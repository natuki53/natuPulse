//! 物理ディスクごとの最大稼働率と、全ディスク合計の読み込み・書き込み速度。

use natupulse_core::metrics::{Reading, TransferRates, Unavailable};

use crate::pdh::{Counter, Query};

pub struct StorageSampler {
    idle: Option<Counter>,
    read: Option<Counter>,
    write: Option<Counter>,
    query: Query,
    buffer: Vec<u64>,
    primed: bool,
}

fn active_time(name: &str, idle: f64) -> Option<f64> {
    (!name.eq_ignore_ascii_case("_Total") && idle.is_finite() && idle >= 0.0)
        .then_some((100.0 - idle).max(0.0))
}

fn transfer_rates(read: Option<f64>, write: Option<f64>) -> Option<TransferRates> {
    let valid = |value: &f64| value.is_finite() && *value >= 0.0;
    Some(TransferRates {
        incoming: read.filter(valid)?,
        outgoing: write.filter(valid)?,
    })
}

impl StorageSampler {
    pub fn open() -> Option<Self> {
        let query = Query::open()?;
        let idle = query.add(r"\PhysicalDisk(*)\% Idle Time");
        // _Total は物理ディスク全体の合計。個別ドライブの値は加算しない。
        let read = query.add(r"\PhysicalDisk(_Total)\Disk Read Bytes/sec");
        let write = query.add(r"\PhysicalDisk(_Total)\Disk Write Bytes/sec");
        if idle.is_none() && (read.is_none() || write.is_none()) {
            return None;
        }
        Some(Self {
            idle,
            read,
            write,
            query,
            buffer: Vec::new(),
            primed: false,
        })
    }

    pub fn sample(&mut self) -> (Reading, Option<TransferRates>) {
        if !self.query.collect() {
            self.primed = false;
            return (Reading::Unavailable(Unavailable::CounterUnavailable), None);
        }
        if !self.primed {
            self.primed = true;
            return (Reading::NotSampled, None);
        }
        let mut peak: Option<f64> = None;
        if let Some(counter) = &self.idle {
            counter.for_each_double(&mut self.buffer, |name, idle| {
                if let Some(busy) = active_time(name, idle) {
                    peak = Some(peak.unwrap_or(0.0).max(busy));
                }
            });
        }
        let usage = peak.map_or(
            Reading::Unavailable(Unavailable::CounterUnavailable),
            Reading::percent,
        );
        let rates = transfer_rates(
            self.read.as_ref().and_then(Counter::double_uncapped),
            self.write.as_ref().and_then(Counter::double_uncapped),
        );
        (usage, rates)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disk_activity_excludes_total_and_bad_counters() {
        assert_eq!(active_time("_Total", 0.0), None);
        assert_eq!(active_time("0 C:", 17.5), Some(82.5));
        assert_eq!(active_time("1 D:", 100.1), Some(0.0));
        assert_eq!(active_time("1 D:", f64::NAN), None);
        assert_eq!(active_time("1 D:", -1.), None);
    }

    #[test]
    fn disk_rates_preserve_bytes_per_second_and_distinguish_missing_from_idle() {
        assert_eq!(
            transfer_rates(Some(1_200_000.5), Some(0.)),
            Some(TransferRates {
                incoming: 1_200_000.5,
                outgoing: 0.
            })
        );
        for bad in [None, Some(-1.), Some(f64::NAN), Some(f64::INFINITY)] {
            assert_eq!(transfer_rates(bad, Some(0.)), None);
            assert_eq!(transfer_rates(Some(0.), bad), None);
        }
    }
}
