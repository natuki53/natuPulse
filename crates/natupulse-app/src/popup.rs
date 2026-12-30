//! 左クリックで開く使用率パネル。計測はアプリに任せ、表示する値が変わった時だけ描画する。
use natupulse_core::i18n::{tr, Lang};
use natupulse_core::metrics::{MetricKind, Reading, Snapshot};
use natupulse_core::settings::PanelStyle;
use std::cell::RefCell;
use std::rc::Rc;
use windows::core::{w, HSTRING, PCWSTR, PWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Dwm::{
    DwmSetWindowAttribute, DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND,
};
use windows::Win32::Graphics::Gdi::{
    GetMonitorInfoW, MonitorFromPoint, DT_CENTER, DT_LEFT, DT_RIGHT, HDC, MONITORINFO,
    MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    DRAWITEMSTRUCT, NMHDR, NMTTDISPINFOW, TOOLTIPS_CLASSW, TTF_IDISHWND, TTF_SUBCLASS,
    TTM_ADDTOOLW, TTN_GETDISPINFOW, TTS_ALWAYSTIP, TTS_NOPREFIX, TTTOOLINFOW,
};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    EnableWindow, GetAsyncKeyState, VK_ESCAPE, VK_LBUTTON, VK_RBUTTON,
};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::{WM_POPUP_CLOSED, WM_POPUP_MENU, WM_UI_COMMAND};
use crate::chart;
use crate::history::Plot;
use crate::icons::OwnedIcon;
use crate::settings_window::{CMD_PAUSE, CMD_SETTINGS};
use crate::theme::{apply_title_bar, Palette};
use crate::ui::{self, rect, ButtonState, Canvas, Fonts, Window};
use crate::util::{loword, scale};

const CLASS: PCWSTR = w!("natuPulse.Popup");
const TIMER_TRAY_PRESS: usize = 1;
const CMD_MENU: usize = 200;
const ACTIONS: [usize; 3] = [CMD_PAUSE, CMD_SETTINGS, CMD_MENU];
const WIDTH: i32 = 380;
const HEADER: i32 = 62;
const EMPTY_ROW: i32 = 58;
const RATE_HEIGHT: i32 = 21;
const MARGIN: i32 = 12;
const ICON_LOGICAL: i32 = 32;

#[derive(Clone, Debug, PartialEq)]
pub struct PopupRow {
    pub label: String,
    pub value: String,
    pub detail: String,
    pub fraction: Option<f32>,
    pub rates: Option<[String; 2]>,
    pub plot: Plot,
}

fn format_rate(value: f64) -> String {
    if !value.is_finite() || value < 0.0 {
        return "—".into();
    }
    if value > 0.0 && value < 1.0 {
        return "<1 B/s".into();
    }
    let mut scaled = value;
    let mut unit = "B/s";
    for next in ["KB/s", "MB/s", "GB/s", "TB/s"] {
        if scaled < 999.5 {
            break;
        }
        scaled /= 1000.0;
        unit = next;
    }
    let digits = usize::from(unit != "B/s" && scaled < 100.0 && scaled.fract() != 0.0);
    format!("{scaled:.digits$} {unit}")
}

pub fn rate_labels(lang: Lang, kind: MetricKind, snapshot: &Snapshot) -> Option<[String; 2]> {
    let (labels, rates) = match kind {
        MetricKind::Network => (["popup.receive", "popup.send"], snapshot.network_rates),
        MetricKind::Storage => (["popup.read", "popup.write"], snapshot.storage_rates),
        _ => return None,
    };
    let missing = if matches!(snapshot.get(kind), Reading::NotSampled) {
        "…"
    } else {
        "—"
    };
    let pair = rates.map(|r| [r.incoming, r.outgoing]);
    Some(std::array::from_fn(|i| {
        let rate = pair.map_or_else(|| missing.to_owned(), |v| format_rate(v[i]));
        format!("{} {rate}", tr(lang, labels[i]))
    }))
}

#[derive(Clone, Debug, PartialEq)]
pub struct PopupData {
    pub rows: Vec<PopupRow>,
    pub colors: Palette,
    pub lang: Lang,
    pub pause: crate::pause::Pause,
    pub style: PanelStyle,
}

impl PopupData {
    fn row_height(&self, row: &PopupRow) -> i32 {
        let base = match self.style {
            PanelStyle::Bars => 58,
            PanelStyle::Graphs => 72,
            PanelStyle::Numbers => 46,
        };
        base + if row.rates.is_some() { RATE_HEIGHT } else { 0 }
    }

    fn height(&self) -> i32 {
        let content = if self.rows.is_empty() {
            EMPTY_ROW
        } else {
            self.rows.iter().map(|row| self.row_height(row)).sum()
        };
        HEADER + content + MARGIN
    }

    fn title(&self) -> String {
        let mut s = tr(self.lang, self.pause.title_key()).to_owned();
        if self.rows.is_empty() {
            s.push_str(" — ");
            s.push_str(tr(self.lang, "popup.no_metrics"));
        }
        for row in &self.rows {
            s.push_str(if self.lang == Lang::Ja { "、" } else { ", " });
            s.push_str(&format!("{} {}", row.label, row.value));
            if !row.detail.is_empty() {
                s.push_str(&format!(" ({})", row.detail));
            }
            if let Some([first, second]) = &row.rates {
                s.push_str(&format!(" ({first}, {second})"));
            }
        }
        s
    }
    fn action(&self, cmd: usize) -> &'static str {
        tr(
            self.lang,
            match cmd {
                CMD_PAUSE => self.pause.action_key(),
                CMD_SETTINGS => "menu.settings",
                _ => "popup.menu",
            },
        )
    }
}

struct State {
    data: PopupData,
    anchor: Option<RECT>,
    dpi: u32,
    fonts: Fonts,
    main: HWND,
    buttons: [HWND; 3],
    icon: Option<OwnedIcon>,
}

thread_local! {
    static CURRENT: RefCell<Option<Window<State>>> = const {RefCell::new(None)};
}

pub fn current() -> Option<HWND> {
    CURRENT.with(|slot| slot.borrow().as_ref().map(|s| s.hwnd))
}

fn state_of(hwnd: HWND) -> Option<Rc<RefCell<State>>> {
    CURRENT.with(|slot| Window::get(slot, hwnd))
}

fn fit_dpi(dpi: u32, work: RECT, height: i32) -> u32 {
    // 全6項目をグラフで表示したときも作業領域からはみ出さないよう余白を含めて合わせる。
    let limit = |pixels: i32, logical: i32| (pixels.max(0) as u32 * 96) / (logical + 16) as u32;
    dpi.min(limit(work.right - work.left, WIDTH))
        .min(limit(work.bottom - work.top, height))
        .max(72)
}

fn position(anchor: Option<RECT>, height: i32) -> (u32, RECT) {
    // 位置の基準：アイコン矩形の中心（取得できなければカーソル位置）。
    let mut pt = POINT::default();
    if let Some(r) = anchor {
        pt = POINT {
            x: (r.left + r.right) / 2,
            y: (r.top + r.bottom) / 2,
        };
    } else {
        // SAFETY: 出力先は有効。
        unsafe {
            let _ = GetCursorPos(&mut pt);
        }
    }
    // SAFETY: 読み取り専用のモニター情報取得。
    let (dpi, work) = unsafe {
        let mon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        let _ = GetMonitorInfoW(mon, &mut mi);
        (dx.max(96), mi.rcWork)
    };
    let dpi = fit_dpi(dpi, work, height);
    let size = SIZE {
        cx: scale(WIDTH, dpi),
        cy: scale(height, dpi),
    };
    let mut pos = RECT::default();
    let exclude = anchor.unwrap_or(RECT {
        left: pt.x,
        top: pt.y,
        right: pt.x + 1,
        bottom: pt.y + 1,
    });
    // SAFETY: 入出力構造体は有効。
    let ok = unsafe {
        CalculatePopupWindowPosition(
            &pt,
            &size,
            (TPM_CENTERALIGN | TPM_VERTICAL | TPM_WORKAREA).0,
            Some(&exclude),
            &mut pos,
        )
    }
    .is_ok();
    if !ok {
        pos = RECT {
            left: work.right - size.cx - 12,
            top: work.bottom - size.cy - 12,
            right: work.right - 12,
            bottom: work.bottom - 12,
        };
    }

    let gap = scale(8, dpi);
    let x = pos.left.clamp(
        work.left + gap,
        (work.right - size.cx - gap).max(work.left + gap),
    );
    let y = pos.top.clamp(
        work.top + gap,
        (work.bottom - size.cy - gap).max(work.top + gap),
    );
    (dpi, rect(x, y, size.cx, size.cy))
}

fn attach_tooltips(hwnd: HWND, buttons: &[HWND]) {
    // SAFETY: ツールチップはパネルが所有する。文言は表示時にボタンから取得する。
    unsafe {
        let Ok(tips) = CreateWindowExW(
            WS_EX_TOPMOST | WS_EX_NOACTIVATE,
            TOOLTIPS_CLASSW,
            None,
            WS_POPUP | WINDOW_STYLE(TTS_ALWAYSTIP | TTS_NOPREFIX),
            0,
            0,
            0,
            0,
            Some(hwnd),
            None,
            GetModuleHandleW(None).ok().map(Into::into),
            None,
        ) else {
            return;
        };
        for button in buttons {
            let tool = TTTOOLINFOW {
                cbSize: size_of::<TTTOOLINFOW>() as u32,
                uFlags: TTF_IDISHWND | TTF_SUBCLASS,
                hwnd,
                uId: button.0 as usize,
                lpszText: PWSTR(-1isize as _), // LPSTR_TEXTCALLBACKW
                ..Default::default()
            };
            SendMessageW(
                tips,
                TTM_ADDTOOLW,
                None,
                Some(LPARAM(&tool as *const _ as isize)),
            );
        }
    }
}

pub fn open(main: HWND, anchor: Option<RECT>, data: PopupData) -> Option<HWND> {
    let (dpi, pos) = position(anchor, data.height());
    let icon = crate::app::app_icon(scale(ICON_LOGICAL, dpi) as u32);
    // SAFETY: 非表示のウィンドウを作り、ボタンと状態を用意してから表示する。
    unsafe {
        let hinst = GetModuleHandleW(None).ok()?.into();
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_DROPSHADOW,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        });
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW | WS_EX_TOPMOST,
            CLASS,
            &HSTRING::from(data.title()),
            WS_POPUP | WS_CLIPCHILDREN,
            pos.left,
            pos.top,
            pos.right - pos.left,
            pos.bottom - pos.top,
            None,
            None,
            Some(hinst),
            None,
        )
        .ok()?;
        apply_title_bar(hwnd, data.colors.dark);
        let pref = DWMWCP_ROUND;
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_WINDOW_CORNER_PREFERENCE,
            &pref as *const _ as *const _,
            4,
        );
        let buttons = ACTIONS.map(|id| ui::button(hwnd, id, data.action(id)));
        let _ = EnableWindow(buttons[0], !data.pause.automatic());
        attach_tooltips(hwnd, &buttons);
        for (i, &button) in buttons.iter().enumerate() {
            ui::place(
                button,
                rect(
                    scale(WIDTH - 124 + i as i32 * 37, dpi),
                    scale(15, dpi),
                    scale(34, dpi),
                    scale(34, dpi),
                ),
            );
        }
        CURRENT.with(|s| {
            s.replace(Some(Window::new(
                hwnd,
                State {
                    data,
                    anchor,
                    dpi,
                    fonts: Fonts::new(dpi),
                    main,
                    buttons,
                    icon,
                },
            )))
        });
        if !cfg!(test) {
            let _ = ShowWindow(hwnd, SW_SHOW);
            if !IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOW);
            }
            let _ = SetForegroundWindow(hwnd);
        }
        Some(hwnd)
    }
}

pub fn update(hwnd: HWND, data: PopupData) {
    let Some(st) = state_of(hwnd) else {
        return;
    };
    let Ok(mut s) = st.try_borrow_mut() else {
        return;
    };
    if s.data == data {
        return;
    }
    let changed =
        s.data.pause != data.pause || s.data.lang != data.lang || s.data.colors != data.colors;
    let mode_changed = s.data.colors.dark != data.colors.dark;
    let keys = changed.then(|| s.buttons);
    let resize = s.data.height() != data.height();
    s.data = data;
    let title = HSTRING::from(s.data.title());
    let height = scale(s.data.height(), s.dpi);
    drop(s);
    if resize {
        // SAFETY: 計測項目の変更時もパネル下端とフォーカスを維持する。
        unsafe {
            let mut r = RECT::default();
            if GetWindowRect(hwnd, &mut r).is_ok() {
                let _ = SetWindowPos(
                    hwnd,
                    None,
                    r.left,
                    r.bottom - height,
                    r.right - r.left,
                    height,
                    SWP_NOZORDER | SWP_NOACTIVATE,
                );
            }
        }
    }
    if mode_changed {
        apply_title_bar(hwnd, st.borrow().data.colors.dark);
    }
    if let Some(controls) = keys {
        let can_pause = !st.borrow().data.pause.automatic();
        // SAFETY: 自動停止中は手動の停止状態に触れず、設定から解除できるようにする。
        unsafe {
            let _ = EnableWindow(controls[0], can_pause);
        }
        for (id, button) in ACTIONS.into_iter().zip(controls) {
            let label = st.borrow().data.action(id);
            ui::set_text(button, label);
        }
    }
    // SAFETY: 表示内容をスクリーンリーダー用のタイトルにも反映。
    unsafe {
        let _ = SetWindowTextW(hwnd, &title);
    }
    ui::invalidate(hwnd, None);
}

pub fn close(hwnd: HWND) {
    if current() == Some(hwnd) {
        // SAFETY: 自プロセスが所有するパネルを閉じる。
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn paint(c: &Canvas, client: RECT, s: &State) {
    let p = s.data.colors;
    let f = &s.fonts;
    c.fill(client, p.card);
    c.fill(rect(0, 0, client.right, c.s(HEADER)), p.window);
    if let Some(icon) = &s.icon {
        c.icon(
            icon.0,
            c.r(20, (HEADER - ICON_LOGICAL) / 2, ICON_LOGICAL, ICON_LOGICAL),
        );
    }
    let graphs = s.data.style == PanelStyle::Graphs && !s.data.rows.is_empty();
    let title_y = if s.data.pause.active() { 8 } else { 17 };
    c.text(
        "natuPulse",
        c.r(60, title_y, 185, 30),
        f.medium,
        p.text,
        DT_LEFT,
    );
    if s.data.pause.active() {
        c.text(
            tr(
                s.data.lang,
                match s.data.pause {
                    crate::pause::Pause::Vrchat => "popup.vrchat_paused",
                    crate::pause::Pause::Game => "popup.game_paused",
                    _ => "popup.paused",
                },
            ),
            c.r(60, 35, 188, 19),
            f.small,
            p.warn,
            DT_LEFT,
        );
    }

    c.fill(rect(0, c.s(HEADER) - 1, client.right, 1), p.divider);
    if s.data.rows.is_empty() {
        c.text(
            tr(s.data.lang, "popup.no_metrics"),
            c.r(16, HEADER + 6, WIDTH - 32, EMPTY_ROW - 4),
            f.medium,
            p.subtext,
            DT_CENTER,
        );
    }
    let mut top = HEADER;
    for row in &s.data.rows {
        let y = top;
        top += s.data.row_height(row);
        let available = row.fraction.is_some();
        let fg = if available { p.text } else { p.subtext };
        let x = 20;
        let detail_width = WIDTH - 2 * x - 62;
        let label_width = (c.width(&row.label, f.medium) + c.s(10)).max(c.s(50));
        let below = !row.detail.is_empty()
            && c.width(&row.detail, f.small) + label_width > c.s(detail_width);
        let text_y = y + if below {
            1
        } else if graphs {
            3
        } else {
            8
        };
        c.text(
            &row.label,
            c.r(x, text_y, detail_width, 30),
            f.medium,
            fg,
            DT_LEFT,
        );
        if !row.detail.is_empty() {
            let detail = if below {
                c.r(x, y + 27, WIDTH - 2 * x, 18)
            } else {
                let mut r = c.r(x, text_y, detail_width, 30);
                r.left += label_width;
                r
            };
            c.text(&row.detail, detail, f.small, p.subtext, DT_LEFT);
        } else if graphs && row.rates.is_some() && row.plot.points.iter().any(|(_, v)| v.is_some())
        {
            let scale = format!("0 – {}", format_rate(row.plot.ceiling));
            let mut area = c.r(x, text_y, detail_width, 30);
            area.left += label_width;
            c.text(&scale, area, f.small, p.subtext, DT_LEFT);
        }
        c.text(
            &row.value,
            c.r(WIDTH - x - 63, text_y, 63, 30),
            f.heading,
            fg,
            DT_RIGHT,
        );
        if let Some(rates) = &row.rates {
            let inks = chart::inks(&p);
            let w = (WIDTH - 2 * x) / 2;
            let legend_y = y + if graphs { 30 } else { 35 };
            for (i, text) in rates.iter().enumerate() {
                let mut left = x + i as i32 * w;
                if graphs {
                    let line_y = legend_y + 9;
                    if i == 1 && p.high_contrast {
                        for offset in [0, 7] {
                            c.fill(c.r(left + offset, line_y, 5, 2), inks[i]);
                        }
                    } else {
                        c.round(c.r(left, line_y, 12, 2), 1, inks[i], inks[i]);
                    }
                    left += 18;
                }
                let right = x + (i as i32 + 1) * w;
                c.text(
                    text,
                    c.r(left, legend_y, right - left, 20),
                    f.small,
                    p.subtext,
                    DT_LEFT,
                );
            }
        }
        if graphs {
            let chart_y = if row.rates.is_some() {
                y + 52
            } else if below {
                y + 44
            } else {
                y + 31
            };
            chart::draw(
                c,
                c.r(x, chart_y, WIDTH - 2 * x, top - chart_y - 7),
                &p,
                &row.plot.points,
                row.rates.is_some(),
            );
            continue;
        }
        if s.data.style == PanelStyle::Numbers {
            if top < s.data.height() - MARGIN {
                c.fill(rect(c.s(x), c.s(top), c.s(WIDTH - 2 * x), 1), p.divider);
            }
            continue;
        }
        let track = c.r(x, top - if below { 9 } else { 16 }, WIDTH - x * 2, 4);
        let line = rect(
            track.left,
            (track.top + track.bottom - 1) / 2,
            track.right - track.left,
            1,
        );
        if p.high_contrast {
            c.round(track, 2, p.window, p.text);
        } else {
            c.fill(line, p.track);
        }
        if let Some(frac) = row.fraction {
            let physical = ((track.right - track.left) as f32 * frac.clamp(0., 1.)).round() as i32;
            if physical > 0 {
                let fill = RECT {
                    right: track.left + physical,
                    ..track
                };
                let ink = if p.high_contrast {
                    p.text
                } else if frac >= 0.9 {
                    p.high
                } else if frac >= 0.7 {
                    p.warn
                } else {
                    p.accent
                };
                if physical < c.s(4) {
                    c.fill(fill, ink);
                } else {
                    c.round(fill, 2, ink, ink);
                }
            }
        }
    }
}

fn draw_action(s: &State, d: &DRAWITEMSTRUCT) {
    let c = Canvas::new(d.hDC, s.dpi);
    let state = ButtonState::new(d);
    let r = d.rcItem;
    let p = s.data.colors;
    c.fill(r, p.window);
    let active = s.data.pause.active() && !state.disabled && d.CtlID as usize == CMD_PAUSE;
    let highlighted = active || (state.hot && p.high_contrast);
    let bg = if highlighted {
        p.accent
    } else if state.hot || state.pressed {
        state.bg(&p)
    } else {
        p.window
    };
    c.round(r, 4, bg, bg);
    let glyph = match d.CtlID as usize {
        CMD_PAUSE if s.data.pause == crate::pause::Pause::Manual => ui::PLAY,
        CMD_PAUSE => ui::PAUSE,
        CMD_SETTINGS => ui::SETTINGS,
        _ => ui::MORE,
    };
    c.text(
        glyph,
        r,
        s.fonts.symbol,
        if state.disabled {
            p.disabled
        } else if highlighted {
            p.on_accent
        } else {
            p.text
        },
        DT_CENTER,
    );
    if state.focused {
        c.focus(r, &p);
    }
}

fn pressing_tray_icon(anchor: Option<RECT>) -> bool {
    let Some(slot) = anchor else {
        return false;
    };
    let mut pt = POINT::default();
    // SAFETY: 主ボタンの状態とカーソル位置のみを照会し、クリックは Explorer に任せる。
    unsafe {
        let primary = if GetSystemMetrics(SM_SWAPBUTTON) == 0 {
            VK_LBUTTON
        } else {
            VK_RBUTTON
        };
        GetAsyncKeyState(primary.0.into()) < 0
            && GetCursorPos(&mut pt).is_ok()
            && (slot.left..slot.right).contains(&pt.x)
            && (slot.top..slot.bottom).contains(&pt.y)
    }
}

fn pinned_for_debug() -> bool {
    cfg!(debug_assertions)
        && std::env::var_os("NATUPULSE_DEBUG_PIN_POPUP").is_some_and(|v| v == "1")
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if matches!(msg, WM_MEASUREITEM | WM_DRAWITEM) {
        // SAFETY: パネルが所有する右クリックメニューの項目を描画する。
        if let Some(result) = unsafe { crate::menu::handle(msg, lp) } {
            return result;
        }
    }
    let Some(st) = state_of(hwnd) else {
        // SAFETY: 初期化前と破棄後は既定の処理へ。
        return unsafe { DefWindowProcW(hwnd, msg, wp, lp) };
    };
    // SAFETY: パラメーターは対応する Win32 メッセージの間だけ読む。
    unsafe {
        match msg {
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT | WM_PRINTCLIENT => {
                if let Ok(s) = st.try_borrow() {
                    ui::paint(
                        hwnd,
                        s.dpi,
                        (msg == WM_PRINTCLIENT).then_some(HDC(wp.0 as _)),
                        |c, r, _| paint(c, r, &s),
                    );
                    return LRESULT(0);
                }
            }
            WM_DRAWITEM if lp.0 != 0 => {
                if let Ok(s) = st.try_borrow() {
                    draw_action(&s, &*(lp.0 as *const DRAWITEMSTRUCT));
                    return LRESULT(1);
                }
            }
            WM_NOTIFY if lp.0 != 0 => {
                let header = &*(lp.0 as *const NMHDR);
                if header.code == TTN_GETDISPINFOW {
                    let button = HWND(header.idFrom as _);
                    if st.borrow().buttons.contains(&button) {
                        let info = &mut *(lp.0 as *mut NMTTDISPINFOW);
                        GetWindowTextW(button, &mut info.szText);
                    }
                    return LRESULT(0);
                }
            }
            WM_ACTIVATE if loword(wp.0) == WA_INACTIVE && !pinned_for_debug() => {
                // アイコンを押した時点で閉じると、長押し後に届く NIN_SELECT で開き直してしまう。
                // 通常は NIN_SELECT で閉じる。ドラッグ等で選択通知が来ない場合だけタイマーで閉じる。
                if pressing_tray_icon(st.borrow().anchor)
                    && SetTimer(Some(hwnd), TIMER_TRAY_PRESS, 80, None) != 0
                {
                    return LRESULT(0);
                }
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            WM_ACTIVATE if loword(wp.0) != WA_INACTIVE => {
                let _ = KillTimer(Some(hwnd), TIMER_TRAY_PRESS);
            }
            WM_TIMER if wp.0 == TIMER_TRAY_PRESS => {
                if !pressing_tray_icon(st.borrow().anchor) {
                    let _ = DestroyWindow(hwnd);
                }
                return LRESULT(0);
            }
            WM_KEYDOWN if wp.0 as u16 == VK_ESCAPE.0 => {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            WM_COMMAND if loword(wp.0) == 2 => {
                let _ = DestroyWindow(hwnd);
                return LRESULT(0);
            }
            WM_CONTEXTMENU | WM_COMMAND => {
                let id = if msg == WM_CONTEXTMENU {
                    CMD_MENU
                } else {
                    loword(wp.0) as usize
                };
                if let Ok(s) = st.try_borrow() {
                    if id == CMD_MENU {
                        let mut pos = lp.0 as usize;
                        if msg == WM_COMMAND || lp.0 == -1 {
                            let mut r = RECT::default();
                            let _ = GetWindowRect(s.buttons[2], &mut r);
                            pos = (r.right as u16 as usize) | ((r.bottom as u16 as usize) << 16);
                        }
                        let _ = PostMessageW(
                            Some(s.main),
                            WM_POPUP_MENU,
                            WPARAM(pos),
                            LPARAM(hwnd.0 as isize),
                        );
                    } else if matches!(id, CMD_SETTINGS | CMD_PAUSE) {
                        let _ = PostMessageW(Some(s.main), WM_UI_COMMAND, WPARAM(id), LPARAM(0));
                    }
                }
                return LRESULT(0);
            }
            WM_DESTROY => {
                if let Ok(s) = st.try_borrow() {
                    let _ = PostMessageW(
                        Some(s.main),
                        WM_POPUP_CLOSED,
                        WPARAM(hwnd.0 as usize),
                        LPARAM(0),
                    );
                }
                CURRENT.with(|slot| Window::remove(slot, hwnd));
            }
            _ => {}
        }
        DefWindowProcW(hwnd, msg, wp, lp)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use natupulse_core::metrics::TransferRates;

    #[test]
    fn transfer_units_distinguish_missing_and_zero_and_keep_direction() {
        assert_eq!(format_rate(0.), "0 B/s");
        assert_eq!(format_rate(5_660.), "5.7 KB/s");
        assert_eq!(format_rate(8_300_000.), "8.3 MB/s");
        assert_eq!(format_rate(1e9), "1 GB/s");
        assert_eq!(format_rate(f64::NAN), "—");
        let mut snapshot = Snapshot::default();
        let labels = |k, s: &Snapshot| rate_labels(Lang::Ja, k, s).unwrap();
        assert_eq!(labels(MetricKind::Network, &snapshot), ["受信 …", "送信 …"]);
        snapshot.network_rates = Some(TransferRates {
            incoming: 2_000.,
            outgoing: 0.,
        });
        snapshot.storage_rates = Some(TransferRates {
            incoming: 0.,
            outgoing: 1_000_000.,
        });
        assert_eq!(
            labels(MetricKind::Network, &snapshot),
            ["受信 2 KB/s", "送信 0 B/s"]
        );
        assert_eq!(
            labels(MetricKind::Storage, &snapshot),
            ["読込 0 B/s", "書込 1 MB/s"]
        );
        assert!(rate_labels(Lang::Ja, MetricKind::Ram, &snapshot).is_none());
    }

    #[test]
    fn graphs_fit_short_monitors_at_high_dpi() {
        let height = HEADER + 6 * 72 + 2 * RATE_HEIGHT + MARGIN;
        assert_eq!(fit_dpi(144, rect(0, 0, 3840, 2088), height), 144);
        let dpi = fit_dpi(144, rect(0, 0, 1366, 696), height);
        assert!(scale(height, dpi) + 2 * scale(8, dpi) <= 696);
    }
}
