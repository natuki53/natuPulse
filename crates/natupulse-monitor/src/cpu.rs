//! CPU 使用率。

use std::sync::OnceLock;

use natupulse_core::metrics::{Reading, Unavailable};
use windows::core::w;
use windows::Win32::Foundation::FILETIME;
use windows::Win32::System::Registry::{RegGetValueW, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ};
use windows::Win32::System::Threading::GetSystemTimes;

use crate::pdh::{Counter, Query};

/// OS の CPU 名を一度だけ取得する。レジストリを読めない場合は環境変数の識別名を使う。
pub fn cpu_name() -> Option<String> {
    static NAME: OnceLock<Option<String>> = OnceLock::new();
    NAME.get_or_init(|| {
        let mut buf = [0u16; 256];
        let mut bytes = std::mem::size_of_val(&buf) as u32;
        // SAFETY: buf は bytes バイト書き込み可能な UTF-16 バッファ。REG_SZ だけを受け入れる。
        let status = unsafe {
            RegGetValueW(
                HKEY_LOCAL_MACHINE,
                w!(r"HARDWARE\DESCRIPTION\System\CentralProcessor\0"),
                w!("ProcessorNameString"),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr().cast()),
                Some(&mut bytes),
            )
        };
        if status.is_ok() {
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            let name = String::from_utf16_lossy(&buf[..len]).trim().to_owned();
            if !name.is_empty() {
                return Some(name);
            }
        }
        std::env::var("PROCESSOR_IDENTIFIER")
            .ok()
            .map(|value| value.trim().to_owned())
            .filter(|value| !value.is_empty())
    })
    .clone()
}

enum Source {
    // フィールドの宣言順に drop されるため Counter を先に置く。
    Pdh { counter: Counter, query: Query },
    SystemTimes { prev: Option<(u64, u64)> },
}

pub struct CpuSampler {
    source: Source,
}

fn ft(f: FILETIME) -> u64 {
    ((f.dwHighDateTime as u64) << 32) | f.dwLowDateTime as u64
}

fn system_times() -> Option<(u64, u64)> {
    let (mut idle, mut kernel, mut user) = (
        FILETIME::default(),
        FILETIME::default(),
        FILETIME::default(),
    );
    // SAFETY: 出力先は有効なローカル変数。
    unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)) }.ok()?;
    // kernel 時間は idle 時間を含む。
    Some((ft(idle), ft(kernel) + ft(user)))
}

impl CpuSampler {
    pub fn new() -> Self {
        let pdh = Query::open().and_then(|query| {
            let counter = query
                .add(r"\Processor Information(_Total)\% Processor Utility")
                .or_else(|| query.add(r"\Processor(_Total)\% Processor Time"))?;
            // レートカウンターのため初回収集でベースラインを作る。
            query.collect().then_some(Source::Pdh { counter, query })
        });
        let source = pdh.unwrap_or(Source::SystemTimes {
            prev: system_times(),
        });
        Self { source }
    }

    pub fn sample(&mut self) -> Reading {
        match &mut self.source {
            Source::Pdh { counter, query } => {
                if !query.collect() {
                    return Reading::Unavailable(Unavailable::CounterUnavailable);
                }
                match counter.double_uncapped() {
                    Some(v) => Reading::percent(v),
                    None => Reading::NotSampled,
                }
            }
            Source::SystemTimes { prev } => {
                let Some(now) = system_times() else {
                    return Reading::Unavailable(Unavailable::CounterUnavailable);
                };
                let result = match *prev {
                    Some((pi, pt)) if now.1 > pt => {
                        let total = (now.1 - pt) as f64;
                        let idle = now.0.saturating_sub(pi) as f64;
                        Reading::percent((1.0 - idle / total) * 100.0)
                    }
                    _ => Reading::NotSampled,
                };
                *prev = Some(now);
                result
            }
        }
    }
}
