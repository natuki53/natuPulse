//! 権利レジストリ・キャラクターパック・未許諾素材の混入検査。

use std::fs;
use std::path::{Path, PathBuf};

use natupulse_core::character::Manifest;
use natupulse_core::rights::{DistributionStatus, Registry};

use crate::png;

/// 画像・3D モデル等、キャラクター素材になり得るファイル拡張子。
const ASSET_EXTENSIONS: &[&str] = &[
    "png",
    "jpg",
    "jpeg",
    "gif",
    "webp",
    "bmp",
    "tga",
    "tif",
    "tiff",
    "dds",
    "psd",
    "clip",
    "kra",
    "ai",
    "svg",
    "ico",
    "fbx",
    "obj",
    "blend",
    "vrm",
    "glb",
    "gltf",
    "unitypackage",
    "prefab",
    "mat",
    "anim",
    "controller",
    "vrca",
    "vrcw",
    "asset",
    "mp4",
    "webm",
    "gif",
];

const SKIP_DIRS: &[&str] = &["target", ".git", "node_modules", ".wix", ".vs", "dist"];

pub fn load_registry(root: &Path) -> Result<Registry, String> {
    Registry::load(&root.join("assets/characters"), true)
}

/// パック 1 つを検証し、マニフェストを返す。
pub fn check_pack(dir: &Path, registry: &Registry, errors: &mut Vec<String>) -> Option<Manifest> {
    let name = dir.file_name()?.to_string_lossy().to_string();
    let manifest_path = dir.join("manifest.json");
    let text = match fs::read_to_string(&manifest_path) {
        Ok(t) => t,
        Err(e) => {
            errors.push(format!("{name}: manifest.json: {e}"));
            return None;
        }
    };
    let manifest = match Manifest::from_json(&text) {
        Ok(m) => m,
        Err(e) => {
            errors.push(format!("{name}: manifest.json: {e}"));
            return None;
        }
    };
    if let Err(es) = manifest.validate(&name) {
        errors.extend(es.into_iter().map(|e| format!("{name}: {e}")));
    }
    match registry.get(&manifest.rights_id) {
        None => errors.push(format!(
            "{name}: rights_id '{}' is not in registry.json",
            manifest.rights_id
        )),
        Some(entry) => match entry.status {
            DistributionStatus::Approved => {
                let blockers = entry.approval_blockers();
                if !blockers.is_empty() {
                    errors.push(format!(
                        "{name}: rights entry '{}' is marked approved but missing requirements: {}",
                        entry.id,
                        blockers.join("; ")
                    ));
                }
            }
            DistributionStatus::Pending => {}
            DistributionStatus::Rejected | DistributionStatus::Retired => {
                errors.push(format!(
                    "{name}: image assets exist for {} rights entry '{}'",
                    entry.status.key(),
                    entry.id
                ));
            }
        },
    }
    if !dir.join("LICENSE.md").is_file() {
        errors.push(format!("{name}: LICENSE.md is missing"));
    }
    let check_png = |rel: &str,
                     expected_dims: &mut Option<(u32, u32)>,
                     errors: &mut Vec<String>| {
        let p = dir.join(rel);
        match fs::read(&p) {
            Err(e) => errors.push(format!("{name}: {rel}: {e}")),
            Ok(data) => match png::read_header(&data) {
                None => errors.push(format!("{name}: {rel}: not a PNG file")),
                Some((w, h, color)) => {
                    if !(16..=512).contains(&w) || w != h {
                        errors.push(format!(
                            "{name}: {rel}: must be square 16..=512 px, got {w}x{h}"
                        ));
                    }
                    if color != 6 {
                        errors.push(format!(
                            "{name}: {rel}: must be RGBA (color type 6) for transparency"
                        ));
                    }
                    if let Some((ew, eh)) = *expected_dims {
                        if (ew, eh) != (w, h) {
                            errors
                                .push(format!("{name}: {rel}: all frames must have the same size"));
                        }
                    } else {
                        *expected_dims = Some((w, h));
                    }
                }
            },
        }
    };
    let mut dims = None;
    for f in manifest.motion_files().chain(&manifest.idle_frame) {
        check_png(f, &mut dims, errors);
    }
    if dir.join("preview.png").is_file() {
        let mut preview_dims = None;
        check_png("preview.png", &mut preview_dims, errors);
    }
    Some(manifest)
}

pub fn pack_dirs(characters: &Path) -> Vec<PathBuf> {
    let mut dirs: Vec<PathBuf> = fs::read_dir(characters)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_dir())
        .collect();
    dirs.sort();
    dirs
}

fn scan_assets(dir: &Path, root: &Path, allowed: &[PathBuf], found: &mut Vec<String>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() {
            if !SKIP_DIRS.contains(&name.as_str()) {
                scan_assets(&path, root, allowed, found);
            }
            continue;
        }
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if ASSET_EXTENSIONS.contains(&ext.as_str()) && !allowed.iter().any(|a| path.starts_with(a))
        {
            found.push(
                path.strip_prefix(root)
                    .unwrap_or(&path)
                    .display()
                    .to_string(),
            );
        }
    }
}

pub fn run(root: &Path) -> Result<(), String> {
    let registry = load_registry(root)?;
    let mut errors = registry.validate();

    let characters = root.join("assets/characters");
    let mut allowed = vec![root.join("assets/icons")];
    let mut dev_only_packs = Vec::new();
    for dir in pack_dirs(&characters) {
        if let Some(m) = check_pack(&dir, &registry, &mut errors) {
            if let Some(entry) = registry.get(&m.rights_id) {
                if entry.is_distributable() || entry.status == DistributionStatus::Pending {
                    for f in m.motion_files().chain(&m.idle_frame) {
                        allowed.push(dir.join(f));
                    }
                    if dir.join("preview.png").is_file() {
                        allowed.push(dir.join("preview.png"));
                    }
                    if !entry.is_distributable() {
                        dev_only_packs.push(m.id);
                    }
                }
            }
        }
    }

    // 承認済み・検証中パックの宣言済みフレームとアプリアイコン以外の素材ファイルを検出する。
    let mut stray = Vec::new();
    scan_assets(root, root, &allowed, &mut stray);
    for s in stray {
        errors.push(format!("unapproved asset file outside approved packs: {s}"));
    }

    let approved = registry
        .entries
        .iter()
        .filter(|e| e.is_distributable())
        .count();
    let candidates = registry.entries.iter().filter(|e| !e.self_owned).count();
    println!(
        "registry: {} entries ({} avatar candidates, {} distributable)",
        registry.entries.len(),
        candidates,
        approved
    );
    if !dev_only_packs.is_empty() {
        println!(
            "dev-only packs (pending, excluded from release): {}",
            dev_only_packs.join(", ")
        );
    }
    for e in &registry.entries {
        println!(
            "  {:<18} {:<9} group={}",
            e.id,
            e.status.key(),
            e.group.as_deref().unwrap_or("-")
        );
    }

    if errors.is_empty() {
        println!("check-assets: OK");
        Ok(())
    } else {
        for e in &errors {
            eprintln!("  - {e}");
        }
        Err(format!("check-assets found {} problem(s)", errors.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use natupulse_core::character::LocalizedText;
    use natupulse_core::rights::{Permission, RightsEntry, TermsDocument};

    #[test]
    fn repo_assets_pass_check() {
        let root = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("..")
            .join("..");
        run(&root).expect("repository assets should pass check-assets");
    }

    #[test]
    fn rejected_rights_entry_fails_pack_check() {
        let temp = std::env::temp_dir().join("natupulse-xtask-check-rejected");
        let _ = fs::remove_dir_all(&temp);
        fs::create_dir_all(temp.join("frames")).unwrap();
        let px = png::encode_rgba(24, 24, &[0u8; 24 * 24 * 4]);
        fs::write(temp.join("frames/a.png"), &px).unwrap();
        fs::write(temp.join("frames/b.png"), &px).unwrap();
        fs::write(temp.join("LICENSE.md"), "test").unwrap();
        let dir_name = temp.file_name().unwrap().to_string_lossy().to_string();
        let manifest = format!(
            r#"{{"format_version":1,"id":"{dir_name}","name":{{"en":"T"}},"rights_id":"{dir_name}","frames":["frames/a.png","frames/b.png"]}}"#
        );
        fs::write(temp.join("manifest.json"), manifest).unwrap();

        let mk_reg = |status| Registry {
            format_version: 1,
            entries: vec![RightsEntry {
                id: dir_name.clone(),
                avatar_name: LocalizedText {
                    en: "T".into(),
                    ja: None,
                },
                group: Some("A".into()),
                original_author: Some("Author".into()),
                booth_url: None,
                terms: vec![TermsDocument {
                    label: "T".into(),
                    url: "https://example.com/terms".into(),
                }],
                terms_version: None,
                terms_checked_on: None,
                guideline_url: None,
                derivative_permission: Permission::Allowed,
                bundling_permission: Permission::Conditional,
                commercial_and_donation_terms: None,
                credit: None,
                illustrator: None,
                status,
                evidence: None,
                self_owned: false,
                notes: None,
            }],
        };

        let mut pending_errors = Vec::new();
        assert!(check_pack(
            &temp,
            &mk_reg(DistributionStatus::Pending),
            &mut pending_errors
        )
        .is_some());
        assert!(pending_errors.is_empty(), "{pending_errors:?}");

        let mut rejected_errors = Vec::new();
        check_pack(
            &temp,
            &mk_reg(DistributionStatus::Rejected),
            &mut rejected_errors,
        );
        assert!(
            rejected_errors.iter().any(|e| e.contains("rejected")),
            "{rejected_errors:?}"
        );
        let _ = fs::remove_dir_all(&temp);
    }
}
