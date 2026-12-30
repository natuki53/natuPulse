//! キャラクターの権利管理レジストリ（`assets/characters/registry.json`）。
//!
//! 候補アバターの登録（権利情報の管理）と、実際の画像素材の同梱を分離する。
//! リリース成果物には `approved` かつ必須項目と確認記録が揃ったエントリーのパックだけを含める。

use serde::{Deserialize, Serialize};
use std::path::Path;

use crate::character::{is_valid_id, LocalizedText};

pub const REGISTRY_FORMAT_VERSION: u32 = 1;

/// 配布状態。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DistributionStatus {
    /// 配布条件確認中。
    #[default]
    Pending,
    /// 配布条件確認済み。
    Approved,
    /// 配布不可。
    Rejected,
    /// 配布終了（規約変更・公開停止要請など）。
    Retired,
}

impl DistributionStatus {
    pub fn key(self) -> &'static str {
        match self {
            DistributionStatus::Pending => "pending",
            DistributionStatus::Approved => "approved",
            DistributionStatus::Rejected => "rejected",
            DistributionStatus::Retired => "retired",
        }
    }
}

/// 許諾状況。
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Permission {
    /// 未確認。
    #[default]
    Unknown,
    /// 規約上、一般に許可されている。
    Allowed,
    /// 条件付きで許可されている（条件の充足確認が必要）。
    Conditional,
    /// 個別問い合わせが必要。
    InquiryRequired,
    /// 権利者から本プロジェクトに対して個別に許諾を得た、または自作物である。
    Granted,
    /// 許可されていない。
    Denied,
}

/// 利用規約・ガイドライン文書。
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct TermsDocument {
    pub label: String,
    pub url: String,
}

/// 1 キャラクター分の権利情報。
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RightsEntry {
    /// キャラクター ID。
    pub id: String,
    /// アバター名。
    pub avatar_name: LocalizedText,
    /// 調査時の分類（A / B / C / own）。
    #[serde(default)]
    pub group: Option<String>,
    /// 原作者名。未確認なら `None`。
    #[serde(default)]
    pub original_author: Option<String>,
    /// 公式 BOOTH URL。未確認なら `None`。
    #[serde(default)]
    pub booth_url: Option<String>,
    /// 利用規約 URL（複数可）。
    #[serde(default)]
    pub terms: Vec<TermsDocument>,
    /// 利用規約のバージョン。
    #[serde(default)]
    pub terms_version: Option<String>,
    /// 規約確認日（YYYY-MM-DD）。
    #[serde(default)]
    pub terms_checked_on: Option<String>,
    /// キャラクター使用ガイドライン URL。
    #[serde(default)]
    pub guideline_url: Option<String>,
    /// 二次創作の許諾状況。
    #[serde(default)]
    pub derivative_permission: Permission,
    /// アプリ同梱（ソフトウェア組み込み）の許諾状況。
    #[serde(default)]
    pub bundling_permission: Permission,
    /// 商用利用・寄付に関する条件。
    #[serde(default)]
    pub commercial_and_donation_terms: Option<String>,
    /// アプリ内に表示するクレジット表記。
    #[serde(default)]
    pub credit: Option<String>,
    /// 独自イラストの制作者。
    #[serde(default)]
    pub illustrator: Option<String>,
    /// 公開状態。
    #[serde(default)]
    pub status: DistributionStatus,
    /// 許諾を確認した記録の所在（文書パス・問い合わせ記録 ID 等）。approved には必須。
    #[serde(default)]
    pub evidence: Option<String>,
    /// 自作物（他者の著作物を含まない）か。
    #[serde(default)]
    pub self_owned: bool,
    /// 備考。
    #[serde(default)]
    pub notes: Option<String>,
}

fn non_empty(v: &Option<String>) -> bool {
    v.as_deref().is_some_and(|s| !s.trim().is_empty())
}

/// YYYY-MM-DD 形式か（簡易チェック）。
pub fn is_iso_date(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 10 || b[4] != b'-' || b[7] != b'-' {
        return false;
    }
    let digits = |r: std::ops::Range<usize>| b[r].iter().all(u8::is_ascii_digit);
    if !(digits(0..4) && digits(5..7) && digits(8..10)) {
        return false;
    }
    let month: u32 = s[5..7].parse().unwrap_or(0);
    let day: u32 = s[8..10].parse().unwrap_or(0);
    (1..=12).contains(&month) && (1..=31).contains(&day)
}

fn is_https_url(s: &str) -> bool {
    s.starts_with("https://") && s.len() > 8 && !s.contains(char::is_whitespace)
}

impl RightsEntry {
    /// 項目の形式を検証する（状態に依らない）。
    pub fn validate_format(&self) -> Vec<String> {
        let mut e = Vec::new();
        if !is_valid_id(&self.id) {
            e.push(format!("{}: invalid id", self.id));
        }
        if self.avatar_name.en.trim().is_empty() {
            e.push(format!("{}: avatar_name.en is empty", self.id));
        }
        for url in self
            .terms
            .iter()
            .map(|t| &t.url)
            .chain(self.booth_url.iter())
            .chain(self.guideline_url.iter())
        {
            if !is_https_url(url) {
                e.push(format!("{}: URL must be https: {url}", self.id));
            }
        }
        if let Some(d) = &self.terms_checked_on {
            if !is_iso_date(d) {
                e.push(format!(
                    "{}: terms_checked_on must be YYYY-MM-DD: {d}",
                    self.id
                ));
            }
        }
        e
    }

    /// `approved` として配布するための要件を満たしていない理由を列挙する。
    ///
    /// 開発者の推測で承認状態にできないよう、確認記録（evidence）と
    /// 明示的な同梱許諾（Granted）を必須にしている。
    pub fn approval_blockers(&self) -> Vec<String> {
        let mut b = Vec::new();
        if self.status != DistributionStatus::Approved {
            b.push(format!("status is {}", self.status.key()));
        }
        if self.bundling_permission != Permission::Granted {
            b.push("bundling_permission is not 'granted'".into());
        }
        if !matches!(
            self.derivative_permission,
            Permission::Allowed | Permission::Conditional | Permission::Granted
        ) {
            b.push("derivative_permission is not allowed".into());
        }
        if !non_empty(&self.evidence) {
            b.push("evidence (record of permission) is missing".into());
        }
        if !non_empty(&self.credit) {
            b.push("credit is missing".into());
        }
        if !non_empty(&self.illustrator) {
            b.push("illustrator is missing".into());
        }
        if !self.self_owned {
            if !non_empty(&self.original_author) {
                b.push("original_author is missing".into());
            }
            if self.terms.is_empty() {
                b.push("terms URL is missing".into());
            }
            if !non_empty(&self.terms_version) {
                b.push("terms_version is missing".into());
            }
            if !non_empty(&self.terms_checked_on) {
                b.push("terms_checked_on is missing".into());
            }
            if !non_empty(&self.commercial_and_donation_terms) {
                b.push("commercial_and_donation_terms is missing".into());
            }
        }
        b.extend(self.validate_format());
        b
    }

    /// リリースに同梱してよいか。
    pub fn is_distributable(&self) -> bool {
        self.approval_blockers().is_empty()
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Registry {
    pub format_version: u32,
    pub entries: Vec<RightsEntry>,
}

impl Registry {
    /// 開発版と素材検査では、Git 管理外の確認中データも参照する。
    /// 公開用の記録の上書きやローカルファイルだけでの配布許可は認めない。
    pub fn load(dir: &Path, include_local: bool) -> Result<Self, String> {
        let path = dir.join("registry.json");
        let text =
            std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let mut registry =
            Self::from_json(&text).map_err(|e| format!("{}: {e}", path.display()))?;
        if include_local {
            let local = dir.join("registry.local.json");
            match std::fs::read_to_string(&local) {
                Ok(text) => registry
                    .add_local(&text)
                    .map_err(|e| format!("{}: {e}", local.display()))?,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{}: {e}", local.display())),
            }
        }
        Ok(registry)
    }

    fn add_local(&mut self, text: &str) -> Result<(), String> {
        let local = Self::from_json(text)?;
        let errors = local.validate();
        if !errors.is_empty() {
            return Err(errors.join("; "));
        }
        for entry in &local.entries {
            if entry.status != DistributionStatus::Pending {
                return Err(format!("{}: local entries must be pending", entry.id));
            }
            if self.get(&entry.id).is_some() {
                return Err(format!("{}: already listed in registry.json", entry.id));
            }
        }
        self.entries.extend(local.entries);
        Ok(())
    }

    pub fn from_json(text: &str) -> Result<Registry, String> {
        serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| e.to_string())
    }

    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(self).unwrap_or_else(|_| "{}".into())
    }

    pub fn get(&self, id: &str) -> Option<&RightsEntry> {
        self.entries.iter().find(|e| e.id == id)
    }

    /// レジストリ全体の検証（ID 重複・形式）。
    pub fn validate(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.format_version != REGISTRY_FORMAT_VERSION {
            errors.push(format!(
                "unsupported registry format_version {}",
                self.format_version
            ));
        }
        let mut seen = std::collections::HashSet::new();
        for e in &self.entries {
            if !seen.insert(e.id.as_str()) {
                errors.push(format!("duplicate id {}", e.id));
            }
            errors.extend(e.validate_format());
            // approved と宣言しているのに要件不足なら誤登録としてエラーにする。
            if e.status == DistributionStatus::Approved {
                for b in e.approval_blockers() {
                    errors.push(format!("{}: marked approved but {b}", e.id));
                }
            }
        }
        errors
    }

    /// 配布可能なエントリーだけを残したレジストリ。
    pub fn distributable_only(&self) -> Registry {
        Registry {
            format_version: self.format_version,
            entries: self
                .entries
                .iter()
                .filter(|e| e.is_distributable())
                .cloned()
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pending(id: &str) -> RightsEntry {
        RightsEntry {
            id: id.into(),
            avatar_name: LocalizedText {
                en: id.into(),
                ja: None,
            },
            group: Some("A".into()),
            original_author: Some("Author".into()),
            booth_url: None,
            terms: vec![TermsDocument {
                label: "Terms".into(),
                url: "https://example.com/t".into(),
            }],
            terms_version: None,
            terms_checked_on: None,
            guideline_url: None,
            derivative_permission: Permission::Conditional,
            bundling_permission: Permission::Conditional,
            commercial_and_donation_terms: None,
            credit: None,
            illustrator: None,
            status: DistributionStatus::Pending,
            evidence: None,
            self_owned: false,
            notes: None,
        }
    }

    #[test]
    fn local_records_cannot_replace_or_approve_public_entries() {
        let mut public = Registry {
            format_version: REGISTRY_FORMAT_VERSION,
            entries: vec![pending("original")],
        };
        let mut local = Registry {
            format_version: REGISTRY_FORMAT_VERSION,
            entries: vec![pending("sample")],
        };
        public.add_local(&local.to_json()).unwrap();
        assert_eq!(public.entries.len(), 2);
        assert!(public.distributable_only().entries.is_empty());
        assert!(public.add_local(&local.to_json()).is_err());
        local.entries[0].id = "other".into();
        let entry = &mut local.entries[0];
        entry.status = DistributionStatus::Approved;
        entry.self_owned = true;
        entry.bundling_permission = Permission::Granted;
        entry.credit = Some("Credit".into());
        entry.illustrator = Some("Illustrator".into());
        entry.evidence = Some("Original artwork".into());
        assert!(entry.is_distributable());
        assert!(public.add_local(&local.to_json()).is_err());
        assert_eq!(public.entries.len(), 2);
    }

    #[test]
    fn pending_is_not_distributable() {
        let e = pending("manuka");
        assert!(!e.is_distributable());
        assert!(!e.approval_blockers().is_empty());
    }

    #[test]
    fn approved_without_evidence_is_rejected_by_validation() {
        let mut e = pending("manuka");
        e.status = DistributionStatus::Approved;
        let reg = Registry {
            format_version: 1,
            entries: vec![e],
        };
        let errs = reg.validate();
        assert!(errs.iter().any(|x| x.contains("evidence")), "{errs:?}");
        assert!(
            errs.iter().any(|x| x.contains("bundling_permission")),
            "{errs:?}"
        );
        assert!(reg.distributable_only().entries.is_empty());
    }

    #[test]
    fn fully_documented_entry_is_distributable() {
        let mut e = pending("manuka");
        e.status = DistributionStatus::Approved;
        e.bundling_permission = Permission::Granted;
        e.evidence = Some("docs/rights/manuka.md".into());
        e.credit = Some("Credit".into());
        e.illustrator = Some("Illustrator".into());
        e.terms_version = Some("1.0".into());
        e.terms_checked_on = Some("2026-12-01".into());
        e.commercial_and_donation_terms = Some("free only".into());
        assert!(e.is_distributable(), "{:?}", e.approval_blockers());
    }

    #[test]
    fn retired_and_rejected_are_excluded() {
        let mut e = pending("x");
        e.status = DistributionStatus::Retired;
        assert!(!e.is_distributable());
        e.status = DistributionStatus::Rejected;
        assert!(!e.is_distributable());
    }

    #[test]
    fn duplicate_ids_and_http_urls_are_errors() {
        let mut a = pending("dup");
        a.booth_url = Some("http://insecure".into());
        let reg = Registry {
            format_version: 1,
            entries: vec![a, pending("dup")],
        };
        let errs = reg.validate();
        assert!(errs.iter().any(|x| x.contains("duplicate")));
        assert!(errs.iter().any(|x| x.contains("https")));
    }

    #[test]
    fn iso_date() {
        assert!(is_iso_date("2026-09-07"));
        assert!(!is_iso_date("2026-13-01"));
        assert!(!is_iso_date("2026/09/07"));
    }

    #[test]
    fn unknown_fields_rejected() {
        let json = r#"{"format_version":1,"entries":[{"id":"a","avatar_name":{"en":"A"},"approved_by_guess":true}]}"#;
        assert!(Registry::from_json(json).is_err());
    }
}
