//! 使用率パネル用の直近 60 秒分の計測値。描画時だけ座標と縦軸の上限を求める。

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use natupulse_core::metrics::{MetricKind, Snapshot};

const WINDOW: Duration = Duration::from_secs(60);
const MAX_SAMPLES: usize = 256;

struct Sample {
    at: Instant,
    values: [Option<[f64; 2]>; MetricKind::ALL.len()],
    // 全 GPU 計測時だけ確保する。表示名は最新の Snapshot に任せる。
    gpus: Box<[GpuSample]>,
}

struct GpuSample {
    luid: u64,
    gpu: Option<f32>,
    vram: Option<f32>,
}

#[derive(Default)]
pub struct History {
    samples: VecDeque<Sample>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plot {
    /// 時間と値は 0〜1。未計測・取得不可の区間では線を切る。
    pub points: Vec<(f32, Option<[f32; 2]>)>,
    /// 使用率は 100%、転送速度は 2 系列共通の上限（バイト/秒）。
    pub ceiling: f64,
}

fn index(kind: MetricKind) -> usize {
    MetricKind::ALL.iter().position(|&k| k == kind).unwrap()
}

fn values(snap: &Snapshot, kind: MetricKind) -> Option<[f64; 2]> {
    let pair = match kind {
        MetricKind::Network => snap.network_rates.map(|v| [v.incoming, v.outgoing]),
        MetricKind::Storage => snap.storage_rates.map(|v| [v.incoming, v.outgoing]),
        _ => snap.get(kind).value().map(|v| [f64::from(v), 0.0]),
    };
    pair.filter(|v| v.iter().all(|x| x.is_finite() && *x >= 0.0))
}

fn rate_ceiling(peak: f64) -> f64 {
    if peak == 0.0 {
        return 1.0;
    }
    let scale = 10_f64.powf(peak.log10().floor());
    [1.0, 2.0, 5.0, 10.0]
        .into_iter()
        .map(|n| n * scale)
        .find(|&n| n >= peak && n.is_finite())
        .unwrap_or(peak)
}

impl History {
    pub fn record(&mut self, snap: &Snapshot, now: Instant) {
        if self.samples.capacity() == 0 {
            self.samples.reserve_exact(MAX_SAMPLES);
        }
        while self.samples.len() >= MAX_SAMPLES
            || self
                .samples
                .front()
                .is_some_and(|s| now.duration_since(s.at) > WINDOW)
        {
            self.samples.pop_front();
        }
        self.samples.push_back(Sample {
            at: now,
            values: MetricKind::ALL.map(|kind| values(snap, kind)),
            gpus: snap
                .gpus
                .iter()
                .map(|adapter| GpuSample {
                    luid: adapter.luid,
                    gpu: adapter.gpu.value(),
                    vram: adapter.vram.value(),
                })
                .collect(),
        });
    }

    pub fn forget(&mut self, kind: MetricKind) {
        let i = index(kind);
        for sample in &mut self.samples {
            sample.values[i] = None;
            if !sample.gpus.is_empty() && matches!(kind, MetricKind::Gpu | MetricKind::Vram) {
                for adapter in &mut sample.gpus {
                    if kind == MetricKind::Gpu {
                        adapter.gpu = None;
                    } else {
                        adapter.vram = None;
                    }
                }
                if sample
                    .gpus
                    .iter()
                    .all(|g| g.gpu.is_none() && g.vram.is_none())
                {
                    sample.gpus = Box::default();
                }
            }
        }
    }

    pub fn plot(&self, kind: MetricKind) -> Plot {
        let i = index(kind);
        let ceiling = match kind {
            MetricKind::Network | MetricKind::Storage => {
                let peak = self
                    .samples
                    .iter()
                    .filter_map(|s| s.values[i])
                    .flatten()
                    .fold(0.0, f64::max);
                rate_ceiling(peak)
            }
            _ => 100.0,
        };
        self.timeline(ceiling, |sample| sample.values[i])
    }

    /// 列挙順が変わっても同じアダプターだけを追い、未検出の期間は空白にする。
    pub fn gpu_plot(&self, kind: MetricKind, luid: u64) -> Plot {
        self.timeline(100., |sample| {
            let adapter = sample.gpus.iter().find(|g| g.luid == luid)?;
            let percent = match kind {
                MetricKind::Gpu => adapter.gpu,
                MetricKind::Vram => adapter.vram,
                _ => None,
            };
            percent
                .filter(|v| v.is_finite() && *v >= 0.)
                .map(|v| [f64::from(v), 0.])
        })
    }

    fn timeline(&self, ceiling: f64, read: impl Fn(&Sample) -> Option<[f64; 2]>) -> Plot {
        let mut points = Vec::with_capacity(self.samples.len());
        if let Some(last) = self.samples.back() {
            for sample in &self.samples {
                let age = last.at.duration_since(sample.at);
                let x = 1.0 - age.as_secs_f32() / WINDOW.as_secs_f32();
                let y = read(sample).map(|pair| pair.map(|v| (v / ceiling).min(1.0) as f32));
                points.push((x, y));
            }
        }
        Plot { points, ceiling }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use natupulse_core::metrics::{GpuReading, Reading, TransferRates, Unavailable};

    #[test]
    fn gpu_history_follows_luid_across_reordering_and_missing_readings() {
        let mut history = History::default();
        let start = Instant::now();
        let first = GpuReading {
            luid: 1,
            name: "GPU".into(),
            gpu: Reading::percent(10.),
            vram: Reading::bytes(3, 4),
        };
        let second = GpuReading {
            luid: (1 << 32) + 1,
            name: "GPU".into(),
            gpu: Reading::percent(0.),
            vram: Reading::Unavailable(Unavailable::NoDedicatedMemory),
        };
        let other = second.luid;
        let mut snap = Snapshot {
            gpus: vec![first, second],
            ..Default::default()
        };
        history.record(&snap, start);
        snap.gpus.reverse();
        snap.gpus[1].gpu = Reading::NotSampled;
        history.record(&snap, start + Duration::from_secs(30));
        snap.gpus.remove(0);
        snap.gpus[0].gpu = Reading::percent(40.);
        history.record(&snap, start + WINDOW);
        assert_eq!(
            history.gpu_plot(MetricKind::Gpu, 1).points,
            [(0., Some([0.1, 0.])), (0.5, None), (1., Some([0.4, 0.]))]
        );
        assert_eq!(
            history.gpu_plot(MetricKind::Gpu, other).points,
            [(0., Some([0., 0.])), (0.5, Some([0., 0.])), (1., None)]
        );
        let vram = history.gpu_plot(MetricKind::Vram, 1);
        assert_eq!(vram.points[1].1, Some([0.75, 0.]));
        assert_eq!(history.gpu_plot(MetricKind::Vram, other).points[1].1, None);
        history.forget(MetricKind::Gpu);
        assert_eq!(history.gpu_plot(MetricKind::Vram, 1), vram);
        assert_eq!(history.gpu_plot(MetricKind::Gpu, 1).points[0].1, None);
        history.forget(MetricKind::Vram);
        assert!(history.samples.iter().all(|s| s.gpus.is_empty()));
    }

    #[test]
    fn per_gpu_history_expires_together_with_the_snapshot() {
        let mut history = History::default();
        let start = Instant::now();
        let snap = Snapshot {
            gpus: vec![GpuReading {
                luid: 5,
                name: "GPU".into(),
                gpu: Reading::percent(80.),
                vram: Reading::percent(20.),
            }],
            ..Default::default()
        };
        history.record(&snap, start);
        history.record(
            &Snapshot::default(),
            start + WINDOW + Duration::from_millis(1),
        );
        assert_eq!(history.gpu_plot(MetricKind::Gpu, 5).points, [(1., None)]);
        assert!(history.samples.iter().all(|s| s.gpus.is_empty()));
    }

    #[test]
    fn time_axis_keeps_exactly_one_minute_and_preserves_gaps() {
        let mut history = History::default();
        let start = Instant::now();
        let mut snap = Snapshot {
            cpu: Reading::percent(0.0),
            ..Default::default()
        };
        history.record(&snap, start);
        snap.cpu = Reading::NotSampled;
        history.record(&snap, start + Duration::from_secs(15));
        snap.cpu = Reading::percent(40.0);
        history.record(&snap, start + WINDOW);
        let plot = history.plot(MetricKind::Cpu);
        assert_eq!(plot.ceiling, 100.0);
        assert_eq!(
            plot.points,
            [
                (0.0, Some([0.0, 0.0])),
                (0.25, None),
                (1.0, Some([0.4, 0.0]))
            ]
        );
        history.record(&snap, start + WINDOW + Duration::from_millis(1));
        assert_eq!(history.plot(MetricKind::Cpu).points[0].1, None);
    }

    #[test]
    fn rate_channels_share_a_scale_and_forgetting_is_per_metric() {
        let mut history = History::default();
        let start = Instant::now();
        let mut snap = Snapshot {
            network_rates: Some(TransferRates {
                incoming: 120.,
                outgoing: 250.,
            }),
            storage_rates: Some(TransferRates {
                incoming: 2_000.,
                outgoing: 300.,
            }),
            ..Default::default()
        };
        history.record(&snap, start);
        snap.network_rates = None;
        history.record(&snap, start + Duration::from_secs(30));
        let plot = history.plot(MetricKind::Network);
        assert_eq!(plot.ceiling, 500.);
        assert_eq!(plot.points, [(0.5, Some([0.24, 0.5])), (1.0, None)]);
        let disk = history.plot(MetricKind::Storage);
        assert_eq!(disk.ceiling, 2_000.);
        assert_eq!(disk.points[1].1, Some([1., 0.15]));
        history.forget(MetricKind::Network);
        assert_eq!(history.plot(MetricKind::Storage), disk);
        let cleared = history.plot(MetricKind::Network);
        assert_eq!(cleared.ceiling, 1.);
        assert!(cleared.points.iter().all(|(_, y)| y.is_none()));
    }

    #[test]
    fn bursts_cannot_grow_the_buffer_and_expired_spikes_leave_the_scale() {
        let mut history = History::default();
        let start = Instant::now();
        let mut snap = Snapshot {
            network_rates: Some(TransferRates {
                incoming: 9999.,
                outgoing: 0.,
            }),
            ..Default::default()
        };
        history.record(&snap, start);
        assert_eq!(history.plot(MetricKind::Network).ceiling, 10_000.);
        let capacity = history.samples.capacity();
        snap.network_rates = Some(TransferRates {
            incoming: 11.,
            outgoing: 0.,
        });
        for i in 1..=MAX_SAMPLES {
            history.record(&snap, start + Duration::from_millis(i as u64));
        }
        assert_eq!(history.samples.capacity(), capacity);
        let plot = history.plot(MetricKind::Network);
        assert_eq!(plot.points.len(), MAX_SAMPLES);
        assert_eq!(plot.ceiling, 20.);
    }
}
