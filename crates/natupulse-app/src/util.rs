//! Win32 まわりの小さな共通処理。

use std::path::Path;

use windows::core::{HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, WPARAM};
use windows::Win32::Globalization::GetUserDefaultUILanguage;
use windows::Win32::UI::Shell::ShellExecuteW;
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// NUL 終端付き UTF-16。
pub fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// 固定長バッファ（`szTip` など）へ切り詰めてコピーする。
pub fn copy_to_buf(buf: &mut [u16], s: &str) {
    let mut n = 0;
    for (i, c) in s
        .encode_utf16()
        .take(buf.len().saturating_sub(1))
        .enumerate()
    {
        buf[i] = c;
        n = i + 1;
    }
    buf[n] = 0;
}

pub fn loword(v: usize) -> u32 {
    (v & 0xFFFF) as u32
}

pub fn hiword(v: usize) -> u32 {
    ((v >> 16) & 0xFFFF) as u32
}

/// `GET_X_LPARAM` / `GET_Y_LPARAM` 相当（符号付き）。
pub fn point_from_wparam(wp: WPARAM) -> (i32, i32) {
    (
        (wp.0 & 0xFFFF) as u16 as i16 as i32,
        ((wp.0 >> 16) & 0xFFFF) as u16 as i16 as i32,
    )
}

/// 96 DPI 基準の値を指定 DPI に換算する。
pub fn scale(v: i32, dpi: u32) -> i32 {
    ((v as i64 * dpi as i64 + 48) / 96) as i32
}

/// OS の UI 言語が日本語か。
pub fn os_is_japanese() -> bool {
    // SAFETY: 引数なしの読み取り専用 API。
    let lang = unsafe { GetUserDefaultUILanguage() };
    lang & 0x3FF == 0x11
}

/// 許可したスキームの URL だけを既定のアプリで開く。
pub fn open_url(url: &str) {
    let allowed = url.starts_with("https://") || url.starts_with("ms-settings:");
    if !allowed || url.contains(char::is_whitespace) {
        crate::log_warn!("refused to open url: {url}");
        return;
    }
    shell_open(&HSTRING::from(url));
}

/// ローカルファイルを既定のアプリで開く（存在するファイルのみ）。
pub fn open_file(path: &Path) {
    if path.is_file() {
        shell_open(&HSTRING::from(path.as_os_str()));
    }
}

fn shell_open(target: &HSTRING) {
    // SAFETY: すべての文字列は呼び出し中有効。
    unsafe {
        ShellExecuteW(
            None,
            &HSTRING::from("open"),
            target,
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        );
    }
}

pub fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// HWND をスレッド間で受け渡すためのラッパー。
#[derive(Clone, Copy, Debug)]
pub struct SendHwnd(pub isize);

impl SendHwnd {
    pub fn new(h: HWND) -> Self {
        SendHwnd(h.0 as isize)
    }
    pub fn get(self) -> HWND {
        HWND(self.0 as *mut _)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wide_is_nul_terminated() {
        assert_eq!(wide("ab"), vec![97, 98, 0]);
    }

    #[test]
    fn copy_truncates() {
        let mut buf = [1u16; 4];
        copy_to_buf(&mut buf, "abcdef");
        assert_eq!(buf, [97, 98, 99, 0]);
    }

    #[test]
    fn signed_points() {
        let wp = WPARAM(((-5i16 as u16 as usize) << 16) | (10u16 as usize));
        assert_eq!(point_from_wparam(wp), (10, -5));
    }

    #[test]
    fn dpi_scale() {
        assert_eq!(scale(16, 96), 16);
        assert_eq!(scale(16, 144), 24);
        assert_eq!(scale(16, 120), 20);
        assert_eq!(scale(16, 192), 32);
    }
}
