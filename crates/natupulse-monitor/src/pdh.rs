//! PDH（Performance Data Helper）の薄いラッパー。

use windows::core::HSTRING;
use windows::Win32::System::Performance::{
    PdhAddEnglishCounterW, PdhCloseQuery, PdhCollectQueryData, PdhGetFormattedCounterArrayW,
    PdhGetFormattedCounterValue, PdhOpenQueryW, PDH_FMT, PDH_FMT_COUNTERVALUE,
    PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE, PDH_FMT_LARGE, PDH_HCOUNTER, PDH_HQUERY,
    PDH_MORE_DATA,
};

/// 100% で値を丸めない（windows-rs に定義が無いため定義）。
const PDH_FMT_NOCAP100: u32 = 0x0000_8000;
const PDH_CSTATUS_VALID_DATA: u32 = 0;
const PDH_CSTATUS_NEW_DATA: u32 = 1;
const ERROR_SUCCESS: u32 = 0;

pub struct Query {
    handle: PDH_HQUERY,
}

impl Query {
    pub fn open() -> Option<Query> {
        let mut handle = PDH_HQUERY::default();
        // SAFETY: 出力ポインタは有効なローカル変数。
        let status = unsafe { PdhOpenQueryW(None, 0, &mut handle) };
        (status == ERROR_SUCCESS).then_some(Query { handle })
    }

    /// 英語名のカウンターパスを追加する（OS の表示言語に依存しない）。
    pub fn add(&self, path: &str) -> Option<Counter> {
        let mut counter = PDH_HCOUNTER::default();
        let path = HSTRING::from(path);
        // SAFETY: handle は open 済み、path は呼び出し中有効。
        let status = unsafe { PdhAddEnglishCounterW(self.handle, &path, 0, &mut counter) };
        (status == ERROR_SUCCESS).then_some(Counter { handle: counter })
    }

    pub fn collect(&self) -> bool {
        // SAFETY: handle は open 済み。
        unsafe { PdhCollectQueryData(self.handle) == ERROR_SUCCESS }
    }
}

impl Drop for Query {
    fn drop(&mut self) {
        // SAFETY: open で得たハンドルを一度だけ閉じる（カウンターも同時に解放される）。
        unsafe {
            PdhCloseQuery(self.handle);
        }
    }
}

/// クエリに属するカウンター。クエリより長く使ってはならない（所有者側で順序を保証）。
pub struct Counter {
    handle: PDH_HCOUNTER,
}

fn status_ok(s: u32) -> bool {
    s == PDH_CSTATUS_VALID_DATA || s == PDH_CSTATUS_NEW_DATA
}

fn active_engine(value: f64) -> Option<f64> {
    (value.is_finite() && value > 0.).then_some(value)
}

impl Counter {
    /// 単一値（100% を超える値も丸めない）。
    pub fn double_uncapped(&self) -> Option<f64> {
        let mut value = PDH_FMT_COUNTERVALUE::default();
        // SAFETY: value は有効な出力先。
        let status = unsafe {
            PdhGetFormattedCounterValue(
                self.handle,
                PDH_FMT(PDH_FMT_DOUBLE.0 | PDH_FMT_NOCAP100),
                None,
                &mut value,
            )
        };
        if status != ERROR_SUCCESS || !status_ok(value.CStatus) {
            return None;
        }
        // SAFETY: PDH_FMT_DOUBLE を指定したので doubleValue が有効。
        let v = unsafe { value.Anonymous.doubleValue };
        v.is_finite().then_some(v)
    }

    fn array_raw(&self, format: PDH_FMT, buffer: &mut Vec<u64>) -> Option<usize> {
        for _ in 0..3 {
            let mut size_bytes: u32 = (buffer.len() * 8) as u32;
            let mut count: u32 = 0;
            let ptr = if buffer.is_empty() {
                None
            } else {
                Some(buffer.as_mut_ptr() as *mut PDH_FMT_COUNTERVALUE_ITEM_W)
            };
            // SAFETY: buffer は size_bytes 以上の 8 バイト境界の領域。
            let status = unsafe {
                PdhGetFormattedCounterArrayW(self.handle, format, &mut size_bytes, &mut count, ptr)
            };
            if status == ERROR_SUCCESS {
                return Some(count as usize);
            }
            if status != PDH_MORE_DATA {
                return None;
            }
            // インスタンス数の増加に備えて少し余裕を持たせる。
            buffer.resize((size_bytes as usize).div_ceil(8) + 64, 0);
        }
        None
    }

    /// インスタンスごとの値を `f(名前, 値)` で走査する（double）。
    pub fn for_each_double(&self, buffer: &mut Vec<u64>, mut f: impl FnMut(&str, f64)) -> bool {
        let mut name_buf = String::new();
        self.for_each(
            PDH_FMT_DOUBLE,
            buffer,
            // SAFETY: PDH_FMT_DOUBLE で取得した値だけを読み出す。
            |v| Some(unsafe { v.Anonymous.doubleValue }),
            |wide, value| {
                name_buf.clear();
                name_buf.extend(char::decode_utf16(wide.iter().copied()).map(|c| c.unwrap_or('?')));
                f(&name_buf, value);
            },
        )
    }

    /// GPU Engine の大半はアイドル。0% の項目は名前の長さを求める前に除外する。
    pub fn for_each_active_engine(
        &self,
        buffer: &mut Vec<u64>,
        f: impl FnMut(&[u16], f64),
    ) -> bool {
        self.for_each(
            PDH_FMT_DOUBLE,
            buffer,
            // SAFETY: PDH_FMT_DOUBLE で取得した値だけを読み出す。
            |v| active_engine(unsafe { v.Anonymous.doubleValue }),
            f,
        )
    }

    /// 専用 VRAM の 0 バイトは取得成功なので名前を含めて渡す。
    pub fn for_each_large(&self, buffer: &mut Vec<u64>, f: impl FnMut(&[u16], i64)) -> bool {
        // SAFETY: PDH_FMT_LARGE で取得した値だけを読み出す。
        self.for_each(
            PDH_FMT_LARGE,
            buffer,
            |v| Some(unsafe { v.Anonymous.largeValue }),
            f,
        )
    }

    fn for_each<T>(
        &self,
        format: PDH_FMT,
        buffer: &mut Vec<u64>,
        read: impl Fn(&PDH_FMT_COUNTERVALUE) -> Option<T>,
        mut f: impl FnMut(&[u16], T),
    ) -> bool {
        let Some(count) = self.array_raw(format, buffer) else {
            return false;
        };
        let items = buffer.as_ptr() as *const PDH_FMT_COUNTERVALUE_ITEM_W;
        for i in 0..count {
            // SAFETY: PDH が count 個の要素と、それが指す名前文字列を buffer 内に書き込んでいる。
            let item = unsafe { &*items.add(i) };
            if !status_ok(item.FmtValue.CStatus) || item.szName.is_null() {
                continue;
            }
            if let Some(value) = read(&item.FmtValue) {
                // SAFETY: szName はこのバッファ内の NUL 終端の UTF-16 文字列。
                f(unsafe { item.szName.as_wide() }, value);
            }
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skip_idle_and_invalid_engine_entries_including_negative_zero() {
        for value in [0., -0., -1., f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert_eq!(active_engine(value), None);
        }
        for value in [0.0001, 20., 110.] {
            assert_eq!(active_engine(value), Some(value));
        }
        assert!(status_ok(PDH_CSTATUS_VALID_DATA));
        assert!(status_ok(PDH_CSTATUS_NEW_DATA));
        assert!(!status_ok(0xC000_0BBA));
    }
}
