//! リリース成果物用のディレクトリを作る。
//!
//! `approved` かつ要件を満たす権利エントリーのパックだけをコピーし、
//! 同梱するレジストリも配布可能なエントリーだけに絞る。

use std::fs;
use std::path::Path;

use crate::check::{check_pack, load_registry, pack_dirs};

const STAGE_MARKER: &str = ".natupulse-stage";

fn copy(from: &Path, to: &Path) -> Result<(), String> {
    if let Some(dir) = to.parent() {
        fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    fs::copy(from, to)
        .map(|_| ())
        .map_err(|e| format!("copy {} -> {}: {e}", from.display(), to.display()))
}

pub fn run(root: &Path, out: &Path) -> Result<(), String> {
    // 既存ディレクトリは、このツールが作ったもの（マーカーあり）か空の場合だけ消す。
    if out.exists() {
        let empty = fs::read_dir(out)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false);
        if !empty && !out.join(STAGE_MARKER).exists() {
            return Err(format!(
                "{} exists and was not created by `xtask stage`; refusing to overwrite",
                out.display()
            ));
        }
        fs::remove_dir_all(out).map_err(|e| e.to_string())?;
    }
    fs::create_dir_all(out).map_err(|e| e.to_string())?;
    fs::write(out.join(STAGE_MARKER), b"").map_err(|e| e.to_string())?;

    let exe = root.join("target/release/natuPulse.exe");
    if !exe.is_file() {
        return Err(format!(
            "{} not found; run `cargo build --release -p natupulse-app` first",
            exe.display()
        ));
    }
    copy(&exe, &out.join("natuPulse.exe"))?;
    // 設定用の出力ディレクトリを丸ごと入れず、今回の dotnet publish の一覧だけを使う。
    let release = root.join("target/release");
    let ui_files = fs::read_to_string(release.join("winui-files.txt"))
        .map_err(|e| format!("build the WinUI settings first: {e}"))?;
    for name in ui_files.lines() {
        let path = Path::new(name);
        if !path
            .components()
            .all(|p| matches!(p, std::path::Component::Normal(_)))
        {
            return Err(format!("invalid WinUI file name: {name}"));
        }
        copy(&release.join("ui").join(path), &out.join("ui").join(path))?;
    }
    for required in [
        "natuPulse.Settings.exe",
        "SettingsWindow.xbf",
        "Microsoft.ui.xaml.dll",
        "natupulse.ico",
    ] {
        if !out.join("ui").join(required).is_file() {
            return Err(format!("missing WinUI file: {required}"));
        }
    }
    // 配布版にはリポジトリ内の開発資料へのリンクを含まない利用者向けガイドを置く。
    copy(&root.join("docs/USAGE.md"), &out.join("README.md"))?;
    for doc in ["LICENSE", "THIRD_PARTY_NOTICES.md"] {
        copy(&root.join(doc), &out.join(doc))?;
    }

    let registry = load_registry(root)?;
    let mut errors = registry.validate();
    let distributable = registry.distributable_only();
    let chars_out = out.join("characters");
    fs::create_dir_all(&chars_out).map_err(|e| e.to_string())?;

    let mut staged = Vec::new();
    let mut skipped = Vec::new();
    for dir in pack_dirs(&root.join("assets/characters")) {
        let mut pack_errors = Vec::new();
        let Some(m) = check_pack(&dir, &registry, &mut pack_errors) else {
            errors.extend(pack_errors);
            continue;
        };
        if !pack_errors.is_empty() {
            errors.extend(pack_errors);
            continue;
        }
        if distributable.get(&m.rights_id).is_none() {
            skipped.push(m.id.clone());
            continue;
        }
        let dest = chars_out.join(&m.id);
        let mut files: Vec<String> = vec!["manifest.json".into(), "LICENSE.md".into()];
        files.extend(m.motion_files().cloned());
        files.extend(m.idle_frame.iter().cloned());
        if dir.join("preview.png").is_file() {
            files.push("preview.png".into());
        }
        for f in files {
            copy(&dir.join(&f), &dest.join(&f))?;
        }
        staged.push(m.id.clone());
    }
    if !errors.is_empty() {
        for e in &errors {
            eprintln!("  - {e}");
        }
        return Err("registry or pack errors; fix them before staging".into());
    }
    if staged.is_empty() {
        return Err("no distributable character pack; the app would have nothing to show".into());
    }

    // 同梱レジストリは「同梱するパック」に対応するエントリーだけにする。
    let mut bundled = distributable.clone();
    bundled.entries.retain(|e| {
        staged.iter().any(|id| {
            fs::read_to_string(chars_out.join(id).join("manifest.json"))
                .ok()
                .and_then(|t| natupulse_core::character::Manifest::from_json(&t).ok())
                .is_some_and(|m| m.rights_id == e.id)
        })
    });
    fs::write(chars_out.join("registry.json"), bundled.to_json()).map_err(|e| e.to_string())?;

    // 最終確認：同梱レジストリに配布不可のエントリーが無いこと。
    for e in &bundled.entries {
        if !e.is_distributable() {
            return Err(format!(
                "internal error: non-distributable entry {} staged",
                e.id
            ));
        }
    }
    fs::remove_file(out.join(STAGE_MARKER)).ok();
    fs::write(out.join(STAGE_MARKER), b"").map_err(|e| e.to_string())?;
    println!("staged {} pack(s): {}", staged.len(), staged.join(", "));
    if !skipped.is_empty() {
        println!("skipped (not approved): {}", skipped.join(", "));
    }
    println!("output: {}", out.display());
    Ok(())
}
