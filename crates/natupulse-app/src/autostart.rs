//! Windows 起動時の自動実行（HKCU の Run キー。管理者権限不要）。

use windows::core::w;
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::System::Registry::{
    RegCloseKey, RegDeleteKeyValueW, RegGetValueW, RegOpenCurrentUser, RegSetKeyValueW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, KEY_SET_VALUE, REG_SZ, RRF_RT_REG_SZ,
};

const RUN_KEY: windows::core::PCWSTR = w!("Software\\Microsoft\\Windows\\CurrentVersion\\Run");
const VALUE_NAME: windows::core::PCWSTR = w!("natuPulse");

pub fn command_line() -> String {
    format!("\"{}\" --autostart", crate::paths::get().exe.display())
}

/// Run キーに登録されているか。
pub fn is_enabled() -> bool {
    let mut size: u32 = 0;
    // SAFETY: サイズ取得のみ（データバッファなし）。
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            VALUE_NAME,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    r.is_ok()
}

/// Run キーの値を読む。
fn read(root: HKEY) -> Option<String> {
    let mut buf = vec![0u16; 2048];
    let mut size = (buf.len() * 2) as u32;
    // SAFETY: buf はバイト長 size の書き込み可能な領域。
    let r = unsafe {
        RegGetValueW(
            root,
            RUN_KEY,
            VALUE_NAME,
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut size),
        )
    };
    r.is_ok().then(|| {
        let len = (size as usize / 2).min(buf.len());
        String::from_utf16_lossy(&buf[..len])
            .trim_end_matches('\0')
            .to_string()
    })
}

/// アンインストール時の後始末：この実行ファイルを指す自動実行の登録だけを削除する
/// （別の場所にある natuPulse の登録は消さない）。
///
/// Windows Installer から起動されるため、定義済みハンドル HKEY_CURRENT_USER のキャッシュに頼らず、
/// プロセスのトークンが示す利用者のハイブを RegOpenCurrentUser で開く（Microsoft が
/// サービスや偽装時に推奨している方法）。
pub fn remove_if_own() {
    let mut root = HKEY::default();
    // SAFETY: 開いたキーは最後に RegCloseKey で閉じる。
    if unsafe { RegOpenCurrentUser((KEY_READ | KEY_SET_VALUE).0, &mut root) }.is_err() {
        return;
    }
    if let Some(value) = read(root) {
        if value.to_lowercase() == command_line().to_lowercase() {
            // SAFETY: 値の削除のみ。
            unsafe {
                let _ = RegDeleteKeyValueW(root, RUN_KEY, VALUE_NAME);
            }
        }
    }
    // SAFETY: RegOpenCurrentUser で開いたキーを閉じる。
    unsafe {
        let _ = RegCloseKey(root);
    }
}

pub fn set(enabled: bool) -> Result<(), String> {
    if enabled {
        let data: Vec<u16> = crate::util::wide(&command_line());
        // SAFETY: data は NUL 終端の UTF-16 で、バイト長を正しく渡している。
        let r = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                RUN_KEY,
                VALUE_NAME,
                REG_SZ.0,
                Some(data.as_ptr() as *const _),
                (data.len() * 2) as u32,
            )
        };
        r.ok().map_err(|e| e.to_string())
    } else {
        // SAFETY: 値の削除のみ。
        let r = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, RUN_KEY, VALUE_NAME) };
        if r.is_ok() || r == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("{r:?}"))
        }
    }
}
