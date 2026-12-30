//! 設定画面と通知領域のダイアログで同じライセンス情報を使う。
use natupulse_core::i18n::{tr, Lang};

use crate::characters::CharacterPack;
use crate::dialogs::{Icon, LinkTarget, Spec};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum License {
    App,
    Avatars,
    ThirdParty,
}

pub struct Section {
    pub heading: String,
    pub detail: Option<String>,
    pub content: String,
    pub pack_index: Option<usize>,
    pub links: Vec<(String, String)>,
}

impl Section {
    fn text(heading: &str, content: &str) -> Self {
        Self {
            heading: heading.into(),
            detail: None,
            content: content.into(),
            pack_index: None,
            links: Vec::new(),
        }
    }

    fn software(heading: &str, license: &str, components: &str) -> Self {
        Self {
            detail: Some(license.into()),
            ..Self::text(heading, components)
        }
    }

    fn avatar(lang: Lang, index: usize, pack: &CharacterPack) -> Self {
        let rights = &pack.rights;
        let mut entry = Self::text(
            pack.manifest.name.get(lang),
            rights.credit.as_deref().unwrap_or_default(),
        );
        entry.detail = pack.development_label();
        entry.pack_index = pack.license.as_ref().map(|_| index);
        for term in &rights.terms {
            entry.links.push((term.label.clone(), term.url.clone()));
        }
        if let Some(url) = &rights.guideline_url {
            entry
                .links
                .push((tr(lang, "credits.guidelines").into(), url.clone()));
        }
        entry
            .links
            .retain(|(_, url)| url.starts_with("https://") && !url.contains(char::is_whitespace));
        entry
    }
}

impl License {
    pub fn title(self, lang: Lang) -> &'static str {
        tr(
            lang,
            match self {
                Self::App => "credits.app",
                Self::Avatars => "credits.avatars",
                Self::ThirdParty => "credits.third_party",
            },
        )
    }

    pub fn intro(self, lang: Lang, packs: &[CharacterPack]) -> &'static str {
        match self {
            Self::Avatars if packs.is_empty() => tr(lang, "credits.no_avatars"),
            Self::Avatars => tr(lang, "credits.avatars_note"),
            _ => "",
        }
    }

    pub fn sections(self, lang: Lang, packs: &[CharacterPack]) -> Vec<Section> {
        match self {
            Self::App => {
                // 原文の段落を保ちつつ、行の折り返しは表示幅に合わせる。
                let text = include_str!("../../../LICENSE").replace("\r\n", "\n");
                text.split("\n---\n")
                    .map(|part| {
                        let (heading, body) = part.trim().split_once('\n').unwrap_or((part, ""));
                        let paragraphs = body
                            .trim()
                            .split("\n\n")
                            .map(|p| p.replace('\n', " "))
                            .collect::<Vec<_>>();
                        Section::text(heading, &paragraphs.join("\n\n"))
                    })
                    .collect()
            }
            Self::Avatars => packs
                .iter()
                .enumerate()
                .map(|(index, pack)| Section::avatar(lang, index, pack))
                .collect(),
            Self::ThirdParty => vec![
                Section::software(
                    tr(lang, "credits.runtime"),
                    "MIT",
                    "windows-rs, serde, serde_json, itoa, zmij, memchr",
                ),
                Section::software(
                    tr(lang, "credits.settings"),
                    tr(lang, "credits.mixed"),
                    "WinUI 3, Windows App SDK, Windows Community Toolkit\n.NET Native AOT, WebView2",
                ),
                Section::software(tr(lang, "credits.installer"), "MS-RL", "WiX Toolset v5"),
            ],
        }
    }

    pub fn dialog(self, lang: Lang, packs: &[CharacterPack]) -> Spec {
        let title = self.title(lang);
        let mut spec = Spec::simple(title, title, self.intro(lang, packs), Icon::Credits);
        for entry in self.sections(lang, packs) {
            if !spec.content.is_empty() {
                spec.content.push_str("\n\n");
            }
            spec.content.push_str(&entry.heading);
            if let Some(label) = entry.detail {
                spec.content.push_str(&format!(" [{label}]"));
            }
            if !entry.content.is_empty() {
                spec.content.push('\n');
                spec.content.push_str(&entry.content);
            }
            if let Some(path) = entry.pack_index.and_then(|i| packs[i].license.as_ref()) {
                spec.links.push((
                    format!("{} · LICENSE.md", entry.heading),
                    LinkTarget::PackLicense(path.clone()),
                ));
            }
            for (label, url) in entry.links {
                spec.links
                    .push((format!("{} · {label}", entry.heading), LinkTarget::Web(url)));
            }
        }
        if self == Self::ThirdParty {
            spec.buttons
                .push((100, tr(lang, "credits.open_notices").into()));
        }
        spec
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn app_license_keeps_the_full_text_including_scope() {
        let displayed = License::App.dialog(Lang::Ja, &[]).content;
        let source = include_str!("../../../LICENSE").replace("---", "");
        assert!(displayed.split_whitespace().eq(source.split_whitespace()));
    }

    #[test]
    fn only_third_party_offers_the_notices_action() {
        for lang in [Lang::Ja, Lang::En] {
            let empty = License::Avatars.dialog(lang, &[]);
            assert_eq!(empty.content, tr(lang, "credits.no_avatars"));
            assert!(empty.buttons.is_empty() && empty.links.is_empty());
            assert!(License::App.dialog(lang, &[]).buttons.is_empty());
            let third_party = License::ThirdParty.dialog(lang, &[]);
            assert_eq!(
                third_party.buttons,
                [(100, tr(lang, "credits.open_notices").into())]
            );
            assert!(third_party.links.is_empty());
        }
    }
}
