//! 通知領域アイコン（Shell_NotifyIconW、NOTIFYICON_VERSION_4）。

use windows::Win32::Foundation::{HWND, RECT};
use windows::Win32::UI::Shell::{
    Shell_NotifyIconGetRect, Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP,
    NIM_ADD, NIM_DELETE, NIM_MODIFY, NIM_SETVERSION, NOTIFYICONDATAW, NOTIFYICONIDENTIFIER,
    NOTIFYICON_VERSION_4, NOTIFY_ICON_MESSAGE,
};
use windows::Win32::UI::WindowsAndMessaging::HICON;

use crate::util::copy_to_buf;

fn notify(message: NOTIFY_ICON_MESSAGE, data: &NOTIFYICONDATAW) -> bool {
    // SAFETY: data は呼び出し中有効な通知アイコンの情報。
    unsafe { Shell_NotifyIconW(message, data).as_bool() }
}

pub struct Tray {
    hwnd: HWND,
    id: u32,
    callback: u32,
    added: bool,
    tip: String,
}

impl Tray {
    pub fn new(hwnd: HWND, id: u32, callback: u32) -> Self {
        Self {
            hwnd,
            id,
            callback,
            added: false,
            tip: String::new(),
        }
    }

    fn data(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
            hWnd: self.hwnd,
            uID: self.id,
            ..Default::default()
        }
    }

    pub fn is_added(&self) -> bool {
        self.added
    }

    /// 通常のコマ送りでは画像だけを送る。失敗したら同じ画像と保存済みの情報で復旧する。
    fn write_icon(
        &self,
        icon: HICON,
        new_tip: Option<&str>,
        mut send: impl FnMut(NOTIFY_ICON_MESSAGE, &NOTIFYICONDATAW) -> bool,
    ) -> bool {
        let mut d = self.data();
        d.hIcon = icon;
        if new_tip.is_none() {
            d.uFlags = NIF_ICON;
            if send(NIM_MODIFY, &d) {
                return true;
            }
        }

        // 更新が失敗しても Explorer に透明アイコンが残っている場合がある。
        // 登録を削除せず全項目の更新を試し、登録が失われていれば追加する。
        d.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        d.uCallbackMessage = self.callback;
        copy_to_buf(&mut d.szTip, new_tip.unwrap_or(&self.tip));
        if !send(NIM_MODIFY, &d) && !send(NIM_ADD, &d) {
            return false;
        }
        d.Anonymous.uVersion = NOTIFYICON_VERSION_4;
        send(NIM_SETVERSION, &d);
        true
    }

    /// アイコンを追加する（Explorer 再起動後の再登録にも使う）。
    pub fn add(&mut self, icon: HICON, tip: &str) -> bool {
        self.added = self.write_icon(icon, Some(tip), notify);
        if self.added {
            tip.clone_into(&mut self.tip);
        }
        self.added
    }

    pub fn set_icon(&mut self, icon: HICON) -> bool {
        if self.added {
            self.added = self.write_icon(icon, None, notify);
        }
        self.added
    }

    /// 失敗した時だけ呼び出し側に再登録を依頼する。再試行待ちの間はタイマーを延長しない。
    pub fn set_tip(&mut self, tip: &str) -> bool {
        self.write_tip(tip, notify)
    }

    fn write_tip(
        &mut self,
        tip: &str,
        send: impl FnOnce(NOTIFY_ICON_MESSAGE, &NOTIFYICONDATAW) -> bool,
    ) -> bool {
        if !self.added || self.tip == tip {
            return true;
        }
        let mut d = self.data();
        d.uFlags = NIF_TIP | NIF_SHOWTIP;
        copy_to_buf(&mut d.szTip, tip);
        self.added = send(NIM_MODIFY, &d);
        if self.added {
            tip.clone_into(&mut self.tip);
        }
        self.added
    }

    pub fn remove(&mut self) {
        if self.added {
            notify(NIM_DELETE, &self.data());
            self.added = false;
        }
    }

    /// アイコンの画面上の位置（ポップアップの配置に使う）。
    pub fn rect(&self) -> Option<RECT> {
        let id = NOTIFYICONIDENTIFIER {
            cbSize: std::mem::size_of::<NOTIFYICONIDENTIFIER>() as u32,
            hWnd: self.hwnd,
            uID: self.id,
            ..Default::default()
        };
        // SAFETY: id は有効な構造体。
        unsafe { Shell_NotifyIconGetRect(&id) }.ok()
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        self.remove();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registration_updates_existing_or_adds_missing_without_deleting() {
        let tray = Tray::new(HWND::default(), 1, 42);
        for exists in [true, false] {
            let mut calls = Vec::new();
            assert!(tray.write_icon(HICON::default(), Some("CPU"), |op, d| {
                calls.push(op);
                if op == NIM_SETVERSION {
                    // SAFETY: NIM_SETVERSION では uVersion を設定している。
                    assert_eq!(unsafe { d.Anonymous.uVersion }, NOTIFYICON_VERSION_4);
                } else {
                    assert_eq!(d.uFlags, NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP);
                    assert_eq!(d.uCallbackMessage, 42);
                    assert_eq!(&d.szTip[..4], crate::util::wide("CPU"));
                }
                op != NIM_MODIFY || exists
            }));
            if exists {
                assert_eq!(calls, [NIM_MODIFY, NIM_SETVERSION]);
            } else {
                assert_eq!(calls, [NIM_MODIFY, NIM_ADD, NIM_SETVERSION]);
            }
        }
    }

    #[test]
    fn animation_recovers_with_requested_image_and_last_tip() {
        let mut tray = Tray::new(HWND::default(), 1, 42);
        tray.tip = "CPU 10%".into();
        let icon = HICON(std::ptr::dangling_mut());
        let mut calls = Vec::new();
        assert!(tray.write_icon(icon, None, |op, d| {
            calls.push(op);
            assert_eq!(d.hIcon, icon);
            if calls.len() == 1 {
                assert_eq!(d.uFlags, NIF_ICON);
                return false;
            }
            assert_eq!(d.uCallbackMessage, 42);
            assert_eq!(&d.szTip[..8], crate::util::wide("CPU 10%"));
            true
        }));
        assert_eq!(calls, [NIM_MODIFY, NIM_MODIFY, NIM_SETVERSION]);
    }

    #[test]
    fn animation_only_retries_when_needed() {
        let tray = Tray::new(HWND::default(), 1, 42);
        for success in [true, false] {
            let mut calls = Vec::new();
            let ok = tray.write_icon(HICON::default(), None, |op, _| {
                calls.push(op);
                success
            });
            assert_eq!(ok, success);
            if success {
                assert_eq!(calls, [NIM_MODIFY]);
            } else {
                assert_eq!(calls, [NIM_MODIFY, NIM_MODIFY, NIM_ADD]);
            }
        }
    }

    #[test]
    fn failed_tooltip_requests_retry_only_once() {
        let mut tray = Tray::new(HWND::default(), 1, 42);
        tray.added = true;
        assert!(tray.write_tip("old", |_, _| true));
        assert!(tray.write_tip("old", |_, _| unreachable!()));
        assert!(!tray.write_tip("new", |op, _| {
            assert_eq!(op, NIM_MODIFY);
            false
        }));
        assert_eq!(tray.tip, "old");
        assert!(!tray.is_added());
        assert!(tray.write_tip("new", |_, _| unreachable!()));
    }
}
