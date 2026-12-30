//! natuPulse の計測モジュール。
//!
//! * CPU: PDH `\Processor Information(_Total)\% Processor Utility`（タスクマネージャーと同じ指標）。
//!   取得できない環境では `GetSystemTimes` にフォールバックする。
//! * RAM: `GlobalMemoryStatusEx`。
//! * GPU: PDH `\GPU Engine(*)\Utilization Percentage` をアダプター（LUID）・エンジン単位で合算し、
//!   エンジンごとの最大値を GPU 使用率とする（タスクマネージャーと同じ集計方式）。
//! * VRAM: PDH `\GPU Adapter Memory(*)\Dedicated Usage` と DXGI の `DedicatedVideoMemory`。
//!   共有システムメモリは VRAM に含めない。
//! * NET: IP Helper による物理インターフェイスの合計送受信速度と、リンク速度に対する最大使用率。
//! * DISK: PDH の物理ディスクごとの最大稼働率（100% − アイドル時間）と合計読み書き速度。
//!
//! 計測は呼び出されたときだけ行い、必要な項目のカウンターだけを収集する。

pub mod gpu_parse;

#[cfg(windows)]
mod cpu;
#[cfg(windows)]
mod gpu;
#[cfg(windows)]
mod memory;
#[cfg(windows)]
mod network;
#[cfg(windows)]
mod pdh;
#[cfg(windows)]
mod storage;

#[cfg(windows)]
pub use cpu::cpu_name;
#[cfg(windows)]
pub use gpu::enumerate_adapters;

use natupulse_core::settings::GpuSelector;

/// 専用 VRAM がこれ未満のアダプターは共有メモリ型（主に内蔵 GPU）とみなす。
pub const MIN_DEDICATED_VRAM: u64 = 256 * 1024 * 1024;

/// GPU アダプター情報（DXGI から取得）。
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AdapterInfo {
    /// `(HighPart << 32) | LowPart`
    pub luid: u64,
    pub vendor_id: u32,
    pub device_id: u32,
    pub name: String,
    pub dedicated_bytes: u64,
    pub shared_bytes: u64,
    /// 同じベンダー・デバイス・名称のアダプター内での順番。
    pub ordinal: u32,
}

impl AdapterInfo {
    /// 専用 VRAM を持つか（共有メモリ型 GPU と区別する）。
    pub fn has_dedicated_memory(&self) -> bool {
        self.dedicated_bytes >= MIN_DEDICATED_VRAM
    }

    pub fn selector(&self) -> GpuSelector {
        GpuSelector {
            vendor_id: self.vendor_id,
            device_id: self.device_id,
            name: self.name.clone(),
            ordinal: self.ordinal,
        }
    }

    pub fn matches(&self, sel: &GpuSelector) -> bool {
        self.vendor_id == sel.vendor_id
            && self.device_id == sel.device_id
            && self.name == sel.name
            && self.ordinal == sel.ordinal
    }
}

/// 設定に従って計測対象のアダプターを選ぶ。指定が見つからなければ自動選択。
pub fn select_adapter<'a>(
    adapters: &'a [AdapterInfo],
    selector: Option<&GpuSelector>,
) -> Option<&'a AdapterInfo> {
    if let Some(sel) = selector {
        if let Some(a) = adapters.iter().find(|a| a.matches(sel)) {
            return Some(a);
        }
    }
    adapters.iter().max_by_key(|a| a.dedicated_bytes)
}

#[cfg(windows)]
pub use imp::Monitor;

#[cfg(windows)]
mod imp {
    use natupulse_core::metrics::{
        GpuReading, MetricKind, MetricSet, Reading, Snapshot, Unavailable,
    };
    use natupulse_core::settings::GpuSelector;

    use crate::{
        cpu::CpuSampler, gpu::GpuSampler, memory, network::NetworkSampler, select_adapter,
        storage::StorageSampler, AdapterInfo,
    };

    /// 比率の高い GPU の値を採用する。VRAM のバイト数もその GPU のものを保持する。
    fn keep_peak(peak: &mut Reading, value: &Reading) {
        if matches!(peak, Reading::NotSampled) || value.value() > peak.value() {
            *peak = value.clone();
        }
    }

    /// 計測器。PDH ハンドルを持つため、生成したスレッドでのみ使用すること。
    pub struct Monitor {
        cpu: Option<CpuSampler>,
        gpu: Option<GpuSampler>,
        network: Option<NetworkSampler>,
        storage: Option<StorageSampler>,
        adapters: Vec<AdapterInfo>,
        sequence: u64,
    }

    impl Default for Monitor {
        fn default() -> Self {
            Self::new()
        }
    }

    impl Monitor {
        pub fn new() -> Self {
            Self {
                cpu: None,
                gpu: None,
                network: None,
                storage: None,
                adapters: crate::gpu::enumerate_adapters(),
                sequence: 0,
            }
        }

        pub fn adapters(&self) -> &[AdapterInfo] {
            &self.adapters
        }

        /// GPU 構成の変化（スリープ復帰・ドライバー更新など）に備えて再列挙する。
        pub fn refresh_adapters(&mut self) {
            self.adapters = crate::gpu::enumerate_adapters();
        }

        /// 必要な項目だけを計測する。
        pub fn sample(&mut self, needs: MetricSet, gpu_selector: Option<&GpuSelector>) -> Snapshot {
            self.sample_with_gpus(needs, gpu_selector, false)
        }

        pub fn sample_with_gpus(
            &mut self,
            needs: MetricSet,
            gpu_selector: Option<&GpuSelector>,
            all_gpus: bool,
        ) -> Snapshot {
            self.sequence += 1;
            let mut snap = Snapshot {
                sequence: self.sequence,
                ..Default::default()
            };

            if needs.contains(MetricKind::Cpu) {
                snap.cpu = self.cpu.get_or_insert_with(CpuSampler::new).sample();
            }
            if needs.contains(MetricKind::Ram) {
                snap.ram = memory::sample();
            }
            if needs.contains(MetricKind::Network) {
                (snap.network, snap.network_rates) = self
                    .network
                    .get_or_insert_with(NetworkSampler::default)
                    .sample();
            }
            if needs.contains(MetricKind::Storage) {
                if self.storage.is_none() {
                    self.storage = StorageSampler::open();
                }
                (snap.storage, snap.storage_rates) = self.storage.as_mut().map_or(
                    (Reading::Unavailable(Unavailable::CounterUnavailable), None),
                    StorageSampler::sample,
                );
            }
            if needs.needs_gpu() {
                let adapters = if all_gpus {
                    self.adapters.as_slice()
                } else {
                    select_adapter(&self.adapters, gpu_selector)
                        .map_or(&[][..], std::slice::from_ref)
                };
                if adapters.is_empty() {
                    let r = Reading::Unavailable(Unavailable::NoDevice);
                    if needs.contains(MetricKind::Gpu) {
                        snap.gpu = r.clone();
                    }
                    if needs.contains(MetricKind::Vram) {
                        snap.vram = r;
                    }
                } else {
                    if all_gpus {
                        snap.gpus.reserve(adapters.len());
                    }
                    let sampler = self.gpu.get_or_insert_with(GpuSampler::default);
                    sampler.sample(adapters, needs, |adapter, gpu, vram| {
                        if all_gpus {
                            keep_peak(&mut snap.gpu, &gpu);
                            keep_peak(&mut snap.vram, &vram);
                            snap.gpus.push(GpuReading {
                                luid: adapter.luid,
                                name: adapter.name.clone(),
                                gpu,
                                vram,
                            });
                        } else {
                            snap.gpu_name = Some(adapter.name.clone());
                            snap.gpu = gpu;
                            snap.vram = vram;
                        }
                    });
                }
            }
            snap
        }

        /// パネルの間引きでは前回値を維持し、無効化・一時停止でクエリと前回値を解放する。
        pub fn retain_enabled(&mut self, enabled: MetricSet) {
            if !enabled.contains(MetricKind::Cpu) {
                self.cpu = None;
            }
            if !enabled.contains(MetricKind::Network) {
                self.network = None;
            }
            if !enabled.contains(MetricKind::Storage) {
                self.storage = None;
            }
            if !enabled.needs_gpu() {
                self.release_gpu();
            } else if let Some(gpu) = &mut self.gpu {
                gpu.retain_enabled(enabled);
            }
        }

        pub fn release_gpu(&mut self) {
            self.gpu = None;
        }
    }

    #[test]
    fn peak_compares_percentages_and_ignores_unavailable_devices() {
        let mut peak = Reading::NotSampled;
        keep_peak(&mut peak, &Reading::NotSampled);
        assert_eq!(peak, Reading::NotSampled);
        keep_peak(
            &mut peak,
            &Reading::Unavailable(Unavailable::NoDedicatedMemory),
        );
        assert_eq!(peak, Reading::Unavailable(Unavailable::NoDedicatedMemory));
        keep_peak(&mut peak, &Reading::bytes(500, 1000));
        keep_peak(&mut peak, &Reading::bytes(80, 100));
        keep_peak(
            &mut peak,
            &Reading::Unavailable(Unavailable::CounterUnavailable),
        );
        assert_eq!(peak, Reading::bytes(80, 100));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn adapter(name: &str, dedicated_gib: u64, ordinal: u32) -> AdapterInfo {
        AdapterInfo {
            luid: 1,
            vendor_id: 0x10de,
            device_id: 1,
            name: name.into(),
            dedicated_bytes: dedicated_gib * 1024 * 1024 * 1024,
            shared_bytes: 0,
            ordinal,
        }
    }

    #[test]
    fn auto_selects_largest_dedicated() {
        let list = vec![adapter("iGPU", 0, 0), adapter("dGPU", 16, 0)];
        assert_eq!(select_adapter(&list, None).unwrap().name, "dGPU");
    }

    #[test]
    fn explicit_selection_and_fallback() {
        let list = vec![adapter("A", 8, 0), adapter("A", 8, 1), adapter("B", 16, 0)];
        let sel = list[1].selector();
        assert_eq!(select_adapter(&list, Some(&sel)).unwrap().ordinal, 1);
        let missing = GpuSelector {
            vendor_id: 1,
            device_id: 2,
            name: "gone".into(),
            ordinal: 0,
        };
        assert_eq!(select_adapter(&list, Some(&missing)).unwrap().name, "B");
        assert!(select_adapter(&[], None).is_none());
    }

    #[test]
    fn shared_memory_detection() {
        assert!(!adapter("i", 0, 0).has_dedicated_memory());
        assert!(adapter("d", 8, 0).has_dedicated_memory());
    }
}
