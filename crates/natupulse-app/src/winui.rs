//! WinUI 3 の設定画面は開いている間だけ起動する。設定・計測・アニメーションの
//! 所有者は常に本体。設定用の子プロセスとの通信には継承した匿名パイプだけを使う。

use std::cell::Cell;
use std::io::{self, BufRead, BufReader, Write};
use std::os::windows::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Sender};
use std::thread;

use natupulse_core::i18n::Lang;
use natupulse_core::settings::{
    PanelStyle, DEFAULT_TASKBAR_SIZE, INTERVALS_MS, MAX_TASKBAR_SIZE, MIN_TASKBAR_SIZE,
    TASKBAR_SIZE_STEP,
};
use serde_json::{json, Value};
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::System::Threading::CREATE_NO_WINDOW;
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, GetWindowThreadProcessId, PostMessageW, SetForegroundWindow,
};

use crate::app::{self, WM_SETTING, WM_UI_COMMAND, WM_WINUI_CLOSED, WM_WINUI_READY};
use crate::characters::CharacterPack;
use crate::dialogs::LinkTarget;
use crate::licenses::License;
use crate::settings_window::{
    Choice, Field, Model, CMD_BOOTH, CMD_CHECK_NOW, CMD_PAUSE, CMD_SPONSORS, CMD_TASKBAR,
    MEASURE_FIELDS,
};
use crate::util::SendHwnd;
use crate::{icons, paths};

pub const CMD_NOTICES: usize = 108;
pub const CMD_PACK_LICENSE: usize = 117;

// 1 バイトの種類、4 バイトのリトルエンディアン長、内容。App.xaml.cs の Receive と対応。
const MODEL: u8 = 1;
const FRAMES: u8 = 2;
const FRAME_INDEX: u8 = 3;
const ACTIVATE: u8 = 4;
const PREVIEW: u32 = 128;

fn choice(c: &Choice) -> Value {
    json!({"Items": c.items, "Selected": c.selected})
}

fn links(items: impl IntoIterator<Item = (String, String)>) -> Vec<Value> {
    items
        .into_iter()
        .filter(|(_, url)| url.starts_with("https://"))
        .map(|(label, url)| json!({"Label": label, "Url": url}))
        .collect()
}

fn license(page: License, lang: Lang, packs: &[CharacterPack]) -> Value {
    let sections: Vec<_> = page
        .sections(lang, packs)
        .into_iter()
        .map(|s| {
            json!({"Heading": s.heading, "Detail": s.detail, "Content": s.content,
               "PackIndex": s.pack_index, "Links": links(s.links)})
        })
        .collect();
    json!({"Title": page.title(lang), "Intro": page.intro(lang, packs), "Sections": sections})
}

fn model_bytes(m: &Model, packs: &[CharacterPack]) -> Vec<u8> {
    let about = app::about_spec(m.lang);
    let about_links = about
        .links
        .into_iter()
        .filter_map(|(label, target)| match target {
            LinkTarget::Web(url) => Some((label, url)),
            LinkTarget::PackLicense(_) => None,
        });
    let model = json!({
        "Language": if m.lang == Lang::Ja { "ja" } else { "en" },
        "Size": {"Percent": m.size, "Default": DEFAULT_TASKBAR_SIZE, "Min": MIN_TASKBAR_SIZE,
                 "Max": MAX_TASKBAR_SIZE, "Step": TASKBAR_SIZE_STEP},
        "Character": choice(&m.character),
        "Metric": choice(&m.metric),
        "Interval": choice(&m.interval),
        "Measurements": m.measurements,
        "BoothAvailable": m.booth_available,
        "SponsorsAvailable": m.sponsors_available,
        "Theme": choice(&m.theme),
        "Locale": choice(&m.language),
        "Gpu": choice(&m.gpu),
        "PanelStyle": choice(&m.panel_style),
        "Autostart": m.autostart,
        "PauseInVrchat": m.pause_in_vrchat,
        "PauseInGame": m.pause_in_game,
        "VrchatActive": m.pause == crate::pause::Pause::Vrchat,
        "GameActive": m.pause == crate::pause::Pause::Game,
        "UpdateCheck": m.update_check,
        "UpdateBusy": m.update_busy,
        "Paused": m.pause.active(),
        "About": {"Heading": about.heading, "Content": about.content, "Links": links(about_links)},
        "AppLicense": license(License::App, m.lang, packs),
        "Avatars": license(License::Avatars, m.lang, packs),
        "ThirdParty": license(License::ThirdParty, m.lang, packs),
    });
    model.to_string().into_bytes()
}

fn action(line: &str) -> Option<(u32, usize, isize)> {
    // 設定画面からパスを受け取らず、本体が読み込んだパックの番号だけを渡す。
    if let Some(arg) = line.strip_prefix("pack-license ") {
        let index = arg.parse::<u16>().ok()?;
        return Some((WM_UI_COMMAND, CMD_PACK_LICENSE, index as isize));
    }
    if let Some(arg) = line.strip_prefix("preview ") {
        let load = match arg {
            "live" => 101,
            _ => arg.parse::<usize>().ok().filter(|&v| v <= 100)?,
        };
        return Some((app::WM_PREVIEW_LOAD, load, 0));
    }
    let command = match line {
        "taskbar" => CMD_TASKBAR,
        "booth" => CMD_BOOTH,
        "sponsors" => CMD_SPONSORS,
        "pause" => CMD_PAUSE,
        "check" => CMD_CHECK_NOW,
        "notices" => CMD_NOTICES,
        _ => {
            let (key, value) = line.strip_prefix("set ")?.split_once(' ')?;
            let field = match key {
                "character" => Field::Character,
                "metric" => Field::Metric,
                "interval" => Field::Interval,
                key if key.starts_with("measure") => {
                    let id = key.strip_prefix("measure")?.parse::<usize>().ok()?;
                    *MEASURE_FIELDS.get(id)?
                }
                "size" => Field::Size,
                "theme" => Field::Theme,
                "gpu" => Field::Gpu,
                "language" => Field::Language,
                "panel" => Field::PanelStyle,
                "startup" => Field::Autostart,
                "vrchat" => Field::PauseInVrchat,
                "game" => Field::PauseInGame,
                "updates" => Field::UpdateCheck,
                _ => return None,
            };
            let index = value.parse::<u16>().ok()?;
            if field == Field::Size && !(MIN_TASKBAR_SIZE..=MAX_TASKBAR_SIZE).contains(&index) {
                return None;
            }
            if field == Field::Interval && usize::from(index) >= INTERVALS_MS.len() {
                return None;
            }
            if field == Field::PanelStyle && usize::from(index) >= PanelStyle::ALL.len() {
                return None;
            }
            if (MEASURE_FIELDS.contains(&field)
                || matches!(
                    field,
                    Field::Autostart
                        | Field::UpdateCheck
                        | Field::PauseInVrchat
                        | Field::PauseInGame
                ))
                && index > 1
            {
                return None;
            }
            return Some((WM_SETTING, field as usize, index as isize));
        }
    };
    Some((WM_UI_COMMAND, command, 0))
}

fn receive(main: SendHwnd, pid: u32, input: impl io::Read) {
    let notify = |msg, w, l| {
        // SAFETY: 数値のみを自プロセスの UI スレッドに渡す。
        unsafe {
            let _ = PostMessageW(Some(main.get()), msg, WPARAM(w), LPARAM(l));
        }
    };
    for line in BufReader::new(input).lines().map_while(Result::ok) {
        if let Some(handle) = line
            .strip_prefix("ready ")
            .and_then(|h| h.parse::<isize>().ok())
        {
            notify(WM_WINUI_READY, pid as usize, handle);
        } else if let Some((msg, w, l)) = action(&line) {
            notify(msg, w, l);
        } else if line.starts_with("error ") {
            crate::log_warn!("WinUI: {line}");
        }
    }
    notify(WM_WINUI_CLOSED, pid as usize, 0);
}

pub struct SettingsHost {
    child: Child,
    sender: Sender<(u8, Vec<u8>)>,
    window: Option<HWND>,
    preview_key: Cell<Option<(usize, [u8; 3])>>,
    last_frame: Cell<Option<u8>>,
}

impl SettingsHost {
    pub fn launch(main: HWND) -> io::Result<Self> {
        let dir = paths::get().exe.with_file_name("ui");
        let mut child = Command::new(dir.join("natuPulse.Settings.exe"))
            .current_dir(dir)
            .arg("--hosted")
            .creation_flags(CREATE_NO_WINDOW.0)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let pid = child.id();
        let mut pipe = child.stdin.take().expect("piped stdin");
        let input = child.stdout.take().expect("piped stdout");
        let target = SendHwnd::new(main);
        // SAFETY: ユーザー操作を受けた本体から、その設定画面にフォーカスを渡す。
        unsafe {
            let _ = AllowSetForegroundWindow(pid);
        }
        let (sender, receiver) = mpsc::channel::<(u8, Vec<u8>)>();
        // XAML の初期化中でも UI スレッドでパイプの書き込みを待たない。
        thread::Builder::new()
            .name("settings-state".into())
            .spawn(move || {
                for (kind, data) in receiver {
                    let length = (data.len() as u32).to_le_bytes();
                    if pipe
                        .write_all(&[kind])
                        .and_then(|_| pipe.write_all(&length))
                        .and_then(|_| pipe.write_all(&data))
                        .is_err()
                    {
                        break;
                    }
                }
            })?;
        thread::Builder::new()
            .name("settings-events".into())
            .spawn(move || receive(target, pid, input))?;
        Ok(Self {
            child,
            sender,
            window: None,
            preview_key: Cell::new(None),
            last_frame: Cell::new(None),
        })
    }

    pub fn pid(&self) -> usize {
        self.child.id() as usize
    }
    pub fn ready(&self) -> bool {
        self.window.is_some()
    }

    fn owns(&self, hwnd: HWND) -> bool {
        let mut pid = 0;
        // SAFETY: ウィンドウが今も起動した子プロセスに属するか検査する。
        unsafe {
            GetWindowThreadProcessId(hwnd, Some(&mut pid));
        }
        pid == self.child.id()
    }

    pub fn connected(&mut self, hwnd: HWND) {
        if self.owns(hwnd) {
            self.window = Some(hwnd);
            self.activate();
        }
    }

    pub fn activate(&self) {
        if let Some(hwnd) = self.window.filter(|h| self.owns(*h)) {
            // SAFETY: 自分で作成した設定用プロセスのウィンドウ。
            unsafe {
                let _ = AllowSetForegroundWindow(self.child.id());
                let _ = SetForegroundWindow(hwnd);
            }
        }
        let _ = self.sender.send((ACTIVATE, Vec::new()));
    }

    pub fn cancel_startup(&mut self) {
        if !self.ready() {
            let _ = self.child.kill();
        }
    }

    pub fn sync(&self, m: &Model, packs: &[CharacterPack], frame: Option<usize>) {
        let _ = self.sender.send((MODEL, model_bytes(m, packs)));
        let index = m.character.selected;
        let color = m.colors.foreground();
        if let Some(pack) = packs.get(index) {
            self.preview(index, color, |size| {
                icons::preview_pixels(pack, size, color)
            });
        }
        self.animate(frame);
    }

    pub fn preview(
        &self,
        index: usize,
        color: [u8; 3],
        render: impl FnOnce(u32) -> Result<Vec<u8>, String>,
    ) {
        let key = (index, color);
        if self.preview_key.get() == Some(key) {
            return;
        }
        match render(PREVIEW) {
            Ok(pixels) => {
                let _ = self.sender.send((FRAMES, pixels));
                self.preview_key.set(Some(key));
                self.last_frame.set(None);
            }
            Err(e) => crate::log_warn!("WinUI preview: {e}"),
        }
    }

    pub fn animate(&self, frame: Option<usize>) {
        let index = frame.map_or(u8::MAX, |i| i as u8);
        if self.last_frame.replace(Some(index)) != Some(index) {
            let _ = self.sender.send((FRAME_INDEX, vec![index]));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn license_pages_keep_each_avatars_links_with_its_credit() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/characters");
        let packs = crate::characters::discover(&root);
        let original = packs
            .iter()
            .find(|p| p.manifest.id == "placeholder")
            .unwrap();
        for lang in [Lang::Ja, Lang::En] {
            let model = crate::visual_tests::sample_settings(original, lang, false);
            let data = model_bytes(&model, &packs);
            let json: Value = serde_json::from_slice(&data).unwrap();
            let avatars = json["Avatars"]["Sections"].as_array().unwrap();
            assert_eq!(avatars.len(), packs.len());
            for (i, (avatar, pack)) in avatars.iter().zip(&packs).enumerate() {
                assert_eq!(avatar["Heading"], pack.manifest.name.get(lang));
                assert_eq!(avatar["PackIndex"], json!(pack.license.as_ref().map(|_| i)));
                assert_eq!(
                    avatar["Content"],
                    pack.rights.credit.as_deref().unwrap_or_default()
                );
                let links = avatar["Links"].as_array().unwrap();
                let expected = pack
                    .rights
                    .terms
                    .iter()
                    .map(|term| &term.url)
                    .chain(&pack.rights.guideline_url)
                    .filter(|url| {
                        url.starts_with("https://") && !url.contains(char::is_whitespace)
                    });
                assert!(links
                    .iter()
                    .map(|link| link["Url"].as_str().unwrap())
                    .eq(expected.map(String::as_str)));
            }
            assert_eq!(json["AppLicense"]["Sections"][0]["Heading"], "MIT License");
            assert_eq!(json["ThirdParty"], license(License::ThirdParty, lang, &[]));
        }
    }

    #[test]
    fn document_actions_only_accept_known_commands_and_pack_indices() {
        assert_eq!(action("notices"), Some((WM_UI_COMMAND, CMD_NOTICES, 0)));
        assert_eq!(
            action("pack-license 5"),
            Some((WM_UI_COMMAND, CMD_PACK_LICENSE, 5))
        );
        for line in [
            "notices file.md",
            "pack-license -1",
            "pack-license 65536",
            "pack-license 0 other",
            "pack-license ../LICENSE",
            "pack-license",
        ] {
            assert_eq!(action(line), None);
        }
    }

    #[test]
    fn preview_commands_do_not_change_settings() {
        for (arg, value) in [("0", 0), ("47", 47), ("100", 100), ("live", 101)] {
            assert_eq!(
                action(&format!("preview {arg}")),
                Some((app::WM_PREVIEW_LOAD, value, 0))
            );
        }
        for arg in ["101", "-1", "none", "42.5", ""] {
            assert_eq!(action(&format!("preview {arg}")), None);
        }
    }

    #[test]
    fn interval_measurement_and_support_commands_are_bounded() {
        for (i, field) in MEASURE_FIELDS.into_iter().enumerate() {
            for state in [0, 1] {
                assert_eq!(
                    action(&format!("set measure{i} {state}")),
                    Some((WM_SETTING, field as usize, state))
                );
            }
        }
        assert_eq!(
            action("set interval 3"),
            Some((WM_SETTING, Field::Interval as usize, 3))
        );
        assert_eq!(action("booth"), Some((WM_UI_COMMAND, CMD_BOOTH, 0)));
        assert_eq!(action("sponsors"), Some((WM_UI_COMMAND, CMD_SPONSORS, 0)));
        for invalid in [
            "set measure6 0",
            "set measure4 2",
            "set interval 4",
            "booth https://example.com",
        ] {
            assert_eq!(action(invalid), None);
        }
    }

    #[test]
    fn settings_events_use_the_existing_app_commands() {
        for (name, field) in [
            ("character", Field::Character),
            ("metric", Field::Metric),
            ("theme", Field::Theme),
            ("language", Field::Language),
            ("gpu", Field::Gpu),
            ("panel", Field::PanelStyle),
            ("startup", Field::Autostart),
            ("vrchat", Field::PauseInVrchat),
            ("game", Field::PauseInGame),
            ("updates", Field::UpdateCheck),
        ] {
            assert_eq!(
                action(&format!("set {name} 1")),
                Some((WM_SETTING, field as usize, 1))
            );
        }
        assert_eq!(
            action("set size 125"),
            Some((WM_SETTING, Field::Size as usize, 125))
        );
        assert_eq!(action("set size 500"), None);
        assert_eq!(action("pause"), Some((WM_UI_COMMAND, CMD_PAUSE, 0)));
        for s in [
            "exit",
            "set gpu -1",
            "set speed 2",
            "set metric 65536",
            "set startup 2",
            "set vrchat 2",
            "set game 2",
            "set panel 3",
            "set cpu 1",
            "set not_a_field 0",
            "set cpu 0 1",
        ] {
            assert_eq!(action(s), None);
        }
    }
}
