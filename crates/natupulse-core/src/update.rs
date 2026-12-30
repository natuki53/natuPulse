//! GitHub Releases の更新メタデータ処理（通信は app 側で行う）。

use serde::Deserialize;

use crate::version::Version;

/// 配布物の命名規則。
pub const INSTALLER_SUFFIX: &str = "-x64.msi";
pub const CHECKSUMS_ASSET: &str = "SHA256SUMS.txt";

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct ReleaseAsset {
    pub name: String,
    pub browser_download_url: String,
    #[serde(default)]
    pub size: u64,
}

#[derive(Clone, Debug, PartialEq, Eq, Deserialize)]
pub struct Release {
    pub tag_name: String,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    pub html_url: String,
    #[serde(default)]
    pub draft: bool,
    #[serde(default)]
    pub prerelease: bool,
    #[serde(default)]
    pub assets: Vec<ReleaseAsset>,
}

impl Release {
    pub fn from_json(text: &str) -> Result<Release, String> {
        serde_json::from_str(text).map_err(|e| e.to_string())
    }

    pub fn version(&self) -> Option<Version> {
        Version::parse(&self.tag_name)
    }

    /// `current` より新しい正式リリースか。
    pub fn is_newer_than(&self, current: &Version) -> bool {
        !self.draft && !self.prerelease && self.version().is_some_and(|v| v > *current)
    }

    pub fn installer(&self) -> Option<&ReleaseAsset> {
        self.assets
            .iter()
            .find(|a| a.name.ends_with(INSTALLER_SUFFIX) && is_safe_asset_name(&a.name))
    }

    pub fn checksums(&self) -> Option<&ReleaseAsset> {
        self.assets.iter().find(|a| a.name == CHECKSUMS_ASSET)
    }
}

/// ダウンロード先ファイル名として安全か。
pub fn is_safe_asset_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 120
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
}

/// ダウンロード URL が設定済みリポジトリの Releases 配下か。
pub fn is_expected_download_url(url: &str, repo: &str) -> bool {
    let prefix = format!("https://github.com/{repo}/releases/download/");
    url.starts_with(&prefix) && !url[prefix.len()..].contains("..")
}

/// `owner/name` 形式か。
pub fn is_valid_repo(repo: &str) -> bool {
    let mut parts = repo.split('/');
    let ok = |p: Option<&str>| {
        p.is_some_and(|s| {
            !s.is_empty()
                && s.bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.'))
        })
    };
    ok(parts.next()) && ok(parts.next()) && parts.next().is_none()
}

/// `sha256sum` 形式（`<hex>  <name>` / `<hex> *<name>`）からファイル名のハッシュを探す。
pub fn find_checksum(sums: &str, file_name: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let line = line.trim();
        let (hash, rest) = line.split_once(char::is_whitespace)?;
        let name = rest.trim_start().trim_start_matches('*');
        (name == file_name && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit()))
            .then(|| hash.to_ascii_lowercase())
    })
}

/// リリースノートを表示用に切り詰める。
pub fn truncate_notes(body: &str, max_chars: usize) -> String {
    let body = body.replace("\r\n", "\n");
    if body.chars().count() <= max_chars {
        return body;
    }
    let mut s: String = body.chars().take(max_chars).collect();
    s.push('…');
    s
}

#[cfg(test)]
mod tests {
    use super::*;

    const JSON: &str = r#"{
        "tag_name": "v0.2.0",
        "name": "natuPulse 0.2.0",
        "body": "Fixes",
        "html_url": "https://github.com/o/r/releases/tag/v0.2.0",
        "draft": false,
        "prerelease": false,
        "assets": [
            {"name": "natuPulse-0.2.0-x64.msi", "browser_download_url": "https://github.com/o/r/releases/download/v0.2.0/natuPulse-0.2.0-x64.msi", "size": 100},
            {"name": "SHA256SUMS.txt", "browser_download_url": "https://github.com/o/r/releases/download/v0.2.0/SHA256SUMS.txt", "size": 10}
        ],
        "extra": 1
    }"#;

    #[test]
    fn parse_release_and_compare() {
        let r = Release::from_json(JSON).unwrap();
        assert!(r.is_newer_than(&Version::parse("0.1.0").unwrap()));
        assert!(!r.is_newer_than(&Version::parse("0.2.0").unwrap()));
        assert_eq!(r.installer().unwrap().name, "natuPulse-0.2.0-x64.msi");
        assert!(r.checksums().is_some());
    }

    #[test]
    fn prerelease_is_ignored() {
        let mut r = Release::from_json(JSON).unwrap();
        r.prerelease = true;
        assert!(!r.is_newer_than(&Version::parse("0.1.0").unwrap()));
    }

    #[test]
    fn checksum_lookup() {
        let h = "a".repeat(64);
        let sums = format!(
            "{h}  natuPulse-0.2.0-x64.msi\n{}  other.exe\n",
            "b".repeat(64)
        );
        assert_eq!(
            find_checksum(&sums, "natuPulse-0.2.0-x64.msi"),
            Some(h.clone())
        );
        assert_eq!(find_checksum(&format!("{h} *x.msi"), "x.msi"), Some(h));
        assert_eq!(find_checksum("zz  x.msi", "x.msi"), None);
        assert_eq!(find_checksum(&sums, "missing"), None);
    }

    #[test]
    fn url_and_name_validation() {
        assert!(is_expected_download_url(
            "https://github.com/o/r/releases/download/v1/a.msi",
            "o/r"
        ));
        assert!(!is_expected_download_url(
            "https://evil.example/o/r/releases/download/v1/a.msi",
            "o/r"
        ));
        assert!(!is_expected_download_url(
            "https://github.com/o/r/releases/download/../x",
            "o/r"
        ));
        assert!(is_safe_asset_name("natuPulse-1.0.0-x64.msi"));
        assert!(!is_safe_asset_name("..\\evil.msi"));
        assert!(is_valid_repo("owner/natuPulse"));
        assert!(!is_valid_repo("owner"));
        assert!(!is_valid_repo("a/b/c"));
    }

    #[test]
    fn notes_truncation() {
        assert_eq!(truncate_notes("abc", 5), "abc");
        assert_eq!(truncate_notes("abcdef", 3), "abc…");
    }
}
