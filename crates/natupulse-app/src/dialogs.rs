//! 初回案内・アプリ情報・ライセンス・更新・エラーのダイアログ。
//! Windows のダイアログマネージャーにフォーカス、Tab 移動、モーダル処理を任せる。
use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use natupulse_core::i18n::{tr, Lang};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    GetDC, GetMonitorInfoW, GetStockObject, GetTextMetricsW, MonitorFromWindow, ReleaseDC,
    SelectObject, SetBkColor, SetDCBrushColor, SetTextColor, DC_BRUSH, DT_CENTER, DT_LEFT, HDC,
    HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST, TEXTMETRICW,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    ShowScrollBar, DRAWITEMSTRUCT, EM_GETLINECOUNT, EM_SETMARGINS, ODT_MENU,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::SetFocus;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::icons::OwnedIcon;
use crate::theme::{apply_title_bar, Palette};
use crate::ui::{self, inset, rect, ButtonState, Canvas, Fonts};
use crate::util::{hiword, loword, open_file, open_url, scale};

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Welcome,
    App,
    Credits,
    Update,
    Info,
    Warning,
    Error,
}

#[derive(Clone)]
pub enum LinkTarget {
    Web(String),
    PackLicense(PathBuf),
}

#[derive(Clone)]
pub struct Spec {
    pub title: String,
    pub heading: String,
    pub content: String,
    pub expanded: Option<(String, String)>,
    /// コマンドは 100 以上。先頭が主操作。
    pub buttons: Vec<(i32, String)>,
    pub ok_button: bool,
    pub verification: Option<(String, bool)>,
    pub icon: Icon,
    /// 表示名とリンク先。画面の本文を HTML として解釈しない。
    pub links: Vec<(String, LinkTarget)>,
}

impl Spec {
    pub fn simple(title: &str, heading: &str, content: &str, icon: Icon) -> Self {
        Self {
            title: title.into(),
            heading: heading.into(),
            content: content.into(),
            expanded: None,
            buttons: Vec::new(),
            ok_button: true,
            verification: None,
            icon,
            links: Vec::new(),
        }
    }
}

pub struct Outcome {
    pub button: i32,
    pub verified: bool,
}

const OK: usize = 1;
const CANCEL: usize = 2;
const VERIFY: usize = 3;
const NOTES: usize = 4;
const LINK: usize = 5;
const BODY: usize = 6;
const WIDTH: i32 = 488;
const PAD: i32 = 24;
const CONTENT: i32 = WIDTH - 2 * PAD;
const STYLE: u32 =
    WS_POPUP.0 | WS_CAPTION.0 | WS_SYSMENU.0 | WS_CLIPCHILDREN.0 | DS_MODALFRAME as u32;

// 追加の可変長フィールドはメニュー・クラス・タイトルの 3 つの空文字列。
#[repr(C, align(4))]
#[derive(Default)]
struct Template {
    header: DLGTEMPLATE,
    fields: [u16; 3],
}

struct Action {
    id: usize,
    text: String,
    hwnd: HWND,
}

struct State {
    spec: Spec,
    hwnd: HWND,
    footer_y: i32,
    lang: Lang,
    colors: Palette,
    dpi: u32,
    fonts: Fonts,
    actions: Vec<Action>,
    body: HWND,
    expanded: bool,
    verified: bool,
    icon: Option<OwnedIcon>,
}

thread_local! {
    static CURRENT: RefCell<Option<Rc<RefCell<State>>>>=const {RefCell::new(None)};
}

impl State {
    fn new(spec: &Spec, lang: Lang, colors: Palette) -> Self {
        let mut actions = Vec::new();
        let mut add = |id, text: String| {
            actions.push(Action {
                id,
                text,
                hwnd: HWND::default(),
            })
        };
        if let Some((text, _)) = &spec.verification {
            add(VERIFY, text.clone());
        }
        if let Some((text, _)) = &spec.expanded {
            add(NOTES, text.clone());
        }
        if let Some((name, _)) = spec.links.first() {
            add(
                LINK,
                if spec.links.len() == 1 {
                    name.clone()
                } else {
                    tr(lang, "credits.terms").into()
                },
            );
        }
        for (id, label) in &spec.buttons {
            add(*id as usize, label.clone());
        }
        if spec.ok_button || spec.buttons.is_empty() {
            add(
                OK,
                tr(
                    lang,
                    if spec.icon == Icon::Welcome {
                        "firstrun.start"
                    } else {
                        "settings.close"
                    },
                )
                .into(),
            );
        }
        Self {
            spec: spec.clone(),
            hwnd: HWND::default(),
            footer_y: 0,
            lang,
            colors,
            dpi: 96,
            fonts: Fonts::new(96),
            actions,
            body: HWND::default(),
            expanded: false,
            verified: spec.verification.as_ref().is_some_and(|v| v.1),
            icon: None,
        }
    }

    fn content(&self) -> String {
        let mut text = self.spec.content.clone();
        if let Some((label, notes)) = self.spec.expanded.as_ref().filter(|_| self.expanded) {
            text.push_str("\n\n");
            text.push_str(label);
            text.push('\n');
            text.push_str(notes);
        }
        text.replace("\r\n", "\n").replace('\n', "\r\n")
    }

    fn primary(&self) -> usize {
        if self.spec.ok_button {
            OK
        } else {
            self.spec.buttons.first().map_or(OK, |a| a.0 as usize)
        }
    }

    fn name(&self, action: &Action) -> String {
        if action.id == VERIFY {
            format!(
                "{}: {}",
                action.text,
                tr(
                    self.lang,
                    if self.verified {
                        "common.on"
                    } else {
                        "common.off"
                    }
                )
            )
        } else if action.id == NOTES && self.expanded {
            tr(self.lang, "update.hide_notes").into()
        } else {
            action.text.clone()
        }
    }

    fn setup(&mut self, hwnd: HWND) {
        let content = self.content();
        // SAFETY: 本文は標準の読み取り専用コントロール。長い文章をスクロール・選択できる。
        unsafe {
            self.hwnd = hwnd;
            apply_title_bar(hwnd, self.colors.dark);
            let _ = SetWindowTextW(hwnd, &HSTRING::from(&self.spec.title));
            self.body = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("EDIT"),
                &HSTRING::from(content),
                WS_CHILD
                    | WS_VISIBLE
                    | WS_VSCROLL
                    | WINDOW_STYLE((ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32),
                0,
                0,
                1,
                1,
                Some(hwnd),
                Some(HMENU(BODY as _)),
                GetModuleHandleW(None).ok().map(Into::into),
                None,
            )
            .unwrap_or_default();
        }
        for i in 0..self.actions.len() {
            let a = &self.actions[i];
            self.actions[i].hwnd = ui::button(hwnd, a.id, &self.name(a));
        }
    }

    fn layout(&mut self, hwnd: HWND, dpi: u32, position: Option<RECT>) {
        // SAFETY: 各コントロールのサイズを親が所有するフォントで計測する。
        unsafe {
            let mon = if let Some(r) = position {
                windows::Win32::Graphics::Gdi::MonitorFromRect(&r, MONITOR_DEFAULTTONEAREST)
            } else {
                MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST)
            };
            let mut mi = MONITORINFO {
                cbSize: size_of::<MONITORINFO>() as u32,
                ..Default::default()
            };
            if !GetMonitorInfoW(mon, &mut mi).as_bool() {
                return;
            }
            let work = mi.rcWork;
            let usable_height = work.bottom - work.top - scale(52, dpi);
            let d = dpi
                .min(((work.right - work.left - 32).max(1) * 96 / WIDTH) as u32)
                .min((usable_height.max(1) * 96 / 442) as u32)
                .max(64);
            let sc = |v| scale(v, d);
            let fonts = Fonts::new(d);
            SendMessageW(
                self.body,
                WM_SETFONT,
                Some(WPARAM(fonts.body.0 as usize)),
                Some(LPARAM(0)),
            );
            SendMessageW(self.body, EM_SETMARGINS, Some(WPARAM(3)), Some(LPARAM(0)));
            self.fonts = fonts;
            self.dpi = d;
            if matches!(self.spec.icon, Icon::App | Icon::Welcome) {
                self.icon = crate::app::app_icon(sc(44) as u32);
            }
            // EDIT 自身の折り返し行数を使い、短い本文ではスクロールバーを消す。
            let _ = ShowScrollBar(self.body, SB_VERT, false);
            let top = sc(80);
            ui::place(self.body, rect(sc(PAD), top, sc(CONTENT), sc(40)));
            let lines = SendMessageW(self.body, EM_GETLINECOUNT, None, None)
                .0
                .max(1) as i32;
            let mut metrics = TEXTMETRICW::default();
            let dc = GetDC(Some(hwnd));
            let old = SelectObject(dc, HGDIOBJ(self.fonts.body.0));
            let _ = GetTextMetricsW(dc, &mut metrics);
            SelectObject(dc, old);
            ReleaseDC(Some(hwnd), dc);

            let stacked = !self.spec.ok_button;
            let mut reserved = sc(PAD + 32);
            for a in &self.actions {
                reserved += match a.id {
                    VERIFY => sc(52),
                    NOTES | LINK => sc(41),
                    OK => sc(34),
                    _ if stacked => sc(42),
                    _ => 0,
                };
            }
            let max_body = (usable_height - top - reserved).max(sc(48)).min(sc(320));
            let want = (lines * metrics.tmHeight + sc(6)).max(sc(24));
            let body_height = want.min(max_body);
            let style = WINDOW_STYLE(GetWindowLongW(self.body, GWL_STYLE) as u32);
            let new_style = if want > max_body {
                style | WS_TABSTOP
            } else {
                style & !WS_TABSTOP
            };
            SetWindowLongW(self.body, GWL_STYLE, new_style.0 as i32);
            ui::place(self.body, rect(sc(PAD), top, sc(CONTENT), body_height));
            let _ = ShowScrollBar(self.body, SB_VERT, want > max_body);
            let mut y = top + body_height + sc(16);
            let right = sc(WIDTH - PAD);
            self.footer_y = 0;
            for a in &self.actions {
                if self.footer_y == 0 && !matches!(a.id, VERIFY | LINK | NOTES) {
                    self.footer_y = y;
                    y += sc(16);
                }
                let (area, next) = match a.id {
                    VERIFY => (rect(sc(PAD), y, sc(CONTENT), sc(43)), 52),
                    NOTES | LINK => (rect(sc(PAD), y, sc(CONTENT), sc(35)), 41),
                    _ if stacked => (rect(sc(PAD), y, sc(CONTENT), sc(34)), 42),
                    OK => {
                        let w = if self.spec.buttons.is_empty() {
                            sc(118)
                        } else {
                            sc(128)
                        };
                        (rect(right - w, y, w, sc(34)), 34)
                    }
                    _ => (rect(sc(PAD), y, sc(CONTENT - 140), sc(34)), 0),
                };
                ui::place(a.hwnd, area);
                y += sc(next);
            }
            let mut rc = rect(
                0,
                0,
                sc(WIDTH),
                y + sc(PAD) - if stacked { sc(8) } else { 0 },
            );
            let ex = WINDOW_EX_STYLE(GetWindowLongW(hwnd, GWL_EXSTYLE) as u32);
            let _ = AdjustWindowRectExForDpi(&mut rc, WINDOW_STYLE(STYLE), false, ex, dpi);
            let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
            let mut center = work;
            if let Ok(owner) = GetWindow(hwnd, GW_OWNER) {
                if IsWindowVisible(owner).as_bool() && !IsIconic(owner).as_bool() {
                    let _ = GetWindowRect(owner, &mut center);
                }
            }
            let x = position.map_or((center.left + center.right - w) / 2, |r| r.left);
            let y = position.map_or((center.top + center.bottom - h) / 2, |r| r.top);
            let _ = SetWindowPos(
                hwnd,
                None,
                x.clamp(work.left, (work.right - w).max(work.left)),
                y.clamp(work.top, (work.bottom - h).max(work.top)),
                w,
                h,
                SWP_NOZORDER | SWP_NOACTIVATE,
            );
        }
        ui::invalidate(hwnd, None);
    }

    fn paint(&self, c: &Canvas, client: RECT) {
        let p = self.colors;
        let f = &self.fonts;
        c.fill(client, p.card);
        c.fill(
            RECT {
                top: self.footer_y,
                ..client
            },
            p.window,
        );
        c.fill(rect(0, self.footer_y, client.right, 1), p.divider);
        let tile = c.r(PAD, 20, 44, 44);
        if let Some(icon) = &self.icon {
            c.icon(icon.0, tile);
        } else {
            if matches!(self.spec.icon, Icon::App | Icon::Welcome) {
                // SAFETY: アプリの共有アイコン。
                unsafe {
                    if let Ok(icon) =
                        LoadIconW(GetModuleHandleW(None).ok().map(Into::into), PCWSTR(1 as _))
                    {
                        c.icon(icon, tile);
                    }
                }
            } else {
                let (symbol, color) = match self.spec.icon {
                    Icon::Warning => ("\u{E7BA}", p.warn),
                    Icon::Error => ("\u{EA39}", p.high),
                    Icon::Credits => (ui::BOOK, p.link),
                    Icon::Update => (ui::UPDATE, p.link),
                    _ => (ui::INFO, p.link),
                };
                c.text(symbol, tile, f.symbol, color, DT_CENTER);
            }
        }
        c.text(
            &self.spec.heading,
            c.r(PAD + 56, 14, CONTENT - 56, 56),
            f.heading,
            p.text,
            DT_LEFT,
        );
    }

    fn draw(&self, d: &DRAWITEMSTRUCT) {
        let Some(a) = self.actions.iter().find(|a| a.id == d.CtlID as usize) else {
            return;
        };
        let c = Canvas::new(d.hDC, self.dpi);
        let p = self.colors;
        let f = &self.fonts;
        let state = ButtonState::new(d);
        let r = d.rcItem;
        let hot = state.hot || state.pressed;
        let inline = matches!(a.id, VERIFY | NOTES | LINK);
        c.fill(r, if inline { p.card } else { p.window });
        if a.id == VERIFY {
            if hot {
                c.round(r, 4, state.bg(&p), state.bg(&p));
            }
            c.text(
                &a.text,
                RECT {
                    right: r.right - c.s(72),
                    ..r
                },
                f.body,
                p.text,
                DT_LEFT,
            );
            c.toggle(r, self.verified, state, &p);
        } else if matches!(a.id, NOTES | LINK) {
            let ink = if hot && p.high_contrast {
                c.round(r, 4, p.accent, p.accent);
                p.on_accent
            } else {
                if hot {
                    c.round(r, 4, p.control_hover, p.control_hover);
                }
                p.link
            };
            let symbol = if a.id == LINK {
                ui::EXTERNAL
            } else if self.expanded {
                "\u{E70E}"
            } else {
                ui::DOWN
            };
            c.text(
                symbol,
                rect(c.s(6), 0, c.s(24), r.bottom),
                f.small_symbol,
                ink,
                DT_CENTER,
            );
            c.text(
                &self.name(a),
                RECT { left: c.s(36), ..r },
                f.body,
                ink,
                DT_LEFT,
            );
        } else {
            let ink = c.control(r, state, a.id == self.primary(), &p);
            c.text(&a.text, inset(r, c.s(8), 0), f.body, ink, DT_CENTER);
        }
        if state.focused {
            c.focus(r, &p);
        }
    }
}

fn command(hwnd: HWND, state: &RefCell<State>, id: usize) {
    // SAFETY: DialogBox の内部ループに戻る前に借用を解放する。
    unsafe {
        match id {
            CANCEL => {
                let _ = EndDialog(hwnd, CANCEL as isize);
            }
            VERIFY | NOTES => {
                let (control, text, body) = {
                    let Ok(mut s) = state.try_borrow_mut() else {
                        return;
                    };
                    if id == VERIFY {
                        s.verified = !s.verified;
                    } else {
                        s.expanded = !s.expanded;
                    }
                    let Some(a) = s.actions.iter().find(|a| a.id == id) else {
                        return;
                    };
                    (
                        a.hwnd,
                        s.name(a),
                        (id == NOTES).then(|| (s.body, s.content())),
                    )
                };
                ui::set_text(control, &text);
                if let Some((body, content)) = body {
                    ui::set_text(body, &content);
                    let mut rc = RECT::default();
                    let _ = GetWindowRect(hwnd, &mut rc);
                    if let Ok(mut s) = state.try_borrow_mut() {
                        s.layout(hwnd, GetDpiForWindow(hwnd), Some(rc));
                    }
                }
            }
            LINK => {
                let (button, links, colors) = {
                    let s = state.borrow();
                    let Some(a) = s.actions.iter().find(|a| a.id == id) else {
                        return;
                    };
                    (a.hwnd, s.spec.links.clone(), s.colors)
                };
                let index = if links.len() == 1 {
                    Some(0)
                } else {
                    let labels = links
                        .iter()
                        .map(|(name, _)| name.clone())
                        .collect::<Vec<_>>();
                    crate::menu::choose(hwnd, button, &labels, usize::MAX, colors)
                };
                match index.and_then(|n| links.get(n)) {
                    Some((_, LinkTarget::Web(url))) if url.starts_with("https://") => open_url(url),
                    Some((_, LinkTarget::PackLicense(path))) => open_file(path),
                    _ => {}
                }
            }
            _ => {
                let Ok(s) = state.try_borrow() else {
                    return;
                };
                // Enter の既定動作は常に安全な「閉じる」か「後で」にする。
                let id = if id == OK && !s.spec.ok_button {
                    103
                } else {
                    id
                };
                if s.actions.iter().any(|a| a.id == id) {
                    let _ = EndDialog(hwnd, id as isize);
                }
            }
        }
    }
}

unsafe extern "system" fn dialog_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> isize {
    let Some(st) = CURRENT.with(|cell| cell.borrow().clone()) else {
        return 0;
    };
    // SAFETY: メッセージごとの構造体は Windows の呼び出し中だけ読む。
    unsafe {
        if matches!(msg, WM_DRAWITEM | WM_MEASUREITEM) && crate::menu::handle(msg, lp).is_some() {
            SetWindowLongPtrW(hwnd, WINDOW_LONG_PTR_INDEX(DWLP_MSGRESULT as i32), 1);
            return 1;
        }
        match msg {
            WM_INITDIALOG => {
                let (control, id) = {
                    let mut s = st.borrow_mut();
                    s.setup(hwnd);
                    s.layout(hwnd, GetDpiForWindow(hwnd).max(96), None);
                    let action = s.actions.last().unwrap();
                    (action.hwnd, action.id)
                };
                SendMessageW(hwnd, DM_SETDEFID, Some(WPARAM(id)), None);
                if !cfg!(test) {
                    let _ = SetFocus(Some(control));
                }
                return 0;
            }
            WM_ERASEBKGND => return 1,
            WM_PAINT | WM_PRINTCLIENT => {
                if let Ok(s) = st.try_borrow() {
                    ui::paint(
                        hwnd,
                        s.dpi,
                        (msg == WM_PRINTCLIENT).then_some(HDC(wp.0 as _)),
                        |c, r, _| s.paint(c, r),
                    );
                    return 1;
                }
            }
            WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
                if let Ok(s) = st.try_borrow() {
                    let p = s.colors;
                    let dc = HDC(wp.0 as _);
                    SetTextColor(dc, p.text);
                    SetBkColor(dc, p.card);
                    SetDCBrushColor(dc, p.card);
                    return GetStockObject(DC_BRUSH).0 as isize;
                }
            }
            WM_DRAWITEM if lp.0 != 0 => {
                let dis = &*(lp.0 as *const DRAWITEMSTRUCT);
                if dis.CtlType != ODT_MENU {
                    if let Ok(s) = st.try_borrow() {
                        s.draw(dis);
                        SetWindowLongPtrW(hwnd, WINDOW_LONG_PTR_INDEX(DWLP_MSGRESULT as i32), 1);
                        return 1;
                    }
                }
            }
            WM_COMMAND if hiword(wp.0) == BN_CLICKED => {
                command(hwnd, &st, loword(wp.0) as usize);
                return 1;
            }
            WM_DPICHANGED if lp.0 != 0 => {
                if let Ok(mut s) = st.try_borrow_mut() {
                    s.layout(hwnd, hiword(wp.0).max(96), Some(*(lp.0 as *const RECT)));
                }
                return 1;
            }
            WM_CLOSE => {
                let _ = EndDialog(hwnd, CANCEL as isize);
                return 1;
            }
            _ => {}
        }
    }
    0
}

fn template() -> Template {
    Template {
        header: DLGTEMPLATE {
            style: STYLE,
            cx: 240,
            cy: 140,
            ..Default::default()
        },
        ..Default::default()
    }
}

pub fn sync_colors(colors: Palette) {
    let Some(state) = CURRENT.with(|cell| cell.borrow().clone()) else {
        return;
    };
    let Ok(mut s) = state.try_borrow_mut() else {
        return;
    };
    s.colors = colors;
    let hwnd = s.hwnd;
    drop(s);
    apply_title_bar(hwnd, colors.dark);
    // SAFETY: 本文とボタンを含めて再描画。選択、スクロール位置、フォーカスは維持する。
    unsafe {
        use windows::Win32::Graphics::Gdi::{RedrawWindow, RDW_ALLCHILDREN, RDW_INVALIDATE};
        let _ = RedrawWindow(Some(hwnd), None, None, RDW_INVALIDATE | RDW_ALLCHILDREN);
    }
}

pub fn show(spec: &Spec, lang: Lang, colors: Palette) -> Outcome {
    let cancel = Outcome {
        button: CANCEL as i32,
        verified: spec.verification.as_ref().is_some_and(|v| v.1),
    };
    if CURRENT.with(|c| c.borrow().is_some()) {
        return cancel;
    }
    let state = Rc::new(RefCell::new(State::new(spec, lang, colors)));
    CURRENT.with(|c| c.replace(Some(Rc::clone(&state))));
    let template = template();
    // SAFETY: テンプレートは DWORD 境界に配置し、モーダルループの終了まで保持する。
    let result = unsafe {
        let parent = crate::settings_window::current()
            .filter(|h| IsWindowVisible(*h).as_bool() && !IsIconic(*h).as_bool());
        DialogBoxIndirectParamW(
            GetModuleHandleW(None).ok().map(Into::into),
            &template.header,
            parent,
            Some(dialog_proc),
            LPARAM(0),
        )
    };
    CURRENT.with(|c| c.take());
    if result == -1 {
        crate::log_error!("DialogBoxIndirectParamW failed");
        // SAFETY: 作成に失敗してもエラーは通知し、更新などの操作は実行しない。
        unsafe {
            MessageBoxW(
                None,
                &HSTRING::from(spec.content.as_str()),
                &HSTRING::from(spec.title.as_str()),
                MB_OK,
            );
        }
        return cancel;
    }
    if result == 0 || result == CANCEL as isize {
        return cancel;
    }
    let verified = state.borrow().verified;
    Outcome {
        button: result as i32,
        verified,
    }
}

#[cfg(test)]
pub fn capture(spec: &Spec, lang: Lang, colors: Palette, name: &str) {
    let state = Rc::new(RefCell::new(State::new(spec, lang, colors)));
    CURRENT.with(|c| c.replace(Some(Rc::clone(&state))));
    let tpl = template();
    // SAFETY: テスト時は同じテンプレートから非表示のモデルレスウィンドウを作成する。
    unsafe {
        let hwnd = CreateDialogIndirectParamW(
            GetModuleHandleW(None).ok().map(Into::into),
            &tpl.header,
            None,
            Some(dialog_proc),
            LPARAM(0),
        )
        .unwrap();
        crate::visual_tests::capture(hwnd, name);
        if spec.expanded.is_some() {
            command(hwnd, &state, NOTES);
            crate::visual_tests::capture(hwnd, &format!("{name}-notes"));
        }
        DestroyWindow(hwnd).unwrap();
    }
    CURRENT.with(|c| c.take());
}
