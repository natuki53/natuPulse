//! GPU 使用率と専用 VRAM。

use natupulse_core::metrics::{MetricKind, MetricSet, Reading, Unavailable};
use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, IDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE,
};

use crate::gpu_parse::{luid_to_u64, Totals};
use crate::pdh::{Counter, Query};
use crate::AdapterInfo;

const MICROSOFT_VENDOR: u32 = 0x1414;
const BASIC_RENDER_DEVICE: u32 = 0x008c;

/// DXGI でハードウェアアダプターを列挙する。ファクトリーは列挙後すぐに解放する。
pub fn enumerate_adapters() -> Vec<AdapterInfo> {
    let mut list: Vec<AdapterInfo> = Vec::new();
    // SAFETY: COM 初期化を必要としない DXGI のファクトリー生成。
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else {
        return list;
    };
    let mut index = 0;
    // SAFETY: EnumAdapters1 は範囲外で DXGI_ERROR_NOT_FOUND を返す。
    while let Ok(adapter) = unsafe { factory.EnumAdapters1(index) } {
        index += 1;
        let Ok(desc) = (unsafe { adapter.GetDesc1() }) else {
            continue;
        };
        if desc.Flags & (DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32) != 0
            || (desc.VendorId == MICROSOFT_VENDOR && desc.DeviceId == BASIC_RENDER_DEVICE)
        {
            continue;
        }
        let luid = luid_to_u64(desc.AdapterLuid.HighPart, desc.AdapterLuid.LowPart);
        if list.iter().any(|a| a.luid == luid) {
            continue;
        }
        let len = desc
            .Description
            .iter()
            .position(|&c| c == 0)
            .unwrap_or(desc.Description.len());
        let name = String::from_utf16_lossy(&desc.Description[..len])
            .trim()
            .to_string();
        let ordinal = list
            .iter()
            .filter(|a| {
                a.vendor_id == desc.VendorId && a.device_id == desc.DeviceId && a.name == name
            })
            .count() as u32;
        list.push(AdapterInfo {
            luid,
            vendor_id: desc.VendorId,
            device_id: desc.DeviceId,
            name,
            dedicated_bytes: desc.DedicatedVideoMemory as u64,
            shared_bytes: desc.SharedSystemMemory as u64,
            ordinal,
        });
    }
    list
}

struct Pdh {
    // Counter はクエリより先に drop される必要がある（宣言順）。
    counter: Counter,
    query: Query,
    primed: bool,
}

impl Pdh {
    fn open(path: &str) -> Option<Pdh> {
        let query = Query::open()?;
        let counter = query.add(path)?;
        Some(Pdh {
            counter,
            query,
            primed: false,
        })
    }
}

#[derive(Default)]
pub struct GpuSampler {
    engine: Option<Pdh>,
    memory: Option<Pdh>,
    buffer: Vec<u64>,
    totals: Totals,
}

impl GpuSampler {
    pub fn retain_enabled(&mut self, enabled: MetricSet) {
        if !enabled.contains(MetricKind::Gpu) {
            self.engine = None;
        }
        if !enabled.contains(MetricKind::Vram) {
            self.memory = None;
        }
    }

    /// カウンターごとに全インスタンスを一度だけ読み、同一区間の結果を各 GPU に配る。
    pub fn sample(
        &mut self,
        adapters: &[AdapterInfo],
        needs: MetricSet,
        mut emit: impl FnMut(&AdapterInfo, Reading, Reading),
    ) {
        self.totals.clear();
        // PDH からは全 GPU の値が届く。単一 GPU 表示なら別の LUID は集計前に除く。
        let selected = match adapters {
            [adapter] => Some(adapter.luid),
            _ => None,
        };
        let engine_default = if needs.contains(MetricKind::Gpu) {
            self.collect_engines(selected)
        } else {
            Reading::NotSampled
        };
        if needs.contains(MetricKind::Vram)
            && adapters.iter().any(AdapterInfo::has_dedicated_memory)
        {
            self.collect_memory(selected);
        }
        for adapter in adapters {
            let gpu = self
                .totals
                .usage(adapter.luid)
                .map_or_else(|| engine_default.clone(), Reading::percent);
            let vram = if !needs.contains(MetricKind::Vram) {
                Reading::NotSampled
            } else if !adapter.has_dedicated_memory() {
                Reading::Unavailable(Unavailable::NoDedicatedMemory)
            } else if let Some(used) = self.totals.used_bytes(adapter.luid) {
                Reading::bytes(used, adapter.dedicated_bytes)
            } else {
                Reading::Unavailable(Unavailable::CounterUnavailable)
            };
            emit(adapter, gpu, vram);
        }
    }

    fn collect_engines(&mut self, selected: Option<u64>) -> Reading {
        if self.engine.is_none() {
            self.engine = Pdh::open(r"\GPU Engine(*)\Utilization Percentage");
        }
        let Some(pdh) = &mut self.engine else {
            return Reading::Unavailable(Unavailable::CounterUnavailable);
        };
        if !pdh.query.collect() {
            return Reading::Unavailable(Unavailable::CounterUnavailable);
        }
        if !pdh.primed {
            // 使用率はレートカウンターのため 2 回目の収集から有効。
            pdh.primed = true;
            return Reading::NotSampled;
        }
        pdh.counter
            .for_each_active_engine(&mut self.buffer, |name, v| {
                self.totals.add_engine_wide(name, v, selected);
            });
        // インスタンスが 0 件のときも失敗が返る。該当プロセスが無い GPU は 0% とみなす。
        Reading::percent(0.0)
    }

    fn collect_memory(&mut self, selected: Option<u64>) {
        if self.memory.is_none() {
            self.memory = Pdh::open(r"\GPU Adapter Memory(*)\Dedicated Usage");
        }
        let Some(pdh) = &mut self.memory else {
            return;
        };
        if !pdh.query.collect() {
            return;
        }
        pdh.counter.for_each_large(&mut self.buffer, |name, v| {
            self.totals.add_memory_wide(name, v, selected);
        });
    }
}
