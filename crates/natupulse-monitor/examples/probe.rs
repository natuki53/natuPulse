//! 計測の動作確認用：`cargo run -p natupulse-monitor --example probe -- [回数]`

#[cfg(windows)]
fn main() {
    use natupulse_core::metrics::MetricSet;
    use std::time::{Duration, Instant};

    let count: u32 = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(3);
    let t = Instant::now();
    let mut m = natupulse_monitor::Monitor::new();
    println!("init: {:?}", t.elapsed());
    println!("cpu: {:?}", natupulse_monitor::cpu_name());
    for a in m.adapters() {
        println!(
            "adapter: {} vendor={:04x} device={:04x} luid={:#x} dedicated={}MiB shared={}MiB dedicated_vram={}",
            a.name,
            a.vendor_id,
            a.device_id,
            a.luid,
            a.dedicated_bytes >> 20,
            a.shared_bytes >> 20,
            a.has_dedicated_memory()
        );
    }
    for i in 0..count {
        std::thread::sleep(Duration::from_secs(1));
        let t = Instant::now();
        let s = m.sample_with_gpus(MetricSet::ALL, None, true);
        println!(
            "#{i} ({:?}) cpu={:?} ram={:?} gpu_peak={:?} vram_peak={:?} network={:?} rx/tx(B/s)={:?} storage={:?} read/write(B/s)={:?}",
            t.elapsed(),
            s.cpu,
            s.ram,
            s.gpu,
            s.vram,
            s.network,
            s.network_rates.map(|rate| (rate.incoming, rate.outgoing)),
            s.storage,
            s.storage_rates.map(|rate| (rate.incoming, rate.outgoing))
        );
        for a in &s.gpus {
            println!(
                "    {} ({:#x}) gpu={:?} vram={:?}",
                a.name,
                a.luid,
                a.gpu.value(),
                a.vram
            );
        }
    }
}

#[cfg(not(windows))]
fn main() {}
