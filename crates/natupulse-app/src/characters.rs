//! 同梱キャラクターパックの検出。
//!
//! 起動時はマニフェストと権利情報だけを読み、画像は選択中のキャラクターのものだけを
//! `icons::load_frames` で読み込む（未選択キャラクターのフレームは展開しない）。

use std::fs;
use std::path::{Path, PathBuf};

use natupulse_core::character::Manifest;
use natupulse_core::i18n::Lang;
use natupulse_core::rights::{Registry, RightsEntry};

#[derive(Clone, Debug)]
pub struct CharacterPack {
    pub dir: PathBuf,
    pub license: Option<PathBuf>,
    pub manifest: Manifest,
    pub rights: RightsEntry,
}

impl CharacterPack {
    pub fn development_label(&self) -> Option<String> {
        // リリースでは未承認パックを読み込まない。
        (!self.rights.is_distributable()).then(|| format!("DEV: {}", self.rights.status.key()))
    }

    pub fn name(&self, lang: Lang) -> String {
        let name = self.manifest.name.get(lang).to_string();
        if let Some(label) = self.development_label() {
            format!("{name} [{label}]")
        } else {
            name
        }
    }

    pub fn path(&self, rel: &str) -> PathBuf {
        self.dir.join(rel)
    }
}

/// 未承認パックを読み込んでよいか。リリースビルドでは常に不可。
fn allow_unapproved() -> bool {
    cfg!(debug_assertions)
}

pub fn discover(dir: &Path) -> Vec<CharacterPack> {
    let registry = match Registry::load(dir, allow_unapproved()) {
        Ok(r) => r,
        Err(e) => {
            crate::log_error!("character registry unreadable in {}: {e}", dir.display());
            return Vec::new();
        }
    };
    let mut packs = Vec::new();
    let Ok(entries) = fs::read_dir(dir) else {
        return packs;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if !path.is_dir() {
            continue;
        }
        let dir_name = entry.file_name().to_string_lossy().to_string();
        let manifest = match fs::read_to_string(path.join("manifest.json"))
            .map_err(|e| e.to_string())
            .and_then(|t| Manifest::from_json(&t))
        {
            Ok(m) => m,
            Err(e) => {
                crate::log_warn!("skip character '{dir_name}': {e}");
                continue;
            }
        };
        if let Err(errs) = manifest.validate(&dir_name) {
            crate::log_warn!("skip character '{dir_name}': {}", errs.join("; "));
            continue;
        }
        #[cfg(debug_assertions)]
        if manifest
            .motion_files()
            .chain(&manifest.idle_frame)
            .any(|f| !path.join(f).is_file())
        {
            crate::log_warn!("skip incomplete character '{dir_name}'");
            continue;
        }
        let Some(rights) = registry.get(&manifest.rights_id).cloned() else {
            crate::log_warn!(
                "skip character '{dir_name}': no rights entry '{}'",
                manifest.rights_id
            );
            continue;
        };
        if !rights.is_distributable() && !allow_unapproved() {
            crate::log_warn!(
                "skip character '{dir_name}': rights status is {}",
                rights.status.key()
            );
            continue;
        }
        let license = path.join("LICENSE.md");
        packs.push(CharacterPack {
            dir: path,
            license: license.is_file().then_some(license),
            manifest,
            rights,
        });
    }
    packs.sort_by(|a, b| {
        a.manifest
            .name
            .en
            .to_lowercase()
            .cmp(&b.manifest.name.en.to_lowercase())
    });
    packs
}
