//! ユーザー設定（`%LOCALAPPDATA%\natuPulse\settings.json`）。
//!
//! * 未知のフィールドは無視し、不正な値は項目単位で既定値に戻す。
//! * JSON 全体が壊れている場合は呼び出し側で既定値に復旧する。
//! * 保存は一時ファイルへ書き込んでから置き換える（アトミック保存）。

use std::fs;
use std::io::Write;
use std::path::Path;

use serde::de::DeserializeOwned;
use serde::{Deserialize, Deserializer, Serialize};

use crate::metrics::{MetricKind, MetricSet};

pub const SETTINGS_SCHEMA_VERSION: u32 = 2;
pub const INTERVALS_MS: [u16; 4] = [500, 1000, 2000, 5000];
const DEFAULT_INTERVAL_MS: u16 = 1000;

fn default_metrics() -> Vec<MetricKind> {
    use MetricKind::*;
    vec![Cpu, Gpu, Ram, Vram]
}

// 空のリストは全項目オフ。不正な値や型は既定の 4 項目に戻す。
fn read_metrics<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<MetricKind>, D::Error> {
    let value = serde_json::Value::deserialize(d)?;
    Ok(Vec::deserialize(value).unwrap_or_else(|_| default_metrics()))
}
/// 100% は旧スケールの 80%（Windows の通知アイコンの 1.2 倍）。
pub const DEFAULT_TASKBAR_SIZE: u16 = 100;
pub const MIN_TASKBAR_SIZE: u16 = 80;
pub const MAX_TASKBAR_SIZE: u16 = 235;
pub const TASKBAR_SIZE_STEP: u16 = 5;

pub fn taskbar_size(value: u16) -> u16 {
    if !(MIN_TASKBAR_SIZE..=MAX_TASKBAR_SIZE).contains(&value) {
        return DEFAULT_TASKBAR_SIZE;
    }
    ((value + TASKBAR_SIZE_STEP / 2) / TASKBAR_SIZE_STEP) * TASKBAR_SIZE_STEP
}
pub const DEFAULT_CHARACTER: &str = "placeholder";

/// 配色。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemePreference {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemePreference {
    pub const ALL: [ThemePreference; 3] = [
        ThemePreference::System,
        ThemePreference::Light,
        ThemePreference::Dark,
    ];
    pub fn key(self) -> &'static str {
        match self {
            ThemePreference::System => "theme.system",
            ThemePreference::Light => "theme.light",
            ThemePreference::Dark => "theme.dark",
        }
    }
}

/// 表示言語。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LanguagePreference {
    #[default]
    System,
    Ja,
    En,
}

impl LanguagePreference {
    pub const ALL: [LanguagePreference; 3] = [
        LanguagePreference::System,
        LanguagePreference::Ja,
        LanguagePreference::En,
    ];
}

/// 使用率パネルの表示形式。以前の設定ファイルでは従来のバー表示を使う。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum PanelStyle {
    #[default]
    Bars,
    Graphs,
    Numbers,
}

impl PanelStyle {
    pub const ALL: [Self; 3] = [Self::Bars, Self::Graphs, Self::Numbers];

    pub fn key(self) -> &'static str {
        match self {
            Self::Bars => "panel.bars",
            Self::Graphs => "panel.graphs",
            Self::Numbers => "panel.numbers",
        }
    }
}

/// GPU の選択。LUID は再起動で変わるため、ベンダー ID・デバイス ID・名称で識別する。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct GpuSelector {
    pub vendor_id: u32,
    pub device_id: u32,
    pub name: String,
    /// 同一型番が複数ある場合の出現順（0 始まり）。
    #[serde(default)]
    pub ordinal: u32,
}

/// 永続化する設定。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    #[serde(deserialize_with = "lenient")]
    pub schema_version: u32,
    #[serde(deserialize_with = "lenient")]
    pub character: String,
    #[serde(deserialize_with = "lenient")]
    pub metric: MetricKind,
    #[serde(deserialize_with = "read_metrics")]
    pub enabled_metrics: Vec<MetricKind>,
    #[serde(deserialize_with = "lenient")]
    pub interval_ms: u16,
    #[serde(deserialize_with = "lenient")]
    pub taskbar_size_percent: u16,
    /// 全 GPU 表示中は個別の選択を使わない。
    #[serde(deserialize_with = "lenient")]
    pub all_gpus: bool,
    /// `all_gpus` がオフのとき `None` は自動選択。
    #[serde(deserialize_with = "lenient")]
    pub gpu: Option<GpuSelector>,
    #[serde(deserialize_with = "lenient")]
    pub theme: ThemePreference,
    #[serde(deserialize_with = "lenient")]
    pub panel_style: PanelStyle,
    #[serde(deserialize_with = "lenient")]
    pub pause_in_vrchat: bool,
    #[serde(deserialize_with = "lenient")]
    pub pause_in_game: bool,
    #[serde(deserialize_with = "lenient")]
    pub language: LanguagePreference,
    /// GitHub Releases への更新確認（既定は無効：オプトイン）。
    #[serde(deserialize_with = "lenient")]
    pub update_check: bool,
    #[serde(deserialize_with = "lenient")]
    pub first_run_completed: bool,
    #[serde(deserialize_with = "lenient")]
    pub last_update_check_unix: Option<u64>,
    #[serde(deserialize_with = "lenient")]
    pub skipped_version: Option<String>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema_version: SETTINGS_SCHEMA_VERSION,
            character: DEFAULT_CHARACTER.to_string(),
            metric: MetricKind::Cpu,
            enabled_metrics: default_metrics(),
            interval_ms: DEFAULT_INTERVAL_MS,
            taskbar_size_percent: DEFAULT_TASKBAR_SIZE,
            all_gpus: false,
            gpu: None,
            theme: ThemePreference::System,
            panel_style: PanelStyle::default(),
            pause_in_vrchat: false,
            pause_in_game: false,
            language: LanguagePreference::System,
            update_check: false,
            first_run_completed: false,
            last_update_check_unix: None,
            skipped_version: None,
        }
    }
}

/// 項目単位で寛容にデシリアライズする（型が違う・未知の列挙値などは既定値）。
fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: DeserializeOwned + Default,
{
    let value = serde_json::Value::deserialize(d)?;
    Ok(T::deserialize(value).unwrap_or_default())
}

/// 設定の読み込み結果。
#[derive(Debug, PartialEq)]
pub enum LoadOutcome {
    /// 正常に読み込んだ。
    Loaded(Settings),
    /// ファイルが存在しない（初回起動）。
    Missing,
    /// 破損していたため既定値を使う。
    Corrupted(Settings, String),
}

impl Settings {
    pub fn enabled(&self) -> MetricSet {
        self.enabled_metrics
            .iter()
            .copied()
            .fold(MetricSet::EMPTY, MetricSet::with)
    }

    pub fn set_measurement(&mut self, kind: MetricKind, enabled: bool) {
        if enabled {
            self.enabled_metrics.push(kind);
        } else {
            self.enabled_metrics.retain(|&k| k != kind);
        }
        self.normalize_metrics();
    }

    fn normalize_metrics(&mut self) {
        let enabled = self.enabled();
        self.enabled_metrics = MetricKind::ALL
            .into_iter()
            .filter(|&k| enabled.contains(k))
            .collect();
        if !enabled.contains(self.metric) {
            if let Some(&first) = self.enabled_metrics.first() {
                self.metric = first;
            }
        }
    }

    /// JSON 文字列から読み込み、値を正規化する。
    pub fn from_json(text: &str) -> Result<Settings, String> {
        let text = text.trim_start_matches('\u{feff}');
        let value: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
        if !value.is_object() {
            return Err("settings root is not an object".into());
        }
        let had_size = value.get("taskbar_size_percent").is_some();
        let mut s: Settings = serde_json::from_value(value).map_err(|e| e.to_string())?;
        if s.schema_version == 1 && had_size {
            // 旧 80% → 新 100%。設定項目が無かった版は新しい標準値を使用する。
            s.taskbar_size_percent = match s.taskbar_size_percent {
                65..=190 => {
                    ((s.taskbar_size_percent * 5 + 2) / 4).clamp(MIN_TASKBAR_SIZE, MAX_TASKBAR_SIZE)
                }
                _ => DEFAULT_TASKBAR_SIZE,
            };
        }
        s.normalize();
        Ok(s)
    }

    pub fn to_json(&self) -> String {
        // 構造体のシリアライズは失敗しない。
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into())
    }

    /// 範囲外・不正な値を補正する。
    pub fn normalize(&mut self) {
        self.schema_version = SETTINGS_SCHEMA_VERSION;
        self.normalize_metrics();
        if !INTERVALS_MS.contains(&self.interval_ms) {
            self.interval_ms = DEFAULT_INTERVAL_MS;
        }
        self.taskbar_size_percent = taskbar_size(self.taskbar_size_percent);
        if !crate::character::is_valid_id(&self.character) {
            self.character = DEFAULT_CHARACTER.to_string();
        }
        if self.all_gpus {
            self.gpu = None;
        }
        if let Some(gpu) = &mut self.gpu {
            gpu.name.truncate(256);
        }
        if let Some(v) = &self.skipped_version {
            if crate::version::Version::parse(v).is_none() {
                self.skipped_version = None;
            }
        }
    }

    /// ファイルから読み込む。破損時は退避して既定値を返す。
    pub fn load(path: &Path) -> LoadOutcome {
        let text = match fs::read_to_string(path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return LoadOutcome::Missing,
            Err(e) => {
                return LoadOutcome::Corrupted(Settings::default(), format!("read error: {e}"));
            }
        };
        match Settings::from_json(&text) {
            Ok(s) => LoadOutcome::Loaded(s),
            Err(e) => {
                // 破損ファイルは調査用に 1 世代だけ退避する。
                let backup = path.with_extension("json.broken");
                let _ = fs::rename(path, &backup);
                LoadOutcome::Corrupted(Settings::default(), e)
            }
        }
    }

    /// アトミックに保存する（同一ディレクトリの一時ファイルに書いてから rename）。
    pub fn save_atomic(&self, path: &Path) -> std::io::Result<()> {
        write_atomic(path, self.to_json().as_bytes())
    }
}

/// 一時ファイル経由でファイルを置き換える。
pub fn write_atomic(path: &Path, data: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("tmp");
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(data)?;
        f.sync_all()?;
    }
    // Windows の std::fs::rename は既存ファイルを置き換える（MOVEFILE_REPLACE_EXISTING 相当）。
    match fs::rename(&tmp, path) {
        Ok(()) => Ok(()),
        Err(e) => {
            let _ = fs::remove_file(&tmp);
            Err(e)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> std::path::PathBuf {
        let dir =
            std::env::temp_dir().join(format!("natupulse-test-{}-{}", name, std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn defaults_are_sane() {
        let s = Settings::default();
        assert_eq!(s.metric, MetricKind::Cpu);
        assert_eq!(s.character, "placeholder");
        assert!(!s.update_check, "更新確認はオプトイン");
    }

    #[test]
    fn measurement_preferences_survive_changes_and_legacy_files() {
        use MetricKind::*;
        let mut s = Settings::from_json(r#"{"metric":"gpu","show_cpu_number":true}"#).unwrap();
        assert_eq!(s.enabled_metrics, [Cpu, Gpu, Ram, Vram]);
        assert_eq!(s.interval_ms, 1000);
        s.set_measurement(Gpu, false);
        assert_eq!(s.metric, Cpu);
        for kind in MetricKind::ALL {
            s.set_measurement(kind, false);
        }
        assert!(Settings::from_json(&s.to_json())
            .unwrap()
            .enabled()
            .is_empty());
        s.set_measurement(Storage, true);
        s.set_measurement(Network, true);
        s.set_measurement(Network, true);
        s.set_measurement(Cpu, true);
        assert_eq!(s.enabled_metrics, [Cpu, Network, Storage]);
        assert_eq!(s.metric, Storage);
        for ms in INTERVALS_MS {
            s.interval_ms = ms;
            assert_eq!(Settings::from_json(&s.to_json()).unwrap(), s);
        }
    }

    #[test]
    fn invalid_measurement_preferences_fall_back() {
        let s =
            Settings::from_json(r#"{"enabled_metrics":"cpu","interval_ms":1,"character":"test"}"#)
                .unwrap();
        assert_eq!(s.enabled_metrics, default_metrics());
        assert_eq!(s.interval_ms, 1000);
        assert_eq!(s.character, "test");
    }

    #[test]
    fn game_pause_is_independent_and_opt_in() {
        for text in [
            "{}",
            r#"{"pause_in_vrchat":true}"#,
            r#"{"pause_in_game":"yes"}"#,
        ] {
            assert!(!Settings::from_json(text).unwrap().pause_in_game);
        }
        let s = Settings {
            pause_in_game: true,
            ..Default::default()
        };
        let saved = Settings::from_json(&s.to_json()).unwrap();
        assert!(saved.pause_in_game);
        assert!(!saved.pause_in_vrchat);
    }

    #[test]
    fn vrchat_pause_is_opt_in() {
        for text in ["{}", r#"{"pause_in_vrchat":"yes"}"#] {
            assert!(!Settings::from_json(text).unwrap().pause_in_vrchat);
        }
        let s = Settings {
            pause_in_vrchat: true,
            ..Settings::default()
        };
        assert!(Settings::from_json(&s.to_json()).unwrap().pause_in_vrchat);
    }

    #[test]
    fn all_gpus_is_explicit_and_overrides_an_old_device() {
        let mut s = Settings::from_json("{}").unwrap();
        assert!(!s.all_gpus);
        s.all_gpus = true;
        s.gpu = Some(GpuSelector {
            vendor_id: 1,
            device_id: 2,
            name: "GPU".into(),
            ordinal: 0,
        });
        let parsed = Settings::from_json(&s.to_json()).unwrap();
        assert!(parsed.all_gpus);
        assert!(parsed.gpu.is_none());
    }

    #[test]
    fn roundtrip() {
        let s = Settings {
            taskbar_size_percent: 125,
            metric: MetricKind::Vram,
            gpu: Some(GpuSelector {
                vendor_id: 0x10de,
                device_id: 0x2c02,
                name: "GPU".into(),
                ordinal: 0,
            }),
            ..Settings::default()
        };
        let parsed = Settings::from_json(&s.to_json()).unwrap();
        assert_eq!(parsed, s);
    }

    #[test]
    fn invalid_fields_fall_back_individually() {
        let json = r#"{"metric":"bogus","speed":"fast","character":"../evil","show_cpu_number":"yes","unknown":1}"#;
        let s = Settings::from_json(json).unwrap();
        assert_eq!(s.metric, MetricKind::Cpu);
        assert!(!s.to_json().contains("\"speed\""));
        assert_eq!(s.character, DEFAULT_CHARACTER);
        assert!(!s.to_json().contains("show_cpu_number"));
    }

    #[test]
    fn panel_style_roundtrips_and_retired_second_icon_is_ignored() {
        let mut s = Settings::from_json(
            r#"{"show_cpu_number":true,"panel_style":"unknown","metric":"ram"}"#,
        )
        .unwrap();
        assert_eq!(s.panel_style, PanelStyle::Bars);
        assert_eq!(s.metric, MetricKind::Ram);
        assert!(!s.to_json().contains("show_cpu_number"));
        for style in PanelStyle::ALL {
            s.panel_style = style;
            assert_eq!(Settings::from_json(&s.to_json()).unwrap(), s);
        }
    }

    #[test]
    fn taskbar_sizes_have_safe_defaults_and_steps() {
        for invalid in ["0", "-1", "65536", "null", "236", "\"large\""] {
            let json = format!(r#"{{"taskbar_size_percent":{invalid}}}"#);
            assert_eq!(
                Settings::from_json(&json).unwrap().taskbar_size_percent,
                100
            );
        }
        assert_eq!(taskbar_size(80), 80);
        assert_eq!(taskbar_size(107), 105);
        assert_eq!(taskbar_size(188), 190);
        assert_eq!(Settings::from_json("{}").unwrap().taskbar_size_percent, 100);
    }

    #[test]
    fn old_80_percent_becomes_100_exactly_once() {
        for (old, new) in [(65, 80), (80, 100), (100, 125), (140, 175), (190, 235)] {
            let json =
                format!(r#"{{"schema_version":1,"metric":"gpu","taskbar_size_percent":{old}}}"#);
            let upgraded = Settings::from_json(&json).unwrap();
            assert_eq!(upgraded.schema_version, 2);
            assert_eq!(upgraded.taskbar_size_percent, new);
            assert_eq!(upgraded.metric, MetricKind::Gpu);
            assert_eq!(Settings::from_json(&upgraded.to_json()).unwrap(), upgraded);
        }
        assert_eq!(
            Settings::from_json(r#"{"schema_version":1}"#)
                .unwrap()
                .taskbar_size_percent,
            100
        );
    }

    #[test]
    fn old_speed_is_ignored_without_resetting_other_preferences() {
        let previous = r#"{"speed":"very_fast","character":"local","metric":"gpu","theme":"dark"}"#;
        let s = Settings::from_json(previous).unwrap();
        assert_eq!(s.character, "local");
        assert_eq!(s.metric, MetricKind::Gpu);
        assert_eq!(s.theme, ThemePreference::Dark);
        assert!(!s.to_json().contains("\"speed\""));
    }

    #[test]
    fn bom_is_accepted() {
        let s = Settings::from_json("\u{feff}{\"metric\":\"gpu\"}").unwrap();
        assert_eq!(s.metric, MetricKind::Gpu);
    }

    #[test]
    fn non_object_is_error() {
        assert!(Settings::from_json("[]").is_err());
        assert!(Settings::from_json("{").is_err());
    }

    #[test]
    fn load_missing_and_corrupted() {
        let dir = temp_dir("load");
        let path = dir.join("settings.json");
        assert_eq!(Settings::load(&path), LoadOutcome::Missing);
        fs::write(&path, "{ not json").unwrap();
        match Settings::load(&path) {
            LoadOutcome::Corrupted(s, _) => assert_eq!(s, Settings::default()),
            other => panic!("{other:?}"),
        }
        assert!(dir.join("settings.json.broken").exists());
        assert!(!path.exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn atomic_save_replaces_existing() {
        let dir = temp_dir("save");
        let path = dir.join("settings.json");
        let mut s = Settings::default();
        s.save_atomic(&path).unwrap();
        s.metric = MetricKind::Ram;
        s.save_atomic(&path).unwrap();
        match Settings::load(&path) {
            LoadOutcome::Loaded(loaded) => assert_eq!(loaded.metric, MetricKind::Ram),
            other => panic!("{other:?}"),
        }
        assert!(!dir.join("settings.tmp").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn invalid_skipped_version_is_cleared() {
        let s = Settings::from_json(r#"{"skipped_version":"not-a-version"}"#).unwrap();
        assert_eq!(s.skipped_version, None);
    }
}
