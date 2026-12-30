//! 同じ Windows セッションで動くゲーム本体を検出する。
//! ゲームのハンドルは取得しない。プロセス一覧と実行ファイルのパスは保持しない。

use std::collections::HashSet;
use std::time::{Duration, Instant};

use windows::core::{w, PCWSTR, PWSTR};
use windows::Win32::Foundation::{ERROR_NO_MORE_ITEMS, FILETIME, HWND};
use windows::Win32::System::Registry::{
    RegCloseKey, RegEnumKeyExW, RegGetValueW, RegOpenKeyExW, RegQueryInfoKeyW, HKEY,
    HKEY_CURRENT_USER, KEY_READ, RRF_RT_REG_SZ,
};
use windows::Win32::System::RemoteDesktop::{WTSEnumerateProcessesW, WTSFreeMemory};
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, GetWindowThreadProcessId};

const VRCHAT: &[u8] = b"VRChat.exe";
// Windows のゲーム登録がない場合でも判定できるゲーム本体。ランチャーは対象外。
const BUILT_IN: &[&str] = &[
    "osu!.exe",
    "quaver.exe",
    "etterna.exe",
    "stepmania.exe",
    "musedash.exe",
    "cs2.exe",
    "valorant-win64-shipping.exe",
    "r5apex.exe",
    "r5apex_dx12.exe",
    "fortniteclient-win64-shipping.exe",
    "league of legends.exe",
    "rocketleague.exe",
    "eldenring.exe",
    "ffxiv_dx11.exe",
    "genshinimpact.exe",
    "minecraft.windows.exe",
];

#[derive(Clone, Copy, Default)]
pub struct Clients {
    pub vrchat: bool,
    pub game: bool,
}

fn matches_exe(name: &[u16], expected: &[u8]) -> bool {
    name.len() == expected.len()
        && name
            .iter()
            .zip(expected)
            .all(|(&unit, byte)| u8::try_from(unit).is_ok_and(|c| c.eq_ignore_ascii_case(byte)))
}

fn folded(unit: u16) -> u16 {
    if (b'A' as u16..=b'Z' as u16).contains(&unit) {
        unit + 32
    } else {
        unit
    }
}

struct Catalog {
    names: HashSet<Vec<u16>>,
    revision: Option<FILETIME>,
    loaded: Option<Instant>,
}

impl Default for Catalog {
    fn default() -> Self {
        Self {
            names: BUILT_IN
                .iter()
                .map(|s| s.encode_utf16().collect())
                .collect(),
            revision: None,
            loaded: None,
        }
    }
}

impl Catalog {
    fn register(&mut self, path: &[u16]) {
        let Some(name) = path
            .rsplit(|&c| c == b'\\' as u16 || c == b'/' as u16)
            .next()
        else {
            return;
        };
        if name.len() <= 4
            || !matches_exe(&name[name.len() - 4..], b".exe")
            || [
                VRCHAT,
                b"steam.exe",
                b"EpicGamesLauncher.exe",
                b"launcher.exe",
                b"updater.exe",
                b"javaw.exe",
                b"natuPulse.exe",
            ]
            .iter()
            .any(|excluded| matches_exe(name, excluded))
        {
            return;
        }
        self.names
            .insert(name.iter().copied().map(folded).collect());
    }

    // GameConfigStore は環境によって存在しない。読み取りのみで、前回取得したファイル名を再利用する。
    fn refresh(&mut self) {
        let mut key = HKEY::default();
        // SAFETY: 現在のユーザーのキーだけを KEY_READ で開き、成否にかかわらず閉じる。
        unsafe {
            if RegOpenKeyExW(
                HKEY_CURRENT_USER,
                w!("System\\GameConfigStore\\Children"),
                None,
                KEY_READ,
                &mut key,
            )
            .is_err()
            {
                return;
            }
            self.read_catalog(key);
            let _ = RegCloseKey(key);
        }
    }

    fn read_catalog(&mut self, key: HKEY) {
        let mut revision = FILETIME::default();
        // SAFETY: key は refresh で開いたキー。名前の長さは UTF-16 単位、値の長さはバイト単位。
        unsafe {
            if RegQueryInfoKeyW(
                key,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                None,
                Some(&mut revision),
            )
            .is_err()
            {
                return;
            }
            // 子キーの値のみが後から書かれる場合もあるため、定期的に再確認する。
            if self.revision == Some(revision)
                && self
                    .loaded
                    .is_some_and(|at| at.elapsed() < Duration::from_secs(60))
            {
                return;
            }
            let mut next = Self::default();
            let mut path = vec![0u16; 1024];
            let mut subkey = [0u16; 256];
            for index in 0.. {
                let mut len = subkey.len() as u32;
                let status = RegEnumKeyExW(
                    key,
                    index,
                    Some(PWSTR(subkey.as_mut_ptr())),
                    &mut len,
                    None,
                    None,
                    None,
                    None,
                );
                if status == ERROR_NO_MORE_ITEMS {
                    break;
                }
                if status.is_err() {
                    return;
                }
                let mut bytes = std::mem::size_of_val(path.as_slice()) as u32;
                if RegGetValueW(
                    key,
                    PCWSTR(subkey.as_ptr()),
                    w!("MatchedExeFullPath"),
                    RRF_RT_REG_SZ,
                    None,
                    Some(path.as_mut_ptr().cast()),
                    Some(&mut bytes),
                )
                .is_ok()
                {
                    let value = &path[..bytes as usize / 2];
                    next.register(value.strip_suffix(&[0]).unwrap_or(value));
                }
            }
            next.revision = Some(revision);
            next.loaded = Some(Instant::now());
            *self = next;
        }
    }
}

/// プレイ中にプロセス一覧を繰り返し取得しない。前面の対象ウィンドウが
/// 切り替われば再検出し、最小化したゲームも終了するまで対象とする。
#[derive(Default)]
pub struct Detector {
    catalog: Option<Catalog>,
    playing: Option<(HWND, u32, Clients)>,
}

impl Detector {
    pub fn running(&mut self, vrchat: bool, game: bool) -> Option<Clients> {
        // SAFETY: 前面のウィンドウと作成元の PID を照会するだけ。入力やフォーカスは変えない。
        let mut pid = 0;
        let foreground = unsafe {
            let hwnd = GetForegroundWindow();
            if !hwnd.0.is_null() {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            hwnd
        };
        if let Some((window, process, clients)) = self.playing {
            if pid != 0
                && pid == process
                && window == foreground
                && ((vrchat && clients.vrchat) || (game && clients.game))
            {
                return Some(clients);
            }
        }
        self.playing = None;
        let names = game.then(|| {
            let catalog = self.catalog.get_or_insert_with(Catalog::default);
            catalog.refresh();
            &catalog.names
        });
        let mut result = Clients::default();
        let mut scratch = Vec::new();
        let mut playing = false;
        in_current_session(|id, name| {
            if matches_exe(name, VRCHAT) {
                result.vrchat = vrchat;
                playing |= vrchat && id == pid;
            } else if let Some(names) = names {
                if !result.game || id == pid {
                    scratch.clear();
                    scratch.extend(name.iter().copied().map(folded));
                    if names.contains(&scratch) {
                        result.game = true;
                        playing |= id == pid;
                    }
                }
            }
        })?;
        if playing && pid != 0 {
            self.playing = Some((foreground, pid, result));
        }
        Some(result)
    }
}

fn in_current_session(mut visit: impl FnMut(u32, &[u16])) -> Option<()> {
    let mut rows = std::ptr::null_mut();
    let mut count = 0;
    // SAFETY: 返された名前と ID は WTSFreeMemory まで有効。今回のセッションだけを調べる。
    unsafe {
        WTSEnumerateProcessesW(None, 0, 1, &mut rows, &mut count).ok()?;
        if rows.is_null() {
            return None;
        }
        let processes = std::slice::from_raw_parts(rows, count as usize);
        let pid = std::process::id();
        let result = processes.iter().find(|p| p.ProcessId == pid).map(|own| {
            for process in processes {
                if process.SessionId == own.SessionId && !process.pProcessName.is_null() {
                    visit(process.ProcessId, process.pProcessName.as_wide());
                }
            }
        });
        WTSFreeMemory(rows.cast());
        result
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_matches_the_vrchat_executable() {
        let matches = |name: &str| matches_exe(&name.encode_utf16().collect::<Vec<_>>(), VRCHAT);
        assert!(matches("VRChat.exe"));
        assert!(matches("vrchat.EXE"));
        for name in [
            "VRChat",
            "VRChatLauncher.exe",
            "VRChat-Downloader.exe",
            "VRChat.exe.bak",
            "Start_VRChat.exe",
            "VRChatHelper.exe",
            "VRChatClient.exe",
            "ＶRChat.exe",
        ] {
            assert!(!matches(name));
        }
    }

    #[test]
    fn registered_and_windowed_games_are_matched_by_exact_filename() {
        let mut catalog = Catalog::default();
        for path in [
            r"D:\Games\Test Game\MyGame.EXE",
            r"D:\Games\VRChat.exe",
            r"D:\Steam\steam.exe",
            r"D:\Game\javaw.exe",
        ] {
            catalog.register(&path.encode_utf16().collect::<Vec<_>>());
        }
        let matches = |name: &str| {
            catalog
                .names
                .contains(&name.encode_utf16().map(folded).collect::<Vec<_>>())
        };
        assert!(matches("OSU!.EXE"));
        assert!(matches("mygame.exe"));
        for name in [
            "osu!lazer.exe",
            "osu!.exe.bak",
            "osu!Helper.exe",
            "VRChat.exe",
            "steam.exe",
            "javaw.exe",
            "notepad.exe",
        ] {
            assert!(!matches(name));
        }
    }

    #[test]
    #[ignore = "Windows の実セッションでゲーム検出と自動停止を確認する"]
    fn game_pause_in_live_session() {
        use crate::pause::{Pause, PauseState};
        let mut detector = Detector::default();
        let start = Instant::now();
        let detected = detector.running(false, true).unwrap();
        let time = start.elapsed();
        let mut state = PauseState::default();
        state.detect(false, true, || Some(detected));
        assert_eq!(state.reason() == Pause::Game, detected.game);
        assert!(!Detector::default().running(true, false).unwrap().game);
        let start = Instant::now();
        let again = detector.running(false, true).unwrap();
        eprintln!(
            "game detected={}, first={time:?}, cached={:?}",
            again.game,
            start.elapsed()
        );
        state.detect(false, false, || unreachable!());
        assert_eq!(state.reason(), Pause::Running);
    }

    #[test]
    fn detects_the_running_test_process_in_its_session() {
        let exe = std::env::current_exe().unwrap();
        let name = exe.file_name().unwrap().as_encoded_bytes();
        let mut found = false;
        assert_eq!(
            in_current_session(|_, candidate| found |= matches_exe(candidate, name)),
            Some(())
        );
        assert!(found);
    }
}
