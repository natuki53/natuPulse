//! 動作中の物理インターフェイスの送受信速度を集計し、リンクごとの最大使用率も返す。

use std::time::Instant;

use natupulse_core::metrics::{Reading, TransferRates, Unavailable};
use windows::Win32::NetworkManagement::IpHelper::{
    FreeMibTable, GetIfTable2, IF_TYPE_SOFTWARE_LOOPBACK, IF_TYPE_TUNNEL, MIB_IF_ROW2,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;

#[derive(Clone, Copy)]
struct Link {
    luid: u64,
    bytes: [u64; 2],
    bps: [u64; 2],
}

fn known_speed(bps: u64) -> bool {
    bps != 0 && bps != u64::MAX
}

impl Link {
    fn from_row(row: &MIB_IF_ROW2) -> Option<Self> {
        // InterfaceAndOperStatusFlags の下位 1 ビットが HardwareInterface。
        let bps = [row.ReceiveLinkSpeed, row.TransmitLinkSpeed];
        if row.OperStatus != IfOperStatusUp
            || row.InterfaceAndOperStatusFlags._bitfield & 1 == 0
            || matches!(row.Type, IF_TYPE_SOFTWARE_LOOPBACK | IF_TYPE_TUNNEL)
        {
            return None;
        }
        Some(Self {
            // SAFETY: NET_LUID の 64 ビット表現をそのまま識別に使う。
            luid: unsafe { row.InterfaceLuid.Value },
            bytes: [row.InOctets, row.OutOctets],
            bps,
        })
    }
}

fn links() -> Option<Vec<Link>> {
    let mut table = std::ptr::null_mut();
    // SAFETY: 成功時のテーブルは NumEntries 件の行を含む。必要な数値だけをコピーし、
    // テーブルを解放した後はポインターや行への参照を保持しない。
    unsafe {
        if GetIfTable2(&mut table).is_err() || table.is_null() {
            return None;
        }
        let rows = std::slice::from_raw_parts(
            std::ptr::addr_of!((*table).Table).cast::<MIB_IF_ROW2>(),
            (*table).NumEntries as usize,
        );
        let result = rows.iter().filter_map(Link::from_row).collect();
        FreeMibTable(table.cast());
        Some(result)
    }
}

#[derive(Default)]
pub struct NetworkSampler {
    previous: Option<(Instant, Vec<Link>)>,
}

impl NetworkSampler {
    pub fn sample(&mut self) -> (Reading, Option<TransferRates>) {
        let Some(current) = links().filter(|links| !links.is_empty()) else {
            self.previous = None;
            return (Reading::Unavailable(Unavailable::CounterUnavailable), None);
        };
        self.record(Instant::now(), current)
    }

    fn record(&mut self, now: Instant, current: Vec<Link>) -> (Reading, Option<TransferRates>) {
        let sample = match &self.previous {
            Some((last, old)) if now > *last => {
                measure(old, &current, now.duration_since(*last).as_secs_f64())
            }
            _ => (Reading::NotSampled, None),
        };
        self.previous = Some((now, current));
        sample
    }
}

fn measure(previous: &[Link], current: &[Link], seconds: f64) -> (Reading, Option<TransferRates>) {
    let mut peak: Option<f64> = None;
    let mut totals = [0.0; 2];
    // 接続の増減やリセットを含む区間では、部分的な合計を実測値として返さない。
    // リンク速度が不明な場合もバイト数の差分から転送速度は取得できる。
    let mut complete = previous.len() == current.len();
    for link in current {
        let Some(old) = previous.iter().find(|old| old.luid == link.luid) else {
            complete = false;
            continue;
        };
        for (i, total) in totals.iter_mut().enumerate() {
            let Some(delta) = link.bytes[i].checked_sub(old.bytes[i]) else {
                complete = false;
                continue;
            };
            let rate = delta as f64 / seconds;
            *total += rate;
            if known_speed(link.bps[i]) {
                let percent = rate * 800.0 / link.bps[i] as f64;
                peak = Some(peak.unwrap_or(0.0).max(percent));
            }
        }
    }
    let usage = match peak {
        Some(value) => Reading::percent(value),
        None if complete => Reading::Unavailable(Unavailable::CounterUnavailable),
        None => Reading::NotSampled,
    };
    let rates = complete.then_some(TransferRates {
        incoming: totals[0],
        outgoing: totals[1],
    });
    (usage, rates)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn ignores_virtual_and_down_links_but_keeps_unknown_speeds() {
        let mut row = MIB_IF_ROW2 {
            ReceiveLinkSpeed: 1000,
            ..Default::default()
        };
        assert!(Link::from_row(&row).is_none());
        row.OperStatus = IfOperStatusUp;
        assert!(Link::from_row(&row).is_none());
        row.InterfaceAndOperStatusFlags._bitfield = 1;
        assert!(Link::from_row(&row).is_some());
        row.ReceiveLinkSpeed = u64::MAX;
        assert!(Link::from_row(&row).is_some());
        row.Type = IF_TYPE_TUNNEL;
        assert!(Link::from_row(&row).is_none());
    }

    #[test]
    fn busiest_direction_uses_matching_link_and_elapsed_time() {
        let mut sampler = NetworkSampler::default();
        let link = |luid, bytes| Link {
            luid,
            bytes,
            bps: [8000, 4000],
        };
        let t = Instant::now();
        let step = Duration::from_secs(2);
        assert_eq!(
            sampler.record(t, vec![link(1, [40, 100]), link(2, [0, 0])]),
            (Reading::NotSampled, None)
        );
        let links = vec![link(2, [1000, 0]), link(1, [540, 850])];
        assert_eq!(
            sampler.record(t + step, links.clone()),
            (
                Reading::percent(75.),
                Some(TransferRates {
                    incoming: 750.,
                    outgoing: 375.
                })
            )
        );
        assert_eq!(
            sampler.record(t + step * 2, links),
            (Reading::percent(0.), Some(TransferRates::default()))
        );
        assert_eq!(
            sampler.record(t + step * 3, vec![link(1, [0, 0]), link(3, [10000, 10000])]),
            (Reading::NotSampled, None)
        );
    }

    #[test]
    fn usage_and_rates_can_be_unavailable_independently() {
        let old = Link {
            luid: 1,
            bytes: [300, 20],
            bps: [0, u64::MAX],
        };
        let current = Link {
            bytes: [500, 50],
            ..old
        };
        assert_eq!(
            measure(&[old], &[current], 0.5),
            (
                Reading::Unavailable(Unavailable::CounterUnavailable),
                Some(TransferRates {
                    incoming: 400.,
                    outgoing: 60.
                })
            )
        );
        let reset = Link {
            bytes: [10, 30],
            bps: [8000, 8000],
            ..old
        };
        assert_eq!(measure(&[old], &[reset], 0.5), (Reading::percent(2.), None));
    }
}
