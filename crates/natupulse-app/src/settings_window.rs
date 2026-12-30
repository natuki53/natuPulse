//! 設定モデルと、WinUI を起動できないときの互換画面。
//! 設定の変更はメインウィンドウに通知し、確定したモデルで描画を更新する。
use std::cell::RefCell;
use std::rc::Rc;

use natupulse_core::i18n::{tr, Lang};
use natupulse_core::settings::{
    DEFAULT_TASKBAR_SIZE, MAX_TASKBAR_SIZE, MIN_TASKBAR_SIZE, TASKBAR_SIZE_STEP,
};
use windows::core::{w, HSTRING, PCWSTR};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    DrawTextW, GetMonitorInfoW, MonitorFromWindow, SelectObject, SetTextColor, DT_CENTER, DT_LEFT,
    DT_NOPREFIX, DT_RIGHT, DT_WORDBREAK, HDC, HGDIOBJ, MONITORINFO, MONITOR_DEFAULTTONEAREST,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    InitCommonControlsEx, DRAWITEMSTRUCT, ICC_BAR_CLASSES, INITCOMMONCONTROLSEX, ODT_MENU,
    TBM_SETPOS, TBM_SETRANGE, TBS_NOTICKS, TRACKBAR_CLASSW,
};
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::{EnableWindow, GetFocus, SetFocus};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::app::{WM_PREVIEW_LOAD, WM_SETTING, WM_SETTINGS_CLOSED, WM_UI_COMMAND};
use crate::icons::FrameSet;
use crate::menu;
use crate::theme::{apply_title_bar, Palette};
use crate::ui::{self, inset, rect, ButtonState, Canvas, Fonts, Window};
use crate::util::{hiword, loword, scale};

const CLASS: PCWSTR = w!("natuPulse.Settings");

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(usize)]
pub enum Field {
    Character = 1,
    Metric,
    Gpu,
    Size,
    Theme,
    PanelStyle,
    Autostart,
    Language,
    UpdateCheck,
    Interval,
    MeasureCpu,
    MeasureGpu,
    MeasureRam,
    MeasureVram,
    MeasureNetwork,
    MeasureStorage,
    PauseInVrchat,
    PauseInGame,
}

pub const MEASURE_FIELDS: [Field; 6] = [
    Field::MeasureCpu,
    Field::MeasureGpu,
    Field::MeasureRam,
    Field::MeasureVram,
    Field::MeasureNetwork,
    Field::MeasureStorage,
];

impl Field {
    pub fn from_usize(v: usize) -> Option<Field> {
        use Field::*;
        [
            Character,
            Metric,
            Gpu,
            Size,
            Theme,
            PanelStyle,
            Autostart,
            Language,
            UpdateCheck,
            Interval,
            PauseInVrchat,
            PauseInGame,
        ]
        .into_iter()
        .chain(MEASURE_FIELDS)
        .find(|f| *f as usize == v)
    }

    pub fn measurement_index(self) -> Option<usize> {
        MEASURE_FIELDS.iter().position(|f| *f == self)
    }
}

/// ボタン操作。値は WM_UI_COMMAND の wParam に入る。
pub const CMD_CHECK_NOW: usize = 101;
pub const CMD_AVATARS: usize = 102;
pub const CMD_APP_LICENSE: usize = 115;
pub const CMD_THIRD_PARTY: usize = 116;
const ID_CLOSE: usize = 103;
const ID_SIZE: usize = 110;
const ID_SIZE_RESET: usize = 111;
const ID_PREVIEW_LOAD: usize = 112;
const ID_PREVIEW_RESET: usize = 113;
const LIVE_PREVIEW: usize = 101;
const TBM_GETPOS: u32 = WM_USER;
pub const CMD_TASKBAR: usize = 104;
pub const CMD_PAUSE: usize = 105;
pub const CMD_SETTINGS: usize = 106;
const IDCANCEL_: usize = 2;
const COMBO_BASE: usize = 10;

pub const CMD_ABOUT: usize = 107;
pub const CMD_BOOTH: usize = 109;
pub const CMD_SPONSORS: usize = 114;
const NAV_BASE: usize = 150;
const OPTION_BASE: usize = 200;
const WIDTH: i32 = 628;
const HEIGHT: i32 = 400 + PREVIEW_CARD_H + 4;
const PAD: i32 = 20;
const INSET: i32 = 16;
const LABEL: i32 = PAD + INSET + 32;
const W: i32 = WIDTH - 2 * PAD;
const RIGHT: i32 = WIDTH - PAD;
const TAB_H: i32 = 48;
const CONTENT_TOP: i32 = TAB_H + 12;
const FOOTER: i32 = HEIGHT - 60;
const CHOICE_W: i32 = 250;
const CONTROL_H: i32 = 32;
const DISPLAY_STEP: i32 = 56;
const MEASURE_TOP: i32 = CONTENT_TOP + 2 * DISPLAY_STEP;
const MEASURE_HEADING: i32 = 56;
const MEASURE_STEP: i32 = 50;
const MEASURE_H: i32 = MEASURE_HEADING + MEASURE_STEP * (MEASURE_FIELDS.len() as i32 / 2);
const SUPPORT_INTRO_H: i32 = 120;
pub const PREVIEW_SIZE: i32 = 128;
const PREVIEW_CARD_TOP: i32 = CONTENT_TOP;
const PREVIEW_CARD_H: i32 = PREVIEW_SIZE + 24;
const PREVIEW_Y: i32 = PREVIEW_CARD_TOP + 12;
const PREVIEW_TEXT_X: i32 = PAD + INSET + PREVIEW_SIZE + 20;
const PREVIEW_TEXT_W: i32 = RIGHT - INSET - PREVIEW_TEXT_X;
const PREVIEW_CONTROL_Y: i32 = PREVIEW_Y + PREVIEW_SIZE - CONTROL_H - 8;
const PREVIEW_RESET_W: i32 = 104;
const PREVIEW_RESET_X: i32 = RIGHT - INSET - PREVIEW_RESET_W;

fn preview_rect(dpi: u32) -> RECT {
    let x = PAD + INSET;
    RECT {
        left: scale(x, dpi),
        right: scale(x + PREVIEW_SIZE, dpi),
        top: scale(PREVIEW_Y, dpi),
        bottom: scale(PREVIEW_Y + PREVIEW_SIZE, dpi),
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Choice {
    pub items: Vec<String>,
    pub selected: usize,
}

impl Choice {
    fn value(&self) -> &str {
        self.items
            .get(self.selected)
            .map(String::as_str)
            .unwrap_or("—")
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Model {
    pub lang: Lang,
    pub colors: Palette,
    pub pause: crate::pause::Pause,
    pub character: Choice,
    pub metric: Choice,
    pub size: u16,
    pub gpu: Choice,
    pub theme: Choice,
    pub language: Choice,
    pub interval: Choice,
    pub panel_style: Choice,
    pub measurements: [bool; 6],
    pub booth_available: bool,
    pub sponsors_available: bool,
    pub autostart: bool,
    pub pause_in_vrchat: bool,
    pub pause_in_game: bool,
    pub update_check: Option<bool>,
    pub update_busy: bool,
}

impl Model {
    fn t(&self, key: &str) -> &'static str {
        tr(self.lang, key)
    }

    fn choice(&self, field: Field) -> &Choice {
        match field {
            Field::Character => &self.character,
            Field::Metric => &self.metric,
            Field::Gpu => &self.gpu,
            Field::Theme => &self.theme,
            Field::Language => &self.language,
            Field::Interval => &self.interval,
            Field::PanelStyle => &self.panel_style,
            _ => unreachable!("toggle has no list"),
        }
    }
    fn choice_text(&self, field: Field) -> &str {
        if field == Field::Metric && self.metric.items.is_empty() {
            self.t("popup.no_metrics")
        } else {
            self.choice(field).value()
        }
    }
    fn checked(&self, field: Field) -> bool {
        match field {
            Field::Autostart => self.autostart,
            Field::PauseInVrchat => self.pause_in_vrchat,
            Field::PauseInGame => self.pause_in_game,
            Field::UpdateCheck => self.update_check.unwrap_or(false),
            _ => self.measurements[field.measurement_index().expect("not a toggle")],
        }
    }
    fn label(&self, field: Field) -> &'static str {
        self.t(match field {
            Field::Character => "settings.character",
            Field::Metric => "settings.metric",
            Field::Size => "settings.size",
            Field::Gpu => "settings.gpu",
            Field::Theme => "settings.theme",
            Field::Language => "settings.language",
            Field::PanelStyle => "settings.panel_style",
            Field::Autostart => "settings.autostart",
            Field::PauseInVrchat => "settings.pause_vrchat",
            Field::PauseInGame => "settings.pause_in_game",
            Field::UpdateCheck => "settings.update",
            Field::Interval => "settings.interval",
            Field::MeasureCpu => "settings.measure.cpu",
            Field::MeasureGpu => "settings.measure.gpu",
            Field::MeasureRam => "settings.measure.ram",
            Field::MeasureVram => "settings.measure.vram",
            Field::MeasureNetwork => "settings.measure.network",
            Field::MeasureStorage => "settings.measure.storage",
        })
    }
    fn action(&self, cmd: usize) -> &'static str {
        self.t(match cmd {
            CMD_ABOUT => "menu.about",
            ID_SIZE_RESET => "settings.size_reset",
            ID_PREVIEW_RESET => "settings.preview_reset",
            CMD_APP_LICENSE => "credits.app",
            CMD_AVATARS => "credits.avatars",
            CMD_THIRD_PARTY => "credits.third_party",
            CMD_BOOTH => "support.booth",
            CMD_SPONSORS => "support.sponsors",
            CMD_TASKBAR => "settings.open_taskbar",
            CMD_PAUSE => self.pause.action_key(),
            CMD_CHECK_NOW if self.update_busy => "settings.checking",
            CMD_CHECK_NOW => "settings.check_now",
            _ => "settings.close",
        })
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Page {
    #[default]
    General,
    Character,
    Display,
    About,
    Support,
}
impl Page {
    const ALL: [Self; 5] = [
        Self::General,
        Self::Character,
        Self::Display,
        Self::About,
        Self::Support,
    ];
    fn tab_width(self) -> i32 {
        // 英語の「Display & monitoring」には長い見出し用の幅を確保する。
        const STANDARD: i32 = 104;
        if self == Self::Display {
            W - STANDARD * (Self::ALL.len() as i32 - 1)
        } else {
            STANDARD
        }
    }

    fn title(self, m: &Model) -> &'static str {
        m.t(match self {
            Self::Character => "settings.section.character",
            Self::Display => "settings.section.appearance",
            Self::General => "settings.section.general",
            Self::About => "settings.section.about",
            Self::Support => "settings.section.support",
        })
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Control {
    Nav(Page),
    SizeSlider,
    PreviewSlider,
    Select(Field),
    Option(Field, usize),
    Toggle(Field),
    Action(usize),
}

impl Control {
    fn id(self) -> usize {
        match self {
            Self::SizeSlider => ID_SIZE,
            Self::PreviewSlider => ID_PREVIEW_LOAD,
            Self::Nav(p) => NAV_BASE + p as usize,
            Self::Select(f) | Self::Toggle(f) => COMBO_BASE + f as usize,
            Self::Option(f, i) => OPTION_BASE + f as usize * 10 + i,
            Self::Action(cmd) => cmd,
        }
    }
    fn name(self, m: &Model, page: Page) -> String {
        match self {
            Self::SizeSlider => format!("{}: {}%", m.label(Field::Size), m.size),
            Self::PreviewSlider => m.t("settings.preview_load").into(),
            Self::Nav(p) => {
                if page == p {
                    format!("{} ({})", p.title(m), m.t("settings.selected"))
                } else {
                    p.title(m).into()
                }
            }
            Self::Select(f) => format!("{}: {}", m.label(f), m.choice_text(f)),
            Self::Option(f, i) => {
                let choices = m.choice(f);
                let label = choices.items.get(i).map(String::as_str).unwrap_or("");
                let state = if choices.selected == i {
                    format!(" ({})", m.t("settings.selected"))
                } else {
                    String::new()
                };
                format!("{}: {label}{state}", m.label(f))
            }
            Self::Toggle(f) => format!(
                "{}: {}",
                m.label(f),
                m.t(if m.checked(f) {
                    "common.on"
                } else {
                    "common.off"
                })
            ),
            Self::Action(cmd) => m.action(cmd).into(),
        }
    }
    fn enabled(self, m: &Model, preview_load: Option<u8>) -> bool {
        match self {
            Self::Select(Field::Gpu) => {
                (m.measurements[1] || m.measurements[3]) && m.gpu.items.len() > 1
            }
            Self::Select(f) => m.choice(f).items.len() > 1,
            Self::Action(CMD_PAUSE) => !m.pause.automatic(),
            Self::Action(CMD_CHECK_NOW) => m.update_check.is_some() && !m.update_busy,
            Self::Action(CMD_BOOTH) => m.booth_available,
            Self::Action(CMD_SPONSORS) => m.sponsors_available,
            Self::Action(ID_PREVIEW_RESET) => preview_load.is_some(),
            Self::Toggle(Field::UpdateCheck) => m.update_check.is_some(),
            _ => true,
        }
    }
}

struct Button {
    kind: Control,
    page: Option<Page>,
    area: RECT,
    hwnd: HWND,
}

impl Button {
    fn new(kind: Control, page: Option<Page>, area: RECT) -> Self {
        Self {
            kind,
            page,
            area,
            hwnd: HWND::default(),
        }
    }
}

/// 描画と入力で同じ行の位置を共有する。
fn row(page: Page, index: i32) -> RECT {
    let (start, step) = match page {
        Page::Character => (PREVIEW_CARD_TOP + PREVIEW_CARD_H + 4, 68),
        Page::General => (CONTENT_TOP, 54),
        Page::About => (CONTENT_TOP, 68),
        Page::Display => {
            let grid = if index >= 2 { MEASURE_H } else { 0 };
            (CONTENT_TOP + grid, DISPLAY_STEP)
        }
        Page::Support => (CONTENT_TOP + SUPPORT_INTRO_H + 4, 92),
    };
    rect(PAD, start + index * step, W, step - 4)
}

fn measurement_tile(index: usize) -> RECT {
    let width = (W - 4) / 2;
    let x = PAD + (index % 2) as i32 * (width + 4);
    let y = MEASURE_TOP + MEASURE_HEADING + (index / 2) as i32 * MEASURE_STEP;
    rect(x, y, width, MEASURE_STEP - 4)
}

fn controls(updates: bool) -> Vec<Button> {
    use Control::*;
    let mut buttons = Vec::new();
    let mut left = PAD;
    for page in Page::ALL {
        let width = page.tab_width();
        buttons.push(Button::new(Nav(page), None, rect(left, 0, width, TAB_H)));
        left += width;
    }
    let mut add = |page, kind, area| buttons.push(Button::new(kind, Some(page), area));
    let field = |page, index, width| {
        let line = row(page, index);
        rect(
            RIGHT - INSET - width,
            (line.top + line.bottom - CONTROL_H) / 2,
            width,
            CONTROL_H,
        )
    };

    add(
        Page::General,
        Select(Field::Language),
        field(Page::General, 0, CHOICE_W),
    );
    let strip = field(Page::General, 1, CHOICE_W);
    for i in 0..3 {
        let left = strip.left + CHOICE_W * i / 3;
        let right = strip.left + CHOICE_W * (i + 1) / 3;
        add(
            Page::General,
            Option(Field::Theme, i as usize),
            rect(left, strip.top, right - left, CONTROL_H),
        );
    }
    add(
        Page::General,
        Toggle(Field::Autostart),
        field(Page::General, 2, 104),
    );
    add(
        Page::General,
        Toggle(Field::PauseInVrchat),
        field(Page::General, 3, 104),
    );
    add(
        Page::General,
        Toggle(Field::PauseInGame),
        field(Page::General, 4, 104),
    );
    add(
        Page::General,
        Select(Field::Interval),
        field(Page::General, 5, CHOICE_W),
    );
    if updates {
        add(
            Page::General,
            Toggle(Field::UpdateCheck),
            field(Page::General, 6, 104),
        );
        add(
            Page::General,
            Action(CMD_CHECK_NOW),
            field(Page::General, 7, CHOICE_W),
        );
    }
    add(
        Page::Character,
        PreviewSlider,
        rect(
            PREVIEW_TEXT_X + 28,
            PREVIEW_CONTROL_Y,
            PREVIEW_RESET_X - 52 - (PREVIEW_TEXT_X + 28),
            CONTROL_H,
        ),
    );
    add(
        Page::Character,
        Action(ID_PREVIEW_RESET),
        rect(
            PREVIEW_RESET_X,
            PREVIEW_CONTROL_Y,
            PREVIEW_RESET_W,
            CONTROL_H,
        ),
    );
    add(
        Page::Character,
        Select(Field::Character),
        field(Page::Character, 0, CHOICE_W),
    );
    add(
        Page::Character,
        Select(Field::Metric),
        field(Page::Character, 1, CHOICE_W),
    );

    let mut slider = field(Page::Display, 0, CHOICE_W);
    slider.right -= 98;
    add(Page::Display, SizeSlider, slider);
    add(
        Page::Display,
        Action(ID_SIZE_RESET),
        field(Page::Display, 0, 32),
    );
    add(
        Page::Display,
        Action(CMD_TASKBAR),
        field(Page::Display, 1, CHOICE_W),
    );
    for (index, setting) in MEASURE_FIELDS.into_iter().enumerate() {
        add(Page::Display, Toggle(setting), measurement_tile(index));
    }
    add(
        Page::Display,
        Select(Field::PanelStyle),
        field(Page::Display, 2, CHOICE_W),
    );
    add(
        Page::Display,
        Select(Field::Gpu),
        field(Page::Display, 3, CHOICE_W),
    );

    for (page, commands) in [
        (
            Page::About,
            &[CMD_ABOUT, CMD_APP_LICENSE, CMD_AVATARS, CMD_THIRD_PARTY][..],
        ),
        (Page::Support, &[CMD_BOOTH, CMD_SPONSORS][..]),
    ] {
        for (i, &cmd) in commands.iter().enumerate() {
            add(page, Action(cmd), row(page, i as i32));
        }
    }
    let y = FOOTER + (HEIGHT - FOOTER - CONTROL_H) / 2;
    buttons.push(Button::new(
        Action(CMD_PAUSE),
        None,
        rect(PAD + INSET, y, CHOICE_W, CONTROL_H),
    ));
    buttons.push(Button::new(
        Action(ID_CLOSE),
        None,
        rect(RIGHT - INSET - CHOICE_W, y, CHOICE_W, CONTROL_H),
    ));
    buttons
}

struct State {
    model: Model,
    main: HWND,
    page: Page,
    dpi: u32,
    fonts: Fonts,
    buttons: Vec<Button>,
    frames: Option<FrameSet>,
    frame: Option<usize>,
    // プレビュー専用の一時値。設定モデルやタスクバーには反映しない。
    preview_load: Option<u8>,
}

impl State {
    fn button(&self, id: usize) -> Option<&Button> {
        self.buttons.iter().find(|b| b.kind.id() == id)
    }
    fn layout(&self) {
        for b in &self.buttons {
            let r = b.area;
            ui::place(
                b.hwnd,
                RECT {
                    left: scale(r.left, self.dpi),
                    top: scale(r.top, self.dpi),
                    right: scale(r.right, self.dpi),
                    bottom: scale(r.bottom, self.dpi),
                },
            );
        }
    }
    fn refresh(&self) {
        for b in &self.buttons {
            ui::set_text(b.hwnd, &b.kind.name(&self.model, self.page));
            if b.kind == Control::SizeSlider {
                let pos = (self.model.size - MIN_TASKBAR_SIZE) / TASKBAR_SIZE_STEP;
                // SAFETY: 親ウィンドウ所有のトラックバー。通知を発生させず表示のみ更新する。
                unsafe {
                    SendMessageW(
                        b.hwnd,
                        TBM_SETPOS,
                        Some(WPARAM(1)),
                        Some(LPARAM(pos as isize)),
                    );
                }
            }
            let visible = b.page.is_none_or(|p| p == self.page);
            // SAFETY: アクティブなページだけキーボード移動の対象にする。
            unsafe {
                let _ = EnableWindow(b.hwnd, b.kind.enabled(&self.model, self.preview_load));
                let _ = ShowWindow(b.hwnd, if visible { SW_SHOWNA } else { SW_HIDE });
            }
        }
    }
}

thread_local! {
    static CURRENT: RefCell<Option<Window<State>>> = const {RefCell::new(None)};
}

pub fn current() -> Option<HWND> {
    CURRENT.with(|slot| slot.borrow().as_ref().map(|w| w.hwnd))
}

fn state_of(hwnd: HWND) -> Option<Rc<RefCell<State>>> {
    CURRENT.with(|slot| Window::get(slot, hwnd))
}

fn layout_dpi(dpi: u32, work: RECT) -> u32 {
    let width = (work.right - work.left - 24).max(1) as u32;
    let height = (work.bottom - work.top - scale(48, dpi)).max(1) as u32;
    dpi.min(width * 96 / WIDTH as u32)
        .min(height * 96 / HEIGHT as u32)
        .max(64)
}

fn size_window(hwnd: HWND, dpi: u32, suggested: Option<RECT>) {
    let Some(st) = state_of(hwnd) else {
        return;
    };
    // SAFETY: モニターの作業領域内にクライアント領域とタイトルバーを収める。
    unsafe {
        let mon = if let Some(r) = suggested {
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
        let d = layout_dpi(dpi, work);
        let mut rc = rect(0, 0, scale(WIDTH, d), scale(HEIGHT, d));
        // タイトルバーと枠は Windows が実際に適用している倍率で確保する。
        let _ = AdjustWindowRectExForDpi(
            &mut rc,
            STYLE,
            false,
            WINDOW_EX_STYLE::default(),
            GetDpiForWindow(hwnd).max(96),
        );
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        let x = suggested
            .map_or((work.left + work.right - w) / 2, |r| r.left)
            .clamp(work.left, (work.right - w).max(work.left));
        let y = suggested
            .map_or((work.top + work.bottom - h) / 2, |r| r.top)
            .clamp(work.top, (work.bottom - h).max(work.top));
        {
            let mut s = st.borrow_mut();
            if s.dpi != d {
                s.dpi = d;
                s.fonts = Fonts::new(d);
            }
        }
        st.borrow().layout();
        let _ = SetWindowPos(hwnd, None, x, y, w, h, SWP_NOZORDER | SWP_NOACTIVATE);
    }
    ui::invalidate(hwnd, None);
}

const STYLE: WINDOW_STYLE =
    WINDOW_STYLE(WS_CAPTION.0 | WS_SYSMENU.0 | WS_MINIMIZEBOX.0 | WS_CLIPCHILDREN.0);

pub fn open(
    main: HWND,
    model: Model,
    frames: Option<FrameSet>,
    frame: Option<usize>,
) -> Option<HWND> {
    if current().is_some() {
        return current();
    }
    // SAFETY: 非表示の親ウィンドウと、その所有下にある標準コントロールを作成する。
    unsafe {
        let hinst = GetModuleHandleW(None).ok()?.into();
        RegisterClassExW(&WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            hIcon: LoadIconW(Some(hinst), PCWSTR(1 as _)).unwrap_or_default(),
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: CLASS,
            ..Default::default()
        });
        let hwnd = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            CLASS,
            &HSTRING::from(model.t("settings.title")),
            STYLE,
            CW_USEDEFAULT,
            CW_USEDEFAULT,
            100,
            100,
            None,
            None,
            Some(hinst),
            None,
        )
        .ok()?;
        apply_title_bar(hwnd, model.colors.dark);
        let dpi = GetDpiForWindow(hwnd).max(96);
        let mut buttons = controls(model.update_check.is_some());
        let _ = InitCommonControlsEx(&INITCOMMONCONTROLSEX {
            dwSize: size_of::<INITCOMMONCONTROLSEX>() as u32,
            dwICC: ICC_BAR_CLASSES,
        });
        for b in &mut buttons {
            let name = b.kind.name(&model, Page::default());
            if matches!(b.kind, Control::SizeSlider | Control::PreviewSlider) {
                let slider = CreateWindowExW(
                    WINDOW_EX_STYLE::default(),
                    TRACKBAR_CLASSW,
                    &HSTRING::from(name),
                    WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(TBS_NOTICKS),
                    0,
                    0,
                    1,
                    1,
                    Some(hwnd),
                    Some(HMENU(b.kind.id() as _)),
                    Some(hinst),
                    None,
                )
                .unwrap_or_default();
                let steps = if b.kind == Control::PreviewSlider {
                    100
                } else {
                    (MAX_TASKBAR_SIZE - MIN_TASKBAR_SIZE) / TASKBAR_SIZE_STEP
                };
                SendMessageW(
                    slider,
                    TBM_SETRANGE,
                    Some(WPARAM(0)),
                    Some(LPARAM((steps as isize) << 16)),
                );
                b.hwnd = slider;
            } else {
                b.hwnd = ui::button(hwnd, b.kind.id(), &name);
            }
        }
        let first = buttons[0].hwnd;
        let entry = Window::new(
            hwnd,
            State {
                model,
                main,
                page: Page::default(),
                dpi,
                fonts: Fonts::new(dpi),
                buttons,
                frames,
                frame,
                preview_load: None,
            },
        );
        entry.data.borrow().refresh();
        CURRENT.with(|s| s.replace(Some(entry)));
        size_window(hwnd, dpi, None);
        if !cfg!(test) {
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            if !IsWindowVisible(hwnd).as_bool() {
                let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            }
            let _ = SetForegroundWindow(hwnd);
            // マウスで開いたときはタブの下線だけを表示し、キーボード操作時はフォーカスも示す。
            SendMessageW(
                hwnd,
                WM_CHANGEUISTATE,
                Some(WPARAM(UIS_INITIALIZE as usize)),
                None,
            );
            let _ = SetFocus(Some(first));
        }
        Some(hwnd)
    }
}

pub fn sync(hwnd: HWND, model: Model) {
    let Some(st) = state_of(hwnd) else {
        return;
    };
    let changed = {
        let Ok(mut s) = st.try_borrow_mut() else {
            return;
        };
        if s.model == model {
            return;
        }
        let changed = s.model.colors.dark != model.colors.dark || s.model.lang != model.lang;
        s.model = model;
        changed
    };
    let s = st.borrow();
    if changed {
        apply_title_bar(hwnd, s.model.colors.dark);
        // SAFETY: 言語変更時も画面とフォーカスを維持する。
        unsafe {
            let _ = SetWindowTextW(hwnd, &HSTRING::from(s.model.t("settings.title")));
        }
    }
    s.refresh();
    ui::invalidate(hwnd, None);
}

pub fn set_frames(hwnd: HWND, frames: Option<FrameSet>) {
    if let Some(st) = state_of(hwnd) {
        st.borrow_mut().frames = frames;
        ui::invalidate(hwnd, None);
    }
}

pub fn animate(hwnd: HWND, frame: Option<usize>) {
    let Some(st) = state_of(hwnd) else {
        return;
    };
    let Ok(mut s) = st.try_borrow_mut() else {
        return;
    };
    if s.frame == frame {
        return;
    }
    s.frame = frame;
    if s.page != Page::Character || unsafe { IsIconic(hwnd).as_bool() } {
        return;
    }
    let r = preview_rect(s.dpi);
    ui::invalidate(hwnd, Some(&r));
}

pub fn close(hwnd: HWND) {
    if current() == Some(hwnd) {
        // SAFETY: 自プロセスの設定画面。
        unsafe {
            let _ = DestroyWindow(hwnd);
        }
    }
}

fn set_preview_load(hwnd: HWND, st: &RefCell<State>, load: Option<u8>) {
    let (main, slider, reset, dpi) = {
        let mut s = st.borrow_mut();
        if s.preview_load == load {
            return;
        }
        s.preview_load = load;
        let control = |id| s.button(id).map(|b| b.hwnd).unwrap_or_default();
        (
            s.main,
            control(ID_PREVIEW_LOAD),
            control(ID_PREVIEW_RESET),
            s.dpi,
        )
    };
    // SAFETY: 操作中の子ウィンドウだけを更新する。サイズ設定の WM_SETTING とは別に送る。
    unsafe {
        if load.is_none() {
            if GetFocus() == reset {
                let _ = SetFocus(Some(slider));
            }
            SendMessageW(slider, TBM_SETPOS, Some(WPARAM(1)), Some(LPARAM(0)));
        }
        let _ = EnableWindow(reset, load.is_some());
        let _ = PostMessageW(
            Some(main),
            WM_PREVIEW_LOAD,
            WPARAM(load.map_or(LIVE_PREVIEW, usize::from)),
            LPARAM(0),
        );
    }
    let area = rect(
        scale(PREVIEW_TEXT_X, dpi),
        scale(PREVIEW_Y, dpi),
        scale(PREVIEW_TEXT_W, dpi),
        scale(36, dpi),
    );
    ui::invalidate(hwnd, Some(&area));
}

fn description(c: &Canvas, s: &State, key: &str, mut bounds: RECT) {
    let mut text: Vec<_> = s.model.t(key).encode_utf16().collect();
    // SAFETY: 日本語と英語の案内を領域内で折り返す。DC は Canvas の破棄時に復元される。
    unsafe {
        SelectObject(c.dc, HGDIOBJ(s.fonts.small.0));
        SetTextColor(c.dc, s.model.colors.subtext);
        DrawTextW(
            c.dc,
            &mut text,
            &mut bounds,
            DT_LEFT | DT_WORDBREAK | DT_NOPREFIX,
        );
    }
}

fn paint_preview_labels(c: &Canvas, s: &State) {
    let m = &s.model;
    let f = &s.fonts;
    let p = m.colors;
    let status = match s.preview_load {
        Some(load) => format!("{} {load}%", m.t("settings.preview_load")),
        None => m.t("settings.preview_live").into(),
    };
    let heading = c.r(PREVIEW_TEXT_X, PREVIEW_Y + 4, PREVIEW_TEXT_W / 2, 26);
    c.text(m.t("settings.preview"), heading, f.medium, p.text, DT_LEFT);
    c.text(
        &status,
        c.r(
            PREVIEW_TEXT_X + PREVIEW_TEXT_W / 2,
            PREVIEW_Y + 4,
            PREVIEW_TEXT_W / 2,
            26,
        ),
        f.medium,
        p.link,
        DT_RIGHT,
    );
    description(
        c,
        s,
        "settings.desc.preview",
        c.r(PREVIEW_TEXT_X, PREVIEW_Y + 36, PREVIEW_TEXT_W, 48),
    );
    for (text, x, width) in [
        ("0%", PREVIEW_TEXT_X, 28),
        ("100%", PREVIEW_RESET_X - 52, 44),
    ] {
        c.text(
            text,
            c.r(x, PREVIEW_CONTROL_Y, width, CONTROL_H),
            f.small,
            p.subtext,
            DT_CENTER,
        );
    }
}

fn paint(c: &Canvas, client: RECT, dirty: RECT, s: &State) {
    let m = &s.model;
    let p = m.colors;
    let f = &s.fonts;
    // 部分再描画も同じ無地で消去し、ひとつ前のポーズを残さない。
    c.fill(client, p.window);
    if s.page == Page::Character {
        let r = preview_rect(s.dpi);
        c.round(
            c.r(PAD, PREVIEW_CARD_TOP, W, PREVIEW_CARD_H),
            4,
            p.card,
            p.divider,
        );
        if let Some(frames) = &s.frames {
            let icon = s
                .frame
                .and_then(|n| frames.frames.get(n))
                .unwrap_or(&frames.idle);
            c.icon(icon.0, r);
        }
        if dirty.left >= r.left
            && dirty.right <= r.right
            && dirty.top >= r.top
            && dirty.bottom <= r.bottom
        {
            return;
        }
        paint_preview_labels(c, s);
    }
    c.fill(rect(0, c.s(FOOTER), client.right, 1), p.divider);
    let updates = m.update_check.is_some();
    let fields: &[(&str, &str)] = match s.page {
        Page::General => {
            const GENERAL: &[(&str, &str)] = &[
                ("settings.language", ui::LANGUAGE),
                ("settings.theme", ui::THEME),
                ("settings.autostart", ui::STARTUP),
                ("settings.pause_vrchat", ui::PAUSE),
                ("settings.pause_in_game", ui::PAUSE),
                ("settings.interval", "\u{E823}"),
                ("settings.update", ui::UPDATE),
                ("settings.check_label", ui::CHECK),
            ];
            if updates {
                GENERAL
            } else {
                &GENERAL[..6]
            }
        }
        Page::Character => {
            if m.metric.items.is_empty() {
                description(
                    c,
                    s,
                    "settings.desc.no_metrics",
                    c.r(
                        PAD + INSET,
                        row(Page::Character, 1).bottom + 8,
                        W - 2 * INSET,
                        44,
                    ),
                );
            }
            &[
                ("settings.character", "\u{E77B}"),
                ("settings.metric", ui::MONITOR),
            ]
        }
        Page::Display => {
            c.text(
                m.t("settings.measurements"),
                c.r(PAD + INSET, MEASURE_TOP + 6, W - 2 * INSET, 22),
                f.medium,
                p.text,
                DT_LEFT,
            );
            c.text(
                m.t("settings.desc.measurements"),
                c.r(PAD + INSET, MEASURE_TOP + 28, W - 2 * INSET, 20),
                f.small,
                p.subtext,
                DT_LEFT,
            );
            &[
                ("settings.size", "\u{E740}"),
                ("settings.placement", ui::DISPLAY),
                ("settings.panel_style", ui::CHART),
                ("settings.gpu", ui::DISPLAY),
            ]
        }
        Page::About => &[],
        Page::Support => {
            c.round(
                c.r(PAD, CONTENT_TOP, W, SUPPORT_INTRO_H),
                4,
                p.card,
                p.divider,
            );
            c.text(
                ui::HEART,
                c.r(PAD + INSET, CONTENT_TOP + 20, 20, 28),
                f.symbol,
                p.link,
                DT_CENTER,
            );
            c.text(
                m.t("support.heading"),
                c.r(LABEL, CONTENT_TOP + 20, RIGHT - LABEL - INSET, 28),
                f.heading,
                p.text,
                DT_LEFT,
            );
            description(
                c,
                s,
                "support.body",
                c.r(LABEL, CONTENT_TOP + 56, RIGHT - LABEL - INSET, 52),
            );
            &[]
        }
    };
    for (i, &(key, glyph)) in fields.iter().enumerate() {
        let line = row(s.page, i as i32);
        c.round(
            c.r(PAD, line.top, W, line.bottom - line.top),
            4,
            p.card,
            p.divider,
        );
        let center = (line.top + line.bottom) / 2;
        c.text(
            glyph,
            c.r(PAD + INSET, center - 12, 20, 24),
            f.symbol,
            p.text,
            DT_CENTER,
        );
        let width = RIGHT
            - INSET
            - LABEL
            - 12
            - match key {
                "settings.autostart"
                | "settings.pause_vrchat"
                | "settings.pause_in_game"
                | "settings.update" => 104,
                _ => CHOICE_W,
            };
        if key == "settings.size" {
            c.text(
                &format!("{}%", m.size),
                c.r(RIGHT - INSET - 96, center - 14, 60, 28),
                f.body,
                p.text,
                DT_CENTER,
            );
        }
        let description = match key {
            "settings.placement" => Some("settings.desc.placement"),
            "settings.panel_style" => Some("settings.desc.panel_style"),
            _ => None,
        };
        if let Some(description) = description {
            c.text(
                m.t(key),
                c.r(LABEL, center - 21, width, 22),
                f.body,
                p.text,
                DT_LEFT,
            );
            c.text(
                m.t(description),
                c.r(LABEL, center + 1, width, 18),
                f.small,
                p.subtext,
                DT_LEFT,
            );
        } else {
            c.text(
                m.t(key),
                c.r(LABEL, center - 14, width, 28),
                f.body,
                p.text,
                DT_LEFT,
            );
        }
    }
}

fn draw_button(s: &State, dis: &DRAWITEMSTRUCT) {
    let Some(b) = s.button(dis.CtlID as usize) else {
        return;
    };
    let m = &s.model;
    let c = Canvas::new(dis.hDC, s.dpi);
    let p = m.colors;
    let f = &s.fonts;
    let r = dis.rcItem;
    let w = r.right - r.left;
    let h = r.bottom - r.top;
    let state = ButtonState::new(dis);
    let hot = state.hot || state.pressed;
    let on_card = matches!(
        b.kind,
        Control::Select(_)
            | Control::Option(_, _)
            | Control::Toggle(_)
            | Control::Action(CMD_TASKBAR | CMD_CHECK_NOW | ID_SIZE_RESET | ID_PREVIEW_RESET)
    );
    c.fill(r, if on_card { p.card } else { p.window });
    match b.kind {
        Control::SizeSlider | Control::PreviewSlider => return,
        Control::Action(ID_SIZE_RESET) => {
            let ink = c.control(r, state, false, &p);
            c.text("\u{E7A7}", r, f.symbol, ink, DT_CENTER);
        }
        Control::Nav(page) => {
            let active = page == s.page;
            let area = inset(r, c.s(4), c.s(5));
            let ink = if hot && p.high_contrast {
                c.round(area, 4, p.accent, p.accent);
                p.on_accent
            } else {
                if hot {
                    c.round(area, 4, state.bg(&p), state.bg(&p));
                }
                if active || hot {
                    p.text
                } else {
                    p.subtext
                }
            };
            let title = page.title(m);
            let font = if active { f.medium } else { f.body };
            let font = if c.width(title, font) > w - c.s(12) {
                f.small
            } else {
                font
            };
            c.text(title, r, font, ink, DT_CENTER);
            if active {
                let mark = rect((w - c.s(28)) / 2, h - c.s(6), c.s(28), c.s(3));
                let color = if p.high_contrast { p.text } else { p.accent };
                c.round(mark, 2, color, color);
            }
        }
        Control::Select(field) => {
            let ink = c.control(r, state, false, &p);
            c.text(
                m.choice_text(field),
                rect(c.s(12), 0, w - c.s(44), h),
                f.body,
                ink,
                DT_LEFT,
            );
            c.text(
                ui::DOWN,
                rect(w - c.s(30), 0, c.s(24), h),
                f.small_symbol,
                ink,
                DT_CENTER,
            );
        }
        Control::Option(field, i) => {
            let items = m.choice(field);
            let selected = items.selected == i;
            let left = if i == 0 { 0 } else { c.s(2) };
            let right = if i + 1 == items.items.len() {
                0
            } else {
                c.s(2)
            };
            let area = rect(left, 0, w - left - right, h);
            let ink = c.control(area, state, selected, &p);
            c.text(
                items.items.get(i).map_or("", String::as_str),
                area,
                if selected { f.medium } else { f.body },
                ink,
                DT_CENTER,
            );
        }
        Control::Toggle(field) => {
            let checked = m.checked(field);
            let area = if let Some(index) = field.measurement_index() {
                // 計測項目はラベルを含めた行全体で切り替える。読み上げには長いラベルを使う。
                let label = [
                    "metric.cpu",
                    "metric.gpu",
                    "settings.memory",
                    "metric.vram",
                    "metric.network",
                    "metric.storage",
                ][index];
                c.round(r, 4, p.card, p.divider);
                c.text(
                    m.t(label),
                    rect(c.s(INSET), 0, w - c.s(INSET * 2 + 104), h),
                    f.body,
                    p.text,
                    DT_LEFT,
                );
                inset(r, c.s(INSET), 0)
            } else {
                r
            };
            c.text(
                m.t(if checked { "common.on" } else { "common.off" }),
                rect(area.right - c.s(104), 0, c.s(52), h),
                f.body,
                if state.disabled {
                    p.disabled
                } else {
                    p.subtext
                },
                DT_RIGHT,
            );
            c.toggle(area, checked, state, &p);
        }
        Control::Action(CMD_PAUSE) => {
            let ink = if state.disabled {
                p.disabled
            } else if hot && p.high_contrast {
                c.round(r, 4, p.accent, p.accent);
                p.on_accent
            } else {
                if hot {
                    c.round(r, 4, state.bg(&p), state.bg(&p));
                }
                if m.pause.active() {
                    p.link
                } else {
                    p.text
                }
            };
            c.text(
                if m.pause == crate::pause::Pause::Manual {
                    ui::PLAY
                } else {
                    ui::PAUSE
                },
                rect(c.s(4), 0, c.s(24), h),
                f.small_symbol,
                ink,
                DT_CENTER,
            );
            c.text(
                m.action(CMD_PAUSE),
                rect(c.s(33), 0, w - c.s(35), h),
                f.body,
                ink,
                DT_LEFT,
            );
        }
        Control::Action(cmd @ (CMD_ABOUT | CMD_APP_LICENSE | CMD_AVATARS | CMD_THIRD_PARTY)) => {
            c.round(r, 4, p.card, p.divider);
            let icon = match cmd {
                CMD_ABOUT => ui::INFO,
                CMD_APP_LICENSE => "\u{E943}",
                CMD_AVATARS => "\u{E77B}",
                _ => ui::BOOK,
            };
            c.text(
                icon,
                rect(c.s(INSET), 0, c.s(20), h),
                f.symbol,
                p.text,
                DT_CENTER,
            );
            c.text(
                m.action(cmd),
                rect(
                    c.s(LABEL - PAD),
                    0,
                    c.s(W - INSET - CHOICE_W - (LABEL - PAD) - 12),
                    h,
                ),
                f.body,
                p.text,
                DT_LEFT,
            );
            let field = rect(
                w - c.s(INSET + CHOICE_W),
                (h - c.s(CONTROL_H)) / 2,
                c.s(CHOICE_W),
                c.s(CONTROL_H),
            );
            let ink = c.control(field, state, false, &p);
            c.text(m.t("common.open"), field, f.body, ink, DT_CENTER);
        }
        Control::Action(cmd @ (CMD_BOOTH | CMD_SPONSORS)) => {
            const OPEN_W: i32 = 144;
            let text_w = W - 3 * INSET - OPEN_W;
            c.round(r, 4, p.card, p.divider);
            c.text(
                m.action(cmd),
                c.r(INSET, 12, text_w, 24),
                f.medium,
                p.text,
                DT_LEFT,
            );
            description(
                &c,
                s,
                if cmd == CMD_BOOTH {
                    "support.desc.booth"
                } else {
                    "support.desc.sponsors"
                },
                c.r(INSET, 40, text_w, 42),
            );
            let field = rect(
                w - c.s(INSET + OPEN_W),
                (h - c.s(CONTROL_H)) / 2,
                c.s(OPEN_W),
                c.s(CONTROL_H),
            );
            let ink = c.control(field, state, false, &p);
            if state.disabled {
                c.text(m.t("support.unavailable"), field, f.body, ink, DT_CENTER);
            } else {
                c.text(m.t("common.open"), field, f.body, ink, DT_CENTER);
                c.text(
                    ui::EXTERNAL,
                    rect(field.right - c.s(30), 0, c.s(24), h),
                    f.small_symbol,
                    ink,
                    DT_CENTER,
                );
            }
        }
        Control::Action(cmd) => {
            let ink = c.control(r, state, false, &p);
            if cmd == CMD_TASKBAR {
                c.text(
                    ui::EXTERNAL,
                    rect(w - c.s(30), 0, c.s(24), h),
                    f.small_symbol,
                    ink,
                    DT_CENTER,
                );
                c.text(
                    m.action(cmd),
                    rect(c.s(12), 0, w - c.s(44), h),
                    f.body,
                    ink,
                    DT_LEFT,
                );
            } else {
                c.text(m.action(cmd), r, f.body, ink, DT_CENTER);
            }
        }
    }
    if state.focused {
        c.focus(
            if matches!(b.kind, Control::Nav(_)) {
                inset(r, c.s(4), c.s(4))
            } else {
                r
            },
            &p,
        );
    }
}

fn command(hwnd: HWND, st: &RefCell<State>, id: usize) {
    let (main, kind, control, model) = {
        let s = st.borrow();
        let Some(b) = s.button(id) else {
            return;
        };
        if !b.kind.enabled(&s.model, s.preview_load) || b.page.is_some_and(|page| s.page != page) {
            return;
        }
        (s.main, b.kind, b.hwnd, s.model.clone())
    };
    let change = match kind {
        Control::SizeSlider | Control::PreviewSlider => None,
        Control::Action(ID_PREVIEW_RESET) => {
            set_preview_load(hwnd, st, None);
            None
        }
        Control::Action(ID_SIZE_RESET) => Some((Field::Size, DEFAULT_TASKBAR_SIZE as usize)),
        Control::Nav(page) => {
            if page != Page::Character {
                set_preview_load(hwnd, st, None);
            }
            st.borrow_mut().page = page;
            st.borrow().refresh();
            ui::invalidate(hwnd, None);
            None
        }
        Control::Toggle(field) => Some((field, usize::from(!model.checked(field)))),
        Control::Option(field, choice) => {
            (model.choice(field).selected != choice).then_some((field, choice))
        }
        Control::Select(field) => {
            let list = model.choice(field);
            menu::choose(hwnd, control, &list.items, list.selected, model.colors)
                .map(|i| (field, i))
        }
        Control::Action(ID_CLOSE) => {
            close(hwnd);
            None
        }
        Control::Action(cmd) => {
            // SAFETY: メインへの通知は値だけを渡す。
            unsafe {
                let _ = PostMessageW(Some(main), WM_UI_COMMAND, WPARAM(cmd), LPARAM(0));
            }
            None
        }
    };
    if let Some((field, index)) = change {
        // SAFETY: 設定値はメインで検査して反映する。
        unsafe {
            let _ = PostMessageW(
                Some(main),
                WM_SETTING,
                WPARAM(field as usize),
                LPARAM(index as isize),
            );
        }
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    // SAFETY: Windows からメッセージに対応した構造体が渡される。
    unsafe {
        if matches!(msg, WM_DRAWITEM | WM_MEASUREITEM) {
            if let Some(result) = menu::handle(msg, lp) {
                return result;
            }
        }
        let Some(st) = state_of(hwnd) else {
            return DefWindowProcW(hwnd, msg, wp, lp);
        };
        match msg {
            WM_ERASEBKGND => return LRESULT(1),
            WM_PAINT | WM_PRINTCLIENT => {
                if let Ok(s) = st.try_borrow() {
                    ui::paint(
                        hwnd,
                        s.dpi,
                        (msg == WM_PRINTCLIENT).then_some(HDC(wp.0 as _)),
                        |c, r, dirty| paint(c, r, dirty, &s),
                    );
                    return LRESULT(0);
                }
            }
            WM_DRAWITEM if lp.0 != 0 => {
                let dis = &*(lp.0 as *const DRAWITEMSTRUCT);
                if dis.CtlType != ODT_MENU {
                    if let Ok(s) = st.try_borrow() {
                        draw_button(&s, dis);
                        return LRESULT(1);
                    }
                }
            }
            WM_HSCROLL if lp.0 != 0 => {
                let (kind, slider, main) = {
                    let s = st.borrow();
                    let Some(b) = s
                        .buttons
                        .iter()
                        .find(|b| b.hwnd.0 as isize == lp.0 && b.page == Some(s.page))
                    else {
                        return LRESULT(0);
                    };
                    (b.kind, b.hwnd, s.main)
                };
                match kind {
                    Control::PreviewSlider => {
                        let step = SendMessageW(slider, TBM_GETPOS, None, None).0;
                        set_preview_load(hwnd, &st, Some(step.clamp(0, 100) as u8));
                    }
                    Control::SizeSlider => {
                        let step = SendMessageW(slider, TBM_GETPOS, None, None).0;
                        let percent = MIN_TASKBAR_SIZE as isize + step * TASKBAR_SIZE_STEP as isize;
                        let _ = PostMessageW(
                            Some(main),
                            WM_SETTING,
                            WPARAM(Field::Size as usize),
                            LPARAM(percent),
                        );
                    }
                    _ => {}
                }
                return LRESULT(0);
            }
            WM_CTLCOLORSTATIC if lp.0 != 0 => {
                use windows::Win32::Graphics::Gdi::{GetStockObject, SetDCBrushColor, DC_BRUSH};
                if let Ok(s) = st.try_borrow() {
                    SetDCBrushColor(HDC(wp.0 as _), s.model.colors.card);
                    return LRESULT(GetStockObject(DC_BRUSH).0 as isize);
                }
            }
            WM_COMMAND if hiword(wp.0) == BN_CLICKED => {
                let id = loword(wp.0) as usize;
                if id == IDCANCEL_ {
                    close(hwnd);
                } else {
                    command(hwnd, &st, id);
                }
                return LRESULT(0);
            }
            WM_DPICHANGED if lp.0 != 0 => {
                size_window(hwnd, hiword(wp.0).max(96), Some(*(lp.0 as *const RECT)));
                return LRESULT(0);
            }
            WM_DESTROY => {
                if let Ok(s) = st.try_borrow() {
                    let _ = PostMessageW(
                        Some(s.main),
                        WM_SETTINGS_CLOSED,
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

    #[test]
    fn starts_on_general_and_keeps_controls_on_their_pages() {
        use Control::*;
        let buttons = controls(true);
        let page_of = |kind| buttons.iter().find(|b| b.kind == kind).unwrap().page;
        assert_eq!(Page::default(), Page::General);
        assert_eq!(
            Page::ALL,
            [
                Page::General,
                Page::Character,
                Page::Display,
                Page::About,
                Page::Support
            ]
        );
        assert_eq!(page_of(Select(Field::Language)), Some(Page::General));
        assert_eq!(page_of(Option(Field::Theme, 0)), Some(Page::General));
        assert_eq!(page_of(Toggle(Field::Autostart)), Some(Page::General));
        assert_eq!(page_of(Toggle(Field::PauseInVrchat)), Some(Page::General));
        assert_eq!(Field::from_usize(17), Some(Field::PauseInVrchat));
        assert_eq!(Toggle(Field::PauseInVrchat).id(), 27);
        assert_eq!(page_of(Toggle(Field::PauseInGame)), Some(Page::General));
        assert_eq!(Field::from_usize(18), Some(Field::PauseInGame));
        assert_eq!(Toggle(Field::PauseInGame).id(), 28);
        assert!(row(Page::General, 7).bottom < FOOTER);
        assert_eq!(page_of(Select(Field::Interval)), Some(Page::General));
        assert_eq!(page_of(PreviewSlider), Some(Page::Character));
        assert_eq!(page_of(Select(Field::Character)), Some(Page::Character));
        assert_eq!(page_of(Select(Field::Metric)), Some(Page::Character));
        assert_eq!(page_of(SizeSlider), Some(Page::Display));
        assert_eq!(page_of(Action(CMD_TASKBAR)), Some(Page::Display));
        assert_eq!(page_of(Select(Field::PanelStyle)), Some(Page::Display));
        assert_eq!(Field::from_usize(6), Some(Field::PanelStyle));
        assert_eq!(Select(Field::PanelStyle).id(), 16);
        for (index, field) in MEASURE_FIELDS.into_iter().enumerate() {
            assert_eq!(page_of(Toggle(field)), Some(Page::Display));
            assert_eq!(Field::from_usize(field as usize), Some(field));
            assert_eq!(field.measurement_index(), Some(index));
            let tile = measurement_tile(index);
            assert!(tile.top >= MEASURE_TOP + MEASURE_HEADING);
            assert!(tile.bottom < row(Page::Display, 2).top);
        }
        assert_eq!(Nav(Page::About).id(), 153);
        assert_eq!(Nav(Page::Support).id(), 154);
        assert_eq!(page_of(Action(CMD_ABOUT)), Some(Page::About));
        for cmd in [CMD_APP_LICENSE, CMD_AVATARS, CMD_THIRD_PARTY] {
            assert_eq!(page_of(Action(cmd)), Some(Page::About));
        }
        assert_eq!(page_of(Action(CMD_BOOTH)), Some(Page::Support));
        assert_eq!(page_of(Action(CMD_SPONSORS)), Some(Page::Support));
    }

    fn test_model() -> Model {
        let empty = Choice {
            items: vec![],
            selected: 0,
        };
        Model {
            lang: Lang::Ja,
            colors: Palette::standard(false, None),
            pause: Default::default(),
            character: empty.clone(),
            metric: empty.clone(),
            size: DEFAULT_TASKBAR_SIZE,
            gpu: Choice {
                items: vec!["Auto".into(), "GPU".into()],
                selected: 0,
            },
            theme: empty.clone(),
            language: empty.clone(),
            interval: empty,
            panel_style: Choice {
                items: vec!["Bars".into(), "Graphs".into(), "Numbers".into()],
                selected: 1,
            },
            measurements: [false; 6],
            booth_available: false,
            sponsors_available: false,
            autostart: false,
            pause_in_vrchat: false,
            pause_in_game: false,
            update_check: None,
            update_busy: false,
        }
    }

    #[test]
    fn vrchat_pause_disables_only_the_manual_pause_action() {
        let mut m = test_model();
        let manual = Control::Action(CMD_PAUSE);
        let automatic = Control::Toggle(Field::PauseInVrchat);
        assert!(!m.checked(Field::PauseInVrchat));
        assert!(manual.enabled(&m, None));
        assert_eq!(m.action(CMD_PAUSE), m.t("menu.pause"));
        m.pause_in_vrchat = true;
        m.pause = crate::pause::Pause::Vrchat;
        assert!(m.checked(Field::PauseInVrchat));
        assert!(automatic.enabled(&m, None));
        assert!(!manual.enabled(&m, None));
        assert_eq!(m.action(CMD_PAUSE), m.t("menu.vrchat_paused"));
        m.pause = crate::pause::Pause::Game;
        assert!(!m.checked(Field::PauseInGame));
        m.pause_in_game = true;
        assert!(m.checked(Field::PauseInGame));
        assert!(Control::Toggle(Field::PauseInGame).enabled(&m, None));
        assert!(!manual.enabled(&m, None));
        assert_eq!(m.action(CMD_PAUSE), m.t("menu.game_paused"));
        m.pause = crate::pause::Pause::Manual;
        assert!(manual.enabled(&m, None));
        assert_eq!(m.action(CMD_PAUSE), m.t("menu.resume"));
    }

    #[test]
    fn disabled_measurements_and_missing_links_do_not_offer_invalid_actions() {
        let mut m = test_model();
        let style = Control::Select(Field::PanelStyle);
        let gpu = Control::Select(Field::Gpu);
        let source = Control::Select(Field::Metric);
        assert!(!source.enabled(&m, None));
        assert_eq!(m.choice_text(Field::Metric), m.t("popup.no_metrics"));
        assert!(style.enabled(&m, None));
        assert_eq!(m.choice_text(Field::PanelStyle), "Graphs");
        assert!(!gpu.enabled(&m, None));
        assert!(!Control::Action(CMD_BOOTH).enabled(&m, None));
        assert!(!Control::Action(CMD_SPONSORS).enabled(&m, None));
        m.measurements[0] = true;
        m.measurements[3] = true;
        m.metric.items = vec!["CPU".into(), "VRAM".into()];
        m.sponsors_available = true;
        assert!(source.enabled(&m, None));
        assert_eq!(m.choice_text(Field::Metric), "CPU");
        assert!(style.enabled(&m, None));
        assert!(gpu.enabled(&m, None));
        assert!(!Control::Action(CMD_BOOTH).enabled(&m, None));
        assert!(Control::Action(CMD_SPONSORS).enabled(&m, None));
    }

    #[test]
    fn every_control_has_a_unique_id_and_fits_its_page() {
        for updates in [false, true] {
            let all = controls(updates);
            let mut ids = std::collections::HashSet::new();
            for b in &all {
                assert!(ids.insert(b.kind.id()));
                let r = b.area;
                assert!(r.left >= 0 && r.top >= 0 && r.right <= WIDTH && r.bottom <= HEIGHT);
            }
            for page in Page::ALL {
                let visible: Vec<_> = all
                    .iter()
                    .filter(|b| b.page.is_none_or(|p| p == page))
                    .collect();
                for (i, first) in visible.iter().enumerate() {
                    let a = first.area;
                    for second in &visible[i + 1..] {
                        let b = second.area;
                        assert!(
                            a.left >= b.right
                                || b.left >= a.right
                                || a.top >= b.bottom
                                || b.top >= a.bottom
                        );
                    }
                }
            }
            assert_eq!(ids.contains(&CMD_CHECK_NOW), updates);
            assert!(ids.contains(&Control::Toggle(Field::PauseInVrchat).id()));
            assert!(ids.contains(&Control::Toggle(Field::PauseInGame).id()));
        }
    }

    #[test]
    fn preview_stays_clear_of_tabs_selector_and_first_setting() {
        let selector = controls(false)
            .into_iter()
            .find(|b| b.kind == Control::Select(Field::Character))
            .unwrap()
            .area;
        for dpi in [96, 120, 144, 192] {
            let r = preview_rect(dpi);
            assert_eq!(r.right - r.left, r.bottom - r.top);
            assert!(r.top > scale(TAB_H, dpi));
            assert!(r.bottom < scale(row(Page::Character, 0).top, dpi));
            assert!(r.right < scale(selector.left, dpi));
        }
    }

    #[test]
    fn size_respects_dpi_and_small_work_areas() {
        for dpi in [96, 120, 144, 192] {
            assert_eq!(layout_dpi(dpi, rect(-3840, 0, 3840, 2088)), dpi);
            let small = layout_dpi(dpi, rect(0, 0, 1280, 670));
            assert!(scale(WIDTH, small) + 24 <= 1280);
            assert!(scale(HEIGHT, small) + scale(48, dpi) <= 670);
        }
    }
}
