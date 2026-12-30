//! 日本語・英語の文字列リソース。
//!
//! 文字列は `assets/locales/*.json`（キーと文字列の平坦なオブジェクト）に置き、
//! コンパイル時に埋め込む。未翻訳キーは英語、英語にも無ければキー名を返す。

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::settings::LanguagePreference;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Ja,
    En,
}

impl Lang {
    /// 設定と OS の UI 言語（Windows の LANGID の primary language）から決める。
    pub fn resolve(pref: LanguagePreference, os_primary_lang_is_japanese: bool) -> Lang {
        match pref {
            LanguagePreference::Ja => Lang::Ja,
            LanguagePreference::En => Lang::En,
            LanguagePreference::System => {
                if os_primary_lang_is_japanese {
                    Lang::Ja
                } else {
                    Lang::En
                }
            }
        }
    }
}

const JA_JSON: &str = include_str!("../../../assets/locales/ja.json");
const EN_JSON: &str = include_str!("../../../assets/locales/en.json");

fn parse(text: &str) -> HashMap<String, String> {
    serde_json::from_str(text).unwrap_or_default()
}

fn catalog(lang: Lang) -> &'static HashMap<String, String> {
    static JA: OnceLock<HashMap<String, String>> = OnceLock::new();
    static EN: OnceLock<HashMap<String, String>> = OnceLock::new();
    match lang {
        Lang::Ja => JA.get_or_init(|| parse(JA_JSON)),
        Lang::En => EN.get_or_init(|| parse(EN_JSON)),
    }
}

/// キーに対応する文字列。
pub fn tr(lang: Lang, key: &str) -> &'static str {
    if let Some(s) = catalog(lang).get(key) {
        return s.as_str();
    }
    if let Some(s) = catalog(Lang::En).get(key) {
        return s.as_str();
    }
    // 開発時に未定義キーを見つけやすいよう、キー自体を返す（リーク回避のため static な既知キーのみ）。
    "???"
}

/// `{0}`, `{1}` … を引数で置換する。
pub fn trf(lang: Lang, key: &str, args: &[&str]) -> String {
    let mut s = tr(lang, key).to_string();
    for (i, a) in args.iter().enumerate() {
        s = s.replace(&format!("{{{i}}}"), a);
    }
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn locale_files_parse_and_have_same_keys() {
        let ja: HashMap<String, String> = serde_json::from_str(JA_JSON).expect("ja.json");
        let en: HashMap<String, String> = serde_json::from_str(EN_JSON).expect("en.json");
        let mut missing_en: Vec<_> = ja.keys().filter(|k| !en.contains_key(*k)).collect();
        let mut missing_ja: Vec<_> = en.keys().filter(|k| !ja.contains_key(*k)).collect();
        missing_en.sort();
        missing_ja.sort();
        assert!(missing_en.is_empty(), "missing in en: {missing_en:?}");
        assert!(missing_ja.is_empty(), "missing in ja: {missing_ja:?}");
    }

    #[test]
    fn placeholders_match_between_languages() {
        let ja: HashMap<String, String> = serde_json::from_str(JA_JSON).unwrap();
        let en: HashMap<String, String> = serde_json::from_str(EN_JSON).unwrap();
        for (k, v) in &ja {
            for i in 0..5 {
                let p = format!("{{{i}}}");
                assert_eq!(
                    v.contains(&p),
                    en[k].contains(&p),
                    "placeholder {p} mismatch in {k}"
                );
            }
        }
    }

    #[test]
    fn lookup_and_format() {
        assert_eq!(tr(Lang::Ja, "menu.exit"), "終了");
        assert_eq!(tr(Lang::En, "menu.exit"), "Exit");
        assert_eq!(tr(Lang::En, "no.such.key"), "???");
        assert!(trf(Lang::En, "update.available_heading", &["1.2.3"]).contains("1.2.3"));
    }

    #[test]
    fn resolve_language() {
        assert_eq!(Lang::resolve(LanguagePreference::System, true), Lang::Ja);
        assert_eq!(Lang::resolve(LanguagePreference::System, false), Lang::En);
        assert_eq!(Lang::resolve(LanguagePreference::En, true), Lang::En);
    }
}
