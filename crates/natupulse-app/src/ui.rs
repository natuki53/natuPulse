//! Win32 の描画と入力の共通部品。UI スレッドだけで使用し、画面を閉じたら資源を解放する。
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::OnceLock;
use windows::core::{w, HSTRING};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{
    DRAWITEMSTRUCT, ODS_DISABLED, ODS_FOCUS, ODS_NOFOCUSRECT, ODS_SELECTED, WM_MOUSELEAVE,
};
use windows::Win32::UI::HiDpi::SystemParametersInfoForDpi;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT, VK_RETURN,
};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::theme::Palette;
use crate::util::{copy_to_buf, scale};

pub const SETTINGS: &str = "\u{E713}";
pub const MORE: &str = "\u{E712}";
pub const PLAY: &str = "\u{E768}";
pub const PAUSE: &str = "\u{E769}";
pub const INFO: &str = "\u{E946}";
pub const CHECK: &str = "\u{E73E}";
pub const DOWN: &str = "\u{E70D}";
pub const EXTERNAL: &str = "\u{E8A7}";
pub const HEART: &str = "\u{EB51}";
pub const MONITOR: &str = "\u{E9D9}";
pub const UPDATE: &str = "\u{E895}";
pub const DISPLAY: &str = "\u{E7F4}";
pub const THEME: &str = "\u{E790}";
pub const LANGUAGE: &str = "\u{E774}";
pub const CHART: &str = "\u{E9D2}";
pub const STARTUP: &str = "\u{E7E8}";
pub const BOOK: &str = "\u{E8F1}";

/// 各種類の画面は UI スレッドに 1 枚だけ。メッセージ処理中に閉じても、
/// 呼び出し元が持っている状態はその呼び出しが終わるまで生存する。
pub struct Window<T> {
    pub hwnd: HWND,
    pub data: Rc<RefCell<T>>,
}

impl<T> Window<T> {
    pub fn new(hwnd: HWND, value: T) -> Self {
        Self {
            hwnd,
            data: Rc::new(RefCell::new(value)),
        }
    }

    pub fn get(slot: &RefCell<Option<Self>>, hwnd: HWND) -> Option<Rc<RefCell<T>>> {
        slot.borrow()
            .as_ref()
            .filter(|w| w.hwnd == hwnd)
            .map(|w| Rc::clone(&w.data))
    }

    pub fn remove(slot: &RefCell<Option<Self>>, hwnd: HWND) {
        if slot.borrow().as_ref().is_some_and(|w| w.hwnd == hwnd) {
            slot.borrow_mut().take();
        }
    }
}

pub struct Fonts {
    pub small: HFONT,
    pub body: HFONT,
    pub medium: HFONT,
    pub heading: HFONT,
    pub symbol: HFONT,
    pub small_symbol: HFONT,
}

/// Windows 11 のシステムアイコンを優先し、未導入の環境では従来の字形を使う。
fn symbol_font() -> &'static str {
    static FACE: OnceLock<&str> = OnceLock::new();
    FACE.get_or_init(|| {
        let mut font = LOGFONTW::default();
        let name = "Segoe Fluent Icons";
        copy_to_buf(&mut font.lfFaceName, name);
        font.lfCharSet = DEFAULT_CHARSET;
        // SAFETY: 列挙はこの呼び出しの中で完結し、DC は終了時に返す。
        unsafe extern "system" fn found(
            _: *const LOGFONTW,
            _: *const TEXTMETRICW,
            _: u32,
            _: LPARAM,
        ) -> i32 {
            0
        }
        unsafe {
            let dc = GetDC(None);
            let result = EnumFontFamiliesExW(dc, &font, Some(found), LPARAM(0), 0);
            ReleaseDC(None, dc);
            if result == 0 {
                name
            } else {
                "Segoe MDL2 Assets"
            }
        }
    })
}

impl Fonts {
    pub fn new(dpi: u32) -> Self {
        let mut metrics = NONCLIENTMETRICSW {
            cbSize: size_of::<NONCLIENTMETRICSW>() as u32,
            ..Default::default()
        };
        // SAFETY: ダイアログ用のシステムフォントを基準にする。ハンドルは Drop で解放。
        unsafe {
            let _ = SystemParametersInfoForDpi(
                SPI_GETNONCLIENTMETRICS.0,
                metrics.cbSize,
                Some(&mut metrics as *mut _ as *mut _),
                0,
                dpi,
            );
            let make = |height, weight, face: &str| {
                let mut f = metrics.lfMessageFont;
                f.lfHeight = -scale(height, dpi);
                f.lfWeight = weight;
                if !face.is_empty() {
                    copy_to_buf(&mut f.lfFaceName, face);
                    f.lfCharSet = DEFAULT_CHARSET;
                    // 記号の輪郭に ClearType の色が残らないよう階調だけで補間する。
                    f.lfQuality = ANTIALIASED_QUALITY;
                }
                CreateFontIndirectW(&f)
            };
            Self {
                small: make(12, 400, ""),
                body: make(14, 400, ""),
                medium: make(14, 600, ""),
                heading: make(18, 600, ""),
                symbol: make(16, 400, symbol_font()),
                small_symbol: make(12, 400, symbol_font()),
            }
        }
    }
}

impl Drop for Fonts {
    fn drop(&mut self) {
        for f in [
            self.small,
            self.body,
            self.medium,
            self.heading,
            self.symbol,
            self.small_symbol,
        ] {
            // SAFETY: 選択した DC は Canvas の破棄時に復元済み。
            unsafe {
                let _ = DeleteObject(HGDIOBJ(f.0));
            }
        }
    }
}

pub fn rect(x: i32, y: i32, w: i32, h: i32) -> RECT {
    RECT {
        left: x,
        top: y,
        right: x + w,
        bottom: y + h,
    }
}

pub fn inset(r: RECT, dx: i32, dy: i32) -> RECT {
    RECT {
        left: r.left + dx,
        top: r.top + dy,
        right: r.right - dx,
        bottom: r.bottom - dy,
    }
}

pub fn invalidate(hwnd: HWND, area: Option<&RECT>) {
    // SAFETY: 指定した自ウィンドウの更新領域を追加する。
    unsafe {
        let _ = InvalidateRect(Some(hwnd), area.map(std::ptr::from_ref), false);
    }
}

/// 座標は物理ピクセル。論理ピクセルからの変換には s と r を使用する。
pub struct Canvas {
    pub dc: HDC,
    pub dpi: u32,
    saved: i32,
}

impl Drop for Canvas {
    fn drop(&mut self) {
        // SAFETY: この描画中だけ選択したオブジェクトを元に戻す。
        unsafe {
            let _ = RestoreDC(self.dc, self.saved);
        }
    }
}

impl Canvas {
    pub fn new(dc: HDC, dpi: u32) -> Self {
        // SAFETY: 描画メッセージで渡された DC を描画中のみ使う。
        unsafe {
            let saved = SaveDC(dc);
            SetBkMode(dc, TRANSPARENT);
            Self { dc, dpi, saved }
        }
    }
    pub fn s(&self, logical: i32) -> i32 {
        scale(logical, self.dpi)
    }
    pub fn r(&self, x: i32, y: i32, width: i32, height: i32) -> RECT {
        RECT {
            left: self.s(x),
            top: self.s(y),
            right: self.s(x + width),
            bottom: self.s(y + height),
        }
    }
    pub fn fill(&self, r: RECT, color: COLORREF) {
        // SAFETY: DC のストックブラシは OS が管理する。
        unsafe {
            SetDCBrushColor(self.dc, color);
            FillRect(self.dc, &r, HBRUSH(GetStockObject(DC_BRUSH).0));
        }
    }
    pub fn round(&self, r: RECT, radius: i32, fill: COLORREF, border: COLORREF) {
        let diameter = self.s(2 * radius);
        // SAFETY: DC のストックオブジェクトは Canvas の終了時に選択解除される。
        unsafe {
            SelectObject(self.dc, GetStockObject(DC_BRUSH));
            SelectObject(self.dc, GetStockObject(DC_PEN));
            SetDCBrushColor(self.dc, fill);
            SetDCPenColor(self.dc, border);
            let _ = RoundRect(
                self.dc, r.left, r.top, r.right, r.bottom, diameter, diameter,
            );
        }
    }
    pub fn dot(&self, x: i32, y: i32, radius: i32, color: COLORREF) {
        let d = self.s(radius);
        self.round(rect(x - d, y - d, d * 2, d * 2), radius, color, color);
    }
    pub fn text(&self, text: &str, r: RECT, font: HFONT, color: COLORREF, align: DRAW_TEXT_FORMAT) {
        if text.is_empty() || r.right <= r.left || r.bottom <= r.top {
            return;
        }
        let mut area = r;
        let mut chars: Vec<_> = text.encode_utf16().collect();
        // SAFETY: 非空の UTF-16 バッファと、描画中有効なフォントを使う。
        unsafe {
            SelectObject(self.dc, HGDIOBJ(font.0));
            SetTextColor(self.dc, color);
            DrawTextW(
                self.dc,
                &mut chars,
                &mut area,
                align | DT_SINGLELINE | DT_VCENTER | DT_NOPREFIX | DT_END_ELLIPSIS,
            );
        }
    }
    pub fn width(&self, text: &str, font: HFONT) -> i32 {
        let mut size = SIZE::default();
        let chars: Vec<_> = text.encode_utf16().collect();
        if !chars.is_empty() {
            // SAFETY: 出力先と文字列は呼び出し中有効。
            unsafe {
                SelectObject(self.dc, HGDIOBJ(font.0));
                let _ = GetTextExtentPoint32W(self.dc, &chars, &mut size);
            }
        }
        size.cx
    }
    pub fn icon(&self, icon: HICON, r: RECT) {
        // SAFETY: 所有者が描画中保持するアイコンを借用する。
        unsafe {
            let _ = DrawIconEx(
                self.dc,
                r.left,
                r.top,
                icon,
                r.right - r.left,
                r.bottom - r.top,
                0,
                None,
                DI_NORMAL,
            );
        }
    }
    pub fn focus(&self, r: RECT, p: &Palette) {
        // SAFETY: 2 色の輪郭で背景色・選択色のどちらの上でもフォーカスが見えるようにする。
        unsafe {
            SelectObject(self.dc, GetStockObject(NULL_BRUSH));
            SelectObject(self.dc, GetStockObject(DC_PEN));
            for (offset, color) in [(1, p.text), (2, p.window)] {
                SetDCPenColor(self.dc, color);
                let r = inset(r, offset, offset);
                let _ = RoundRect(
                    self.dc,
                    r.left,
                    r.top,
                    r.right,
                    r.bottom,
                    self.s(8),
                    self.s(8),
                );
            }
        }
    }

    /// ボタンと選択欄に共通の面、下辺、前景色。
    pub fn control(&self, r: RECT, state: ButtonState, primary: bool, p: &Palette) -> COLORREF {
        let highlight = primary || (p.high_contrast && state.hot);
        let (fill, border, text) = if state.disabled {
            (p.card, p.control_border, p.disabled)
        } else if highlight {
            (
                p.accent,
                if p.high_contrast { p.text } else { p.accent },
                p.on_accent,
            )
        } else {
            (state.bg(p), p.control_border, p.text)
        };
        self.round(r, 4, fill, border);
        if !highlight && !state.pressed && !state.disabled {
            let left = r.left + self.s(3);
            self.fill(
                rect(left, r.bottom - 1, r.right - left - self.s(3), 1),
                p.control_bottom,
            );
        }
        text
    }

    pub fn toggle(&self, area: RECT, on: bool, state: ButtonState, p: &Palette) {
        let h = self.s(20);
        let r = rect(
            area.right - self.s(40),
            (area.top + area.bottom - h) / 2,
            self.s(40),
            h,
        );
        let (fill, stroke, knob) = if state.disabled {
            (p.card, p.disabled, p.disabled)
        } else if on {
            (
                p.accent,
                if p.high_contrast { p.text } else { p.accent },
                p.on_accent,
            )
        } else {
            (
                if state.hot { p.control_hover } else { p.card },
                p.subtext,
                p.subtext,
            )
        };
        self.round(r, 10, fill, stroke);
        let x = if on { r.right - h / 2 } else { r.left + h / 2 };
        let radius = if state.hot && !state.disabled { 7 } else { 6 };
        self.dot(x, r.top + h / 2, radius, knob);
    }
}

/// ウィンドウの更新範囲だけをメモリ DC に描き、1 回で転送する。
pub fn paint(hwnd: HWND, dpi: u32, print: Option<HDC>, draw: impl FnOnce(&Canvas, RECT, RECT)) {
    // SAFETY: WM_PAINT の BeginPaint/EndPaint と、WM_PRINTCLIENT の借用 DC を区別する。
    unsafe {
        let mut ps = PAINTSTRUCT::default();
        let mut client = RECT::default();
        let _ = GetClientRect(hwnd, &mut client);
        let hdc = print.unwrap_or_else(|| BeginPaint(hwnd, &mut ps));
        let dirty = if print.is_some() { client } else { ps.rcPaint };
        let (w, h) = (dirty.right - dirty.left, dirty.bottom - dirty.top);
        if w > 0 && h > 0 {
            let mem = CreateCompatibleDC(Some(hdc));
            let bitmap = CreateCompatibleBitmap(hdc, w, h);
            if mem.is_invalid() || bitmap.is_invalid() {
                draw(&Canvas::new(hdc, dpi), client, dirty);
            } else {
                let old = SelectObject(mem, HGDIOBJ(bitmap.0));
                let _ = SetViewportOrgEx(mem, -dirty.left, -dirty.top, None);
                draw(&Canvas::new(mem, dpi), client, dirty);
                let _ = BitBlt(
                    hdc,
                    dirty.left,
                    dirty.top,
                    w,
                    h,
                    Some(mem),
                    dirty.left,
                    dirty.top,
                    SRCCOPY,
                );
                SelectObject(mem, old);
            }
            let _ = DeleteObject(HGDIOBJ(bitmap.0));
            let _ = DeleteDC(mem);
        }
        if print.is_none() {
            let _ = EndPaint(hwnd, &ps);
        }
    }
}

#[derive(Clone, Copy)]
pub struct ButtonState {
    pub disabled: bool,
    pub hot: bool,
    pub pressed: bool,
    pub focused: bool,
}

impl ButtonState {
    pub fn new(dis: &DRAWITEMSTRUCT) -> Self {
        let flags = dis.itemState.0;
        Self {
            disabled: flags & ODS_DISABLED.0 != 0,
            hot: HOT.with(|h| h.get() == dis.hwndItem),
            pressed: flags & ODS_SELECTED.0 != 0,
            focused: flags & ODS_FOCUS.0 != 0 && flags & ODS_NOFOCUSRECT.0 == 0,
        }
    }

    pub fn bg(&self, p: &Palette) -> COLORREF {
        if self.disabled {
            p.control
        } else if self.pressed {
            p.control_pressed
        } else if self.hot {
            p.control_hover
        } else {
            p.control
        }
    }
}

thread_local! {
    static HOT: Cell<HWND> = Cell::new(HWND::default());
}

unsafe extern "system" fn button_proc(
    hwnd: HWND,
    msg: u32,
    wp: WPARAM,
    lp: LPARAM,
    id: usize,
    _: usize,
) -> LRESULT {
    // SAFETY: 各 BUTTON で最初の入退時だけ再描画する。ウィンドウ破棄時に登録を解除する。
    unsafe {
        match msg {
            WM_GETDLGCODE if wp.0 == VK_RETURN.0 as usize => {
                // オーナードローでも、フォーカス中のボタンを Enter で操作できるようにする。
                return LRESULT((DLGC_BUTTON | DLGC_WANTMESSAGE) as isize);
            }
            WM_KEYDOWN if wp.0 == VK_RETURN.0 as usize => {
                if lp.0 & (1 << 30) == 0 {
                    SendMessageW(hwnd, BM_CLICK, None, None);
                }
                return LRESULT(0);
            }
            WM_MOUSEMOVE if HOT.with(|h| h.get() != hwnd) => {
                let mut t = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    ..Default::default()
                };
                if TrackMouseEvent(&mut t).is_ok() {
                    HOT.with(|h| h.set(hwnd));
                    invalidate(hwnd, None);
                }
            }
            WM_MOUSELEAVE | WM_NCDESTROY => {
                if HOT.with(|h| h.get() == hwnd) {
                    HOT.with(|h| h.set(HWND::default()));
                    if msg == WM_MOUSELEAVE {
                        invalidate(hwnd, None);
                    }
                }
                if msg == WM_NCDESTROY {
                    let _ = RemoveWindowSubclass(hwnd, Some(button_proc), id);
                }
            }
            _ => {}
        }
        DefSubclassProc(hwnd, msg, wp, lp)
    }
}

pub fn button(parent: HWND, id: usize, text: &str) -> HWND {
    // SAFETY: Win32 の子ボタン。タブ移動・スペースキー・アクセシビリティは標準の動作を使う。
    unsafe {
        let h = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("BUTTON"),
            &HSTRING::from(text),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_OWNERDRAW as u32),
            0,
            0,
            1,
            1,
            Some(parent),
            Some(HMENU(id as *mut _)),
            GetModuleHandleW(None).ok().map(Into::into),
            None,
        )
        .unwrap_or_default();
        if !h.is_invalid() {
            let _ = SetWindowSubclass(h, Some(button_proc), 1, 0);
        }
        h
    }
}

pub fn place(hwnd: HWND, r: RECT) {
    // SAFETY: 親のクライアント領域内に子ボタンを配置する。
    unsafe {
        let _ = SetWindowPos(
            hwnd,
            None,
            r.left,
            r.top,
            r.right - r.left,
            r.bottom - r.top,
            SWP_NOACTIVATE | SWP_NOZORDER,
        );
    }
}

pub fn set_text(hwnd: HWND, text: &str) {
    // SAFETY: 文字列は同期呼び出しでコピーされる。
    unsafe {
        let _ = SetWindowTextW(hwnd, &HSTRING::from(text));
    }
    invalidate(hwnd, None);
}
