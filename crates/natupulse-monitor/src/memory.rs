//! 物理メモリ使用率。

use natupulse_core::metrics::{Reading, Unavailable};
use windows::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};

pub fn sample() -> Reading {
    let mut status = MEMORYSTATUSEX {
        dwLength: std::mem::size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: dwLength を設定済みの構造体へのポインタ。
    match unsafe { GlobalMemoryStatusEx(&mut status) } {
        Ok(()) if status.ullTotalPhys > 0 => Reading::bytes(
            status.ullTotalPhys.saturating_sub(status.ullAvailPhys),
            status.ullTotalPhys,
        ),
        _ => Reading::Unavailable(Unavailable::CounterUnavailable),
    }
}
