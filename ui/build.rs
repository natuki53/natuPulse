//! WinUI と .NET ランタイムは設定画面用のフォルダーにだけ配置する。

use std::env;
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

pub fn build(project: &Path, out: &Path) {
    // XAML コンパイラが一時ファイルを作るため、ディレクトリ自体の更新日時は使わない。
    for entry in fs::read_dir(project).expect("WinUI project directory") {
        let path = entry.unwrap().path();
        if path.is_file() {
            println!("cargo:rerun-if-changed={}", path.display());
        }
    }
    println!(
        "cargo:rerun-if-changed={}",
        project.join("../assets/locales").display()
    );
    // OUT_DIR は <profile>/build/ の下。build より下の階層数は Cargo の版で変わるため、名前で探す。
    // XAML はプロファイルを問わず Native AOT。
    let profile = out
        .ancestors()
        .find(|dir| dir.file_name().is_some_and(|name| name == "build"))
        .and_then(Path::parent)
        .expect("Cargo profile directory");
    let destination = profile.join("ui");
    // 既存の配布物・手元のファイルを混ぜないよう、この実行用の出力先を用意する。
    let published = out.join(format!("winui-{}", std::process::id()));
    fs::create_dir(&published).expect("create WinUI build directory");
    let status = Command::new("dotnet")
        .current_dir(project)
        .env("DOTNET_CLI_TELEMETRY_OPTOUT", "1")
        .env("PATH", path_with_vswhere())
        .args([
            "publish",
            "natuPulse.Settings.csproj",
            "-c",
            "Release",
            "-p:RestoreLockedMode=true",
            "-p:TreatWarningsAsErrors=true",
            "-o",
        ])
        .arg(&published)
        .status()
        .expect("WinUI build requires the .NET 10 SDK");
    assert!(status.success(), "could not publish WinUI settings");
    let mut files = Vec::new();
    install(&published, &destination, Path::new(""), &mut files);
    files.sort();
    fs::write(profile.join("winui-files.txt"), files.join("\n")).expect("write UI file list");
    // ビルドツール自身が作った今回の一時出力だけを片付ける。
    fs::remove_dir_all(published).expect("remove WinUI build directory");
}

/// Visual Studio の vcvarsall.bat は vswhere.exe を PATH から探す。見つからないとエラー文が
/// リンカーのパスに混ざって Native AOT のリンクが失敗するため、標準の配置先を加える。
fn path_with_vswhere() -> OsString {
    let path = env::var_os("PATH").unwrap_or_default();
    let Some(program_files) = env::var_os("ProgramFiles(x86)") else {
        return path;
    };
    let installer = PathBuf::from(program_files).join("Microsoft Visual Studio/Installer");
    env::join_paths(env::split_paths(&path).chain([installer])).unwrap_or(path)
}

fn install(source: &Path, dest: &Path, relative: &Path, files: &mut Vec<String>) {
    fs::create_dir_all(dest.join(relative)).unwrap();
    for entry in fs::read_dir(source.join(relative)).unwrap() {
        let entry = entry.unwrap();
        let path = relative.join(entry.file_name());
        let kind = entry.file_type().unwrap();
        if kind.is_dir() {
            install(source, dest, &path, files);
        } else if kind.is_file() && path.extension().is_none_or(|e| e != "pdb") {
            let target = dest.join(&path);
            let contents = fs::read(entry.path()).unwrap();
            if !fs::read(&target).is_ok_and(|current| current == contents) {
                fs::write(&target, contents)
                    .unwrap_or_else(|e| panic!("{}: {e}", target.display()));
            }
            files.push(path.to_string_lossy().replace('\\', "/"));
        }
    }
}
