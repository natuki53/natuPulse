//! natuPulse の開発タスク。
//!
//! ```text
//! cargo xtask gen-placeholder        プレースホルダーキャラクターとアプリアイコンを生成
//! cargo xtask gen-milfy [--from <dir>] ミルフィの確認用画像を生成。--from で新しい作画を取り込む
//! cargo xtask gen-stride <id> [--from <dir>] 小走り5段階を含む各16コマのパックを確認する
//! cargo xtask gen-mamehinata [--from <dir> | --raw <dir>] まめひなたの確認用画像を生成・取り込む
//! cargo xtask check-assets           権利レジストリ・キャラクターパック・未許諾素材の混入を検査
//! cargo xtask stage <out-dir>        リリース用に approved のパックだけを配置
//! ```

mod art;
mod check;
mod gaits;
mod mamehinata;
mod png;
mod stage;

use std::path::PathBuf;
use std::process::ExitCode;

fn repo_root() -> PathBuf {
    // crates/xtask → リポジトリルート
    let p = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("..")
        .join("..")
        .canonicalize()
        .expect("repo root");
    // Windows の canonicalize が付ける `\\?\` 接頭辞を外す（表示と外部ツール連携のため）。
    match p.to_str().and_then(|s| s.strip_prefix(r"\\?\")) {
        Some(s) if !s.starts_with("UNC") => PathBuf::from(s),
        _ => p,
    }
}

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let root = repo_root();
    let result = match args.first().map(String::as_str) {
        Some("gen-placeholder") => art::generate(&root),
        Some("gen-milfy") => match &args[1..] {
            [] => gaits::generate(&root, "milfy", None),
            [flag, input] if flag == "--from" => gaits::generate(&root, "milfy", Some(input.as_ref())),
            _ => Err("usage: cargo xtask gen-milfy [--from <dir>]".into()),
        },
        Some("gen-stride") => match &args[1..] {
            [id] => gaits::generate(&root, id, None),
            [id, flag, input] if flag == "--from" => gaits::generate(&root, id, Some(input.as_ref())),
            _ => Err("usage: cargo xtask gen-stride <id> [--from <dir>]".into()),
        },
        Some("gen-mamehinata") => mamehinata::run_cli(&root, &args[1..]),
        Some("check-assets") => check::run(&root),
        Some("stage") => match args.get(1) {
            Some(out) => stage::run(&root, &PathBuf::from(out)),
            None => Err("usage: cargo xtask stage <out-dir>".into()),
        },
        _ => Err(
            "usage: cargo xtask <gen-placeholder | gen-milfy | gen-mamehinata | gen-stride | check-assets | stage <out-dir>>"
                .into(),
        ),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
