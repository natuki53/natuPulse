//! 障害調査用の最小限のログ（`%LOCALAPPDATA%\natuPulse\logs\natupulse.log`）。
//!
//! 計測値や個人情報は記録しない。サイズ上限でローテーションし、3 世代まで保持する。

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use windows::Win32::System::SystemInformation::GetLocalTime;

const MAX_BYTES: u64 = 256 * 1024;
const KEEP: usize = 3;

static LOG_FILE: OnceLock<PathBuf> = OnceLock::new();
static LOCK: Mutex<()> = Mutex::new(());

pub fn init(dir: PathBuf) {
    let _ = fs::create_dir_all(&dir);
    let path = dir.join("natupulse.log");
    let _ = LOG_FILE.set(path);
    rotate_if_needed();
}

fn rotated(i: usize) -> Option<PathBuf> {
    LOG_FILE.get().map(|p| p.with_extension(format!("{i}.log")))
}

fn rotate_if_needed() {
    let Some(path) = LOG_FILE.get() else { return };
    let size = fs::metadata(path).map(|m| m.len()).unwrap_or(0);
    if size < MAX_BYTES {
        return;
    }
    for i in (1..KEEP).rev() {
        if let (Some(from), Some(to)) = (
            if i == 1 {
                Some(path.clone())
            } else {
                rotated(i - 1)
            },
            rotated(i),
        ) {
            let _ = fs::rename(from, to);
        }
    }
}

pub fn write(level: &str, msg: &str) {
    let Some(path) = LOG_FILE.get() else { return };
    let _guard = LOCK.lock().unwrap_or_else(|e| e.into_inner());
    rotate_if_needed();
    // SAFETY: 引数なしで SYSTEMTIME を返す。
    let t = unsafe { GetLocalTime() };
    let line = format!(
        "{:04}-{:02}-{:02} {:02}:{:02}:{:02} {level} {msg}\r\n",
        t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond
    );
    if let Ok(mut f) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = f.write_all(line.as_bytes());
    }
    #[cfg(debug_assertions)]
    eprint!("{line}");
}

#[macro_export]
macro_rules! log_info { ($($t:tt)*) => { $crate::logger::write("INFO ", &format!($($t)*)) } }
#[macro_export]
macro_rules! log_warn { ($($t:tt)*) => { $crate::logger::write("WARN ", &format!($($t)*)) } }
#[macro_export]
macro_rules! log_error { ($($t:tt)*) => { $crate::logger::write("ERROR", &format!($($t)*)) } }
