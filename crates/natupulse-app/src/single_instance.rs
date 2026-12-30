//! 二重起動の防止。

use windows::core::w;
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ALREADY_EXISTS, HANDLE};
use windows::Win32::System::Threading::CreateMutexW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, FindWindowW, PostMessageW, RegisterWindowMessageW, ASFW_ANY,
};

use crate::app::MAIN_CLASS;

pub struct InstanceGuard(HANDLE);

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        // SAFETY: CreateMutexW で得たハンドルを一度だけ閉じる。
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// ログオンセッション内で唯一のインスタンスなら `Some`。
pub fn acquire() -> Option<InstanceGuard> {
    // SAFETY: 名前付きミューテックスの作成。
    let handle = unsafe {
        CreateMutexW(
            None,
            false,
            w!("Local\\natuPulse.SingleInstance.{8C1E7A52-3F0B-4D7E-9A61-2B5C4E9F0D13}"),
        )
    };
    match handle {
        Ok(h) => {
            // SAFETY: 直前の API のエラーコードを読む。
            if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
                unsafe {
                    let _ = CloseHandle(h);
                }
                None
            } else {
                Some(InstanceGuard(h))
            }
        }
        // 作成に失敗した場合は起動を妨げない。
        Err(_) => Some(InstanceGuard(HANDLE::default())),
    }
}

pub fn show_message_id() -> u32 {
    // SAFETY: 定数文字列でメッセージを登録する。
    unsafe { RegisterWindowMessageW(w!("natuPulse.ShowPopup")) }
}

pub fn settings_message_id() -> u32 {
    // SAFETY: 定数文字列でメッセージを登録する。
    unsafe { RegisterWindowMessageW(w!("natuPulse.ShowSettings")) }
}

/// 起動済みのインスタンスにポップアップ（`open_settings` なら設定画面）の表示を依頼する。
pub fn notify_existing(open_settings: bool) {
    // SAFETY: クラス名で既存ウィンドウを探し、メッセージを送るだけ。
    unsafe {
        if let Ok(hwnd) = FindWindowW(MAIN_CLASS, None) {
            let _ = AllowSetForegroundWindow(ASFW_ANY);
            let _ = PostMessageW(
                Some(hwnd),
                if open_settings {
                    settings_message_id()
                } else {
                    show_message_id()
                },
                Default::default(),
                Default::default(),
            );
        }
    }
}
