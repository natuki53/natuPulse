//! 計測スレッド。
//!
//! アニメーション（UI スレッドのタイマー）とは独立して動き、連動先とパネル用の値を計測して
//! 最新値を共有領域に置き、UI スレッドへ通知する。一時停止中は条件変数で待機し、
//! CPU 時間を消費しない（busy loop・余分なポーリングなし）。

use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use natupulse_core::metrics::{MetricKind, MetricSet, Reading, Snapshot};
use natupulse_core::settings::GpuSelector;
use natupulse_monitor::{AdapterInfo, Monitor};
use windows::Win32::Foundation::{LPARAM, WPARAM};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_MULTITHREADED};
use windows::Win32::System::Threading::{
    GetCurrentThread, SetThreadPriority, THREAD_PRIORITY_BELOW_NORMAL,
};
use windows::Win32::UI::WindowsAndMessaging::PostMessageW;

use crate::util::SendHwnd;

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// 設定で有効な計測の上限。パネル用のバックグラウンド計測にも適用する。
    pub enabled: MetricSet,
    /// 連動先・グラフ・表示中のパネルが毎回必要とする項目。
    pub needs: MetricSet,
    pub gpu: Option<GpuSelector>,
    /// 単体選択と区別し、全アダプターの GPU・VRAM を個別に保持する。
    pub all_gpus: bool,
    /// 計測を止める（一時停止・画面オフ）。
    pub paused: bool,
    pub interval: Duration,
}

impl Config {
    fn stopped(&self) -> bool {
        self.paused || self.enabled.is_empty()
    }
}

struct Control {
    config: Config,
    exit: bool,
    /// 設定変更などで即時に計測し直す。
    wake: bool,
    refresh_adapters: bool,
}

struct Shared {
    control: Mutex<Control>,
    cv: Condvar,
    latest: Mutex<Option<Snapshot>>,
    adapters: Mutex<Option<Vec<AdapterInfo>>>,
}

pub struct Worker {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Worker {
    /// `metrics_msg` は計測完了、`adapters_msg` は GPU 一覧更新の通知メッセージ。
    pub fn start(hwnd: SendHwnd, metrics_msg: u32, adapters_msg: u32, config: Config) -> Worker {
        let shared = Arc::new(Shared {
            control: Mutex::new(Control {
                config,
                exit: false,
                wake: false,
                refresh_adapters: false,
            }),
            cv: Condvar::new(),
            latest: Mutex::new(None),
            adapters: Mutex::new(None),
        });
        let s = shared.clone();
        let thread = std::thread::Builder::new()
            .name("natupulse-monitor".into())
            .stack_size(256 * 1024)
            .spawn(move || run(s, hwnd, metrics_msg, adapters_msg))
            .ok();
        Worker { shared, thread }
    }

    pub fn configure(&self, config: Config) {
        let mut c = self
            .shared
            .control
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        if c.config != config {
            if c.config.needs != config.needs
                || c.config.gpu != config.gpu
                || c.config.all_gpus != config.all_gpus
                || c.config.enabled != config.enabled
                || c.config.paused != config.paused
            {
                // すでに投函された通知でも、変更前の計測値を返さない。
                self.shared
                    .latest
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
            }
            c.config = config;
            c.wake = true;
            self.shared.cv.notify_one();
        }
    }

    pub fn refresh_adapters(&self) {
        let mut c = self
            .shared
            .control
            .lock()
            .unwrap_or_else(|e| e.into_inner());
        c.refresh_adapters = true;
        c.wake = true;
        self.shared.cv.notify_one();
    }

    pub fn take_snapshot(&self) -> Option<Snapshot> {
        self.shared
            .latest
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub fn take_adapters(&self) -> Option<Vec<AdapterInfo>> {
        self.shared
            .adapters
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .take()
    }

    pub fn stop(&mut self) {
        {
            let mut c = self
                .shared
                .control
                .lock()
                .unwrap_or_else(|e| e.into_inner());
            c.exit = true;
            self.shared.cv.notify_one();
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop();
    }
}

/// パネルを閉じた後は、連動先の計測タイミングを使って低頻度で値を更新する。
/// 前回の値はメモリ上の 1 件だけ。デバイス変更・休止をまたいで再利用しない。
const PANEL_INTERVAL: Duration = Duration::from_secs(5);
const PRIME_INTERVAL: Duration = Duration::from_millis(250);

struct PanelSamples {
    enabled: MetricSet,
    latest: Snapshot,
    full_at: Option<Instant>,
    priming: bool,
}

impl PanelSamples {
    fn new(enabled: MetricSet) -> Self {
        Self {
            enabled,
            latest: Snapshot::default(),
            full_at: None,
            priming: false,
        }
    }

    fn needs(&self, active: MetricSet, now: Instant) -> MetricSet {
        if self
            .full_at
            .is_none_or(|at| now.duration_since(at) >= PANEL_INTERVAL)
        {
            self.enabled
        } else {
            active.intersection(self.enabled)
        }
    }

    fn record(&mut self, mut sample: Snapshot, needs: MetricSet, now: Instant) {
        // 計測対象外の値だけを補う。取得失敗や実測の 0% は必ず今回の値を反映する。
        let mut pending = false;
        let mut merge = |kind, value: &mut Reading, previous: Option<&Reading>| {
            if !self.enabled.contains(kind) {
                *value = Reading::NotSampled;
            } else if !needs.contains(kind) {
                *value = previous.cloned().unwrap_or_default();
            } else if matches!(value, Reading::NotSampled) {
                pending = true;
            }
        };
        for kind in MetricKind::ALL {
            merge(kind, sample.get_mut(kind), Some(self.latest.get(kind)));
        }
        if !self.enabled.needs_gpu() {
            sample.gpu_name = None;
            sample.gpus.clear();
        } else if !needs.needs_gpu() {
            sample.gpu_name = self.latest.gpu_name.take();
            sample.gpus = std::mem::take(&mut self.latest.gpus);
        } else {
            // GPU と VRAM の片方だけを間引いた場合、同名の機器も LUID で区別する。
            let partial = [MetricKind::Gpu, MetricKind::Vram]
                .into_iter()
                .any(|kind| self.enabled.contains(kind) && !needs.contains(kind));
            for adapter in &mut sample.gpus {
                let last = if partial {
                    self.latest.gpus.iter().find(|old| old.luid == adapter.luid)
                } else {
                    None
                };
                merge(MetricKind::Gpu, &mut adapter.gpu, last.map(|a| &a.gpu));
                merge(MetricKind::Vram, &mut adapter.vram, last.map(|a| &a.vram));
            }
        }
        // 速度も使用率と同じ区間の値を使う。欠測した場合は古い値で補わない。
        for (kind, rates, last) in [
            (
                MetricKind::Network,
                &mut sample.network_rates,
                self.latest.network_rates,
            ),
            (
                MetricKind::Storage,
                &mut sample.storage_rates,
                self.latest.storage_rates,
            ),
        ] {
            if !self.enabled.contains(kind) {
                *rates = None;
            } else if !needs.contains(kind) {
                *rates = last;
            }
        }
        // レートカウンターの 2 点目を早く集める。未計測が続いても短周期で回し続けない。
        self.priming = pending && self.full_at.is_none() && !self.priming;
        if needs == self.enabled && !self.priming {
            self.full_at = Some(now);
        }
        self.latest = sample;
    }
}

fn run(shared: Arc<Shared>, hwnd: SendHwnd, metrics_msg: u32, adapters_msg: u32) {
    // SAFETY: 計測スレッド自身だけを通常より低くする。変更できない場合も計測は継続する。
    if unsafe { SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_BELOW_NORMAL) }.is_err() {
        crate::log_warn!("could not lower monitor thread priority");
    }
    // DXGI は COM を要求しないが、PDH のプロバイダーに備えて MTA を初期化しておく。
    // SAFETY: このスレッド専用の COM 初期化。
    let com = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.is_ok();
    let mut monitor = Monitor::new();
    let mut panel = PanelSamples::new(MetricSet::EMPTY);
    let mut gpu = None;
    let mut all_gpus = false;
    publish_adapters(&shared, &monitor, hwnd, adapters_msg);

    loop {
        let (config, refresh) = {
            let mut c = shared.control.lock().unwrap_or_else(|e| e.into_inner());
            while !c.exit && c.config.stopped() && !c.refresh_adapters && !c.wake {
                c = shared.cv.wait(c).unwrap_or_else(|e| e.into_inner());
            }
            if c.exit {
                break;
            }
            c.wake = false;
            let refresh = std::mem::take(&mut c.refresh_adapters);
            (c.config.clone(), refresh)
        };
        if refresh {
            let before = monitor.adapters().to_vec();
            monitor.refresh_adapters();
            if monitor.adapters() != before {
                panel = PanelSamples::new(config.enabled);
                shared
                    .latest
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .take();
                monitor.release_gpu();
            }
            publish_adapters(&shared, &monitor, hwnd, adapters_msg);
        }
        if config.stopped() {
            panel = PanelSamples::new(MetricSet::EMPTY);
            monitor.retain_enabled(MetricSet::EMPTY);
            continue;
        }
        if gpu != config.gpu || all_gpus != config.all_gpus || panel.enabled != config.enabled {
            gpu = config.gpu.clone();
            all_gpus = config.all_gpus;
            panel = PanelSamples::new(config.enabled);
        }
        monitor.retain_enabled(config.enabled);
        let mut interval = config.interval;
        let now = Instant::now();
        let needs = panel.needs(config.needs, now);
        if !needs.is_empty() {
            let snap = monitor.sample_with_gpus(needs, config.gpu.as_ref(), config.all_gpus);
            panel.record(snap, needs, now);
            if panel.priming {
                interval = interval.min(PRIME_INTERVAL);
            }
            let c = shared.control.lock().unwrap_or_else(|e| e.into_inner());
            if c.exit || c.wake || c.config != config {
                continue;
            }
            *shared.latest.lock().unwrap_or_else(|e| e.into_inner()) = Some(panel.latest.clone());
            drop(c);
            // SAFETY: UI スレッドのウィンドウへ通知を投函するだけ。
            unsafe {
                let _ = PostMessageW(Some(hwnd.get()), metrics_msg, WPARAM(0), LPARAM(0));
            }
        }
        // 次の計測まで待つ。設定変更・終了要求で即座に起きる。
        let c = shared.control.lock().unwrap_or_else(|e| e.into_inner());
        if !c.exit && !c.wake {
            let _ = shared
                .cv
                .wait_timeout_while(c, interval, |c| !c.exit && !c.wake);
        }
    }
    drop(monitor);
    if com {
        // SAFETY: 成功した CoInitializeEx と対になる。
        unsafe { CoUninitialize() };
    }
}

fn publish_adapters(shared: &Shared, monitor: &Monitor, hwnd: SendHwnd, msg: u32) {
    *shared.adapters.lock().unwrap_or_else(|e| e.into_inner()) = Some(monitor.adapters().to_vec());
    // SAFETY: 通知の投函のみ。
    unsafe {
        let _ = PostMessageW(Some(hwnd.get()), msg, WPARAM(0), LPARAM(0));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use natupulse_core::metrics::{GpuReading, Unavailable};

    #[test]
    #[ignore = "実際の Windows の GPU とバックグラウンド計測を検証する"]
    fn gpu_readings_survive_real_panel_cycles() {
        use windows::core::w;
        use windows::Win32::UI::WindowsAndMessaging::*;
        // SAFETY: アプリのウィンドウやユーザー設定には触れず、ワーカー通知の受信先を作る。
        let sink = unsafe {
            CreateWindowExW(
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
            .unwrap()
        };
        let mut config = Config {
            enabled: MetricSet::ALL,
            needs: MetricSet::only(MetricKind::Cpu),
            gpu: None,
            all_gpus: false,
            paused: false,
            interval: Duration::from_secs(1),
        };
        let mut worker = Worker::start(SendHwnd::new(sink), WM_APP + 2, WM_APP + 3, config.clone());
        let next = |w: &Worker| {
            let t = Instant::now();
            loop {
                if let Some(s) = w.take_snapshot() {
                    return s;
                }
                assert!(t.elapsed() < Duration::from_secs(10), "計測がタイムアウト");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let mut sample = next(&worker);
        // SAFETY: 実行中のワーカーが所有する有効なスレッドハンドルを参照する。
        use std::os::windows::io::AsRawHandle;
        use windows::Win32::Foundation::HANDLE;
        use windows::Win32::System::Threading::GetThreadPriority;
        let handle = HANDLE(worker.thread.as_ref().unwrap().as_raw_handle());
        assert_eq!(
            unsafe { GetThreadPriority(handle) },
            THREAD_PRIORITY_BELOW_NORMAL.0
        );
        if sample.gpu == Reading::NotSampled {
            sample = next(&worker);
        }
        assert_ne!(sample.gpu, Reading::NotSampled);
        let adapters = worker.take_adapters().unwrap();
        let expected = natupulse_monitor::select_adapter(&adapters, None).map(|a| a.name.clone());
        for cycle in 1..=4 {
            for open in [true, false] {
                config.needs = if open {
                    MetricSet::ALL
                } else {
                    MetricSet::only(MetricKind::Cpu)
                };
                let start = Instant::now();
                worker.configure(config.clone());
                let next_sample = next(&worker);
                assert!(next_sample.sequence > sample.sequence);
                assert_eq!(next_sample.gpu_name, expected);
                assert_ne!(next_sample.gpu, Reading::NotSampled);
                if sample.gpu.value().is_some() {
                    assert!(next_sample.gpu.value().is_some());
                }
                println!(
                    "cycle={cycle} open={open} GPU={:?} elapsed={:?}",
                    next_sample.gpu.value(),
                    start.elapsed()
                );
                sample = next_sample;
                if !open {
                    let steady = next(&worker);
                    assert_eq!(steady.gpu, sample.gpu);
                    assert_eq!(steady.gpu_name, sample.gpu_name);
                    sample = steady;
                }
            }
        }
        for a in &adapters {
            config.gpu = Some(a.selector());
            worker.configure(config.clone());
            let s = next(&worker);
            assert_eq!(s.gpu_name.as_deref(), Some(a.name.as_str()));
            assert!(s.gpus.is_empty());
            println!("switch {}: {:?}", a.name, s.gpu.value());
        }
        // パネルを閉じたまま全 GPU に切り替える。次の全項目計測を待たずに個別値が揃う。
        config.gpu = None;
        config.all_gpus = true;
        worker.configure(config.clone());
        let mut all = next(&worker);
        if MetricKind::ALL
            .into_iter()
            .any(|kind| *all.get(kind) == Reading::NotSampled)
            || all.gpus.iter().any(|a| a.gpu == Reading::NotSampled)
        {
            all = next(&worker);
        }
        assert_eq!(all.gpu_name, None);
        assert_eq!(all.gpus.len(), adapters.len());
        for (reading, adapter) in all.gpus.iter().zip(&adapters) {
            assert_eq!(reading.luid, adapter.luid);
            assert_eq!(reading.name, adapter.name);
            assert_ne!(reading.gpu, Reading::NotSampled);
            assert_ne!(reading.vram, Reading::NotSampled);
            println!(
                "all {}: GPU={:?} VRAM={:?}",
                reading.name, reading.gpu, reading.vram
            );
        }
        let cpu_only = next(&worker);
        assert_eq!(cpu_only.gpus, all.gpus);
        // 自動選択と全 GPU はセレクターが同じ None でも別の表示に戻る。
        config.all_gpus = false;
        worker.configure(config.clone());
        let auto = next(&worker);
        assert!(auto.gpus.is_empty());
        assert_eq!(auto.gpu_name, expected);
        config.paused = true;
        worker.configure(config.clone());
        std::thread::sleep(Duration::from_millis(1200));
        assert!(worker.take_snapshot().is_none());
        config.paused = false;
        worker.configure(config.clone());
        let mut resumed = next(&worker);
        if resumed.gpu == Reading::NotSampled {
            resumed = next(&worker);
        }
        assert_ne!(resumed.gpu, Reading::NotSampled);
        config.enabled = MetricSet::EMPTY;
        config.needs = MetricSet::ALL;
        config.interval = Duration::from_millis(250);
        worker.configure(config.clone());
        std::thread::sleep(Duration::from_millis(500));
        assert!(worker.take_snapshot().is_none());
        config.enabled = MetricSet::only(MetricKind::Network).with(MetricKind::Storage);
        worker.configure(config);
        let first = next(&worker);
        assert_eq!(first.cpu, Reading::NotSampled);
        assert_eq!(first.gpu, Reading::NotSampled);
        assert_eq!(first.gpu_name, None);
        assert!(first.gpus.is_empty());
        assert!(first.network.value().is_none());
        assert!(first.storage.value().is_none());
        let second = next(&worker);
        assert_ne!(second.network, Reading::NotSampled);
        assert_ne!(second.storage, Reading::NotSampled);
        println!(
            "NET={:?} DISK={:?}",
            second.network.value(),
            second.storage.value()
        );
        worker.stop();
        unsafe {
            DestroyWindow(sink).unwrap();
        }
    }

    #[test]
    fn skipped_gpu_and_vram_are_reused_by_adapter_only() {
        let t = Instant::now();
        let gpu = MetricSet::only(MetricKind::Gpu);
        let vram = MetricSet::only(MetricKind::Vram);
        let mut panel = PanelSamples::new(gpu.with(MetricKind::Vram));
        let adapter = |luid, gpu, vram| GpuReading {
            luid,
            name: "Same model".into(),
            gpu,
            vram,
        };
        let sample = |gpus| Snapshot {
            gpu: Reading::percent(80.),
            vram: Reading::percent(70.),
            gpus,
            ..Snapshot::default()
        };
        let full = sample(vec![
            adapter(1, Reading::percent(80.), Reading::percent(40.)),
            adapter(2, Reading::percent(60.), Reading::percent(70.)),
        ]);
        panel.record(full.clone(), panel.enabled, t);
        panel.record(Snapshot::default(), MetricSet::EMPTY, t);
        assert_eq!(panel.latest.gpus, full.gpus);
        let failed = Reading::Unavailable(Unavailable::CounterUnavailable);
        panel.record(
            sample(vec![
                adapter(2, Reading::percent(0.), Reading::NotSampled),
                adapter(1, failed.clone(), Reading::NotSampled),
                adapter(3, Reading::percent(12.), Reading::NotSampled),
            ]),
            gpu,
            t,
        );
        assert_eq!(panel.latest.gpus[0].vram, Reading::percent(70.));
        assert_eq!(panel.latest.gpus[1].vram, Reading::percent(40.));
        assert_eq!(panel.latest.gpus[2].vram, Reading::NotSampled);
        panel.record(
            sample(vec![
                adapter(1, Reading::NotSampled, Reading::percent(10.)),
                adapter(2, Reading::NotSampled, failed.clone()),
            ]),
            vram,
            t,
        );
        assert_eq!(panel.latest.gpus.len(), 2);
        assert_eq!(panel.latest.gpus[0].gpu, failed);
        assert_eq!(panel.latest.gpus[1].gpu, Reading::percent(0.));
        assert_eq!(panel.latest.gpus[1].vram, failed);

        let mut gpu_only = PanelSamples::new(gpu);
        gpu_only.record(full.clone(), gpu, t);
        assert_eq!(gpu_only.latest.gpus[0].vram, Reading::NotSampled);
        let mut disabled = PanelSamples::new(MetricSet::only(MetricKind::Ram));
        disabled.record(full, disabled.enabled, t);
        assert!(disabled.latest.gpus.is_empty());
    }

    #[test]
    fn panel_and_background_respect_every_enabled_combination() {
        let t = Instant::now();
        for mask in 0..(1 << MetricKind::ALL.len()) {
            let mut enabled = MetricSet::EMPTY;
            let mut full = Snapshot::default();
            for (i, kind) in MetricKind::ALL.into_iter().enumerate() {
                if mask & (1 << i) != 0 {
                    enabled.insert(kind);
                }
                *full.get_mut(kind) = Reading::percent(20.);
            }
            let mut panel = PanelSamples::new(enabled);
            assert_eq!(panel.needs(MetricSet::ALL, t), enabled);
            panel.record(full, enabled, t);
            assert!(!panel.priming);
            for kind in MetricKind::ALL {
                assert_eq!(
                    panel.latest.get(kind).value().is_some(),
                    enabled.contains(kind)
                );
                let active = MetricSet::only(kind);
                assert_eq!(panel.needs(active, t), active.intersection(enabled));
                assert_eq!(panel.needs(active, t + PANEL_INTERVAL), enabled);
            }
        }
    }

    #[test]
    fn prime_pending_rate_once_without_gpu() {
        let enabled = MetricSet::only(MetricKind::Network).with(MetricKind::Storage);
        let mut panel = PanelSamples::new(enabled);
        let t = Instant::now();
        for pass in 0..4 {
            panel.record(Snapshot::default(), enabled, t + PRIME_INTERVAL * pass);
            assert_eq!(panel.priming, pass == 0);
        }
    }

    #[test]
    fn throughput_is_reused_only_for_skipped_measurements() {
        use natupulse_core::metrics::TransferRates;
        let t = Instant::now();
        let mut panel = PanelSamples::new(MetricSet::only(MetricKind::Network));
        let rates = Some(TransferRates {
            incoming: 12.0,
            outgoing: 15.0,
        });
        panel.record(
            Snapshot {
                network_rates: rates,
                storage_rates: rates,
                ..Snapshot::default()
            },
            panel.enabled,
            t,
        );
        panel.record(Snapshot::default(), MetricSet::EMPTY, t);
        assert_eq!(panel.latest.network_rates, rates);
        assert_eq!(panel.latest.storage_rates, None);
        panel.record(Snapshot::default(), panel.enabled, t);
        assert_eq!(panel.latest.network_rates, None);
    }

    #[test]
    fn reopening_gets_recent_results_even_between_full_samples() {
        let mut panel = PanelSamples::new(MetricSet::ALL);
        let t = Instant::now();
        let cpu = MetricSet::only(MetricKind::Cpu);
        assert_eq!(panel.needs(cpu, t), MetricSet::ALL);
        // GPU の 1 点目ではまだ間引かない。
        panel.record(Snapshot::default(), MetricSet::ALL, t);
        assert_eq!(panel.needs(cpu, t + PRIME_INTERVAL), MetricSet::ALL);
        let t = t + PRIME_INTERVAL;
        let full = Snapshot {
            cpu: Reading::percent(29.),
            network: Reading::percent(6.),
            storage: Reading::percent(14.),
            gpu: Reading::percent(37.),
            ram: Reading::bytes(1, 3),
            vram: Reading::bytes(100, 120),
            gpu_name: Some("GPU A".into()),
            ..Snapshot::default()
        };
        panel.record(full.clone(), MetricSet::ALL, t);
        let next = t + Duration::from_secs(1);
        assert_eq!(panel.needs(cpu, next), cpu);
        panel.record(
            Snapshot {
                cpu: Reading::percent(5.),
                ..Snapshot::default()
            },
            cpu,
            next,
        );
        assert_eq!(panel.latest.gpu, full.gpu);
        assert_eq!(panel.latest.gpu_name, full.gpu_name);
        assert_eq!(panel.latest.ram, full.ram);
        assert_eq!(panel.latest.vram, full.vram);
        assert_eq!(panel.latest.network, full.network);
        assert_eq!(panel.latest.storage, full.storage);
        assert_eq!(panel.latest.cpu.value(), Some(5.));
        assert_eq!(panel.needs(MetricSet::ALL, next), MetricSet::ALL);
        assert_eq!(panel.needs(cpu, t + PANEL_INTERVAL), MetricSet::ALL);
    }

    #[test]
    fn zeros_and_failures_replace_the_previous_gpu_reading() {
        let enabled = MetricSet::only(MetricKind::Gpu).with(MetricKind::Ram);
        let mut panel = PanelSamples::new(enabled);
        let now = Instant::now();
        for gpu in [
            Reading::percent(93.),
            Reading::percent(0.),
            Reading::Unavailable(Unavailable::NoDevice),
            Reading::Unavailable(Unavailable::CounterUnavailable),
        ] {
            panel.record(
                Snapshot {
                    gpu: gpu.clone(),
                    ram: Reading::percent(55.),
                    ..Snapshot::default()
                },
                enabled,
                now,
            );
            assert_eq!(panel.latest.gpu, gpu);
            assert_eq!(
                panel.needs(MetricSet::only(MetricKind::Ram), now),
                MetricSet::only(MetricKind::Ram)
            );
        }
    }
}
