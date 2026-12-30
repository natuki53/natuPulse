//! キャラクターパックのマニフェスト（`characters/<id>/manifest.json`）。
//!
//! キャラクターの追加はデータ（マニフェストと PNG 連番）だけで行い、
//! キャラクター固有のコードを追加しない設計にする。

use serde::{Deserialize, Serialize};

use crate::animation::{SpeedProfile, JOG_LEVELS};
use crate::i18n::Lang;

pub const MANIFEST_FORMAT_VERSION: u32 = 1;
pub const MIN_FRAMES: usize = 2;
pub const MAX_FRAMES: usize = 24;

/// 言語別テキスト。英語を必須、日本語を任意とする。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocalizedText {
    pub en: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ja: Option<String>,
}

impl LocalizedText {
    pub fn get(&self, lang: Lang) -> &str {
        match lang {
            Lang::Ja => self
                .ja
                .as_deref()
                .filter(|s| !s.is_empty())
                .unwrap_or(&self.en),
            Lang::En => &self.en,
        }
    }
}

/// フレームの色の扱い。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tint {
    /// アルファ値だけを使い、タスクバーの配色に合わせて単色化する（シルエット向け）。
    #[default]
    Auto,
    /// PNG の色をそのまま使う。
    None,
}

/// 拡大縮小の補間方法。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Scaling {
    /// 高品質補間（線画・シルエット向け）。
    #[default]
    Smooth,
    /// 最近傍補間（ドット絵向け）。
    Pixel,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Manifest {
    pub format_version: u32,
    /// ディレクトリ名と一致する ID（英小文字・数字・ハイフン）。
    pub id: String,
    pub name: LocalizedText,
    /// 権利管理レジストリ（`characters/registry.json`）のエントリー ID。
    pub rights_id: String,
    /// 走行アニメーションのフレーム（パック内の相対パス）。
    pub frames: Vec<String>,
    /// 低負荷時の歩行アニメーションのフレーム（任意。省略時は `frames` を使う）。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub walk_frames: Vec<String>,
    /// 歩きから走りにつながる小走り。遅い順に各段階を歩行と同じ位相で並べる。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub jog_frames: Vec<Vec<String>>,
    /// 待機・停止時の静止画。省略時は先頭フレーム。
    #[serde(default)]
    pub idle_frame: Option<String>,
    #[serde(default)]
    pub tint: Tint,
    #[serde(default)]
    pub scaling: Scaling,
    /// 同じ枚数の歩行と走行を持つパックは自動的に段階加速を使う。
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub speed_profile: Option<SpeedProfile>,
    /// フレーム数の違いを補正する速度倍率（0.25〜4.0、既定 1.0）。
    #[serde(default = "one")]
    pub frame_rate_scale: f32,
}

fn one() -> f32 {
    1.0
}

/// キャラクター ID として妥当か（パス区切りや `..` を含まない）。
pub fn is_valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 64
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && !id.starts_with('-')
        && !id.ends_with('-')
}

/// パック内の相対パスとして安全か。
pub fn is_safe_relative_path(p: &str) -> bool {
    if p.is_empty() || p.len() > 200 || p.contains(':') || p.starts_with('/') || p.starts_with('\\')
    {
        return false;
    }
    p.split(['/', '\\'])
        .all(|seg| !seg.is_empty() && seg != "." && seg != "..")
}

impl Manifest {
    pub fn profile(&self) -> SpeedProfile {
        self.speed_profile.unwrap_or({
            if self.frames.len() == self.walk_frames.len() && !self.frames.is_empty() {
                SpeedProfile::Stride
            } else {
                SpeedProfile::Default
            }
        })
    }

    pub fn staged(&self) -> bool {
        self.profile() == SpeedProfile::Stride && self.frames.len() == self.walk_frames.len()
    }

    pub fn motion_files(&self) -> impl Iterator<Item = &String> {
        self.frames
            .iter()
            .chain(&self.walk_frames)
            .chain(self.jog_frames.iter().flatten())
    }

    pub fn from_json(text: &str) -> Result<Manifest, String> {
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())
    }

    /// 構造を検証する。`dir_name` はパックのディレクトリ名。
    pub fn validate(&self, dir_name: &str) -> Result<(), Vec<String>> {
        let mut errors = Vec::new();
        if self.format_version != MANIFEST_FORMAT_VERSION {
            errors.push(format!(
                "unsupported format_version {}",
                self.format_version
            ));
        }
        if !is_valid_id(&self.id) {
            errors.push(format!("invalid id '{}'", self.id));
        }
        if self.id != dir_name {
            errors.push(format!(
                "id '{}' does not match directory '{}'",
                self.id, dir_name
            ));
        }
        if !is_valid_id(&self.rights_id) {
            errors.push(format!("invalid rights_id '{}'", self.rights_id));
        }
        if self.name.en.trim().is_empty() {
            errors.push("name.en is empty".into());
        }
        if !(MIN_FRAMES..=MAX_FRAMES).contains(&self.frames.len()) {
            errors.push(format!(
                "frame count {} is outside {}..={}",
                self.frames.len(),
                MIN_FRAMES,
                MAX_FRAMES
            ));
        }
        if !self.walk_frames.is_empty()
            && !(MIN_FRAMES..=MAX_FRAMES).contains(&self.walk_frames.len())
        {
            errors.push(format!(
                "walk_frames count {} is outside {}..={}",
                self.walk_frames.len(),
                MIN_FRAMES,
                MAX_FRAMES
            ));
        }
        if !self.jog_frames.is_empty()
            && (!self.staged()
                || self.jog_frames.len() != JOG_LEVELS
                || self
                    .jog_frames
                    .iter()
                    .any(|level| level.len() != self.frames.len()))
        {
            errors.push(format!("jog_frames requires {JOG_LEVELS} levels matching walk and run counts with stride playback"));
        }
        for f in self.motion_files().chain(&self.idle_frame) {
            if !is_safe_relative_path(f) {
                errors.push(format!("unsafe frame path '{f}'"));
            } else if !f.to_ascii_lowercase().ends_with(".png") {
                errors.push(format!("frame '{f}' is not a .png file"));
            }
        }
        if !(0.25..=4.0).contains(&self.frame_rate_scale) || self.frame_rate_scale.is_nan() {
            errors.push(format!(
                "frame_rate_scale {} is outside 0.25..=4.0",
                self.frame_rate_scale
            ));
        }
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"{
        "format_version": 1,
        "id": "placeholder",
        "name": { "en": "Placeholder", "ja": "プレースホルダー" },
        "rights_id": "placeholder",
        "frames": ["frames/run_00.png", "frames/run_01.png"],
        "idle_frame": "frames/idle.png",
        "tint": "auto",
        "scaling": "smooth"
    }"#;

    #[test]
    fn parses_and_validates() {
        let m = Manifest::from_json(SAMPLE).unwrap();
        assert_eq!(m.profile(), SpeedProfile::Default);
        assert_eq!(m.frame_rate_scale, 1.0);
        m.validate("placeholder").unwrap();
        assert_eq!(m.name.get(Lang::Ja), "プレースホルダー");
        assert_eq!(m.name.get(Lang::En), "Placeholder");
    }

    #[test]
    fn speed_profile_is_opt_in() {
        let json = SAMPLE.replace("\"scaling\"", "\"speed_profile\": \"stride\", \"scaling\"");
        let m = Manifest::from_json(&json).unwrap();
        assert_eq!(m.profile(), SpeedProfile::Stride);
        assert!(Manifest::from_json(&json.replace("stride", "unknown")).is_err());
    }

    #[test]
    fn rejects_mismatched_dir_and_traversal() {
        let mut m = Manifest::from_json(SAMPLE).unwrap();
        m.frames.push("../../secret.png".into());
        let errs = m.validate("other").unwrap_err();
        assert!(errs.iter().any(|e| e.contains("does not match")));
        assert!(errs.iter().any(|e| e.contains("unsafe")));
    }

    #[test]
    fn rejects_unknown_fields() {
        let json = SAMPLE.replace("\"tint\"", "\"script\": \"x\", \"tint\"");
        assert!(Manifest::from_json(&json).is_err());
    }

    #[test]
    fn id_rules() {
        assert!(is_valid_id("manuka"));
        assert!(is_valid_id("kumari-hikikuma"));
        assert!(!is_valid_id("Manuka"));
        assert!(!is_valid_id("a/b"));
        assert!(!is_valid_id(".."));
        assert!(!is_valid_id("-a"));
        assert!(!is_valid_id(""));
    }

    #[test]
    fn path_rules() {
        assert!(is_safe_relative_path("frames/a.png"));
        assert!(!is_safe_relative_path("C:/a.png"));
        assert!(!is_safe_relative_path("/a.png"));
        assert!(!is_safe_relative_path("frames/../a.png"));
        assert!(!is_safe_relative_path("frames//a.png"));
    }

    #[test]
    fn ja_falls_back_to_en() {
        let t = LocalizedText {
            en: "Name".into(),
            ja: None,
        };
        assert_eq!(t.get(Lang::Ja), "Name");
    }

    #[test]
    fn walk_frames_optional_and_validated() {
        let m = Manifest::from_json(SAMPLE).unwrap();
        assert!(m.walk_frames.is_empty());

        let with_walk = r#"{
            "format_version": 1,
            "id": "placeholder",
            "name": { "en": "Placeholder" },
            "rights_id": "placeholder",
            "frames": ["frames/run_00.png", "frames/run_01.png"],
            "walk_frames": ["frames/walk_00.png", "frames/walk_01.png"]
        }"#;
        let mw = Manifest::from_json(with_walk).unwrap();
        assert!(mw.staged());
        assert_eq!(mw.walk_frames.len(), 2);
        mw.validate("placeholder").unwrap();
        let mut jog = mw.clone();
        jog.jog_frames = vec![jog.frames.clone(); JOG_LEVELS];
        jog.validate("placeholder").unwrap();
        jog.jog_frames[0].pop();
        assert!(jog.validate("placeholder").is_err());
        jog.jog_frames.clear();
        jog.speed_profile = Some(SpeedProfile::Default);
        assert!(!jog.staged());

        let mut bad = mw.clone();
        bad.walk_frames = vec!["frames/walk_00.png".into()];
        assert!(bad
            .validate("placeholder")
            .unwrap_err()
            .iter()
            .any(|e| e.contains("walk_frames count")));

        let mut unsafe_walk = mw;
        unsafe_walk.walk_frames.push("../escape.png".into());
        assert!(unsafe_walk
            .validate("placeholder")
            .unwrap_err()
            .iter()
            .any(|e| e.contains("unsafe")));
    }
}
