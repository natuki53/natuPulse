//! Windows の配色を起動時と変更通知時に読み、全画面で同じパレットを使う。

use natupulse_core::settings::ThemePreference;
use windows::core::{w, IInspectable, Interface, RuntimeName, HSTRING};
use windows::Foundation::TypedEventHandler;
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::{
    GetSysColor, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_HOTLIGHT,
    COLOR_WINDOW, COLOR_WINDOWTEXT,
};
use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_DWORD};
use windows::Win32::System::WinRT::RoActivateInstance;
use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
use windows::Win32::UI::WindowsAndMessaging::{
    PostMessageW, SystemParametersInfoW, SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};
use windows::UI::ViewManagement::{UIColorType, UISettings};

use crate::util::SendHwnd;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Theme {
    pub colors: Palette,
    // タスクバーの明暗はアプリとは別に設定できる。
    pub tray: [u8; 3],
}

/// WinRT の通知元を保持し、アプリを閉じる時に購読を解除する。
pub struct WindowsTheme {
    settings: Option<UISettings>,
    cookie: Option<i64>,
}

impl WindowsTheme {
    fn activate() -> windows::core::Result<UISettings> {
        // SAFETY: RoInitialize 済みの UI スレッドで生成する。WinRT の終了と
        // 再初期化をまたいで以前のアクティベーションファクトリを再利用しない。
        unsafe { RoActivateInstance(&HSTRING::from(UISettings::NAME))?.cast() }
    }

    #[cfg(test)]
    pub fn preview(pref: ThemePreference) -> Palette {
        Self {
            settings: Self::activate().ok(),
            cookie: None,
        }
        .resolve(pref)
        .colors
    }

    pub fn watch(hwnd: HWND, msg: u32) -> Self {
        let settings = Self::activate().ok();
        let target = SendHwnd::new(hwnd);
        let cookie = settings.as_ref().and_then(|s| {
            let handler = TypedEventHandler::<UISettings, IInspectable>::new(move |_, _| {
                // SAFETY: 別スレッドからも呼ばれる。状態には触れず、UI スレッドに通知する。
                unsafe {
                    let _ = PostMessageW(Some(target.get()), msg, WPARAM(0), LPARAM(0));
                }
                Ok(())
            });
            s.ColorValuesChanged(&handler).ok()
        });
        Self { settings, cookie }
    }

    pub fn stop(&mut self) {
        if let (Some(s), Some(token)) = (&self.settings, self.cookie.take()) {
            let _ = s.RemoveColorValuesChanged(token);
        }
    }

    fn color(&self, role: UIColorType) -> Option<COLORREF> {
        let c = self.settings.as_ref()?.GetColorValue(role).ok()?;
        Some(rgb(c.R, c.G, c.B))
    }

    pub fn resolve(&self, pref: ThemePreference) -> Theme {
        if high_contrast() {
            // SAFETY: コントラストテーマは利用者が指定した色の組み合わせをそのまま使う。
            let colors = unsafe {
                Palette::contrast(
                    COLORREF(GetSysColor(COLOR_WINDOW)),
                    COLORREF(GetSysColor(COLOR_WINDOWTEXT)),
                    COLORREF(GetSysColor(COLOR_HIGHLIGHT)),
                    COLORREF(GetSysColor(COLOR_HIGHLIGHTTEXT)),
                    COLORREF(GetSysColor(COLOR_HOTLIGHT)),
                    COLORREF(GetSysColor(COLOR_GRAYTEXT)),
                )
            };
            return Theme {
                colors,
                tray: colors.foreground(),
            };
        }
        let dark = match pref {
            ThemePreference::Light => false,
            ThemePreference::Dark => true,
            ThemePreference::System => self
                .color(UIColorType::Foreground)
                .map(is_light)
                .unwrap_or_else(|| !read_light_flag(w!("AppsUseLightTheme")).unwrap_or(true)),
        };
        let accent = self
            .color(if dark {
                UIColorType::AccentLight2
            } else {
                UIColorType::AccentDark1
            })
            .or_else(|| self.color(UIColorType::Accent));
        let taskbar_light = read_light_flag(w!("SystemUsesLightTheme")).unwrap_or(!dark);
        Theme {
            colors: Palette::standard(dark, accent),
            tray: if taskbar_light { [0x1c; 3] } else { [0xff; 3] },
        }
    }
}

impl Drop for WindowsTheme {
    fn drop(&mut self) {
        self.stop();
    }
}

fn high_contrast() -> bool {
    let mut hc = HIGHCONTRASTW {
        cbSize: size_of::<HIGHCONTRASTW>() as u32,
        ..Default::default()
    };
    // SAFETY: SPI_GETHIGHCONTRAST に初期化済みの出力領域を渡す。
    unsafe {
        SystemParametersInfoW(
            SPI_GETHIGHCONTRAST,
            hc.cbSize,
            Some(std::ptr::from_mut(&mut hc).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS::default(),
        )
        .is_ok()
            && hc.dwFlags.contains(HCF_HIGHCONTRASTON)
    }
}

fn read_light_flag(name: windows::core::PCWSTR) -> Option<bool> {
    let mut value: u32 = 0;
    let mut size = size_of::<u32>() as u32;
    // SAFETY: 出力先は u32 で、サイズを正しく渡している。
    let r = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            name,
            RRF_RT_REG_DWORD,
            None,
            Some(&mut value as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    r.is_ok().then_some(value != 0)
}

pub const fn rgb(r: u8, g: u8, b: u8) -> COLORREF {
    COLORREF(r as u32 | (g as u32) << 8 | (b as u32) << 16)
}

pub const fn hex(color: u32) -> COLORREF {
    rgb((color >> 16) as u8, (color >> 8) as u8, color as u8)
}

fn channels(color: COLORREF) -> [u8; 3] {
    [color.0 as u8, (color.0 >> 8) as u8, (color.0 >> 16) as u8]
}

fn is_light(color: COLORREF) -> bool {
    let [r, g, b] = channels(color).map(u32::from);
    2 * r + 5 * g + b > 8 * 128
}

fn luminance(color: COLORREF) -> f32 {
    let [r, g, b] = channels(color).map(|v| {
        let s = f32::from(v) / 255.;
        if s <= 0.04045 {
            s / 12.92
        } else {
            ((s + 0.055) / 1.055).powf(2.4)
        }
    });
    0.2126 * r + 0.7152 * g + 0.0722 * b
}

fn ratio(a: COLORREF, b: COLORREF) -> f32 {
    let (a, b) = (luminance(a), luminance(b));
    (a.max(b) + 0.05) / (a.min(b) + 0.05)
}

/// 淡すぎるカスタム色でもリンクや小さな記号が読めるようにする。描画中には計算しない。
fn readable(accent: COLORREF, surface: COLORREF, dark: bool) -> COLORREF {
    let end = if dark { 255 } else { 0 };
    for steps in 0..=32 {
        let [r, g, b] =
            channels(accent).map(|v| ((i32::from(v) * (32 - steps) + end * steps + 16) / 32) as u8);
        let color = rgb(r, g, b);
        if ratio(color, surface) >= 4.5 {
            return color;
        }
    }
    rgb(end as u8, end as u8, end as u8)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Palette {
    pub dark: bool,
    pub high_contrast: bool,
    pub text: COLORREF,
    pub subtext: COLORREF,
    pub accent: COLORREF,
    pub on_accent: COLORREF,
    pub link: COLORREF,
    pub track: COLORREF,
    pub divider: COLORREF,
    pub window: COLORREF,
    pub card: COLORREF,
    pub warn: COLORREF,
    pub high: COLORREF,
    pub control: COLORREF,
    pub control_hover: COLORREF,
    pub control_pressed: COLORREF,
    pub control_border: COLORREF,
    pub control_bottom: COLORREF,
    pub disabled: COLORREF,
}

impl Palette {
    pub fn foreground(self) -> [u8; 3] {
        channels(self.text)
    }

    pub fn standard(dark: bool, accent: Option<COLORREF>) -> Self {
        let tone = |light, night| hex(if dark { night } else { light });
        let hover = tone(0xEDEDED, 0x3C3C3C);
        let accent = readable(accent.unwrap_or(tone(0x0067C0, 0x60CDFF)), hover, dark);
        Self {
            dark,
            high_contrast: false,
            text: tone(0x1B1B1B, 0xFFFFFF),
            subtext: tone(0x5D5D5D, 0xC5C5C5),
            accent,
            on_accent: tone(0xFFFFFF, 0x000000),
            link: accent,
            track: tone(0xBBBBBB, 0x747474),
            divider: tone(0xE5E5E5, 0x1D1D1D),
            window: tone(0xF3F3F3, 0x202020),
            card: tone(0xFBFBFB, 0x2B2B2B),
            warn: tone(0x9D5D00, 0xF5C15D),
            high: tone(0xC42B1C, 0xFF99A4),
            control: tone(0xFFFFFF, 0x373737),
            control_hover: hover,
            control_pressed: tone(0xE6E6E6, 0x303030),
            control_border: tone(0xE0E0E0, 0x434343),
            control_bottom: tone(0xCCCCCC, 0x242424),
            disabled: tone(0x818181, 0x919191),
        }
    }

    pub(crate) fn contrast(
        window: COLORREF,
        text: COLORREF,
        accent: COLORREF,
        on_accent: COLORREF,
        link: COLORREF,
        disabled: COLORREF,
    ) -> Self {
        Self {
            dark: !is_light(window),
            high_contrast: true,
            text,
            subtext: text,
            accent,
            on_accent,
            link,
            track: window,
            divider: text,
            window,
            card: window,
            warn: text,
            high: text,
            control: window,
            control_hover: window,
            control_pressed: window,
            control_border: text,
            control_bottom: text,
            disabled,
        }
    }
}

/// タイトルバーの明暗と角丸は Windows が描く。
pub fn apply_title_bar(hwnd: HWND, dark: bool) {
    let value: i32 = dark as i32;
    // SAFETY: 4 バイトの BOOL を渡す。
    unsafe {
        let _ = DwmSetWindowAttribute(
            hwnd,
            DWMWA_USE_IMMERSIVE_DARK_MODE,
            &value as *const i32 as *const _,
            size_of::<i32>() as u32,
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "Windows の実際の配色と変更通知の購読を検証する"]
    fn current_user_colors_and_subscription() {
        use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_SINGLETHREADED};
        use windows::Win32::UI::WindowsAndMessaging::*;
        // SAFETY: このテスト専用の受信ウィンドウ。OS の設定は変更しない。
        unsafe {
            RoInitialize(RO_INIT_SINGLETHREADED).unwrap();
            let sink = CreateWindowExW(
                WINDOW_EX_STYLE::default(),
                w!("STATIC"),
                None,
                WS_POPUP,
                0,
                0,
                0,
                0,
                Some(HWND_MESSAGE),
                None,
                None,
                None,
            )
            .unwrap();
            let mut source = WindowsTheme::watch(sink, WM_APP + 61);
            assert!(source.cookie.is_some());
            let system = source.resolve(ThemePreference::System);
            let light = source.resolve(ThemePreference::Light);
            let dark = source.resolve(ThemePreference::Dark);
            assert_eq!(system.tray, light.tray);
            assert_eq!(system.tray, dark.tray);
            if system.colors.high_contrast {
                assert_eq!(system, light);
                assert_eq!(system, dark);
            } else {
                let requested_dark = is_light(source.color(UIColorType::Foreground).unwrap());
                assert_eq!(system, if requested_dark { dark } else { light });
                for (theme, is_dark, role) in [
                    (light, false, UIColorType::AccentDark1),
                    (dark, true, UIColorType::AccentLight2),
                ] {
                    let raw = source.color(role).unwrap();
                    assert_eq!(theme.colors, Palette::standard(is_dark, Some(raw)));
                    println!(
                        "dark={is_dark}, Windows RGB={:?}, rendered RGB={:?}",
                        channels(raw),
                        channels(theme.colors.accent)
                    );
                }
            }
            source.stop();
            assert!(source.cookie.is_none());
            drop(source);
            DestroyWindow(sink).unwrap();
            RoUninitialize();
        }
    }

    #[test]
    fn windows_accent_is_preserved_when_readable() {
        for (dark, accent) in [
            (true, 0x60CDFF),
            (false, 0x0067C0),
            (true, 0xFFB3E6),
            (false, 0x622680),
        ] {
            let p = Palette::standard(dark, Some(hex(accent)));
            assert_eq!(p.accent, hex(accent));
            assert_eq!(p.link, p.accent);
        }
    }

    #[test]
    fn text_contrast_holds_for_extreme_and_custom_accents() {
        for dark in [true, false] {
            for code in [
                0, 0xffffff, 0xffd800, 0x888888, 0xff0000, 0x00ff00, 0x0000ff, 0x8310f5,
            ] {
                let p = Palette::standard(dark, Some(hex(code)));
                for bg in [p.window, p.card, p.control_hover] {
                    for fg in [p.text, p.subtext, p.link] {
                        assert!(ratio(fg, bg) >= 4.5, "{code:06X} {dark} {fg:?} {bg:?}");
                    }
                }
                assert!(ratio(p.accent, p.on_accent) >= 4.5);
            }
        }
    }

    #[test]
    fn contrast_theme_respects_windows_color_pairs() {
        let p = Palette::contrast(
            hex(0x16182C),
            hex(0xF9F9F9),
            hex(0xD3A1FF),
            hex(0x111111),
            hex(0x8ACAFF),
            hex(0x999999),
        );
        assert!(p.dark && p.high_contrast);
        assert_eq!(p.foreground(), [0xf9; 3]);
        assert_eq!(p.window, p.card);
        assert_eq!(p.accent, hex(0xD3A1FF));
        assert_eq!(p.on_accent, hex(0x111111));
        assert_eq!(p.link, hex(0x8ACAFF));
    }
}
