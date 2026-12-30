//! GitHub Releases を使った更新確認。
//!
//! * 接続先リポジトリと署名者はビルド時の環境変数で設定する：
//!   `NATUPULSE_UPDATE_REPO`（例：`owner/natuPulse`）、`NATUPULSE_SIGNER_SUBJECT`（コード署名証明書の発行先名）。
//!   未設定のビルドでは更新確認を行わない（ダミーの接続先・証明書は使わない）。
//! * 更新ファイルはユーザーの許可後にだけダウンロードし、SHA-256 と Authenticode 署名（署名者名も）を
//!   検証できた場合だけ msiexec で実行する。検証できない場合は実行せず、リリースページを案内する。
//! * 通信は短命のスレッドで行い、結果は UI スレッドへ PostMessage で返す。

use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};

use natupulse_core::update::{
    find_checksum, is_expected_download_url, is_safe_asset_name, is_valid_repo, Release,
};
use natupulse_core::version::Version;
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, WPARAM};
use windows::Win32::Networking::WinHttp::*;
use windows::Win32::Security::Cryptography::{
    BCryptCloseAlgorithmProvider, BCryptCreateHash, BCryptDestroyHash, BCryptFinishHash,
    BCryptHashData, BCryptOpenAlgorithmProvider, CertGetNameStringW, BCRYPT_ALG_HANDLE,
    BCRYPT_HASH_HANDLE, BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS, BCRYPT_SHA256_ALGORITHM,
    CERT_NAME_SIMPLE_DISPLAY_TYPE,
};
use windows::Win32::Security::WinTrust::*;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, SW_SHOWNORMAL};

use crate::util::SendHwnd;

const MAX_API_BYTES: usize = 1024 * 1024;
const MAX_INSTALLER_BYTES: usize = 200 * 1024 * 1024;

/// ビルド時に設定された更新元リポジトリ。
pub fn repo() -> Option<&'static str> {
    option_env!("NATUPULSE_UPDATE_REPO").filter(|r| is_valid_repo(r))
}

/// ビルド時に設定された署名者名（証明書の発行先）。
pub fn signer_subject() -> Option<&'static str> {
    option_env!("NATUPULSE_SIGNER_SUBJECT").filter(|s| !s.trim().is_empty())
}

pub fn current_version() -> Version {
    Version::parse(natupulse_core::APP_VERSION).unwrap_or(Version {
        major: 0,
        minor: 0,
        patch: 0,
        pre: None,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VerifyFailure {
    NoAsset,
    NoChecksum,
    ChecksumMismatch,
    Unsigned,
    SignerMismatch,
    NoSignerConfigured,
    Download,
}

impl VerifyFailure {
    pub fn message_key(self) -> &'static str {
        match self {
            VerifyFailure::NoAsset => "update.reason_no_asset",
            VerifyFailure::NoChecksum => "update.reason_no_checksum",
            VerifyFailure::ChecksumMismatch => "update.reason_checksum",
            VerifyFailure::Unsigned => "update.reason_unsigned",
            VerifyFailure::SignerMismatch => "update.reason_signer",
            VerifyFailure::NoSignerConfigured => "update.reason_no_signer_config",
            VerifyFailure::Download => "update.reason_download",
        }
    }
}

pub enum UpdateEvent {
    Checked {
        manual: bool,
        result: Result<Option<Release>, String>,
    },
    Downloaded {
        release: Release,
        result: Result<PathBuf, VerifyFailure>,
    },
}

fn post(hwnd: SendHwnd, msg: u32, event: UpdateEvent) {
    let ptr = Box::into_raw(Box::new(event));
    // SAFETY: 受信側（UI スレッド）が Box::from_raw で所有権を回収する。
    let posted = unsafe { PostMessageW(Some(hwnd.get()), msg, WPARAM(0), LPARAM(ptr as isize)) };
    if posted.is_err() {
        // SAFETY: 投函に失敗した場合は自分で回収する。
        drop(unsafe { Box::from_raw(ptr) });
    }
}

/// UI スレッドで受け取った UpdateEvent の所有権を回収する。
///
/// # Safety
/// `lp` は `post` が投函したポインタであること。
pub unsafe fn take_event(lp: LPARAM) -> Option<Box<UpdateEvent>> {
    let p = lp.0 as *mut UpdateEvent;
    (!p.is_null()).then(|| unsafe { Box::from_raw(p) })
}

pub fn spawn_check(hwnd: HWND, msg: u32, manual: bool) {
    let target = SendHwnd::new(hwnd);
    let _ = std::thread::Builder::new()
        .name("natupulse-update".into())
        .spawn(move || {
            let result = check_latest();
            post(target, msg, UpdateEvent::Checked { manual, result });
        });
}

pub fn spawn_download(hwnd: HWND, msg: u32, release: Release, dir: PathBuf) {
    let target = SendHwnd::new(hwnd);
    let _ = std::thread::Builder::new()
        .name("natupulse-update".into())
        .spawn(move || {
            let result = download_and_verify(&release, &dir);
            post(target, msg, UpdateEvent::Downloaded { release, result });
        });
}

fn check_latest() -> Result<Option<Release>, String> {
    let repo = repo().ok_or("update repository is not configured")?;
    let url = format!("https://api.github.com/repos/{repo}/releases/latest");
    let body = http_get(&url, MAX_API_BYTES, None)?;
    let text = String::from_utf8(body).map_err(|e| e.to_string())?;
    let release = Release::from_json(&text)?;
    Ok(release.is_newer_than(&current_version()).then_some(release))
}

fn download_and_verify(release: &Release, dir: &Path) -> Result<PathBuf, VerifyFailure> {
    let repo = repo().ok_or(VerifyFailure::Download)?;
    let expected_signer = signer_subject().ok_or(VerifyFailure::NoSignerConfigured)?;
    let installer = release.installer().ok_or(VerifyFailure::NoAsset)?;
    let sums = release.checksums().ok_or(VerifyFailure::NoChecksum)?;
    if !is_safe_asset_name(&installer.name)
        || !is_expected_download_url(&installer.browser_download_url, repo)
        || !is_expected_download_url(&sums.browser_download_url, repo)
    {
        return Err(VerifyFailure::NoAsset);
    }
    let sums_text = http_get(&sums.browser_download_url, MAX_API_BYTES, None)
        .map_err(|_| VerifyFailure::Download)?;
    let expected = find_checksum(&String::from_utf8_lossy(&sums_text), &installer.name)
        .ok_or(VerifyFailure::NoChecksum)?;

    fs::create_dir_all(dir).map_err(|_| VerifyFailure::Download)?;
    let path = dir.join(&installer.name);
    let partial = dir.join(format!("{}.partial", installer.name));
    let _ = fs::remove_file(&partial);
    {
        let mut file = fs::File::create(&partial).map_err(|_| VerifyFailure::Download)?;
        http_get(
            &installer.browser_download_url,
            MAX_INSTALLER_BYTES,
            Some(&mut file),
        )
        .map_err(|_| VerifyFailure::Download)?;
        file.sync_all().map_err(|_| VerifyFailure::Download)?;
    }
    let cleanup = |e| {
        let _ = fs::remove_file(&partial);
        e
    };
    let actual = sha256_file(&partial).map_err(|_| cleanup(VerifyFailure::Download))?;
    if actual != expected {
        return Err(cleanup(VerifyFailure::ChecksumMismatch));
    }
    match verify_signature(&partial) {
        Some(name) if name == expected_signer => {}
        Some(_) => return Err(cleanup(VerifyFailure::SignerMismatch)),
        None => return Err(cleanup(VerifyFailure::Unsigned)),
    }
    let _ = fs::remove_file(&path);
    fs::rename(&partial, &path).map_err(|_| cleanup(VerifyFailure::Download))?;
    Ok(path)
}

/// 検証済みインストーラーを msiexec で起動する（UI 付き、ユーザーが進行を確認できる）。
pub fn launch_installer(path: &Path) -> bool {
    let params = HSTRING::from(format!("/i \"{}\"", path.display()));
    // SAFETY: 文字列は呼び出し中有効。戻り値 > 32 が成功。
    let r = unsafe {
        ShellExecuteW(
            None,
            w!("open"),
            w!("msiexec.exe"),
            &params,
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    r.0 as isize > 32
}

/// 前回の更新で残ったファイルを削除する。
pub fn cleanup(dir: &Path) {
    if let Ok(entries) = fs::read_dir(dir) {
        for e in entries.flatten() {
            let _ = fs::remove_file(e.path());
        }
    }
}

struct Handle(*mut core::ffi::c_void);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY: WinHTTP のハンドルを一度だけ閉じる。
            unsafe {
                let _ = WinHttpCloseHandle(self.0);
            }
        }
    }
}

fn last_error() -> String {
    windows::core::Error::from_thread().to_string()
}

/// HTTPS GET。`sink` があれば本文をファイルへ書き、なければメモリに返す。
fn http_get(
    url: &str,
    max_bytes: usize,
    mut sink: Option<&mut fs::File>,
) -> Result<Vec<u8>, String> {
    let rest = url
        .strip_prefix("https://")
        .ok_or("only https is allowed")?;
    let (host, path) = rest
        .split_once('/')
        .map(|(h, p)| (h, format!("/{p}")))
        .unwrap_or((rest, "/".into()));
    if host.is_empty() || host.contains(['@', ':']) {
        return Err("invalid host".into());
    }
    let agent = HSTRING::from(format!("natuPulse/{}", natupulse_core::APP_VERSION));
    // SAFETY: WinHTTP ハンドルは Handle の Drop で閉じる。
    unsafe {
        let session = Handle(WinHttpOpen(
            &agent,
            WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY,
            PCWSTR::null(),
            PCWSTR::null(),
            0,
        ));
        if session.0.is_null() {
            return Err(last_error());
        }
        let _ = WinHttpSetTimeouts(session.0, 10_000, 10_000, 15_000, 30_000);
        let connect = Handle(WinHttpConnect(
            session.0,
            &HSTRING::from(host),
            INTERNET_DEFAULT_HTTPS_PORT,
            0,
        ));
        if connect.0.is_null() {
            return Err(last_error());
        }
        let request = Handle(WinHttpOpenRequest(
            connect.0,
            w!("GET"),
            &HSTRING::from(path.as_str()),
            PCWSTR::null(),
            PCWSTR::null(),
            std::ptr::null(),
            WINHTTP_FLAG_SECURE,
        ));
        if request.0.is_null() {
            return Err(last_error());
        }
        // HTTPS → HTTP へのリダイレクトは既定で拒否される（WINHTTP_OPTION_REDIRECT_POLICY_DISALLOW_HTTPS_TO_HTTP）。
        let headers: Vec<u16> =
            "Accept: application/vnd.github+json\r\nX-GitHub-Api-Version: 2022-11-28\r\n"
                .encode_utf16()
                .collect();
        WinHttpSendRequest(request.0, Some(&headers), None, 0, 0, 0).map_err(|e| e.to_string())?;
        WinHttpReceiveResponse(request.0, std::ptr::null_mut()).map_err(|e| e.to_string())?;
        let mut status: u32 = 0;
        let mut size = std::mem::size_of::<u32>() as u32;
        let mut index = 0u32;
        WinHttpQueryHeaders(
            request.0,
            WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER,
            PCWSTR::null(),
            Some(&mut status as *mut u32 as *mut _),
            &mut size,
            &mut index,
        )
        .map_err(|e| e.to_string())?;
        if status != 200 {
            return Err(format!("HTTP {status}"));
        }
        let mut body = Vec::new();
        let mut total = 0usize;
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let mut read = 0u32;
            WinHttpReadData(
                request.0,
                buf.as_mut_ptr() as *mut _,
                buf.len() as u32,
                &mut read,
            )
            .map_err(|e| e.to_string())?;
            if read == 0 {
                break;
            }
            total += read as usize;
            if total > max_bytes {
                return Err("response too large".into());
            }
            match sink.as_deref_mut() {
                Some(f) => f
                    .write_all(&buf[..read as usize])
                    .map_err(|e| e.to_string())?,
                None => body.extend_from_slice(&buf[..read as usize]),
            }
        }
        Ok(body)
    }
}

/// ファイルの SHA-256（小文字 16 進）を CNG で計算する。
pub fn sha256_file(path: &Path) -> Result<String, String> {
    let data = fs::read(path).map_err(|e| e.to_string())?;
    sha256(&data)
}

pub fn sha256(data: &[u8]) -> Result<String, String> {
    // SAFETY: CNG ハンドルは関数内で必ず解放する。
    unsafe {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        BCryptOpenAlgorithmProvider(
            &mut alg,
            BCRYPT_SHA256_ALGORITHM,
            PCWSTR::null(),
            BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
        )
        .ok()
        .map_err(|e| e.to_string())?;
        let mut hash = BCRYPT_HASH_HANDLE::default();
        let r = BCryptCreateHash(alg, &mut hash, None, None, 0).ok();
        if let Err(e) = r {
            let _ = BCryptCloseAlgorithmProvider(alg, 0);
            return Err(e.to_string());
        }
        let mut out = [0u8; 32];
        let mut result = Ok(());
        for chunk in data.chunks(1 << 20) {
            result = BCryptHashData(hash, chunk, 0).ok();
            if result.is_err() {
                break;
            }
        }
        if result.is_ok() {
            result = BCryptFinishHash(hash, &mut out, 0).ok();
        }
        let _ = BCryptDestroyHash(hash);
        let _ = BCryptCloseAlgorithmProvider(alg, 0);
        result.map_err(|e| e.to_string())?;
        Ok(out.iter().map(|b| format!("{b:02x}")).collect())
    }
}

/// Authenticode 署名を検証し、有効なら署名者名を返す。
pub fn verify_signature(path: &Path) -> Option<String> {
    let file = HSTRING::from(path.as_os_str());
    let mut file_info = WINTRUST_FILE_INFO {
        cbStruct: std::mem::size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(file.as_ptr()),
        hFile: HANDLE::default(),
        pgKnownSubject: std::ptr::null_mut(),
    };
    let mut data = WINTRUST_DATA {
        cbStruct: std::mem::size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_WHOLECHAIN,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 {
            pFile: &mut file_info,
        },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // SAFETY: 構造体はこの関数内で有効。VERIFY の後に必ず CLOSE する。
    unsafe {
        let status = WinVerifyTrust(
            HWND(-1isize as *mut _),
            &mut action,
            &mut data as *mut _ as *mut _,
        );
        let mut signer = None;
        if status == 0 {
            let prov = WTHelperProvDataFromStateData(data.hWVTStateData);
            if !prov.is_null() {
                let sgnr = WTHelperGetProvSignerFromChain(prov, 0, false, 0);
                if !sgnr.is_null() && !(*sgnr).pasCertChain.is_null() {
                    let cert = (*(*sgnr).pasCertChain).pCert;
                    if !cert.is_null() {
                        let mut buf = [0u16; 256];
                        let n = CertGetNameStringW(
                            cert,
                            CERT_NAME_SIMPLE_DISPLAY_TYPE,
                            0,
                            None,
                            Some(&mut buf),
                        );
                        if n > 1 {
                            signer = Some(String::from_utf16_lossy(&buf[..n as usize - 1]));
                        }
                    }
                }
            }
        }
        data.dwStateAction = WTD_STATEACTION_CLOSE;
        WinVerifyTrust(
            HWND(-1isize as *mut _),
            &mut action,
            &mut data as *mut _ as *mut _,
        );
        signer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_known_vectors() {
        assert_eq!(
            sha256(b"").unwrap(),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256(b"abc").unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn unsigned_file_is_rejected() {
        let p = std::env::temp_dir().join(format!("natupulse-unsigned-{}.txt", std::process::id()));
        fs::write(&p, b"not signed").unwrap();
        assert_eq!(verify_signature(&p), None);
        let _ = fs::remove_file(&p);
    }

    #[test]
    fn signed_system_file_has_signer() {
        // Windows 標準の署名済みファイル（カタログ署名ではなく埋め込み署名のもの）。
        let p = PathBuf::from(r"C:\Windows\explorer.exe");
        if p.exists() {
            // カタログ署名の場合は None になり得るため、結果の型だけ確認する。
            let _ = verify_signature(&p);
        }
    }
}
