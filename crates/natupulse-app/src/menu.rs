//! 通知領域と設定の選択欄で使うメニュー。移動・選択とサブメニューは Windows に任せる。
use std::cell::RefCell;

use natupulse_core::i18n::{tr, Lang};
use windows::core::PWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    CreateSolidBrush, DeleteObject, GetDC, MonitorFromPoint, ReleaseDC, DT_CENTER, DT_LEFT, HBRUSH,
    HGDIOBJ, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::UI::Controls::{
    DRAWITEMSTRUCT, MEASUREITEMSTRUCT, ODS_DISABLED, ODS_SELECTED, ODT_MENU,
};
use windows::Win32::UI::HiDpi::{
    GetDpiForMonitor, GetDpiForWindow, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::settings_window::Choice;
use crate::theme::Palette;
use crate::ui::{self, inset, rect, Canvas, Fonts};
use crate::util::{scale, wide};

pub const ID_PAUSE: u32 = 10;
pub const ID_AUTOSTART: u32 = 11;
pub const ID_SETTINGS: u32 = 12;
pub const ID_ABOUT: u32 = 13;
pub const ID_EXIT: u32 = 14;
pub const ID_METRIC_BASE: u32 = 100;
pub const ID_CHARACTER_BASE: u32 = 200;
pub const MAX_CHARACTERS: usize = 200;

pub struct Model {
    pub lang: Lang,
    pub colors: Palette,
    pub metric: Choice,
    pub characters: Vec<String>,
    pub current_character: Option<usize>,
    pub pause: crate::pause::Pause,
    pub autostart: bool,
}

struct Item {
    text: String,
    glyph: &'static str,
    selected: bool,
    width: i32,
}

struct Style {
    dpi: u32,
    fonts: Fonts,
    colors: Palette,
    items: Vec<Item>,
}

thread_local! {
    // TrackPopupMenuEx の内部メッセージループからも参照できるようにする。
    static ACTIVE: RefCell<Option<Style>> = const { RefCell::new(None) };
}

/// 表示中のメニューの背景ブラシは TrackPopupMenuEx が保持するので、色の切替時に閉じる。
pub fn colors_changed() {
    if ACTIVE.with(|s| s.borrow().is_some()) {
        // SAFETY: この UI スレッドの追跡中メニューだけが対象。
        unsafe {
            let _ = EndMenu();
        }
    }
}

/// WM_MEASUREITEM / WM_DRAWITEM の lParam を、メニュー表示中のみ扱う。
pub unsafe fn handle(msg: u32, lp: LPARAM) -> Option<LRESULT> {
    if lp.0 == 0 {
        return None;
    }
    ACTIVE.with(|active| {
        let style = active.try_borrow().ok()?;
        let s = style.as_ref()?;
        match msg {
            WM_MEASUREITEM => {
                // SAFETY: このメッセージでは Windows が MEASUREITEMSTRUCT を渡す。
                let m = unsafe { &mut *(lp.0 as *mut MEASUREITEMSTRUCT) };
                if m.CtlType != ODT_MENU {
                    return None;
                }
                let item = s.items.get(m.itemData)?;
                let check = unsafe { GetSystemMetricsForDpi(SM_CXMENUCHECK, s.dpi) };
                m.itemWidth = (item.width - check).max(1) as u32;
                m.itemHeight = scale(if item.text.is_empty() { 9 } else { 36 }, s.dpi) as u32;
            }
            WM_DRAWITEM => {
                // SAFETY: このメッセージでは Windows が DRAWITEMSTRUCT を渡す。
                let d = unsafe { &*(lp.0 as *const DRAWITEMSTRUCT) };
                if d.CtlType != ODT_MENU {
                    return None;
                }
                let item = s.items.get(d.itemData)?;
                let c = Canvas::new(d.hDC, s.dpi);
                let r = d.rcItem;
                let p = s.colors;
                c.fill(r, p.card);
                if item.text.is_empty() {
                    c.fill(
                        rect(
                            r.left + c.s(10),
                            (r.top + r.bottom) / 2,
                            r.right - r.left - c.s(20),
                            1,
                        ),
                        p.divider,
                    );
                } else {
                    let disabled = d.itemState.0 & ODS_DISABLED.0 != 0;
                    let hot = !disabled && d.itemState.0 & ODS_SELECTED.0 != 0;
                    let highlighted = hot && p.high_contrast;
                    let hover = if highlighted {
                        p.accent
                    } else {
                        p.control_hover
                    };
                    if hot {
                        c.round(inset(r, c.s(4), c.s(1)), 4, hover, hover);
                    }
                    let glyph = if item.selected { ui::CHECK } else { item.glyph };
                    let color = if disabled {
                        p.disabled
                    } else if highlighted {
                        p.on_accent
                    } else if item.selected {
                        p.link
                    } else if hot {
                        p.text
                    } else {
                        p.subtext
                    };
                    c.text(
                        glyph,
                        RECT {
                            left: r.left + c.s(7),
                            right: r.left + c.s(37),
                            ..r
                        },
                        s.fonts.symbol,
                        color,
                        DT_CENTER,
                    );
                    c.text(
                        &item.text,
                        RECT {
                            left: r.left + c.s(43),
                            right: r.right - c.s(17),
                            ..r
                        },
                        s.fonts.body,
                        if disabled {
                            p.disabled
                        } else if highlighted {
                            p.on_accent
                        } else {
                            p.text
                        },
                        DT_LEFT,
                    );
                }
            }
            _ => return None,
        }
        Some(LRESULT(1))
    })
}

struct Menu {
    root: HMENU,
    brush: HBRUSH,
    style: Option<Style>,
}

impl Drop for Menu {
    fn drop(&mut self) {
        // SAFETY: 追加したサブメニューは親と一緒に破棄する。
        unsafe {
            let _ = DestroyMenu(self.root);
            let _ = DeleteObject(HGDIOBJ(self.brush.0));
        }
    }
}

impl Menu {
    fn new(dpi: u32, colors: Palette) -> Option<Self> {
        if ACTIVE.with(|s| s.borrow().is_some()) {
            return None;
        }
        // SAFETY: 成功時のハンドルは Menu が所有する。
        unsafe {
            let root = CreatePopupMenu().ok()?;
            Some(Self {
                root,
                brush: CreateSolidBrush(colors.card),
                style: Some(Style {
                    dpi,
                    fonts: Fonts::new(dpi),
                    colors,
                    items: Vec::new(),
                }),
            })
        }
    }

    fn insert(
        &mut self,
        parent: HMENU,
        command: u32,
        submenu: Option<HMENU>,
        mut item: Item,
    ) -> bool {
        let s = self.style.as_mut().unwrap();
        let mut name = wide(&item.text);
        // SAFETY: 項目データには添字を渡す。文字列は InsertMenuItemW がコピーする。
        unsafe {
            if !item.text.is_empty() {
                let dc = GetDC(None);
                let width =
                    Canvas::new(dc, s.dpi).width(&item.text, s.fonts.body) + scale(72, s.dpi);
                ReleaseDC(None, dc);
                item.width = item.width.max(width.min(scale(520, s.dpi)));
            }
            let mut info = MENUITEMINFOW {
                cbSize: size_of::<MENUITEMINFOW>() as u32,
                fMask: MIIM_FTYPE | MIIM_ID | MIIM_STRING | MIIM_DATA | MIIM_STATE,
                fType: MFT_OWNERDRAW,
                wID: command,
                dwTypeData: PWSTR(name.as_mut_ptr()),
                dwItemData: s.items.len(),
                fState: if item.selected {
                    MFS_CHECKED
                } else {
                    MFS_ENABLED
                },
                ..Default::default()
            };
            if let Some(sub) = submenu {
                info.fMask |= MIIM_SUBMENU;
                info.hSubMenu = sub;
            }
            if item.text.is_empty() {
                info.fType |= MFT_SEPARATOR;
                info.fState = MFS_DISABLED;
            }
            if InsertMenuItemW(parent, u32::MAX, true, &info).is_err() {
                return false;
            }
            s.items.push(item);
            true
        }
    }

    fn action(&mut self, id: u32, text: &str, glyph: &'static str, checked: bool) {
        let width = scale(222, self.style.as_ref().unwrap().dpi);
        self.insert(
            self.root,
            id,
            None,
            Item {
                text: text.into(),
                glyph,
                selected: checked,
                width,
            },
        );
    }

    fn separator(&mut self) {
        self.action(0, "", "", false);
    }

    fn choices(
        &mut self,
        parent: HMENU,
        base: u32,
        items: &[String],
        selected: Option<usize>,
        width: i32,
    ) {
        for (i, text) in items.iter().enumerate() {
            self.insert(
                parent,
                base + i as u32,
                None,
                Item {
                    text: text.clone(),
                    glyph: "",
                    selected: selected == Some(i),
                    width,
                },
            );
        }
    }

    fn submenu(
        &mut self,
        text: &str,
        glyph: &'static str,
        base: u32,
        items: &[String],
        selected: Option<usize>,
    ) {
        if items.is_empty() {
            return;
        }
        // SAFETY: 所有権の移譲に失敗した場合はここで解放する。
        unsafe {
            let Ok(child) = CreatePopupMenu() else {
                return;
            };
            let dpi = self.style.as_ref().unwrap().dpi;
            self.choices(child, base, items, selected, scale(146, dpi));
            if !self.insert(
                self.root,
                0,
                Some(child),
                Item {
                    text: text.into(),
                    glyph,
                    selected: false,
                    width: scale(222, dpi),
                },
            ) {
                let _ = DestroyMenu(child);
            }
        }
    }

    fn track(mut self, owner: HWND, pos: POINT, exclude: Option<RECT>) -> u32 {
        let params = exclude.map(|rc| TPMPARAMS {
            cbSize: size_of::<TPMPARAMS>() as u32,
            rcExclude: rc,
        });
        let mut flags = TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON;
        if exclude.is_some() {
            flags |= TPM_LEFTALIGN | TPM_TOPALIGN | TPM_VERTICAL;
        } else {
            flags |= TPM_BOTTOMALIGN;
            // SAFETY: 読み取り専用のシステム設定。
            if unsafe { GetSystemMetrics(SM_MENUDROPALIGNMENT) } != 0 {
                flags |= TPM_RIGHTALIGN;
            }
        }
        ACTIVE.with(|style| *style.borrow_mut() = self.style.take());
        // SAFETY: 消費するまでメニューと描画情報を保持する。内部ループには借用を持ち込まない。
        let cmd = unsafe {
            let info = MENUINFO {
                cbSize: size_of::<MENUINFO>() as u32,
                fMask: MIM_BACKGROUND | MIM_APPLYTOSUBMENUS,
                hbrBack: self.brush,
                ..Default::default()
            };
            let _ = SetMenuInfo(self.root, &info);
            let _ = SetForegroundWindow(owner);
            let result = TrackPopupMenuEx(
                self.root,
                flags.0,
                pos.x,
                pos.y,
                owner,
                params.as_ref().map(std::ptr::from_ref),
            );
            let _ = PostMessageW(Some(owner), WM_NULL, WPARAM(0), LPARAM(0));
            result.0 as u32
        };
        ACTIVE.with(|style| style.borrow_mut().take());
        cmd
    }
}

pub fn choose(
    hwnd: HWND,
    ctl: HWND,
    items: &[String],
    selected: usize,
    colors: Palette,
) -> Option<usize> {
    let mut r = RECT::default();
    // SAFETY: 表示中の設定画面の子コントロール。
    let dpi = unsafe {
        GetWindowRect(ctl, &mut r).ok()?;
        GetDpiForWindow(ctl).max(96)
    };
    let mut menu = Menu::new(dpi, colors)?;
    menu.choices(menu.root, 1, items, Some(selected), r.right - r.left);
    let result = menu.track(
        hwnd,
        POINT {
            x: r.left,
            y: r.bottom,
        },
        Some(r),
    );
    result
        .checked_sub(1)
        .map(|n| n as usize)
        .filter(|n| *n < items.len() && *n != selected)
}

pub fn show(hwnd: HWND, model: &Model, x: i32, y: i32) -> u32 {
    let pt = POINT { x, y };
    let (mut dpi, mut dy) = (96, 96);
    // SAFETY: アイコンがあるモニターの倍率を読む。
    unsafe {
        let _ = GetDpiForMonitor(
            MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST),
            MDT_EFFECTIVE_DPI,
            &mut dpi,
            &mut dy,
        );
    }
    let Some(mut menu) = Menu::new(dpi.max(96), model.colors) else {
        return 0;
    };
    let t = |key| tr(model.lang, key);
    menu.action(ID_SETTINGS, t("menu.settings"), ui::SETTINGS, false);
    menu.action(
        ID_PAUSE,
        t(model.pause.action_key()),
        if model.pause == crate::pause::Pause::Manual {
            ui::PLAY
        } else {
            ui::PAUSE
        },
        false,
    );
    if model.pause.automatic() {
        // SAFETY: 自分のメニューの一時停止コマンドだけを無効化する。
        unsafe {
            let _ = EnableMenuItem(menu.root, ID_PAUSE, MF_BYCOMMAND | MF_GRAYED);
        }
    }
    menu.separator();
    if model.characters.len() > 1 {
        menu.submenu(
            t("menu.character"),
            ui::HEART,
            ID_CHARACTER_BASE,
            &model.characters[..model.characters.len().min(MAX_CHARACTERS)],
            model.current_character,
        );
    }
    if !model.metric.items.is_empty() {
        menu.submenu(
            t("menu.metric"),
            ui::MONITOR,
            ID_METRIC_BASE,
            &model.metric.items,
            Some(model.metric.selected),
        );
    }
    menu.action(
        ID_AUTOSTART,
        t("menu.autostart"),
        ui::STARTUP,
        model.autostart,
    );
    menu.separator();
    menu.action(ID_ABOUT, t("menu.about"), ui::INFO, false);
    menu.action(ID_EXIT, t("menu.exit"), "\u{E8BB}", false);
    menu.track(hwnd, pt, None)
}
