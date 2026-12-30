//! アプリ本体：隠しトップレベルウィンドウとメッセージ処理、状態管理。
//!
//! * 状態（`App`）は UI スレッドの thread_local に置き、ウィンドウプロシージャから短時間だけ借用する。
//! * メニュー・ダイアログなど内部でメッセージループを回す処理は借用を解放してから実行する（`Deferred`）。
//! * ポップアップ・設定画面からの通知は PostMessage で受け取り、再入を避ける。
//! * TaskbarCreated はブロードキャストされるため、メッセージ専用ウィンドウではなく
//!   非表示のトップレベルウィンドウを使う。

use std::cell::RefCell;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use natupulse_core::animation::{Animator, Motion};
use natupulse_core::i18n::{tr, trf, Lang};
use natupulse_core::metrics::{format_gib, MetricKind, MetricSet, Reading, Snapshot};
use natupulse_core::settings::{
    LanguagePreference, LoadOutcome, PanelStyle, Settings, ThemePreference, INTERVALS_MS,
};
use natupulse_core::update::Release;
use natupulse_monitor::AdapterInfo;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::Graphics::Gdi::{MonitorFromPoint, MONITOR_DEFAULTTOPRIMARY};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Power::{
    RegisterPowerSettingNotification, UnregisterPowerSettingNotification, HPOWERNOTIFY,
    POWERBROADCAST_SETTING,
};
use windows::Win32::System::SystemServices::GUID_CONSOLE_DISPLAY_STATE;
use windows::Win32::System::WinRT::{RoInitialize, RoUninitialize, RO_INIT_SINGLETHREADED};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, GetSystemMetricsForDpi, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::Shell::NIN_SELECT;
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::characters::{discover, CharacterPack};
use crate::dialogs::{self, Icon, Spec};
use crate::history::History;
use crate::icons::{self, DecodedFrames, FrameSet, OwnedIcon};
use crate::licenses::License;
use crate::pause::PauseState;
use crate::popup::{self, PopupData, PopupRow};
use crate::settings_window::{
    self, Choice, Field, CMD_ABOUT, CMD_APP_LICENSE, CMD_AVATARS, CMD_BOOTH, CMD_CHECK_NOW,
    CMD_PAUSE, CMD_SETTINGS, CMD_SPONSORS, CMD_TASKBAR, CMD_THIRD_PARTY,
};
use crate::taskbar::{IconSize, TaskbarAvatar};
use crate::theme::{Palette, Theme, WindowsTheme};
use crate::tray::Tray;
use crate::updater::{self, UpdateEvent, VerifyFailure};
use crate::util::{loword, os_is_japanese, point_from_wparam, SendHwnd};
use crate::winui::{SettingsHost, CMD_NOTICES, CMD_PACK_LICENSE};
use crate::worker::{Config, Worker};
use crate::{autostart, menu, paths, single_instance};

pub const MAIN_CLASS: PCWSTR = w!("natuPulse.Main");

pub const WM_TRAY: u32 = WM_APP + 1;
pub const WM_METRICS: u32 = WM_APP + 2;
pub const WM_ADAPTERS: u32 = WM_APP + 3;
pub const WM_POPUP_CLOSED: u32 = WM_APP + 4;
pub const WM_SETTING: u32 = WM_APP + 5;
pub const WM_SETTINGS_CLOSED: u32 = WM_APP + 6;
pub const WM_UI_COMMAND: u32 = WM_APP + 7;
pub const WM_UPDATE: u32 = WM_APP + 8;
pub const WM_POPUP_MENU: u32 = WM_APP + 9;
const WM_COLORS_CHANGED: u32 = WM_APP + 10;
pub const WM_WINUI_READY: u32 = WM_APP + 11;
pub const WM_WINUI_CLOSED: u32 = WM_APP + 12;
pub const WM_PREVIEW_LOAD: u32 = WM_APP + 13;

const TIMER_ANIM: usize = 1;
const TIMER_UPDATE_CHECK: usize = 2;
const TIMER_TRAY_RETRY: usize = 3;
const TIMER_WINUI_START: usize = 4;
const TIMER_TRAY_LAYOUT: usize = 5;
const TIMER_SAVE_SIZE: usize = 6;
const TIMER_CLIENTS: usize = 8;
const ICON_CHARACTER: u32 = 1;
/// NIN_SELECT | NINF_KEY（windows-rs に定義が無いため定義）。
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;

// 公開が済んだ支援先だけを有効にする。設定画面から URL は受け取らない。
const BOOTH_URL: Option<&str> = None;
const SPONSORS_URL: Option<&str> = None;
const UPDATE_CHECK_PERIOD_SECS: u64 = 24 * 60 * 60;

/// 借用を解放してから実行する処理（内部でメッセージループを回すもの）。
enum Deferred {
    Menu {
        owner: HWND,
        x: i32,
        y: i32,
    },
    FirstRun,
    OpenUrl(&'static str),
    About,
    License(License),
    Notices,
    PackLicense(PathBuf),
    UpdateChecked {
        manual: bool,
        result: Result<Option<Release>, String>,
    },
    UpdateDownloaded {
        release: Release,
        result: Result<PathBuf, VerifyFailure>,
    },
    Message {
        heading: String,
        content: String,
        icon: Icon,
    },
    Exit,
}

struct App {
    hwnd: HWND,
    settings: Settings,
    lang: Lang,
    theme: Theme,
    windows_theme: WindowsTheme,
    packs: Vec<CharacterPack>,
    current: Option<usize>,
    frames: Option<FrameSet>,
    fallback_icon: Option<OwnedIcon>,
    icon_size: u32,
    animator: Animator,
    // 設定画面だけで使う疑似負荷と再生位置。実測・保存設定には反映しない。
    simulation: Option<(u8, Animator)>,
    anim_deadline: Option<Instant>,
    tray: Tray,
    taskbar_avatar: TaskbarAvatar,
    history: History,
    worker: Worker,
    snapshot: Snapshot,
    cpu_name: Option<String>,
    adapters: Vec<AdapterInfo>,
    pause: PauseState,
    games: crate::games::Detector,
    display_off: bool,
    suspended: bool,
    popup: Option<HWND>,
    popup_closed_at: Option<Instant>,
    settings_win: Option<HWND>,
    winui: Option<SettingsHost>,
    winui_unavailable: bool,
    taskbar_created: u32,
    show_popup_msg: u32,
    show_settings_msg: u32,
    autostart: bool,
    update_busy: bool,
    power_notify: Option<HPOWERNOTIFY>,
}

thread_local! {
    static APP: RefCell<Option<App>> = const { RefCell::new(None) };
}

/// 状態を短時間借用する。再入時（既に借用中）は `None`。
fn with_app<R>(f: impl FnOnce(&mut App) -> R) -> Option<R> {
    APP.with(|cell| match cell.try_borrow_mut() {
        Ok(mut guard) => guard.as_mut().map(f),
        Err(_) => None,
    })
}

fn tray_icon_size() -> u32 {
    // 通知領域はプライマリモニターのタスクバーにある。
    // SAFETY: 読み取り専用の API。
    unsafe {
        let mon = MonitorFromPoint(POINT { x: 0, y: 0 }, MONITOR_DEFAULTTOPRIMARY);
        let (mut dx, mut dy) = (96u32, 96u32);
        let _ = GetDpiForMonitor(mon, MDT_EFFECTIVE_DPI, &mut dx, &mut dy);
        (GetSystemMetricsForDpi(SM_CXSMICON, dx.max(96)) as u32).clamp(16, 64)
    }
}

pub(crate) fn app_icon(size: u32) -> Option<OwnedIcon> {
    // SAFETY: 自モジュールのアイコンリソース（ID 1）をサイズ指定で読み込む（共有ではないので破棄可能）。
    unsafe {
        let hinst = GetModuleHandleW(None).ok()?;
        LoadImageW(
            Some(hinst.into()),
            PCWSTR(1 as _),
            IMAGE_ICON,
            size as i32,
            size as i32,
            LR_DEFAULTCOLOR,
        )
        .ok()
        .map(|h| OwnedIcon(HICON(h.0)))
    }
}

fn metric_label(lang: Lang, kind: MetricKind) -> &'static str {
    match kind {
        MetricKind::Network => tr(lang, "metric.network"),
        MetricKind::Storage => tr(lang, "metric.storage"),
        _ => kind.label(),
    }
}

fn metric_choice(settings: &Settings, lang: Lang) -> Choice {
    Choice {
        items: settings
            .enabled_metrics
            .iter()
            .map(|&kind| metric_label(lang, kind).to_owned())
            .collect(),
        selected: settings
            .enabled_metrics
            .iter()
            .position(|&k| k == settings.metric)
            .unwrap_or(0),
    }
}

fn reading_text(
    lang: Lang,
    kind: MetricKind,
    r: &Reading,
    device_name: Option<&str>,
) -> (String, String, Option<f32>) {
    match r {
        Reading::Available {
            percent,
            used_bytes,
            total_bytes,
        } => {
            let detail = match (kind, used_bytes, total_bytes) {
                (_, Some(u), Some(t)) => format!("{} / {} GB", format_gib(*u), format_gib(*t)),
                (MetricKind::Cpu | MetricKind::Gpu, _, _) => {
                    device_name.unwrap_or_default().to_string()
                }
                _ => String::new(),
            };
            (format!("{:.0}%", percent), detail, Some(percent / 100.0))
        }
        Reading::Unavailable(u) => ("—".into(), tr(lang, u.message_key()).to_string(), None),
        Reading::NotSampled => ("…".into(), tr(lang, "status.not_sampled").to_string(), None),
    }
}

fn popup_rows(
    settings: &Settings,
    snapshot: &Snapshot,
    history: &History,
    cpu_name: Option<&str>,
    lang: Lang,
    paused: bool,
) -> Vec<PopupRow> {
    let mut rows = Vec::new();
    let enabled = settings.enabled();
    let mut push =
        |kind: MetricKind, reading: &Reading, name: Option<&str>, adapter: Option<(usize, u64)>| {
            let (value, mut detail, fraction) = if paused && matches!(reading, Reading::NotSampled)
            {
                ("—".into(), String::new(), None)
            } else {
                reading_text(lang, kind, reading, name)
            };
            // GPU 行を隠した場合でも VRAM がどのデバイスのものか分かるようにする。
            if kind == MetricKind::Vram && !enabled.contains(MetricKind::Gpu) {
                if let Some(name) = name {
                    detail = if detail.is_empty() {
                        name.into()
                    } else {
                        format!("{name} · {detail}")
                    };
                }
            }
            let label = metric_label(lang, kind);
            let (label, plot) = match adapter {
                Some((index, luid)) => (format!("{label} {index}"), history.gpu_plot(kind, luid)),
                None => (label.to_owned(), history.plot(kind)),
            };
            rows.push(PopupRow {
                label,
                value,
                detail,
                fraction,
                plot,
                rates: popup::rate_labels(lang, kind, snapshot),
            });
        };
    let mut gpu_rows_added = false;
    for &kind in &settings.enabled_metrics {
        if settings.all_gpus
            && !snapshot.gpus.is_empty()
            && matches!(kind, MetricKind::Gpu | MetricKind::Vram)
        {
            if !gpu_rows_added {
                for (i, gpu) in snapshot.gpus.iter().enumerate() {
                    for (metric, reading) in
                        [(MetricKind::Gpu, &gpu.gpu), (MetricKind::Vram, &gpu.vram)]
                    {
                        if enabled.contains(metric) {
                            push(metric, reading, Some(&gpu.name), Some((i, gpu.luid)));
                        }
                    }
                }
                gpu_rows_added = true;
            }
        } else {
            let name = if kind == MetricKind::Cpu {
                cpu_name
            } else {
                snapshot.gpu_name.as_deref()
            };
            push(kind, snapshot.get(kind), name, None);
        }
    }
    rows
}

impl App {
    fn new(hwnd: HWND) -> App {
        let p = paths::get();
        let settings = match Settings::load(&p.settings_file) {
            LoadOutcome::Loaded(s) => s,
            LoadOutcome::Missing => Settings::default(),
            LoadOutcome::Corrupted(s, e) => {
                crate::log_warn!("settings.json was corrupted and has been reset: {e}");
                s
            }
        };
        let lang = Lang::resolve(settings.language, os_is_japanese());
        let windows_theme = WindowsTheme::watch(hwnd, WM_COLORS_CHANGED);
        let theme = windows_theme.resolve(settings.theme);
        let packs = discover(&p.characters_dir);
        crate::log_info!(
            "{} character pack(s) available from {}",
            packs.len(),
            p.characters_dir.display()
        );
        let current = packs
            .iter()
            .position(|c| c.manifest.id == settings.character)
            .or_else(|| {
                packs
                    .iter()
                    .position(|c| c.manifest.id == natupulse_core::settings::DEFAULT_CHARACTER)
            })
            .or(if packs.is_empty() { None } else { Some(0) });
        let icon_size = tray_icon_size();
        // SAFETY: 定数文字列でメッセージを登録する。
        let taskbar_created = unsafe { RegisterWindowMessageW(w!("TaskbarCreated")) };
        let mut app = App {
            hwnd,
            lang,
            theme,
            windows_theme,
            packs,
            current,
            frames: None,
            fallback_icon: None,
            icon_size,
            animator: Animator::new(1, 1.0),
            simulation: None,
            anim_deadline: None,
            tray: Tray::new(hwnd, ICON_CHARACTER, WM_TRAY),
            taskbar_avatar: TaskbarAvatar::default(),
            history: History::default(),
            worker: Worker::start(
                SendHwnd::new(hwnd),
                WM_METRICS,
                WM_ADAPTERS,
                Config {
                    needs: MetricSet::EMPTY,
                    enabled: MetricSet::EMPTY,
                    gpu: None,
                    all_gpus: false,
                    paused: true,
                    interval: Duration::from_millis(settings.interval_ms.into()),
                },
            ),
            snapshot: Snapshot::default(),
            cpu_name: natupulse_monitor::cpu_name(),
            adapters: Vec::new(),
            pause: PauseState::default(),
            games: Default::default(),
            display_off: false,
            suspended: false,
            popup: None,
            popup_closed_at: None,
            settings_win: None,
            winui: None,
            winui_unavailable: false,
            taskbar_created,
            show_popup_msg: single_instance::show_message_id(),
            show_settings_msg: single_instance::settings_message_id(),
            autostart: autostart::is_enabled(),
            update_busy: false,
            power_notify: None,
            settings,
        };
        app.load_character(false);
        app
    }

    fn start(&mut self) -> Option<Deferred> {
        self.watch_clients();
        self.restore_tray();
        self.watch_taskbar();
        self.push_worker_config();
        // SAFETY: 画面の点灯状態の通知を登録する（公開 API）。
        unsafe {
            self.power_notify = RegisterPowerSettingNotification(
                HANDLE(self.hwnd.0),
                &GUID_CONSOLE_DISPLAY_STATE,
                DEVICE_NOTIFY_WINDOW_HANDLE,
            )
            .ok();
        }
        updater::cleanup(&paths::get().updates_dir);
        self.schedule_auto_update_check(Duration::from_secs(30));
        if self.packs.is_empty() {
            return Some(Deferred::Message {
                heading: tr(self.lang, "app.name").into(),
                content: tr(self.lang, "error.no_characters").into(),
                icon: Icon::Error,
            });
        }
        (!self.settings.first_run_completed).then_some(Deferred::FirstRun)
    }

    // ---- キャラクター・アイコン ----

    /// 選択中のキャラクターを読み込み、表示中のアイコンを差し替える。
    /// 古いアイコンは新しいアイコンへ切り替えた後に破棄する（表示中のハンドルを先に壊さない）。
    fn load_character(&mut self, switched: bool) {
        let old = self.frames.take();
        let images = self.load_character_frames();
        if switched {
            // 旧キャラの待機コマを挟まず、新しいコマ数で直近の負荷からすぐ再開する。
            self.animator.stop();
            let now = Instant::now();
            if !self.effective_paused() {
                self.animator
                    .on_sample(self.snapshot.get(self.settings.metric).value(), now);
            }
            if let Some((load, preview)) = &mut self.simulation {
                *preview = self.animator.clone();
                preview.preview(*load, now);
            }
            self.schedule_frame();
        }
        // 設定画面への送信とレイヤーの準備を並行させ、同じ PNG を読み直さない。
        if let (Some(images), Some(index)) = (&images, self.current) {
            let color = self.theme.colors.foreground();
            if let Some(host) = &self.winui {
                host.preview(index, color, |size| images.pixels(size, color));
            }
            if switched {
                if let Some(hwnd) = self.settings_win {
                    let size = (settings_window::PREVIEW_SIZE * 2) as u32;
                    settings_window::set_frames(hwnd, images.icons(size, color).ok());
                }
            }
        }
        self.show_settings_frame();
        self.update_taskbar(images.as_ref(), true);
        drop(old);
    }

    fn load_character_frames(&mut self) -> Option<DecodedFrames> {
        let fg = self.theme.tray;
        let mut tried_placeholder = false;
        while let Some(idx) = self.current {
            let pack = &self.packs[idx];
            let result = DecodedFrames::open(pack).and_then(|images| {
                let frames = images.icons(self.icon_size, fg)?;
                Ok((images, frames))
            });
            match result {
                Ok((images, frames)) => {
                    self.animator.configure(&pack.manifest);
                    self.frames = Some(frames);
                    return Some(images);
                }
                Err(e) => {
                    crate::log_error!("failed to load character '{}': {e}", pack.manifest.id);
                    let placeholder = self
                        .packs
                        .iter()
                        .position(|c| c.manifest.id == natupulse_core::settings::DEFAULT_CHARACTER);
                    if tried_placeholder || placeholder == Some(idx) {
                        self.current = None;
                    } else {
                        tried_placeholder = true;
                        self.current = placeholder;
                    }
                }
            }
        }
        if self.fallback_icon.is_none() {
            self.fallback_icon = app_icon(self.icon_size);
        }
        None
    }

    fn running(&self) -> bool {
        !self.effective_paused() && matches!(self.animator.motion(), Motion::Running { .. })
    }

    fn current_icon(&self) -> HICON {
        match &self.frames {
            Some(f) if self.running() => f.frames[self.animator.active_index() % f.frames.len()].0,
            Some(f) => f.idle.0,
            None => self.fallback_icon.as_ref().map(|i| i.0).unwrap_or_default(),
        }
    }

    fn show_settings_frame(&self) {
        let index = self.settings_index();
        if let Some(host) = &self.winui {
            host.animate(index);
        }
        if let Some(hwnd) = self.settings_win {
            settings_window::animate(hwnd, index);
        }
    }

    fn show_current_icon(&mut self) {
        if self.simulation.is_none() {
            self.show_settings_frame();
        }
        if self.tray.is_added() {
            let frame = self.preview_index();
            let icon = self.current_icon();
            if !self.taskbar_avatar.animate(&mut self.tray, frame, icon) {
                self.schedule_tray_retry();
            }
        }
    }

    fn sync_taskbar_avatar(&mut self) {
        self.update_taskbar(None, false);
    }

    fn update_taskbar(&mut self, images: Option<&DecodedFrames>, reload: bool) {
        if !self.tray.is_added() {
            self.taskbar_avatar.clear();
            return;
        }
        let color = self.theme.tray;
        let render = self
            .current
            .and_then(|i| self.packs.get(i))
            .filter(|_| !self.display_off && !self.suspended && self.frames.is_some())
            .map(|pack| {
                move |side| match images {
                    Some(images) => images.pixels(side, color).ok(),
                    None => icons::preview_pixels(pack, side, color).ok(),
                }
            });
        let frame = self.preview_index();
        let icon = self.current_icon();
        if !self.taskbar_avatar.sync(
            &mut self.tray,
            render,
            reload,
            IconSize {
                small: self.icon_size,
                percent: self.settings.taskbar_size_percent,
            },
            frame,
            icon,
        ) {
            self.schedule_tray_retry();
        }
    }

    fn watch_taskbar(&mut self) {
        // SAFETY: アイコンの並べ替えや自動非表示の検出。画面オフ・スリープ時には停止。
        unsafe {
            if self.display_off
                || self.suspended
                || self.settings.taskbar_size_percent == natupulse_core::settings::MIN_TASKBAR_SIZE
            {
                let _ = KillTimer(Some(self.hwnd), TIMER_TRAY_LAYOUT);
            } else {
                SetCoalescableTimer(Some(self.hwnd), TIMER_TRAY_LAYOUT, 250, None, 25);
            }
        }
        self.sync_taskbar_avatar();
    }

    fn set_tooltip(&mut self) {
        let tip = self.tooltip();
        if !self.tray.set_tip(&tip) {
            self.restore_tray();
        }
    }

    /// 配色・DPI の変化に合わせてアイコンを作り直す。
    fn rebuild_icons(&mut self) {
        let old = self.fallback_icon.take();
        self.load_character(false);
        drop(old);
    }

    fn check_environment(&mut self) {
        let size = tray_icon_size();
        let previous = self.theme;
        self.theme = self.windows_theme.resolve(self.settings.theme);
        if self.icon_size != size || previous.tray != self.theme.tray {
            self.icon_size = size;
            self.rebuild_icons();
        }
        let colors = self.theme.colors;
        if previous.colors != colors {
            if previous.colors.text != colors.text {
                if let Some(hwnd) = self.settings_win {
                    settings_window::set_frames(hwnd, self.preview_frames());
                }
            }
            self.sync_settings_window();
            self.refresh_popup();
            dialogs::sync_colors(colors);
            menu::colors_changed();
        }
    }

    fn schedule_tray_retry(&self) {
        // SAFETY: 自ウィンドウのタイマー。
        unsafe {
            SetTimer(Some(self.hwnd), TIMER_TRAY_RETRY, 2000, None);
        }
    }

    fn restore_tray(&mut self) {
        if self.tray.add(self.current_icon(), &self.tooltip()) {
            self.taskbar_avatar.clear();
            // SAFETY: 自ウィンドウのタイマー。
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_TRAY_RETRY);
            }
        } else {
            self.schedule_tray_retry();
        }
    }

    // ---- 計測・アニメーション ----

    fn effective_paused(&self) -> bool {
        self.pause.reason().active() || self.display_off || self.suspended
    }

    fn push_worker_config(&mut self) {
        let enabled = self.settings.enabled();
        // グラフ選択中は、パネルを開く前から直近の推移を計測する。
        let needs = if self.popup.is_some() || self.settings.panel_style == PanelStyle::Graphs {
            enabled
        } else {
            MetricSet::only(self.settings.metric).intersection(enabled)
        };
        self.worker.configure(Config {
            needs,
            enabled,
            gpu: self.settings.gpu.clone(),
            all_gpus: self.settings.all_gpus,
            paused: self.effective_paused(),
            interval: Duration::from_millis(self.settings.interval_ms.into()),
        });
    }

    fn on_metrics(&mut self) {
        let Some(snap) = self.worker.take_snapshot() else {
            return;
        };
        if self.effective_paused() {
            return;
        }
        // ワーカーは低頻度で更新するパネルの値も含めて通知する。
        self.snapshot = snap;
        let previous = self.preview_index();
        let now = Instant::now();
        if self.settings.panel_style == PanelStyle::Graphs {
            self.history.record(&self.snapshot, now);
        }
        let reading = self.snapshot.get(self.settings.metric);
        if !matches!(reading, Reading::NotSampled) {
            self.animator.on_sample(reading.value(), now);
        }
        self.schedule_frame();
        if self.preview_index() != previous {
            self.show_current_icon();
        }

        self.set_tooltip();
        self.refresh_popup();
    }

    /// コマの境界までの残り時間だけ待つ。同じ期限の計測通知ではタイマーを張り直さない。
    fn schedule_frame(&mut self) {
        let simulated = self
            .simulation
            .as_ref()
            .filter(|_| !self.display_off && !self.suspended && !self.pause.reason().automatic())
            .and_then(|(_, a)| a.next_frame_at());
        let next = self
            .animator
            .next_frame_at()
            .into_iter()
            .chain(simulated)
            .min();
        if self.anim_deadline == next {
            return;
        }
        if let Some(deadline) = next {
            let wait = deadline.saturating_duration_since(Instant::now());
            let delay_ms = wait.as_nanos().div_ceil(1_000_000) as u32;
            // SAFETY: 自ウィンドウの同じ ID のタイマーを置き換える。発火ごとに次の期限を計算する。
            if unsafe { SetTimer(Some(self.hwnd), TIMER_ANIM, delay_ms, None) } != 0 {
                self.anim_deadline = next;
                return;
            }
        }
        // SAFETY: 待機時や再設定失敗時には、以前の繰り返しタイマーを残さない。
        unsafe {
            let _ = KillTimer(Some(self.hwnd), TIMER_ANIM);
        }
        self.anim_deadline = None;
    }

    fn on_anim_timer(&mut self) {
        let previous = self.preview_index();
        let preview = self.settings_index();
        let now = Instant::now();
        self.anim_deadline = None;
        self.animator.advance_to(now);
        if let Some((_, a)) = &mut self.simulation {
            a.advance_to(now);
        }
        self.schedule_frame();
        if self.preview_index() != previous {
            self.show_current_icon();
        }
        if self.simulation.is_some() && self.settings_index() != preview {
            self.show_settings_frame();
        }
    }

    fn stop_animation(&mut self) {
        self.animator.stop();
        self.schedule_frame();
        self.show_current_icon();
    }

    fn toggle_pause(&mut self) {
        if self.pause.toggle_manual() {
            self.pause_changed();
        }
    }

    fn watch_clients(&mut self) {
        let enabled = self.settings.pause_in_game || self.settings.pause_in_vrchat;
        // 設定変更・画面復帰後は、以前の検出結果に頼らず確認する。
        self.games = Default::default();
        // SAFETY: 両方とも有効でも確認は同じタイマーで一回だけ行う。
        unsafe {
            if enabled && !self.display_off && !self.suspended {
                SetCoalescableTimer(Some(self.hwnd), TIMER_CLIENTS, 2000, None, 100);
            } else {
                let _ = KillTimer(Some(self.hwnd), TIMER_CLIENTS);
            }
        }
        self.check_clients();
    }

    fn check_clients(&mut self) {
        let vrchat = self.settings.pause_in_vrchat;
        let game = self.settings.pause_in_game;
        if self.pause.detect(vrchat, game, || {
            if self.display_off || self.suspended {
                return None;
            }
            self.games.running(vrchat, game)
        }) {
            self.pause_changed();
        }
    }

    fn pause_changed(&mut self) {
        if !self.pause.reason().active() {
            self.history = History::default();
        }
        self.stop_animation();
        if self.simulation.is_some() {
            self.show_settings_frame();
        }
        self.push_worker_config();
        self.set_tooltip();
        self.sync_settings_window();
        self.refresh_popup();
    }

    fn tooltip(&self) -> String {
        if self.pause.reason().active() {
            return tr(self.lang, self.pause.reason().title_key()).into();
        }
        if self.settings.enabled_metrics.is_empty() {
            return trf(
                self.lang,
                "tray.tooltip",
                &[tr(self.lang, "popup.no_metrics")],
            );
        }
        let kind = self.settings.metric;
        let label = metric_label(self.lang, kind);
        let r = self.snapshot.get(kind);
        let text = match r {
            Reading::Available { percent, .. } => format!("{label} {percent:.0}%"),
            Reading::Unavailable(u) => {
                format!("{label}: {}", tr(self.lang, u.message_key()))
            }
            Reading::NotSampled => label.to_string(),
        };
        trf(self.lang, "tray.tooltip", &[&text])
    }

    // ---- ポップアップ ----

    fn popup_data(&self) -> PopupData {
        PopupData {
            lang: self.lang,
            pause: self.pause.reason(),
            rows: popup_rows(
                &self.settings,
                &self.snapshot,
                &self.history,
                self.cpu_name.as_deref(),
                self.lang,
                self.pause.reason().active(),
            ),
            style: self.settings.panel_style,
            colors: self.theme.colors,
        }
    }

    fn refresh_popup(&self) {
        if let Some(h) = self.popup {
            popup::update(h, self.popup_data());
        }
    }

    fn toggle_popup(&mut self, anchor: Option<windows::Win32::Foundation::RECT>) {
        if let Some(h) = self.popup.take() {
            popup::close(h);
            self.popup_closed_at = Some(Instant::now());
            self.push_worker_config();
            return;
        }
        // アイコンのクリックでポップアップが非アクティブ化して閉じた直後は開き直さない。
        if self
            .popup_closed_at
            .is_some_and(|t| t.elapsed() < Duration::from_millis(400))
        {
            return;
        }
        self.popup = popup::open(self.hwnd, anchor, self.popup_data());
        self.push_worker_config();
    }

    // ---- 設定 ----

    fn save_settings(&self) {
        if let Err(e) = self.settings.save_atomic(&paths::get().settings_file) {
            crate::log_error!("failed to save settings: {e}");
        }
    }

    fn settings_model(&self) -> settings_window::Model {
        let l = self.lang;
        let t = |k: &str| tr(l, k).to_string();
        let gpu_items: Vec<String> = [t("settings.gpu_auto"), t("settings.gpu_all")]
            .into_iter()
            .chain(self.adapters.iter().map(|a| {
                if a.has_dedicated_memory() {
                    a.name.clone()
                } else {
                    trf(l, "settings.gpu_shared", &[&a.name])
                }
            }))
            .collect();
        let gpu_sel = if self.settings.all_gpus {
            1
        } else {
            self.settings
                .gpu
                .as_ref()
                .and_then(|g| self.adapters.iter().position(|a| a.matches(g)))
                .map(|i| i + 2)
                .unwrap_or(0)
        };
        settings_window::Model {
            lang: l,
            size: self.settings.taskbar_size_percent,
            colors: self.theme.colors,
            pause: self.pause.reason(),
            pause_in_vrchat: self.settings.pause_in_vrchat,
            pause_in_game: self.settings.pause_in_game,
            character: Choice {
                items: self.packs.iter().map(|p| p.name(l)).collect(),
                selected: self.current.unwrap_or(0),
            },
            metric: metric_choice(&self.settings, l),
            interval: Choice {
                items: [
                    "interval.half",
                    "interval.one",
                    "interval.two",
                    "interval.five",
                ]
                .map(t)
                .to_vec(),
                selected: INTERVALS_MS
                    .iter()
                    .position(|&ms| ms == self.settings.interval_ms)
                    .unwrap_or(1),
            },
            measurements: MetricKind::ALL.map(|k| self.settings.enabled_metrics.contains(&k)),
            booth_available: BOOTH_URL.is_some(),
            sponsors_available: SPONSORS_URL.is_some(),
            gpu: Choice {
                items: gpu_items,
                selected: gpu_sel,
            },
            theme: Choice {
                items: ThemePreference::ALL.iter().map(|s| t(s.key())).collect(),
                selected: ThemePreference::ALL
                    .iter()
                    .position(|s| *s == self.settings.theme)
                    .unwrap_or(0),
            },
            language: Choice {
                items: vec![t("lang.system"), t("lang.ja"), t("lang.en")],
                selected: LanguagePreference::ALL
                    .iter()
                    .position(|p| *p == self.settings.language)
                    .unwrap_or(0),
            },
            panel_style: Choice {
                items: PanelStyle::ALL.map(|s| t(s.key())).to_vec(),
                selected: PanelStyle::ALL
                    .iter()
                    .position(|&s| s == self.settings.panel_style)
                    .unwrap_or(0),
            },
            autostart: self.autostart,
            update_check: updater::repo().map(|_| self.settings.update_check),
            update_busy: self.update_busy,
        }
    }

    fn preview_index(&self) -> Option<usize> {
        self.running().then(|| self.animator.active_index())
    }

    fn settings_index(&self) -> Option<usize> {
        if self.pause.reason().automatic() {
            return None;
        }
        match &self.simulation {
            Some((_, a)) => a.next_frame_at().map(|_| a.active_index()),
            None => self.preview_index(),
        }
    }

    fn set_preview_load(&mut self, percent: Option<u8>) {
        if let Some(load) = percent {
            if self.current.is_none() {
                return;
            }
            // 実測から引き継いで、スライダーを掴んだ瞬間の巻き戻りを防ぐ。
            let (value, animator) = self
                .simulation
                .get_or_insert_with(|| (load, self.animator.clone()));
            *value = load;
            animator.preview(load, Instant::now());
        } else {
            self.simulation = None;
        }
        self.schedule_frame();
        self.show_settings_frame();
    }

    /// 設定を開いている間だけ、大きなフレームを個別に持つ。タイマーはトレイと共通。
    fn preview_frames(&self) -> Option<FrameSet> {
        let pack = self.packs.get(self.current?)?;
        let size = (settings_window::PREVIEW_SIZE * 2) as u32;
        icons::load_frames(pack, size, self.theme.colors.foreground())
            .map_err(|e| crate::log_warn!("preview frames: {e}"))
            .ok()
    }

    fn open_settings(&mut self) {
        if let Some(host) = &self.winui {
            host.activate();
            return;
        }
        if let Some(h) = self.settings_win {
            // SAFETY: 既に開いている設定画面を前面に出す。
            unsafe {
                let _ = ShowWindow(h, SW_RESTORE);
                let _ = SetForegroundWindow(h);
            }
            return;
        }
        // 制作中のパックは設定画面を開き直すと取り込む。選択中のキャラは番号でなく ID で追う。
        // 開いている間は、ドロップダウンから送られるインデックスを変更しない。
        #[cfg(debug_assertions)]
        self.refresh_development_packs();
        self.worker.refresh_adapters();
        if !self.winui_unavailable {
            match SettingsHost::launch(self.hwnd) {
                Ok(host) => {
                    host.sync(&self.settings_model(), &self.packs, self.settings_index());
                    self.winui = Some(host);
                    // SAFETY: 初期化できない場合も設定に到達できるよう、起動時だけ監視する。
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_WINUI_START, 12000, None);
                    }
                    return;
                }
                Err(e) => {
                    self.winui_unavailable = true;
                    crate::log_warn!("WinUI unavailable, using Win32 settings: {e}");
                }
            }
        }
        self.open_win32_settings();
    }

    #[cfg(debug_assertions)]
    fn refresh_development_packs(&mut self) {
        let packs = discover(&paths::get().characters_dir);
        let selected = self.current.and_then(|index| self.packs.get(index));
        let id = selected.map_or(&self.settings.character, |p| &p.manifest.id);
        let current = packs.iter().position(|p| &p.manifest.id == id);
        // マニフェストと PNG の書き込みが完了するまでは読み込み済みのデータを維持する。
        if packs.is_empty() || (selected.is_some() && current.is_none()) {
            return;
        }
        let reload = selected.map(|p| &p.manifest) != current.map(|i| &packs[i].manifest);
        self.packs = packs;
        self.current = current;
        if reload {
            self.load_character(true);
        }
    }

    fn open_win32_settings(&mut self) {
        self.settings_win = settings_window::open(
            self.hwnd,
            self.settings_model(),
            self.preview_frames(),
            self.settings_index(),
        );
    }

    fn sync_settings_window(&self) {
        if let Some(host) = &self.winui {
            host.sync(&self.settings_model(), &self.packs, self.settings_index());
        }
        if let Some(h) = self.settings_win {
            settings_window::sync(h, self.settings_model());
        }
    }

    fn switch_character(&mut self, idx: usize) {
        if idx >= self.packs.len() || self.current == Some(idx) {
            return;
        }
        self.current = Some(idx);
        self.settings.character = self.packs[idx].manifest.id.clone();
        self.load_character(true);
        if let Some(i) = self.current {
            self.settings.character = self.packs[i].manifest.id.clone();
        }
        self.refresh_popup();
    }

    fn clear_gpu_readings(&mut self) {
        self.history.forget(MetricKind::Gpu);
        self.history.forget(MetricKind::Vram);
        self.snapshot.gpu = Reading::NotSampled;
        self.snapshot.vram = Reading::NotSampled;
        self.snapshot.gpu_name = None;
        self.snapshot.gpus.clear();
        self.refresh_popup();
        self.set_tooltip();
    }

    fn apply_setting(&mut self, field: Field, index: usize) -> Option<Deferred> {
        let mut deferred = None;
        match field {
            Field::Character => self.switch_character(index),
            Field::Size => {
                let new = natupulse_core::settings::taskbar_size(index.try_into().ok()?);
                if new != self.settings.taskbar_size_percent {
                    self.settings.taskbar_size_percent = new;
                    self.watch_taskbar();
                    // ドラッグ中は即時表示し、停止から 300 ms 後に 1 回だけ保存する。
                    // WinUI 自身の値を送り返すと操作途中のつまみが戻るため、互換画面だけ同期する。
                    if let Some(h) = self.settings_win {
                        settings_window::sync(h, self.settings_model());
                    }
                    unsafe {
                        SetTimer(Some(self.hwnd), TIMER_SAVE_SIZE, 300, None);
                    }
                }
                return None;
            }
            Field::Metric => {
                let kind = *self.settings.enabled_metrics.get(index)?;
                if kind != self.settings.metric {
                    self.settings.metric = kind;
                    self.stop_animation();
                    self.set_tooltip();
                    self.push_worker_config();
                }
            }
            Field::Interval => {
                self.settings.interval_ms = *INTERVALS_MS.get(index)?;
                self.push_worker_config();
            }
            Field::MeasureCpu
            | Field::MeasureGpu
            | Field::MeasureRam
            | Field::MeasureVram
            | Field::MeasureNetwork
            | Field::MeasureStorage => {
                let kind = MetricKind::ALL[field.measurement_index()?];
                let enabled = match index {
                    0 => false,
                    1 => true,
                    _ => return None,
                };
                let previous = self.settings.metric;
                self.settings.set_measurement(kind, enabled);
                if !enabled {
                    *self.snapshot.get_mut(kind) = Reading::NotSampled;
                    self.history.forget(kind);
                    match kind {
                        MetricKind::Network => self.snapshot.network_rates = None,
                        MetricKind::Storage => self.snapshot.storage_rates = None,
                        MetricKind::Gpu => self
                            .snapshot
                            .gpus
                            .iter_mut()
                            .for_each(|g| g.gpu = Reading::NotSampled),
                        MetricKind::Vram => self
                            .snapshot
                            .gpus
                            .iter_mut()
                            .for_each(|g| g.vram = Reading::NotSampled),
                        _ => {}
                    }
                }
                if !self.settings.enabled().needs_gpu() {
                    self.snapshot.gpu_name = None;
                    self.snapshot.gpus.clear();
                }
                if previous != self.settings.metric || self.settings.enabled_metrics.is_empty() {
                    self.stop_animation();
                }
                self.push_worker_config();
                self.set_tooltip();
                self.refresh_popup();
            }
            Field::Gpu => {
                let all_gpus = index == 1;
                let next = if index < 2 {
                    None
                } else {
                    Some(self.adapters.get(index - 2)?.selector())
                };
                if self.settings.gpu != next || self.settings.all_gpus != all_gpus {
                    self.settings.all_gpus = all_gpus;
                    self.settings.gpu = next;
                    self.clear_gpu_readings();
                    self.push_worker_config();
                }
            }
            Field::Theme => {
                self.settings.theme = *ThemePreference::ALL.get(index)?;
                self.check_environment();
            }
            Field::PanelStyle => {
                let style = *PanelStyle::ALL.get(index)?;
                if self.settings.panel_style != style {
                    self.settings.panel_style = style;
                    self.history = History::default();
                    self.push_worker_config();
                    self.refresh_popup();
                }
            }
            Field::PauseInGame => {
                self.settings.pause_in_game = index == 1;
                self.watch_clients();
            }
            Field::PauseInVrchat => {
                self.settings.pause_in_vrchat = index == 1;
                self.watch_clients();
            }
            Field::Autostart => {
                let want = index == 1;
                if let Err(e) = autostart::set(want) {
                    crate::log_error!("autostart change failed: {e}");
                    deferred = Some(Deferred::Message {
                        heading: tr(self.lang, "app.name").into(),
                        content: tr(self.lang, "error.autostart").into(),
                        icon: Icon::Warning,
                    });
                }
                self.autostart = autostart::is_enabled();
            }
            Field::Language => {
                self.settings.language = *LanguagePreference::ALL.get(index)?;
                let lang = Lang::resolve(self.settings.language, os_is_japanese());
                if lang != self.lang {
                    self.lang = lang;
                    self.set_tooltip();
                    self.refresh_popup();
                }
            }
            Field::UpdateCheck => {
                self.settings.update_check = index == 1 && updater::repo().is_some();
                self.schedule_auto_update_check(Duration::from_secs(3));
            }
        }
        self.save_settings();
        self.sync_settings_window();
        deferred
    }

    // ---- 更新確認 ----

    fn schedule_auto_update_check(&self, delay: Duration) {
        if !self.settings.update_check || updater::repo().is_none() {
            // SAFETY: 設定をオフに戻した場合は予約済みの確認も取り消す。
            unsafe {
                let _ = KillTimer(Some(self.hwnd), TIMER_UPDATE_CHECK);
            }
            return;
        }
        let due = self
            .settings
            .last_update_check_unix
            .is_none_or(|t| crate::util::now_unix().saturating_sub(t) >= UPDATE_CHECK_PERIOD_SECS);
        if due {
            // SAFETY: 自ウィンドウのワンショットタイマー（発火時に KillTimer する）。
            unsafe {
                SetTimer(
                    Some(self.hwnd),
                    TIMER_UPDATE_CHECK,
                    delay.as_millis() as u32,
                    None,
                );
            }
        }
    }

    fn start_update_check(&mut self, manual: bool) -> Option<Deferred> {
        if !manual && !self.settings.update_check {
            return None;
        }
        if updater::repo().is_none() {
            return manual.then(|| Deferred::Message {
                heading: tr(self.lang, "update.title").into(),
                content: tr(self.lang, "update.not_configured").into(),
                icon: Icon::Info,
            });
        }
        if self.update_busy {
            return None;
        }
        self.update_busy = true;
        self.settings.last_update_check_unix = Some(crate::util::now_unix());
        self.save_settings();
        self.sync_settings_window();
        updater::spawn_check(self.hwnd, WM_UPDATE, manual);
        None
    }

    // ---- 電源・終了 ----

    fn on_power(&mut self, wp: WPARAM, lp: LPARAM) {
        match wp.0 as u32 {
            PBT_APMSUSPEND => {
                self.suspended = true;
                self.history = History::default();
                self.stop_animation();
                self.push_worker_config();
            }
            PBT_APMRESUMEAUTOMATIC | PBT_APMRESUMESUSPEND if self.suspended => {
                self.suspended = false;
                self.worker.refresh_adapters();
                self.push_worker_config();
                self.restore_tray();
            }
            PBT_POWERSETTINGCHANGE if lp.0 != 0 => {
                // SAFETY: lParam は POWERBROADCAST_SETTING を指す。
                let setting = unsafe { &*(lp.0 as *const POWERBROADCAST_SETTING) };
                if setting.PowerSetting == GUID_CONSOLE_DISPLAY_STATE && setting.DataLength >= 1 {
                    let off = setting.Data[0] == 0;
                    if off != self.display_off {
                        self.display_off = off;
                        if off {
                            self.history = History::default();
                            self.stop_animation();
                        }
                        self.push_worker_config();
                    }
                }
            }
            _ => return,
        }
        self.watch_clients();
        self.watch_taskbar();
        self.schedule_frame();
    }

    fn shutdown(&mut self) {
        self.windows_theme.stop();
        self.taskbar_avatar.clear();
        // 送信パイプを閉じると WinUI の画面も終了する。
        self.winui.take();
        if let Some(h) = self.popup.take() {
            popup::close(h);
        }
        if let Some(h) = self.settings_win.take() {
            settings_window::close(h);
        }
        // SAFETY: 自ウィンドウのタイマー停止と通知登録の解除。
        unsafe {
            for id in [
                TIMER_ANIM,
                TIMER_UPDATE_CHECK,
                TIMER_TRAY_RETRY,
                TIMER_WINUI_START,
                TIMER_TRAY_LAYOUT,
                TIMER_CLIENTS,
                TIMER_SAVE_SIZE,
            ] {
                let _ = KillTimer(Some(self.hwnd), id);
            }
            if let Some(n) = self.power_notify.take() {
                let _ = UnregisterPowerSettingNotification(n);
            }
        }
        self.worker.stop();
        self.tray.remove();
        self.save_settings();
    }

    fn menu_model(&self) -> menu::Model {
        menu::Model {
            lang: self.lang,
            colors: self.theme.colors,
            metric: metric_choice(&self.settings, self.lang),
            characters: self.packs.iter().map(|p| p.name(self.lang)).collect(),
            current_character: self.current,
            pause: self.pause.reason(),
            autostart: self.autostart,
        }
    }

    fn on_menu_command(&mut self, cmd: u32) -> Option<Deferred> {
        match cmd {
            0 => None,
            menu::ID_PAUSE => {
                self.toggle_pause();
                None
            }
            menu::ID_AUTOSTART => self.apply_setting(Field::Autostart, (!self.autostart) as usize),
            menu::ID_SETTINGS => {
                self.open_settings();
                None
            }
            menu::ID_ABOUT => Some(Deferred::About),
            menu::ID_EXIT => Some(Deferred::Exit),
            c if (menu::ID_METRIC_BASE..menu::ID_METRIC_BASE + MetricKind::ALL.len() as u32)
                .contains(&c) =>
            {
                self.apply_setting(Field::Metric, (c - menu::ID_METRIC_BASE) as usize)
            }
            c if c >= menu::ID_CHARACTER_BASE
                && ((c - menu::ID_CHARACTER_BASE) as usize) < menu::MAX_CHARACTERS =>
            {
                self.apply_setting(Field::Character, (c - menu::ID_CHARACTER_BASE) as usize)
            }
            _ => None,
        }
    }

    /// メッセージ処理。`None` は DefWindowProc へ。
    fn handle(&mut self, msg: u32, wp: WPARAM, lp: LPARAM) -> Option<(LRESULT, Option<Deferred>)> {
        let done = |d: Option<Deferred>| Some((LRESULT(0), d));
        if msg == self.taskbar_created && msg != 0 {
            crate::log_info!("TaskbarCreated: re-adding tray icons");
            self.check_environment();
            self.restore_tray();
            return done(None);
        }
        if msg == self.show_popup_msg && msg != 0 {
            if self.popup.is_none() {
                self.popup_closed_at = None;
                let anchor = self.tray.rect();
                self.toggle_popup(anchor);
            }
            return done(None);
        }
        if msg == self.show_settings_msg && msg != 0 {
            self.open_settings();
            return done(None);
        }
        match msg {
            WM_TRAY => {
                let event = loword(lp.0 as usize);
                let (x, y) = point_from_wparam(wp);
                match event {
                    NIN_SELECT | NIN_KEYSELECT => {
                        self.toggle_popup(self.tray.rect());
                        done(None)
                    }
                    WM_CONTEXTMENU => {
                        let owner = popup::current().unwrap_or(self.hwnd);
                        done(Some(Deferred::Menu { owner, x, y }))
                    }
                    _ => done(None),
                }
            }
            WM_POPUP_MENU => {
                // パネル自身にメニューを所有させる。隠しウィンドウへフォーカスを
                // 移すと、パネルの WM_ACTIVATE で自分自身を閉じてしまう。
                let Some(owner) = self
                    .popup
                    .filter(|h| h.0 as isize == lp.0 && popup::current() == Some(*h))
                else {
                    return done(None);
                };
                let (x, y) = point_from_wparam(wp);
                done(Some(Deferred::Menu { owner, x, y }))
            }
            WM_METRICS => {
                self.on_metrics();
                done(None)
            }
            WM_ADAPTERS => {
                if let Some(a) = self.worker.take_adapters() {
                    if a != self.adapters {
                        self.adapters = a;
                        self.clear_gpu_readings();
                        self.sync_settings_window();
                    }
                }
                done(None)
            }
            WM_POPUP_CLOSED => {
                if self.popup.map(|h| h.0 as usize) == Some(wp.0) {
                    self.popup = None;
                    self.popup_closed_at = Some(Instant::now());
                    self.push_worker_config();
                }
                done(None)
            }
            WM_PREVIEW_LOAD => {
                if self.winui.is_some() || self.settings_win.is_some() {
                    match wp.0 {
                        0..=100 => self.set_preview_load(Some(wp.0 as u8)),
                        101 => self.set_preview_load(None),
                        _ => {}
                    }
                }
                done(None)
            }
            WM_SETTING => {
                let d = Field::from_usize(wp.0).and_then(|f| self.apply_setting(f, lp.0 as usize));
                done(d)
            }
            WM_WINUI_READY => {
                if let Some(host) = self.winui.as_mut().filter(|h| h.pid() == wp.0) {
                    host.connected(HWND(lp.0 as _));
                    if host.ready() {
                        // SAFETY: 起動期限の監視はここで終了する。
                        unsafe {
                            let _ = KillTimer(Some(self.hwnd), TIMER_WINUI_START);
                        }
                    }
                }
                done(None)
            }
            WM_WINUI_CLOSED => {
                if self.winui.as_ref().is_some_and(|host| host.pid() == wp.0) {
                    self.set_preview_load(None);
                    // SAFETY: 閉じた設定画面の監視を停止する。
                    unsafe {
                        let _ = KillTimer(Some(self.hwnd), TIMER_WINUI_START);
                    }
                    if self.winui.take().is_some_and(|host| !host.ready()) {
                        crate::log_warn!("WinUI startup failed, using Win32 settings");
                        self.winui_unavailable = true;
                        self.open_win32_settings();
                    }
                }
                done(None)
            }
            WM_SETTINGS_CLOSED => {
                if self.settings_win.map(|h| h.0 as usize) == Some(wp.0) {
                    self.settings_win = None;
                    self.set_preview_load(None);
                }
                done(None)
            }
            WM_UI_COMMAND => match wp.0 {
                CMD_PAUSE => {
                    self.toggle_pause();
                    done(None)
                }
                CMD_SETTINGS => {
                    self.open_settings();
                    done(None)
                }
                CMD_CHECK_NOW => {
                    let d = self.start_update_check(true);
                    done(d)
                }
                CMD_ABOUT => done(Some(Deferred::About)),
                CMD_APP_LICENSE => done(Some(Deferred::License(License::App))),
                CMD_AVATARS => done(Some(Deferred::License(License::Avatars))),
                CMD_THIRD_PARTY => done(Some(Deferred::License(License::ThirdParty))),
                CMD_NOTICES => done(Some(Deferred::Notices)),
                CMD_PACK_LICENSE => done(
                    self.packs
                        .get(lp.0 as usize)
                        .and_then(|pack| pack.license.clone())
                        .map(Deferred::PackLicense),
                ),
                CMD_TASKBAR => done(Some(Deferred::OpenUrl("ms-settings:taskbar"))),
                CMD_BOOTH => done(BOOTH_URL.map(Deferred::OpenUrl)),
                CMD_SPONSORS => done(SPONSORS_URL.map(Deferred::OpenUrl)),
                _ => done(None),
            },
            WM_UPDATE => {
                self.update_busy = false;
                self.sync_settings_window();
                // SAFETY: updater::post が投函したポインタ。
                let event = unsafe { updater::take_event(lp) }?;
                let d = match *event {
                    UpdateEvent::Checked { manual, result } => {
                        Deferred::UpdateChecked { manual, result }
                    }
                    UpdateEvent::Downloaded { release, result } => {
                        Deferred::UpdateDownloaded { release, result }
                    }
                };
                done(Some(d))
            }
            WM_TIMER => {
                match wp.0 {
                    TIMER_ANIM => self.on_anim_timer(),
                    TIMER_TRAY_RETRY => self.restore_tray(),
                    TIMER_TRAY_LAYOUT => self.sync_taskbar_avatar(),
                    TIMER_CLIENTS => self.check_clients(),
                    TIMER_SAVE_SIZE => {
                        // SAFETY: スライダー操作が止まった後に解除する。
                        unsafe {
                            let _ = KillTimer(Some(self.hwnd), TIMER_SAVE_SIZE);
                        }
                        self.save_settings();
                    }
                    TIMER_WINUI_START => {
                        // SAFETY: WinUI の起動時にのみ設定したタイマー。
                        unsafe {
                            let _ = KillTimer(Some(self.hwnd), TIMER_WINUI_START);
                        }
                        if let Some(host) = self.winui.as_mut().filter(|host| !host.ready()) {
                            host.cancel_startup();
                            self.winui = None;
                            self.winui_unavailable = true;
                            crate::log_warn!("WinUI startup timeout, using Win32 settings");
                            self.open_win32_settings();
                        }
                    }
                    TIMER_UPDATE_CHECK => {
                        // SAFETY: ワンショットとして停止する。
                        unsafe {
                            let _ = KillTimer(Some(self.hwnd), TIMER_UPDATE_CHECK);
                        }
                        let d = self.start_update_check(false);
                        return done(d);
                    }
                    _ => {}
                }
                done(None)
            }
            WM_COLORS_CHANGED
            | WM_SETTINGCHANGE
            | WM_DISPLAYCHANGE
            | WM_DPICHANGED
            | WM_THEMECHANGED
            | WM_DWMCOLORIZATIONCOLORCHANGED
            | WM_SYSCOLORCHANGE => {
                self.check_environment();
                self.sync_taskbar_avatar();
                None
            }
            WM_POWERBROADCAST => {
                self.on_power(wp, lp);
                Some((LRESULT(1), None))
            }
            WM_QUERYENDSESSION => Some((LRESULT(1), None)),
            // サインアウト・シャットダウンに加え、インストーラー（Restart Manager）からの終了要求でも
            // 設定を保存して終了する（更新時にファイル使用中にならないようにする）。
            WM_ENDSESSION if wp.0 != 0 => done(Some(Deferred::Exit)),
            _ => None,
        }
    }
}

fn show_dialog(spec: &Spec) -> dialogs::Outcome {
    let (lang, colors) = with_app(|app| (app.lang, app.theme.colors))
        .unwrap_or_else(|| (Lang::En, Palette::standard(false, None)));
    dialogs::show(spec, lang, colors)
}

fn show_simple(lang: Lang, heading: &str, content: &str, icon: Icon) {
    show_dialog(&Spec::simple(tr(lang, "app.name"), heading, content, icon));
}

pub(crate) fn welcome_spec(lang: Lang, autostart: bool) -> Spec {
    let mut spec = Spec::simple(
        tr(lang, "firstrun.title"),
        tr(lang, "firstrun.heading"),
        tr(lang, "firstrun.body"),
        Icon::Welcome,
    );
    spec.buttons = vec![(100, tr(lang, "firstrun.open_settings").into())];
    spec.verification = Some((tr(lang, "firstrun.autostart").into(), autostart));
    spec
}

fn first_run_dialog() {
    let Some(spec) = with_app(|a| welcome_spec(a.lang, a.autostart)) else {
        return;
    };
    let out = show_dialog(&spec);
    if out.button == 100 {
        crate::util::open_url("ms-settings:taskbar");
    }
    with_app(|a| {
        if out.verified != a.autostart {
            a.apply_setting(Field::Autostart, out.verified as usize);
        }
        a.settings.first_run_completed = true;
        a.save_settings();
    });
}

pub(crate) fn about_spec(lang: Lang) -> Spec {
    let mut spec = Spec::simple(
        tr(lang, "about.title"),
        &trf(lang, "about.heading", &[natupulse_core::APP_VERSION]),
        tr(lang, "about.body"),
        Icon::App,
    );
    spec.ok_button = false;
    spec.buttons = vec![
        (100, License::App.title(lang).into()),
        (101, License::Avatars.title(lang).into()),
        (102, License::ThirdParty.title(lang).into()),
        (103, tr(lang, "settings.close").into()),
    ];
    if let Some(repo) = updater::repo() {
        spec.links.push((
            "GitHub".into(),
            dialogs::LinkTarget::Web(format!("https://github.com/{repo}")),
        ));
    }
    spec
}

fn about_dialog() -> Option<Deferred> {
    let spec = with_app(|a| about_spec(a.lang))?;
    match show_dialog(&spec).button {
        100 => Some(Deferred::License(License::App)),
        101 => Some(Deferred::License(License::Avatars)),
        102 => Some(Deferred::License(License::ThirdParty)),
        _ => None,
    }
}

fn open_release_page(release: &Release) {
    if let Some(repo) = updater::repo() {
        if release
            .html_url
            .starts_with(&format!("https://github.com/{repo}/"))
        {
            crate::util::open_url(&release.html_url);
        }
    }
}

pub(crate) fn update_spec(lang: Lang, version: &str, body: &str, signer_ready: bool) -> Spec {
    let mut spec = Spec::simple(
        tr(lang, "update.title"),
        &trf(lang, "update.available_heading", &[version]),
        &trf(
            lang,
            if signer_ready {
                "update.available_body"
            } else {
                "update.web_body"
            },
            &[natupulse_core::APP_VERSION],
        ),
        Icon::Update,
    );
    spec.ok_button = false;
    if signer_ready {
        spec.buttons.push((100, tr(lang, "update.install").into()));
    }
    spec.buttons
        .push((101, tr(lang, "update.open_page").into()));
    spec.buttons.push((102, tr(lang, "update.skip").into()));
    spec.buttons.push((103, tr(lang, "update.later").into()));
    let notes = natupulse_core::update::truncate_notes(body, 2000);
    if !notes.trim().is_empty() {
        spec.expanded = Some((tr(lang, "update.notes").into(), notes));
    }
    spec
}

fn update_checked(manual: bool, result: Result<Option<Release>, String>) -> Option<Deferred> {
    let (lang, skipped) = with_app(|a| (a.lang, a.settings.skipped_version.clone()))?;
    let release = match result {
        Ok(Some(r)) => r,
        Ok(None) => {
            if manual {
                show_simple(
                    lang,
                    tr(lang, "update.title"),
                    &trf(lang, "update.up_to_date", &[natupulse_core::APP_VERSION]),
                    Icon::Info,
                );
            }
            return None;
        }
        Err(e) => {
            crate::log_warn!("update check failed: {e}");
            if manual {
                show_simple(
                    lang,
                    tr(lang, "update.title"),
                    &trf(lang, "update.check_failed", &[&e]),
                    Icon::Warning,
                );
            }
            return None;
        }
    };
    let version = release
        .version()
        .map(|v| v.to_string())
        .unwrap_or_else(|| release.tag_name.clone());
    if !manual && skipped.as_deref() == Some(version.as_str()) {
        return None;
    }
    let signer_ready = updater::signer_subject().is_some();
    let spec = update_spec(
        lang,
        &version,
        release.body.as_deref().unwrap_or_default(),
        signer_ready,
    );
    match show_dialog(&spec).button {
        100 => {
            with_app(|a| {
                a.update_busy = true;
                a.sync_settings_window();
                updater::spawn_download(
                    a.hwnd,
                    WM_UPDATE,
                    release,
                    paths::get().updates_dir.clone(),
                );
            });
        }
        101 => open_release_page(&release),
        102 => {
            with_app(|a| {
                a.settings.skipped_version = Some(version);
                a.save_settings();
            });
        }
        _ => {}
    }
    None
}

fn update_downloaded(release: Release, result: Result<PathBuf, VerifyFailure>) -> Option<Deferred> {
    let lang = with_app(|a| a.lang)?;
    match result {
        Ok(path) => {
            if updater::launch_installer(&path) {
                crate::log_info!("launched installer {}", path.display());
                return Some(Deferred::Exit);
            }
            show_simple(
                lang,
                tr(lang, "update.title"),
                tr(lang, "update.launch_failed"),
                Icon::Warning,
            );
        }
        Err(reason) => {
            crate::log_warn!("update verification failed: {reason:?}");
            let mut spec = Spec::simple(
                tr(lang, "update.title"),
                tr(lang, "update.title"),
                &trf(
                    lang,
                    "update.verify_failed",
                    &[tr(lang, reason.message_key())],
                ),
                Icon::Warning,
            );
            spec.buttons = vec![(101, tr(lang, "update.open_page").into())];
            if show_dialog(&spec).button == 101 {
                open_release_page(&release);
            }
        }
    }
    None
}

/// 借用を解放した状態で実行する。結果として次の処理が生じれば続けて実行する。
fn run_deferred(hwnd: HWND, first: Deferred) {
    let mut next = Some(first);
    while let Some(d) = next.take() {
        next = match d {
            Deferred::Menu { owner, x, y } => {
                let Some(model) = with_app(|a| a.menu_model()) else {
                    return;
                };
                let cmd = menu::show(owner, &model, x, y);
                with_app(|a| a.on_menu_command(cmd)).flatten()
            }
            Deferred::OpenUrl(url) => {
                crate::util::open_url(url);
                None
            }
            Deferred::FirstRun => {
                first_run_dialog();
                None
            }
            Deferred::About => about_dialog(),
            Deferred::Notices => {
                crate::util::open_file(&paths::get().docs_dir.join("THIRD_PARTY_NOTICES.md"));
                None
            }
            Deferred::PackLicense(path) => {
                crate::util::open_file(&path);
                None
            }
            Deferred::License(page) => {
                let Some(spec) = with_app(|a| page.dialog(a.lang, &a.packs)) else {
                    return;
                };
                (show_dialog(&spec).button == 100).then_some(Deferred::Notices)
            }
            Deferred::UpdateChecked { manual, result } => update_checked(manual, result),
            Deferred::UpdateDownloaded { release, result } => update_downloaded(release, result),
            Deferred::Message {
                heading,
                content,
                icon,
            } => {
                if let Some(lang) = with_app(|a| a.lang) {
                    show_simple(lang, &heading, &content, icon);
                }
                None
            }
            Deferred::Exit => {
                with_app(|a| a.shutdown());
                // SAFETY: メインウィンドウを破棄し、WM_DESTROY で終了する。
                unsafe {
                    let _ = DestroyWindow(hwnd);
                }
                None
            }
        };
    }
}

extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if matches!(msg, WM_MEASUREITEM | WM_DRAWITEM) {
        // SAFETY: Windows のメニュー描画メッセージをそのまま渡す。
        if let Some(result) = unsafe { menu::handle(msg, lp) } {
            return result;
        }
    }
    if msg == WM_DESTROY {
        // SAFETY: メッセージループを終了する。
        unsafe { PostQuitMessage(0) };
        return LRESULT(0);
    }
    match with_app(|app| app.handle(msg, wp, lp)).flatten() {
        Some((result, deferred)) => {
            if let Some(d) = deferred {
                run_deferred(hwnd, d);
            }
            result
        }
        // SAFETY: 既定の処理。
        None => unsafe { DefWindowProcW(hwnd, msg, wp, lp) },
    }
}

pub fn run(autostarted: bool, open_settings: bool) -> Result<(), String> {
    let started = Instant::now();
    // SAFETY: UI スレッドで WinRT (UISettings) と COM (WIC) を STA で初期化する。
    unsafe { RoInitialize(RO_INIT_SINGLETHREADED) }.map_err(|e| e.to_string())?;
    struct Apartment;
    impl Drop for Apartment {
        fn drop(&mut self) {
            // SAFETY: 初期化したスレッドで、ウィンドウと購読を破棄してから終了する。
            unsafe { RoUninitialize() };
        }
    }
    let _apartment = Apartment;
    // SAFETY: ウィンドウクラスの登録と非表示ウィンドウの作成。
    let hwnd = unsafe {
        let hinst = GetModuleHandleW(None).map_err(|e| e.to_string())?;
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            lpfnWndProc: Some(wndproc),
            hInstance: hinst.into(),
            lpszClassName: MAIN_CLASS,
            ..Default::default()
        };
        if RegisterClassExW(&wc) == 0 {
            return Err("RegisterClassExW failed".into());
        }
        CreateWindowExW(
            WS_EX_TOOLWINDOW,
            MAIN_CLASS,
            w!("natuPulse"),
            WS_POPUP,
            0,
            0,
            0,
            0,
            None,
            None,
            Some(hinst.into()),
            None,
        )
        .map_err(|e| e.to_string())?
    };

    let app = App::new(hwnd);
    APP.with(|c| *c.borrow_mut() = Some(app));
    let first = with_app(|a| a.start()).flatten();
    crate::log_info!(
        "started in {:?} (autostart: {autostarted})",
        started.elapsed()
    );
    if let Some(d) = first {
        run_deferred(hwnd, d);
    }
    if open_settings {
        with_app(|a| a.open_settings());
    }

    // SAFETY: 標準のメッセージループ。設定画面ではタブ移動のため IsDialogMessage を通す。
    unsafe {
        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).0 > 0 {
            if let Some(panel) = popup::current() {
                if IsDialogMessageW(panel, &msg).as_bool() {
                    continue;
                }
            }
            if let Some(s) = settings_window::current() {
                if IsDialogMessageW(s, &msg).as_bool() {
                    continue;
                }
            }
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }

    if let Some(mut app) = APP.with(|c| c.borrow_mut().take()) {
        app.shutdown();
    }
    crate::log_info!("exited");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panel_groups_each_gpu_with_its_memory_and_respects_disabled_rows() {
        use natupulse_core::metrics::GpuReading;
        let mut settings = Settings {
            all_gpus: true,
            ..Settings::default()
        };
        let snap = Snapshot {
            cpu: Reading::percent(35.),
            gpus: [("GPU A", 4, 50.), ("GPU B", 7, 25.)]
                .map(|(name, luid, percent)| GpuReading {
                    name: name.into(),
                    luid,
                    gpu: Reading::percent(percent),
                    vram: Reading::bytes(luid, 10),
                })
                .to_vec(),
            ..Snapshot::default()
        };
        let mut history = History::default();
        history.record(&snap, Instant::now());
        let display =
            |s: &Settings| popup_rows(s, &snap, &history, Some("CPU model"), Lang::Ja, false);
        let rows = display(&settings);
        assert_eq!(
            rows.iter().map(|r| r.label.as_str()).collect::<Vec<_>>(),
            ["CPU", "GPU 0", "VRAM 0", "GPU 1", "VRAM 1", "RAM"]
        );
        assert_eq!(&rows[0].detail, "CPU model");
        assert_eq!(&rows[3].detail, "GPU B");
        assert_eq!(rows[3].plot.points[0].1, Some([0.25, 0.]));
        assert_eq!(rows[4].fraction, Some(0.7));
        settings.set_measurement(MetricKind::Gpu, false);
        let memory = display(&settings);
        assert_eq!(memory.len(), 4);
        assert_eq!(memory[1].label, "RAM");
        assert!(memory[2].detail.contains("GPU A"));
        assert!(memory[3].detail.contains("GPU B"));
        settings.set_measurement(MetricKind::Vram, false);
        assert_eq!(display(&settings).len(), 2);
    }

    #[test]
    #[ignore = "実機で CPU・GPU 名、各 GPU のグラフ、転送速度を非表示のパネルで確認"]
    fn all_device_panel() {
        let mut monitor = natupulse_monitor::Monitor::new();
        let settings = Settings {
            all_gpus: true,
            enabled_metrics: MetricKind::ALL.to_vec(),
            panel_style: PanelStyle::Graphs,
            ..Settings::default()
        };
        let name = natupulse_monitor::cpu_name();
        let mut history = History::default();
        let mut snapshot = Snapshot::default();
        for _ in 0..8 {
            snapshot = monitor.sample_with_gpus(MetricSet::ALL, None, true);
            history.record(&snapshot, Instant::now());
            std::thread::sleep(Duration::from_millis(250));
        }
        let rows = popup_rows(
            &settings,
            &snapshot,
            &history,
            name.as_deref(),
            Lang::Ja,
            false,
        );
        assert_eq!(rows.len(), 4 + 2 * monitor.adapters().len().max(1));
        for gpu in &snapshot.gpus {
            if gpu.gpu.value().is_some() {
                assert!(rows.iter().any(|r| r.detail == gpu.name));
            }
        }
        for r in &rows {
            eprintln!("{} {} {} {:?}", r.label, r.value, r.detail, r.rates);
        }
        let panel = popup::open(
            HWND::default(),
            None,
            PopupData {
                rows,
                colors: Palette::standard(true, None),
                lang: Lang::Ja,
                pause: Default::default(),
                style: PanelStyle::Graphs,
            },
        )
        .unwrap();
        crate::visual_tests::capture(panel, "all-devices");
        popup::close(panel);
    }

    #[test]
    fn metric_choice_indices_follow_enabled_items() {
        let mut settings = Settings::default();
        for kind in MetricKind::ALL {
            settings.set_measurement(kind, false);
        }
        assert!(metric_choice(&settings, Lang::Ja).items.is_empty());
        settings.set_measurement(MetricKind::Storage, true);
        settings.set_measurement(MetricKind::Network, true);
        let choice = metric_choice(&settings, Lang::Ja);
        assert_eq!(choice.items, ["ネットワーク", "ストレージ"]);
        assert_eq!(choice.selected, 1);
        assert_eq!(
            settings.enabled_metrics[choice.selected],
            MetricKind::Storage
        );
    }

    #[test]
    fn usage_distinguishes_zero_from_missing_or_pending() {
        use natupulse_core::metrics::Unavailable;
        let describe = |v| reading_text(Lang::Ja, MetricKind::Cpu, &v, None);
        assert_eq!(
            describe(Reading::percent(0.0)),
            ("0%".into(), String::new(), Some(0.))
        );
        assert_eq!(describe(Reading::NotSampled).2, None);
        let missing = describe(Reading::Unavailable(Unavailable::CounterUnavailable));
        assert_eq!(missing.0, "—");
        assert_eq!(missing.2, None);
    }

    #[test]
    fn update_actions_fit_the_build_and_do_not_install_by_default() {
        for lang in [Lang::Ja, Lang::En] {
            let web = update_spec(lang, "0.2.0", "", false);
            assert!(web.expanded.is_none());
            assert_eq!(
                web.buttons.iter().map(|b| b.0).collect::<Vec<_>>(),
                [101, 102, 103]
            );
            let signed = update_spec(lang, "0.2.0", "Notes", true);
            assert_eq!(
                signed.buttons.iter().map(|b| b.0).collect::<Vec<_>>(),
                [100, 101, 102, 103]
            );
            assert_eq!(signed.expanded.unwrap().1, "Notes");
            assert_ne!(web.content, signed.content);
            assert!(!signed.ok_button);
        }
    }
}
