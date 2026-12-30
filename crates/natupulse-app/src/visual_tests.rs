//! 手動レビュー用。表示中のアプリ・設定ファイルには触れず、自プロセスの
//! 非表示ウィンドウだけを WM_PRINT で描画して target/ui-gallery に保存する。

use natupulse_core::i18n::{tr, Lang};
use natupulse_core::metrics::{MetricKind, Reading, Snapshot, TransferRates};
use natupulse_core::settings::PanelStyle;
use std::path::Path;
use windows::Win32::Foundation::{HWND, LPARAM, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_SINGLETHREADED};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::{
    icons, popup,
    settings_window::{self, Choice, Model},
    theme::Palette,
};

pub fn capture(hwnd: HWND, name: &str) {
    let mut rc = RECT::default();
    // SAFETY: テスト用ウィンドウのクライアント領域を同じスレッドで描画。
    unsafe {
        GetClientRect(hwnd, &mut rc).unwrap();
        let bmi = BITMAPINFO {
            bmiHeader: BITMAPINFOHEADER {
                biSize: 40,
                biWidth: rc.right,
                biHeight: -rc.bottom,
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB.0,
                ..Default::default()
            },
            ..Default::default()
        };
        let mut pixels = std::ptr::null_mut();
        let bmp = CreateDIBSection(None, &bmi, DIB_RGB_COLORS, &mut pixels, None, 0).unwrap();
        let dc = CreateCompatibleDC(None);
        let old = SelectObject(dc, HGDIOBJ(bmp.0));
        SendMessageW(
            hwnd,
            WM_PRINTCLIENT,
            Some(WPARAM(dc.0 as usize)),
            Some(LPARAM(PRF_CLIENT as isize)),
        );
        // 親の非クライアント領域が含まれないよう、各子の原点を明示する。
        let mut child = GetWindow(hwnd, GW_CHILD);
        while let Ok(h) = child {
            if (GetWindowLongW(h, GWL_STYLE) as u32 & WS_VISIBLE.0) != 0 {
                let saved = SaveDC(dc);
                let mut point = windows::Win32::Foundation::POINT::default();
                MapWindowPoints(Some(h), Some(hwnd), std::slice::from_mut(&mut point));
                let _ = SetViewportOrgEx(dc, point.x, point.y, None);
                SendMessageW(
                    h,
                    WM_PRINT,
                    Some(WPARAM(dc.0 as usize)),
                    Some(LPARAM((PRF_CLIENT | PRF_ERASEBKGND) as isize)),
                );
                let _ = RestoreDC(dc, saved);
            }
            child = GetWindow(h, GW_HWNDNEXT);
        }
        let _ = GdiFlush();
        let bytes =
            std::slice::from_raw_parts(pixels.cast::<u8>(), (rc.right * rc.bottom * 4) as usize);
        let mut out = b"BM".to_vec();
        out.extend_from_slice(&(bytes.len() as u32 + 54).to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&54u32.to_le_bytes());
        out.extend_from_slice(std::slice::from_raw_parts(
            std::ptr::from_ref(&bmi.bmiHeader).cast::<u8>(),
            40,
        ));
        out.extend_from_slice(bytes);
        SelectObject(dc, old);
        let _ = DeleteObject(HGDIOBJ(bmp.0));
        let _ = DeleteDC(dc);
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-gallery");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(format!("{name}.bmp")), out).unwrap();
    }
}

#[test]
#[ignore = "Windows の WIC で各キャラクターの通知アイコンとプレビューを検証する"]
fn character_motion_banks() {
    use natupulse_core::animation::{Animator, JOG_LEVELS};
    use std::time::{Duration, Instant};
    unsafe { RoInitialize(RO_INIT_SINGLETHREADED).unwrap() };
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let packs = crate::characters::discover(&root.join("assets/characters"));
    assert!(!packs.is_empty());
    for pack in &packs {
        let m = &pack.manifest;
        let n = if m.staged() {
            m.frames.len() * (JOG_LEVELS + 2)
        } else {
            m.frames.len() + m.walk_frames.len()
        };
        let mut a = Animator::new(1, 1.);
        a.configure(m);
        let start = Instant::now();
        let images = icons::DecodedFrames::open(pack).unwrap();
        let decoded = start.elapsed();
        let icons = images.icons(24, [255; 3]).unwrap();
        assert_eq!(icons.frames.len(), n);
        for side in [128, 29] {
            let started = Instant::now();
            let px = images.pixels(side, [255; 3]).unwrap();
            eprintln!(
                "{} {side}px {} frames: decode {decoded:?}, resize {:?}, total {:?}",
                m.id,
                n + 1,
                started.elapsed(),
                start.elapsed()
            );
            let len = (side * side * 4) as usize;
            assert_eq!(px.len(), (n + 1) * len);
            for f in px.chunks_exact(len) {
                assert!(f.chunks_exact(4).any(|p| p[3] > 127));
            }
            if std::env::var_os("NATUPULSE_TEST_FRAMES").is_some() {
                let dir = root.join("target/ui-gallery");
                std::fs::create_dir_all(&dir).unwrap();
                std::fs::write(dir.join(format!("{}-{side}.bgra", m.id)), &px).unwrap();
            }
            let mut now = Instant::now();
            for load in [0, 10, 30, 60, 100, 30, 0] {
                a.preview(load, now);
                now += Duration::from_secs(3);
                a.advance_to(now);
                assert_eq!(a.next_frame_at().is_some(), load != 0);
                assert!(a.active_index() < n);
            }
        }
    }
    unsafe { RoUninitialize() };
}

#[test]
#[ignore = "Windows のメッセージタイマーを負荷 60% と 100% で実測する"]
fn preview_timer_at_high_load() {
    use natupulse_core::animation::Animator;
    use std::time::{Duration, Instant};
    use windows::core::w;
    let packs = crate::characters::discover(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters"),
    );
    let Some(pack) = packs.iter().find(|p| p.manifest.id == "milfy") else {
        return;
    };
    // SAFETY: 自スレッドのメッセージ専用ウィンドウに届くタイマーだけを処理する。
    unsafe {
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
        let mut anim = Animator::new(1, 1.);
        anim.configure(&pack.manifest);
        for load in [60, 100] {
            anim.preview(load, Instant::now());
            let started = Instant::now();
            let settle = Duration::from_secs(1);
            let mut changes = 0;
            while started.elapsed() < settle + Duration::from_secs(2) {
                let wait = anim
                    .next_frame_at()
                    .unwrap()
                    .saturating_duration_since(Instant::now());
                assert_ne!(
                    SetTimer(
                        Some(sink),
                        1,
                        wait.as_nanos().div_ceil(1_000_000) as u32,
                        None
                    ),
                    0
                );
                let mut msg = MSG::default();
                assert!(GetMessageW(&mut msg, Some(sink), WM_TIMER, WM_TIMER).0 > 0);
                let before = anim.active_index();
                anim.advance_to(Instant::now());
                if started.elapsed() >= settle && anim.active_index() != before {
                    changes += 1;
                }
            }
            KillTimer(Some(sink), 1).unwrap();
            assert!(changes > 0);
            eprintln!(
                "preview {load}%: {:.1} frame changes/s",
                f64::from(changes) / (started.elapsed() - settle).as_secs_f64()
            );
        }
        DestroyWindow(sink).unwrap();
    }
}

pub(crate) fn sample_settings(
    pack: &crate::characters::CharacterPack,
    lang: Lang,
    dark: bool,
) -> Model {
    let t = |key| tr(lang, key).to_owned();
    let choose = |items: Vec<String>, selected| Choice { items, selected };
    Model {
        lang,
        colors: Palette::standard(dark, None),
        pause: Default::default(),
        pause_in_vrchat: false,
        pause_in_game: false,
        character: choose(vec![pack.name(lang)], 0),
        size: 100,
        metric: choose(
            [
                "metric.cpu",
                "metric.gpu",
                "metric.ram",
                "metric.vram",
                "metric.network",
                "metric.storage",
            ]
            .map(t)
            .to_vec(),
            0,
        ),
        interval: choose(
            [
                "interval.half",
                "interval.one",
                "interval.two",
                "interval.five",
            ]
            .map(t)
            .to_vec(),
            1,
        ),
        measurements: [true; 6],
        booth_available: true,
        sponsors_available: false,
        gpu: choose(
            vec![
                t("settings.gpu_auto"),
                t("settings.gpu_all"),
                "NVIDIA GeForce RTX 5080".into(),
                "AMD Radeon(TM) Graphics".into(),
            ],
            1,
        ),
        theme: choose(
            vec![t("theme.system"), t("theme.light"), t("theme.dark")],
            0,
        ),
        language: choose(vec![t("lang.system"), t("lang.ja"), t("lang.en")], 0),
        panel_style: choose(PanelStyle::ALL.map(|s| t(s.key())).to_vec(), 1),
        autostart: false,
        update_check: dark.then_some(true),
        update_busy: false,
    }
}

#[test]
#[ignore = "Windows のデスクトップ上で画面の見本を生成する"]
fn gallery() {
    unsafe {
        RoInitialize(RO_INIT_SINGLETHREADED).unwrap();
    }
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters");
    let packs = crate::characters::discover(&root);
    let pack = packs
        .iter()
        .find(|p| p.manifest.id == "placeholder")
        .unwrap();
    for (lang, dark, prefix) in [
        (Lang::Ja, true, "ja-night"),
        (Lang::Ja, false, "ja-day"),
        (Lang::En, false, "en-day"),
    ] {
        let t = |key| tr(lang, key).to_owned();
        let mut model = sample_settings(pack, lang, dark);
        use natupulse_core::settings::ThemePreference;
        let colors = crate::theme::WindowsTheme::preview(if dark {
            ThemePreference::Dark
        } else {
            ThemePreference::Light
        });
        model.colors = colors;
        let mut variants = model.clone();
        let tint = colors.foreground();
        let frames =
            icons::load_frames(pack, (settings_window::PREVIEW_SIZE * 2) as u32, tint).unwrap();
        let window = settings_window::open(HWND::default(), model, Some(frames), Some(2)).unwrap();
        for (index, tab) in ["general", "character", "display", "app-info", "support"]
            .iter()
            .enumerate()
        {
            unsafe {
                SendMessageW(window, WM_COMMAND, Some(WPARAM(150 + index)), None);
            }
            capture(window, &format!("{prefix}-{tab}"));
        }
        if dark {
            use crate::theme::hex;
            unsafe {
                SendMessageW(window, WM_COMMAND, Some(WPARAM(152)), None);
            }
            for (name, palette) in [
                ("custom-warm", Palette::standard(true, Some(hex(0xFFB29A)))),
                (
                    "contrast-dark",
                    Palette::contrast(
                        hex(0x202020),
                        hex(0xFFFFFF),
                        hex(0x78E5D9),
                        hex(0),
                        hex(0xC7B9FF),
                        hex(0xBABABA),
                    ),
                ),
                (
                    "contrast-light",
                    Palette::contrast(
                        hex(0xFFFFFF),
                        hex(0x000000),
                        hex(0x472566),
                        hex(0xFFFFFF),
                        hex(0x0000AA),
                        hex(0x6B6B6B),
                    ),
                ),
            ] {
                variants.colors = palette;
                settings_window::sync(window, variants.clone());
                capture(window, name);
            }
            variants.colors = colors;
            settings_window::sync(window, variants);
            for dpi in [96_u32, 120, 144, 192] {
                let mut r = RECT::default();
                unsafe {
                    GetWindowRect(window, &mut r).unwrap();
                    SendMessageW(
                        window,
                        WM_DPICHANGED,
                        Some(WPARAM((dpi | (dpi << 16)) as usize)),
                        Some(LPARAM(std::ptr::from_ref(&r) as isize)),
                    );
                    SendMessageW(window, WM_COMMAND, Some(WPARAM(152)), None);
                }
                capture(window, &format!("{prefix}-dpi-{dpi}"));
            }
        }
        settings_window::close(window);
        let mut history = crate::history::History::default();
        let start = std::time::Instant::now();
        let mut sample = Snapshot::default();
        for i in 0..=60 {
            let phase = (i as f64 - 60.) * 0.3;
            let wave = |f: f64| (phase * f).sin();
            sample.cpu = Reading::percent(12. + 48. * wave(1.8).powi(8) + 10. * wave(5.));
            sample.gpu = Reading::percent(38. + 27. * wave(0.8) + 7. * wave(4.));
            sample.ram = Reading::percent(62. + 6. * wave(0.47));
            sample.vram = Reading::percent(76. + 12. * wave(0.9));
            sample.network_rates = Some(TransferRates {
                incoming: 12_300_000. + 6_000_000. * wave(1.7),
                outgoing: 830_000. + 6_000_000. * wave(1.2).powi(4),
            });
            sample.storage_rates = Some(TransferRates {
                incoming: 632_000. + 8_000_000. * wave(0.7).powi(8),
                outgoing: 1_500_000. + 4_000_000. * wave(2.).powi(6),
            });
            history.record(&sample, start + std::time::Duration::from_secs(i));
        }
        let rows = [
            ("CPU", "12%", "AMD Ryzen 9 9950X3D 16-Core Processor", 0.12),
            ("GPU", "38%", "NVIDIA GeForce RTX 5080", 0.38),
            ("RAM", "62%", "38.2 / 61.6 GB", 0.62),
            ("VRAM", "76%", "12.2 / 16.0 GB", 0.76),
            (tr(lang, "metric.network"), "19%", "", 0.19),
            (tr(lang, "metric.storage"), "3%", "", 0.03),
        ]
        .into_iter()
        .zip(MetricKind::ALL)
        .map(|((key, value, detail, fraction), kind)| popup::PopupRow {
            label: key.into(),
            value: value.into(),
            detail: detail.into(),
            fraction: Some(fraction),
            rates: popup::rate_labels(lang, kind, &sample),
            plot: history.plot(kind),
        })
        .collect();
        let data = popup::PopupData {
            rows,
            colors,
            lang,
            pause: Default::default(),
            style: PanelStyle::Bars,
        };
        let panel = popup::open(HWND::default(), None, data.clone()).unwrap();
        capture(panel, &format!("{prefix}-popup"));
        for (mode, style) in [
            ("graphs", PanelStyle::Graphs),
            ("numbers", PanelStyle::Numbers),
        ] {
            popup::update(
                panel,
                popup::PopupData {
                    style,
                    ..data.clone()
                },
            );
            capture(panel, &format!("{prefix}-{mode}"));
        }
        let mut paused = data;
        paused.pause = crate::pause::Pause::Manual;
        paused.rows[1].detail = "NVIDIA GeForce RTX 4090 Laptop GPU".to_string();
        paused.rows[3].value = "—".to_owned();
        paused.rows[3].detail = t("status.no_dedicated_vram");
        paused.rows[3].fraction = None;
        popup::update(panel, paused);
        capture(panel, &format!("{prefix}-paused"));
        popup::close(panel);
        crate::dialogs::capture(
            &crate::app::welcome_spec(lang, false),
            lang,
            colors,
            &format!("{prefix}-welcome"),
        );
        crate::dialogs::capture(
            &crate::app::about_spec(lang),
            lang,
            colors,
            &format!("{prefix}-about"),
        );
        use crate::licenses::License;
        for (name, page) in [
            ("app-license", License::App),
            ("avatars", License::Avatars),
            ("third-party", License::ThirdParty),
        ] {
            crate::dialogs::capture(
                &page.dialog(lang, &packs),
                lang,
                colors,
                &format!("{prefix}-{name}"),
            );
        }
        let notes = if dark {
            "・キャラクターの表示を改善しました。\n・メニューを整理しました。"
        } else {
            "Improved the settings window and menu."
        };
        crate::dialogs::capture(
            &crate::app::update_spec(lang, "0.2.0", notes, dark),
            lang,
            colors,
            &format!("{prefix}-update"),
        );
        let error = crate::dialogs::Spec::simple(
            t("app.name").as_str(),
            t("update.title").as_str(),
            t("update.launch_failed").as_str(),
            crate::dialogs::Icon::Warning,
        );
        crate::dialogs::capture(&error, lang, colors, &format!("{prefix}-warning"));
        if let Some(milfy) = packs.iter().find(|p| p.manifest.id == "milfy") {
            let mut m_model = sample_settings(milfy, lang, dark);
            let names: Vec<String> = packs.iter().map(|p| p.name(lang)).collect();
            let sel = packs
                .iter()
                .position(|p| p.manifest.id == "milfy")
                .unwrap_or(0);
            m_model.colors = colors;
            m_model.character = Choice {
                items: names,
                selected: sel,
            };
            let m_frames =
                icons::load_frames(milfy, (settings_window::PREVIEW_SIZE * 2) as u32, tint)
                    .unwrap();
            let m_win =
                settings_window::open(HWND::default(), m_model, Some(m_frames), Some(0)).unwrap();
            unsafe {
                SendMessageW(m_win, WM_COMMAND, Some(WPARAM(151)), None);
            }
            capture(m_win, &format!("{prefix}-milfy-character"));
            settings_window::close(m_win);
        }
    }
    unsafe {
        RoUninitialize();
    }
}

#[test]
#[ignore = "Windows で別の GUI テストと並列実行せずに検証する"]
fn window_lifecycle() {
    use crate::app::{WM_POPUP_MENU, WM_PREVIEW_LOAD, WM_SETTING, WM_UI_COMMAND};
    use crate::settings_window::{Field, CMD_PAUSE, CMD_SETTINGS};
    use windows::core::w;
    use windows::Win32::System::Threading::{
        GetCurrentProcess, GetGuiResources, GR_GDIOBJECTS, GR_USEROBJECTS,
    };
    use windows::Win32::UI::Input::KeyboardAndMouse::VK_RETURN;
    let counters = || unsafe {
        (
            GetGuiResources(GetCurrentProcess(), GR_GDIOBJECTS),
            GetGuiResources(GetCurrentProcess(), GR_USEROBJECTS),
        )
    };
    let packs = crate::characters::discover(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters"),
    );
    let pack = packs
        .iter()
        .find(|p| p.manifest.id == "placeholder")
        .unwrap();
    // SAFETY: 実アプリのメインウィンドウを使わない。設定の変更要求はテストの受信箱に届く。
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
        let check = |msg_id, wp, lp| {
            let mut msg = MSG::default();
            assert!(PeekMessageW(&mut msg, Some(sink), msg_id, msg_id, PM_REMOVE).as_bool());
            assert_eq!((msg.wParam.0, msg.lParam.0), (wp, lp));
        };
        let cycle = || {
            let mut model = sample_settings(pack, Lang::Ja, true);
            let frames = icons::load_frames(pack, 126, [240, 255, 240]).unwrap();
            let h = settings_window::open(sink, model.clone(), Some(frames), None).unwrap();
            let click = |id| {
                let button = GetDlgItem(Some(h), id).unwrap();
                assert_ne!(GetWindowLongW(button, GWL_STYLE) as u32 & WS_VISIBLE.0, 0);
                SendMessageW(button, BM_CLICK, None, None);
            };
            let preview = GetDlgItem(Some(h), 112).unwrap();
            let simulate = |percent: usize| {
                SendMessageW(
                    preview,
                    windows::Win32::UI::Controls::TBM_SETPOS,
                    Some(WPARAM(1)),
                    Some(LPARAM(percent as isize)),
                );
                SendMessageW(h, WM_HSCROLL, None, Some(LPARAM(preview.0 as isize)));
                check(WM_PREVIEW_LOAD, percent, 0);
            };
            click(151);
            simulate(0);
            simulate(100);
            click(113);
            check(WM_PREVIEW_LOAD, 101, 0);
            assert_eq!(SendMessageW(preview, WM_USER, None, None).0, 0);
            simulate(25);
            settings_window::animate(h, Some(1));
            click(152);
            check(WM_PREVIEW_LOAD, 101, 0);
            assert_eq!(SendMessageW(preview, WM_USER, None, None).0, 0);
            let slider = GetDlgItem(Some(h), 110).unwrap();
            SendMessageW(
                slider,
                windows::Win32::UI::Controls::TBM_SETPOS,
                Some(WPARAM(1)),
                Some(LPARAM(9)),
            );
            SendMessageW(h, WM_HSCROLL, None, Some(LPARAM(slider.0 as isize)));
            check(WM_SETTING, Field::Size as usize, 125);
            click(111);
            check(WM_SETTING, Field::Size as usize, 100);
            click(25);
            check(WM_SETTING, Field::MeasureNetwork as usize, 0);
            click(153);
            for cmd in [
                settings_window::CMD_ABOUT,
                settings_window::CMD_APP_LICENSE,
                settings_window::CMD_AVATARS,
                settings_window::CMD_THIRD_PARTY,
            ] {
                click(cmd as i32);
                check(WM_UI_COMMAND, cmd, 0);
            }
            click(154);
            click(settings_window::CMD_BOOTH as i32);
            check(WM_UI_COMMAND, settings_window::CMD_BOOTH, 0);
            click(150);
            click(27);
            check(WM_SETTING, Field::PauseInVrchat as usize, 1);
            click(28);
            check(WM_SETTING, Field::PauseInGame as usize, 1);
            click(251);
            check(WM_SETTING, Field::Theme as usize, 1);
            model.lang = Lang::En;
            model.colors = Palette::standard(false, None);
            model.theme.selected = 1;
            settings_window::sync(h, model);
            click(152);
            assert_ne!(
                GetWindowLongW(GetDlgItem(Some(h), 16).unwrap(), GWL_STYLE) as u32 & WS_VISIBLE.0,
                0
            );
            click(CMD_PAUSE as i32);
            check(WM_UI_COMMAND, CMD_PAUSE, 0);
            let close = GetDlgItem(Some(h), 103).unwrap();
            SendMessageW(close, WM_KEYDOWN, Some(WPARAM(VK_RETURN.0 as usize)), None);
            assert!(settings_window::current().is_none());
            let data = popup::PopupData {
                rows: vec![],
                colors: Palette::standard(true, None),
                lang: Lang::Ja,
                pause: Default::default(),
                style: PanelStyle::Numbers,
            };
            let panel = popup::open(sink, Some(crate::ui::rect(10, 10, 24, 24)), data).unwrap();
            SendMessageW(
                panel,
                WM_CONTEXTMENU,
                Some(WPARAM(panel.0 as usize)),
                Some(LPARAM(0x000b000c)),
            );
            check(WM_POPUP_MENU, 0x000b000c, panel.0 as isize);
            assert_eq!(popup::current(), Some(panel));
            SendMessageW(
                GetDlgItem(Some(panel), CMD_SETTINGS as i32).unwrap(),
                BM_CLICK,
                None,
                None,
            );
            check(WM_UI_COMMAND, CMD_SETTINGS, 0);
            popup::close(panel);
            assert!(popup::current().is_none());
            let mut msg = MSG::default();
            while PeekMessageW(&mut msg, Some(sink), 0, 0, PM_REMOVE).as_bool() {}
        };
        for _ in 0..3 {
            cycle();
        }
        let baseline = counters();
        for _ in 0..50 {
            cycle();
        }
        let after = counters();
        println!("50 cycles (GDI, USER): {baseline:?} -> {after:?}");
        assert!(after.0 <= baseline.0 + 2 && after.1 <= baseline.1 + 2);
        DestroyWindow(sink).unwrap();
        RoUninitialize();
    }
}
