//! PDH の GPU カウンターのインスタンス名を解析する（OS 非依存・テスト可能）。
//!
//! 例：
//! * `\GPU Engine(*)`: `pid_1234_luid_0x00000000_0x0000D1E3_phys_0_eng_3_engtype_3D`
//! * `\GPU Adapter Memory(*)`: `luid_0x00000000_0x0000D1E3_phys_0`

use std::collections::HashMap;

/// LUID を `(HighPart << 32) | LowPart` の u64 で表す。
pub fn luid_to_u64(high: i32, low: u32) -> u64 {
    ((high as u32 as u64) << 32) | low as u64
}

// PDH の UTF-16 と公開関数の UTF-8 に共通する ASCII 部分だけを直接読む。
trait Unit: Copy + Eq + From<u8> + Into<u32> {}
impl Unit for u8 {}
impl Unit for u16 {}

fn after<'a, T: Unit, const N: usize>(s: &'a [T], key: &[u8; N]) -> Option<&'a [T]> {
    let token = key.map(T::from);
    let start = s.windows(N).position(|part| part == token)?;
    Some(&s[start + N..])
}

fn number<T: Unit>(digits: &[T], radix: u32) -> Option<u32> {
    if digits.is_empty() {
        return None;
    }
    let mut value = 0u32;
    for &unit in digits {
        let digit = char::from_u32(unit.into())?.to_digit(radix)?;
        value = value.checked_mul(radix)?.checked_add(digit)?;
    }
    Some(value)
}

fn parse_hex32<T: Unit>(s: &[T]) -> Option<u32> {
    let [zero, x, digits @ ..] = s else {
        return None;
    };
    if *zero != T::from(b'0') || (*x != T::from(b'x') && *x != T::from(b'X')) {
        return None;
    }
    number(digits, 16)
}

fn luid_of<T: Unit>(instance: &[T]) -> Option<u64> {
    let mut parts = after(instance, b"luid_")?.split(|&c| c == T::from(b'_'));
    let high = parse_hex32(parts.next()?)?;
    let low = parse_hex32(parts.next()?)?;
    Some(((high as u64) << 32) | low as u64)
}

/// インスタンス名中の `luid_0xHHHHHHHH_0xLLLLLLLL` を解析する。
pub fn parse_luid(instance: &str) -> Option<u64> {
    luid_of(instance.as_bytes())
}

fn parse_field<T: Unit>(rest: &[T]) -> Option<u32> {
    let end = rest
        .iter()
        .position(|&c| !(u32::from(b'0')..=u32::from(b'9')).contains(&c.into()))
        .unwrap_or(rest.len());
    number(&rest[..end], 10)
}

/// エンジンインスタンスの識別情報。
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EngineKey {
    pub luid: u64,
    pub phys: u32,
    pub eng: u32,
}

pub fn parse_engine_instance(instance: &str) -> Option<EngineKey> {
    engine_of(instance.as_bytes(), None)
}

fn engine_of<T: Unit>(instance: &[T], selected: Option<u64>) -> Option<EngineKey> {
    let luid = luid_of(instance)?;
    if selected.is_some_and(|id| id != luid) {
        return None;
    }
    Some(EngineKey {
        luid,
        phys: parse_field(after(instance, b"_phys_")?)?,
        eng: parse_field(after(instance, b"_eng_")?)?,
    })
}

/// 1 回の PDH 収集結果。プロセス名の文字列を保存せず、LUID で各 GPU に振り分ける。
#[derive(Default)]
pub(crate) struct Totals {
    engines: HashMap<EngineKey, f64>,
    memory: HashMap<u64, u64>,
}

impl Totals {
    #[cfg(any(windows, test))]
    pub fn clear(&mut self) {
        self.engines.clear();
        self.memory.clear();
    }

    #[cfg(any(windows, test))]
    pub fn add_engine_wide(&mut self, name: &[u16], value: f64, selected: Option<u64>) {
        if let Some(key) = engine_of(name, selected) {
            self.add_engine(key, value);
        }
    }

    #[cfg(any(windows, test))]
    pub fn add_memory_wide(&mut self, name: &[u16], value: i64, selected: Option<u64>) {
        if let Some(luid) = luid_of(name).filter(|&id| selected.is_none_or(|s| s == id)) {
            self.add_memory(luid, value);
        }
    }

    fn add_engine(&mut self, key: EngineKey, value: f64) {
        if value.is_finite() {
            *self.engines.entry(key).or_default() += value.max(0.0);
        }
    }

    fn add_memory(&mut self, luid: u64, value: i64) {
        let used = self.memory.entry(luid).or_default();
        *used = used.saturating_add(value.max(0) as u64);
    }

    pub fn usage(&self, luid: u64) -> Option<f64> {
        // プロセスごとの加算では最大値を更新せず、集計後の少数のエンジンだけを比較する。
        self.engines
            .iter()
            .filter_map(|(key, &value)| (key.luid == luid).then_some(value))
            .reduce(f64::max)
            .map(|peak| peak.min(100.0))
    }

    pub fn used_bytes(&self, luid: u64) -> Option<u64> {
        self.memory.get(&luid).copied()
    }
}

/// 指定アダプターの GPU 使用率を集計する。
///
/// 同じエンジン（phys, eng）の値をプロセス横断で合計し、その最大値を返す。
/// 該当インスタンスが 1 つも無ければ `None`。
pub fn aggregate_engine_utilization<'a, I>(items: I, luid: u64) -> Option<f64>
where
    I: IntoIterator<Item = (&'a str, f64)>,
{
    let mut totals = Totals::default();
    for (name, value) in items {
        if let Some(key) = engine_of(name.as_bytes(), Some(luid)) {
            totals.add_engine(key, value);
        }
    }
    totals.usage(luid)
}

/// 指定アダプターの専用メモリ使用量（バイト）を合計する。
pub fn aggregate_adapter_memory<'a, I>(items: I, luid: u64) -> Option<u64>
where
    I: IntoIterator<Item = (&'a str, i64)>,
{
    let mut totals = Totals::default();
    for (name, value) in items {
        if parse_luid(name) == Some(luid) {
            totals.add_memory(luid, value);
        }
    }
    totals.used_bytes(luid)
}

#[cfg(test)]
mod tests {
    use super::*;

    const LUID: u64 = 0x0000_D1E3;

    fn wide(name: &str) -> Vec<u16> {
        name.encode_utf16().collect()
    }

    #[test]
    fn multiple_adapters_do_not_share_engines_or_memory() {
        let mut totals = Totals::default();
        totals.add_engine_wide(
            &wide("pid_1_luid_0x0_0x1_phys_0_eng_1_engtype_3D"),
            25.,
            None,
        );
        totals.add_engine_wide(
            &wide("pid_2_luid_0x0_0x1_phys_0_eng_1_engtype_3D"),
            40.,
            None,
        );
        totals.add_engine_wide(
            &wide("pid_3_luid_0x0_0x2_phys_0_eng_1_engtype_3D"),
            80.,
            None,
        );
        totals.add_memory_wide(&wide("luid_0x0_0x1_phys_0"), 100, None);
        totals.add_memory_wide(&wide("luid_0x0_0x2_phys_0"), 150, None);
        totals.add_memory_wide(&wide("luid_0x0_0x2_phys_1"), 200, None);
        assert_eq!(totals.usage(1), Some(65.));
        assert_eq!(totals.usage(2), Some(80.));
        assert_eq!(totals.used_bytes(1), Some(100));
        assert_eq!(totals.used_bytes(2), Some(350));
        assert_eq!(totals.used_bytes(3), None);
    }

    #[test]
    fn selected_adapter_skips_other_luids_and_keeps_zero_vram() {
        let mut totals = Totals::default();
        let wanted = Some(LUID);
        let name = wide("pid_7_luid_0X0_0xd1e3_phys_0_eng_10_engtype_Copy");
        totals.add_engine_wide(&name, 40., wanted);
        totals.add_engine_wide(&wide("pid_8_luid_0x0_0x4_phys_0_eng_10"), 99., wanted);
        totals.add_memory_wide(&wide("luid_0x0_0xd1e3_phys_0"), 0, wanted);
        totals.add_memory_wide(&wide("luid_0x0_0x4_phys_0"), 100, wanted);
        assert_eq!(totals.usage(LUID), Some(40.));
        assert_eq!(totals.usage(4), None);
        assert_eq!(totals.used_bytes(LUID), Some(0));
        assert_eq!(totals.used_bytes(4), None);
        totals.clear();
        assert_eq!(totals.usage(LUID), None);
        assert_eq!(totals.used_bytes(LUID), None);
    }

    #[test]
    fn wide_parser_rejects_invalid_or_overflowing_fields() {
        let name = "pid_2_luid_0xFFFFFFFF_0x0000D1e3_phys_3_eng_12_engtype_3D#1";
        let expected = Some(EngineKey {
            luid: 0xffff_ffff_0000_d1e3,
            phys: 3,
            eng: 12,
        });
        assert_eq!(engine_of(&wide(name), None), expected);
        assert_eq!(parse_engine_instance(name), expected);
        for bad in [
            "luid_0x0_0xz_phys_0_eng_1",
            "luid_0x0_0x100000000_phys_0_eng_1",
            "luid_0x0_0x1_phys_4294967296_eng_1",
            "luid_0x0_0x1_phys_0_eng_",
            "luid_0x0_0x１_phys_0_eng_1",
        ] {
            assert_eq!(engine_of(&wide(bad), None), None);
            assert_eq!(parse_engine_instance(bad), None);
        }
    }

    #[test]
    fn zero_is_distinct_from_missing_and_non_finite_utilization() {
        let name = "pid_7_luid_0x0_0xd1e3_phys_0_eng_1";
        for value in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(aggregate_engine_utilization([(name, value)], LUID), None);
        }
        assert_eq!(aggregate_engine_utilization([(name, 0.)], LUID), Some(0.));
        assert_eq!(
            aggregate_engine_utilization([(name, -5.), (name, 3.)], LUID),
            Some(3.)
        );
    }

    #[test]
    fn parses_engine_instance() {
        let k =
            parse_engine_instance("pid_1234_luid_0x00000000_0x0000D1E3_phys_0_eng_3_engtype_3D")
                .unwrap();
        assert_eq!(
            k,
            EngineKey {
                luid: LUID,
                phys: 0,
                eng: 3
            }
        );
        assert!(parse_engine_instance("garbage").is_none());
    }

    #[test]
    fn parses_high_part() {
        assert_eq!(
            parse_luid("luid_0x00000001_0x00000002_phys_0"),
            Some((1u64 << 32) | 2)
        );
        assert_eq!(luid_to_u64(1, 2), (1u64 << 32) | 2);
        assert_eq!(luid_to_u64(-1, 0), 0xFFFF_FFFF_0000_0000);
    }

    #[test]
    fn engine_aggregation_sums_processes_and_takes_max_engine() {
        let items = [
            (
                "pid_1_luid_0x00000000_0x0000D1E3_phys_0_eng_0_engtype_3D",
                30.0,
            ),
            (
                "pid_2_luid_0x00000000_0x0000D1E3_phys_0_eng_0_engtype_3D",
                25.0,
            ),
            (
                "pid_1_luid_0x00000000_0x0000D1E3_phys_0_eng_1_engtype_Copy",
                70.0,
            ),
            (
                "pid_3_luid_0x00000000_0x0000AAAA_phys_0_eng_0_engtype_3D",
                99.0,
            ),
        ];
        let v = aggregate_engine_utilization(items.iter().map(|(n, v)| (*n, *v)), LUID).unwrap();
        assert!((v - 70.0).abs() < 1e-9);
    }

    #[test]
    fn engine_aggregation_caps_at_100_and_handles_missing() {
        let items = [
            (
                "pid_1_luid_0x00000000_0x0000D1E3_phys_0_eng_0_engtype_3D",
                80.0,
            ),
            (
                "pid_2_luid_0x00000000_0x0000D1E3_phys_0_eng_0_engtype_3D",
                60.0,
            ),
        ];
        assert_eq!(
            aggregate_engine_utilization(items.iter().map(|(n, v)| (*n, *v)), LUID),
            Some(100.0)
        );
        assert_eq!(
            aggregate_engine_utilization(items.iter().map(|(n, v)| (*n, *v)), 42),
            None
        );
    }

    #[test]
    fn memory_aggregation() {
        let items = [
            ("luid_0x00000000_0x0000D1E3_phys_0", 1024i64),
            ("luid_0x00000000_0x0000AAAA_phys_0", 5),
        ];
        assert_eq!(
            aggregate_adapter_memory(items.iter().map(|(n, v)| (*n, *v)), LUID),
            Some(1024)
        );
        assert_eq!(
            aggregate_adapter_memory(items.iter().map(|(n, v)| (*n, *v)), 7),
            None
        );
    }
}
