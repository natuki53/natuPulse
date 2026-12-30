//! Windows リソース（アイコン・マニフェスト・バージョン情報）を .res として生成し、リンクする。
//!
//! rc.exe や追加の build 依存を使わず、RES ファイル形式を直接書き出す。
//! MSVC の link.exe は .res を入力として受け付ける。

#[path = "../../ui/build.rs"]
mod settings_ui;

use std::env;
use std::fs;
use std::path::PathBuf;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const RT_VERSION: u16 = 16;
const RT_MANIFEST: u16 = 24;
const LANG_EN_US: u16 = 0x0409;

fn pad4(v: &mut Vec<u8>) {
    while v.len() % 4 != 0 {
        v.push(0);
    }
}

fn u16le(v: &mut Vec<u8>, x: u16) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn u32le(v: &mut Vec<u8>, x: u32) {
    v.extend_from_slice(&x.to_le_bytes());
}

fn utf16z(v: &mut Vec<u8>, s: &str) {
    for c in s.encode_utf16() {
        u16le(v, c);
    }
    u16le(v, 0);
}

/// RES ファイルの 1 エントリー（型・名前とも数値 ID）。
fn resource(out: &mut Vec<u8>, kind: u16, id: u16, flags: u16, data: &[u8]) {
    u32le(out, data.len() as u32);
    u32le(out, 32);
    u16le(out, 0xFFFF);
    u16le(out, kind);
    u16le(out, 0xFFFF);
    u16le(out, id);
    u32le(out, 0); // DataVersion
    u16le(out, flags);
    u16le(out, LANG_EN_US);
    u32le(out, 0); // Version
    u32le(out, 0); // Characteristics
    out.extend_from_slice(data);
    pad4(out);
}

/// VERSIONINFO のブロック。
fn block(key: &str, w_type: u16, value: &[u8], value_len: u16, children: &[Vec<u8>]) -> Vec<u8> {
    let mut b = Vec::new();
    u16le(&mut b, 0); // wLength（後で設定）
    u16le(&mut b, value_len);
    u16le(&mut b, w_type);
    utf16z(&mut b, key);
    pad4(&mut b);
    b.extend_from_slice(value);
    for c in children {
        pad4(&mut b);
        b.extend_from_slice(c);
    }
    let len = b.len() as u16;
    b[0..2].copy_from_slice(&len.to_le_bytes());
    b
}

fn string_entry(key: &str, value: &str) -> Vec<u8> {
    let mut v = Vec::new();
    utf16z(&mut v, value);
    block(key, 1, &v, (value.encode_utf16().count() + 1) as u16, &[])
}

fn version_info(version: &str) -> Vec<u8> {
    let nums: Vec<u16> = version
        .split(['.', '-', '+'])
        .take(3)
        .map(|p| p.parse().unwrap_or(0))
        .collect();
    let (ma, mi, pa) = (
        nums[0] as u32,
        nums.get(1).copied().unwrap_or(0) as u32,
        nums.get(2).copied().unwrap_or(0) as u32,
    );
    let mut fixed = Vec::new();
    u32le(&mut fixed, 0xFEEF_04BD);
    u32le(&mut fixed, 0x0001_0000);
    for _ in 0..2 {
        u32le(&mut fixed, (ma << 16) | mi);
        u32le(&mut fixed, pa << 16);
    }
    u32le(&mut fixed, 0x3F); // FileFlagsMask
    u32le(&mut fixed, 0); // FileFlags
    u32le(&mut fixed, 0x0004_0004); // VOS_NT_WINDOWS32
    u32le(&mut fixed, 1); // VFT_APP
    u32le(&mut fixed, 0);
    u32le(&mut fixed, 0);
    u32le(&mut fixed, 0);

    let strings = vec![
        string_entry("CompanyName", "natuPulse contributors"),
        string_entry("FileDescription", "natuPulse"),
        string_entry("FileVersion", version),
        string_entry("InternalName", "natuPulse"),
        string_entry(
            "LegalCopyright",
            "Copyright (c) natuPulse contributors. MIT License.",
        ),
        string_entry("OriginalFilename", "natuPulse.exe"),
        string_entry("ProductName", "natuPulse"),
        string_entry("ProductVersion", version),
    ];
    let table = block("040904B0", 1, &[], 0, &strings);
    let sfi = block("StringFileInfo", 1, &[], 0, &[table]);
    let mut translation = Vec::new();
    u16le(&mut translation, 0x0409);
    u16le(&mut translation, 0x04B0);
    let var = block("Translation", 0, &translation, 4, &[]);
    let vfi = block("VarFileInfo", 1, &[], 0, &[var]);
    block(
        "VS_VERSION_INFO",
        0,
        &fixed,
        fixed.len() as u16,
        &[sfi, vfi],
    )
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let ico_path = manifest_dir.join("../../assets/icons/natupulse.ico");
    let manifest_path = manifest_dir.join("natupulse.manifest");
    println!("cargo:rerun-if-changed={}", ico_path.display());
    println!("cargo:rerun-if-changed={}", manifest_path.display());
    println!("cargo:rerun-if-env-changed=NATUPULSE_UPDATE_REPO");
    println!("cargo:rerun-if-env-changed=NATUPULSE_SIGNER_SUBJECT");

    if env::var("CARGO_CFG_TARGET_ENV").as_deref() != Ok("msvc") {
        return;
    }

    let mut res = Vec::new();
    // 先頭の空エントリー（RES ファイルの規約）
    resource(&mut res, 0, 0, 0, &[]);

    let ico = fs::read(&ico_path)
        .expect("assets/icons/natupulse.ico (run `cargo xtask gen-placeholder`)");
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    let mut group = Vec::new();
    u16le(&mut group, 0);
    u16le(&mut group, 1);
    u16le(&mut group, count as u16);
    for i in 0..count {
        let e = &ico[6 + i * 16..6 + (i + 1) * 16];
        let size = u32::from_le_bytes(e[8..12].try_into().unwrap()) as usize;
        let offset = u32::from_le_bytes(e[12..16].try_into().unwrap()) as usize;
        let id = (i + 1) as u16;
        resource(&mut res, RT_ICON, id, 0x1010, &ico[offset..offset + size]);
        group.extend_from_slice(&e[0..12]);
        u16le(&mut group, id);
    }
    // アイコングループ ID 1（エクスプローラー・ウィンドウ・ダイアログで使用）
    resource(&mut res, RT_GROUP_ICON, 1, 0x1030, &group);
    resource(
        &mut res,
        RT_MANIFEST,
        1,
        0x0030,
        &fs::read(&manifest_path).unwrap(),
    );
    resource(
        &mut res,
        RT_VERSION,
        1,
        0x0030,
        &version_info(&env::var("CARGO_PKG_VERSION").unwrap()),
    );

    let out = PathBuf::from(env::var("OUT_DIR").unwrap()).join("natupulse.res");
    fs::write(&out, res).unwrap();
    if env::var("TARGET").as_deref() == Ok("x86_64-pc-windows-msvc") {
        settings_ui::build(&manifest_dir.join("../../ui"), out.parent().unwrap());
    }
    println!("cargo:rustc-link-arg-bins={}", out.display());
    // リンカーが既定のマニフェストを生成して重複しないようにする。
    println!("cargo:rustc-link-arg-bins=/MANIFEST:NO");
}
