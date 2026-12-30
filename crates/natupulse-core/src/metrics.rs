//! 計測値の型定義。
//!
//! 取得できない値は 0% と区別して [`Reading::Unavailable`] で表す。

use serde::{Deserialize, Serialize};

/// 監視対象の種類。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum MetricKind {
    #[default]
    Cpu,
    Gpu,
    Ram,
    Vram,
    Network,
    Storage,
}

impl MetricKind {
    pub const ALL: [MetricKind; 6] = [
        MetricKind::Cpu,
        MetricKind::Gpu,
        MetricKind::Ram,
        MetricKind::Vram,
        MetricKind::Network,
        MetricKind::Storage,
    ];

    /// 翻訳キー等に使う短い識別子。
    pub fn key(self) -> &'static str {
        match self {
            MetricKind::Cpu => "cpu",
            MetricKind::Gpu => "gpu",
            MetricKind::Ram => "ram",
            MetricKind::Vram => "vram",
            MetricKind::Network => "network",
            MetricKind::Storage => "storage",
        }
    }

    /// 表示用ラベル（言語に依存しない略称）。
    pub fn label(self) -> &'static str {
        match self {
            MetricKind::Cpu => "CPU",
            MetricKind::Gpu => "GPU",
            MetricKind::Ram => "RAM",
            MetricKind::Vram => "VRAM",
            MetricKind::Network => "NET",
            MetricKind::Storage => "DISK",
        }
    }

    fn bit(self) -> u8 {
        match self {
            MetricKind::Cpu => 1,
            MetricKind::Gpu => 2,
            MetricKind::Ram => 4,
            MetricKind::Vram => 8,
            MetricKind::Network => 16,
            MetricKind::Storage => 32,
        }
    }
}

/// 計測が必要な項目の集合。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct MetricSet(u8);

impl MetricSet {
    pub const EMPTY: MetricSet = MetricSet(0);
    pub const ALL: MetricSet = MetricSet((1 << MetricKind::ALL.len()) - 1);

    pub fn only(kind: MetricKind) -> Self {
        MetricSet(kind.bit())
    }
    pub fn insert(&mut self, kind: MetricKind) {
        self.0 |= kind.bit();
    }
    pub fn with(mut self, kind: MetricKind) -> Self {
        self.insert(kind);
        self
    }
    pub fn contains(self, kind: MetricKind) -> bool {
        self.0 & kind.bit() != 0
    }
    pub fn intersection(self, other: Self) -> Self {
        MetricSet(self.0 & other.0)
    }
    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
    /// GPU 系（GPU / VRAM）のいずれかを含むか。
    pub fn needs_gpu(self) -> bool {
        self.contains(MetricKind::Gpu) || self.contains(MetricKind::Vram)
    }
}

/// 取得不可の理由。
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unavailable {
    /// 対象デバイス（GPU）が見つからない。
    NoDevice,
    /// 専用 VRAM を持たない（共有メモリ型 GPU）。
    NoDedicatedMemory,
    /// OS のパフォーマンスカウンターから値を取得できない。
    CounterUnavailable,
}

impl Unavailable {
    /// 翻訳キー。
    pub fn message_key(self) -> &'static str {
        match self {
            Unavailable::NoDevice => "status.no_device",
            Unavailable::NoDedicatedMemory => "status.no_dedicated_vram",
            Unavailable::CounterUnavailable => "status.counter_unavailable",
        }
    }
}

/// 1 項目分の計測結果。
#[derive(Clone, Debug, Default, PartialEq)]
pub enum Reading {
    /// 今回は計測対象外だった（または未計測）。
    #[default]
    NotSampled,
    /// 取得不可（0% とは区別する）。
    Unavailable(Unavailable),
    /// 取得成功。
    Available {
        /// 0.0〜100.0 に正規化済みの使用率。
        percent: f32,
        used_bytes: Option<u64>,
        total_bytes: Option<u64>,
    },
}

impl Reading {
    pub fn percent(percent: f64) -> Self {
        Reading::Available {
            percent: clamp_percent(percent),
            used_bytes: None,
            total_bytes: None,
        }
    }

    pub fn bytes(used: u64, total: u64) -> Self {
        if total == 0 {
            return Reading::Unavailable(Unavailable::CounterUnavailable);
        }
        let used = used.min(total);
        Reading::Available {
            percent: clamp_percent(used as f64 * 100.0 / total as f64),
            used_bytes: Some(used),
            total_bytes: Some(total),
        }
    }

    /// 使用率（取得できていれば）。
    pub fn value(&self) -> Option<f32> {
        match self {
            Reading::Available { percent, .. } => Some(*percent),
            _ => None,
        }
    }
}

/// NaN や範囲外の値を 0〜100 に丸める。
pub fn clamp_percent(v: f64) -> f32 {
    if v.is_nan() {
        0.0
    } else {
        v.clamp(0.0, 100.0) as f32
    }
}

/// 同一区間の転送速度（バイト/秒）。未計測は Snapshot 側で None とする。
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct TransferRates {
    /// ネットワーク受信、またはストレージからの読み込み。
    pub incoming: f64,
    /// ネットワーク送信、またはストレージへの書き込み。
    pub outgoing: f64,
}

/// 複数 GPU の表示用。構成変更時も名前や表示順でなく LUID で各 GPU を識別する。
#[derive(Clone, Debug, PartialEq)]
pub struct GpuReading {
    pub luid: u64,
    pub name: String,
    pub gpu: Reading,
    pub vram: Reading,
}

/// 計測スナップショット。
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Snapshot {
    pub cpu: Reading,
    pub gpu: Reading,
    pub ram: Reading,
    pub vram: Reading,
    pub network: Reading,
    pub storage: Reading,
    pub network_rates: Option<TransferRates>,
    pub storage_rates: Option<TransferRates>,
    /// 計測対象 GPU の表示名。
    pub gpu_name: Option<String>,
    /// 全 GPU 表示時のみ格納。連動用の gpu / vram はそれぞれの使用率の最大値。
    pub gpus: Vec<GpuReading>,
    /// 計測ごとに増える連番。
    pub sequence: u64,
}

impl Snapshot {
    pub fn get(&self, kind: MetricKind) -> &Reading {
        match kind {
            MetricKind::Cpu => &self.cpu,
            MetricKind::Gpu => &self.gpu,
            MetricKind::Ram => &self.ram,
            MetricKind::Vram => &self.vram,
            MetricKind::Network => &self.network,
            MetricKind::Storage => &self.storage,
        }
    }

    pub fn get_mut(&mut self, kind: MetricKind) -> &mut Reading {
        match kind {
            MetricKind::Cpu => &mut self.cpu,
            MetricKind::Gpu => &mut self.gpu,
            MetricKind::Ram => &mut self.ram,
            MetricKind::Vram => &mut self.vram,
            MetricKind::Network => &mut self.network,
            MetricKind::Storage => &mut self.storage,
        }
    }
}

/// バイト数を GB 表記（1 GB = 1024^3 B）に整形する。
pub fn format_gib(bytes: u64) -> String {
    let gib = bytes as f64 / (1024.0 * 1024.0 * 1024.0);
    if gib >= 100.0 {
        format!("{gib:.0}")
    } else {
        format!("{gib:.1}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn metric_set_operations() {
        let mut s = MetricSet::only(MetricKind::Cpu);
        assert!(s.contains(MetricKind::Cpu));
        assert!(!s.needs_gpu());
        s.insert(MetricKind::Vram);
        assert!(s.needs_gpu());
        assert!(MetricSet::ALL.contains(MetricKind::Ram));
        assert!(MetricSet::EMPTY.is_empty());
    }

    #[test]
    fn each_metric_can_be_selected_and_updated_independently() {
        let mut snapshot = Snapshot::default();
        let mut seen = MetricSet::EMPTY;
        for kind in MetricKind::ALL {
            let single = MetricSet::only(kind);
            assert_eq!(MetricSet::ALL.intersection(single), single);
            assert!(seen.intersection(single).is_empty());
            assert_eq!(snapshot.get(kind), &Reading::NotSampled);
            *snapshot.get_mut(kind) = Reading::percent(42.0);
            assert_eq!(snapshot.get(kind).value(), Some(42.0));
            seen.insert(kind);
        }
        assert_eq!(seen, MetricSet::ALL);
    }

    #[test]
    fn reading_bytes_computes_percent_and_clamps() {
        let r = Reading::bytes(512, 1024);
        assert_eq!(r.value(), Some(50.0));
        let r = Reading::bytes(4096, 1024);
        assert_eq!(r.value(), Some(100.0));
        assert_eq!(
            Reading::bytes(1, 0),
            Reading::Unavailable(Unavailable::CounterUnavailable)
        );
    }

    #[test]
    fn unavailable_is_not_zero() {
        let r = Reading::Unavailable(Unavailable::NoDevice);
        assert_eq!(r.value(), None);
        assert_ne!(r, Reading::percent(0.0));
    }

    #[test]
    fn clamp_handles_nan_and_overflow() {
        assert_eq!(clamp_percent(f64::NAN), 0.0);
        assert_eq!(clamp_percent(150.0), 100.0);
        assert_eq!(clamp_percent(-3.0), 0.0);
    }

    #[test]
    fn gib_formatting() {
        assert_eq!(format_gib(16 * 1024 * 1024 * 1024), "16.0");
        assert_eq!(format_gib(128 * 1024 * 1024 * 1024), "128");
    }
}
