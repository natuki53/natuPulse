//! ファイルの場所。

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use windows::Win32::System::Com::CoTaskMemFree;
use windows::Win32::UI::Shell::{FOLDERID_LocalAppData, SHGetKnownFolderPath, KF_FLAG_DEFAULT};

pub struct Paths {
    pub settings_file: PathBuf,
    pub logs_dir: PathBuf,
    pub updates_dir: PathBuf,
    pub exe: PathBuf,
    /// 同梱キャラクターパックのディレクトリ。
    pub characters_dir: PathBuf,
    /// 同梱ドキュメント（THIRD_PARTY_NOTICES.md など）のディレクトリ。
    pub docs_dir: PathBuf,
}

static PATHS: OnceLock<Paths> = OnceLock::new();

fn local_app_data() -> PathBuf {
    // SAFETY: 戻り値の PWSTR は CoTaskMemFree で解放する。
    unsafe {
        if let Ok(p) = SHGetKnownFolderPath(&FOLDERID_LocalAppData, KF_FLAG_DEFAULT, None) {
            let s = p.to_string().unwrap_or_default();
            CoTaskMemFree(Some(p.0 as *const _));
            if !s.is_empty() {
                return PathBuf::from(s);
            }
        }
    }
    std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir)
}

/// 開発時（`cargo run`）はリポジトリの assets を使う。
fn find_repo_root(start: &Path) -> Option<PathBuf> {
    start
        .ancestors()
        .find(|p| {
            p.join("assets")
                .join("characters")
                .join("registry.json")
                .is_file()
        })
        .map(Path::to_path_buf)
}

pub fn get() -> &'static Paths {
    PATHS.get_or_init(|| {
        let data_dir = local_app_data().join("natuPulse");
        let exe = std::env::current_exe().unwrap_or_else(|_| PathBuf::from("natuPulse.exe"));
        let exe_dir = exe.parent().map(Path::to_path_buf).unwrap_or_default();
        let (characters_dir, docs_dir) =
            if exe_dir.join("characters").join("registry.json").is_file() {
                (exe_dir.join("characters"), exe_dir.clone())
            } else if let Some(root) = find_repo_root(&exe_dir) {
                (root.join("assets").join("characters"), root)
            } else {
                (exe_dir.join("characters"), exe_dir.clone())
            };
        Paths {
            settings_file: data_dir.join("settings.json"),
            logs_dir: data_dir.join("logs"),
            updates_dir: data_dir.join("updates"),
            exe,
            characters_dir,
            docs_dir,
        }
    })
}
