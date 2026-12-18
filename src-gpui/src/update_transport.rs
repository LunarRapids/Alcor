//! Signed update transport: the manifest, the download and the check of its
#![cfg_attr(feature = "offline", allow(dead_code))]
//! signatures. Application lifecycle and installation stay in updater.rs.
use crate::update_signature::{Signatures, TrustedKeys, verify_update};
use alcor_update_signature::{Arch, Artifact};
use futures_util::{Stream, StreamExt};
use serde_json::Value;
use std::{fmt, time::Duration};
use url::Url;

// Both x64 and ARM64 release installers fit comfortably below 512 MiB.
const MAX_INSTALLER_BYTES: usize = 512 * 1024 * 1024;

#[derive(Debug)]
pub enum Error {
    Minisign,
    MissingSignedVersion,
    ReleaseNotFound,
    /// A prerelease in the manifest of a channel without them: the source
    /// sent the beta channel's.
    Prerelease,
    Reqwest(reqwest::Error),
}
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Reqwest(error) => write!(f, "{error}"),
            Self::ReleaseNotFound | Self::Prerelease => {
                f.write_str(&alcor_core::tr!("updater.notFound"))
            }
            _ => f.write_str(&alcor_core::tr!("updater.signatureFailed")),
        }
    }
}
impl std::error::Error for Error {}
impl From<reqwest::Error> for Error {
    fn from(error: reqwest::Error) -> Self {
        Self::Reqwest(error)
    }
}

#[derive(Clone)]
pub struct Update {
    pub version: String,
    pub date: Option<time::OffsetDateTime>,
    pub signature: String,
    /// The ML-DSA signature, from releases signed with one.
    pub pq_signature: Option<String>,
    pub download_url: Url,
    pub raw_json: Value,
    pub timeout: Option<Duration>,
    keys: TrustedKeys,
    /// Plain GitHub Release fetched via REST API without signed manifest.
    pub github_release: bool,
    /// True when `download_url` points directly to a portable ZIP asset
    /// (`Alcor-Enhanced-x64.zip`) for one-click in-app download, extract & hot-replace.
    pub portable_zip: bool,
    pub notes: Option<String>,
}

/// A manifest's entry for one platform: the installer's address and signatures.
pub(crate) struct PlatformEntry {
    pub(crate) signature: String,
    pub(crate) pq_signature: Option<String>,
    pub(crate) url: Url,
}

impl PlatformEntry {
    pub(crate) fn read(platform: &Value) -> Result<Self, Error> {
        let signature = platform["signature"]
            .as_str()
            .ok_or(Error::MissingSignedVersion)?
            .to_owned();
        let url = Url::parse(platform["url"].as_str().ok_or(Error::ReleaseNotFound)?)
            .map_err(|_| Error::ReleaseNotFound)?;
        if url.scheme() != "https" {
            return Err(Error::ReleaseNotFound);
        }
        Ok(Self {
            signature,
            pq_signature: platform["pqSignature"].as_str().map(str::to_owned),
            url,
        })
    }
}
fn client(timeout: Duration) -> Result<reqwest::Client, Error> {
    // Feeds and installers are https; a redirect must not drop to plain http.
    Ok(reqwest::Client::builder()
        .https_only(true)
        .timeout(timeout)
        .user_agent(concat!("Alcor/", env!("CARGO_PKG_VERSION")))
        .build()?)
}
/// The release `endpoint`'s manifest offers, if newer than this copy.
/// `prereleases`: whether the channel takes them (beta).
pub async fn check(
    endpoint: Url,
    keys: &TrustedKeys,
    timeout: Duration,
    prereleases: bool,
) -> Result<Option<Update>, Error> {
    let response = client(timeout)?.get(endpoint).send().await?;
    if response.status() == reqwest::StatusCode::NO_CONTENT {
        return Ok(None);
    }
    let response = response.error_for_status()?;
    if response
        .content_length()
        .is_some_and(|n| n > 2 * 1024 * 1024)
    {
        return Err(Error::ReleaseNotFound);
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if bytes.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err(Error::ReleaseNotFound);
        }
        bytes.extend_from_slice(&chunk);
    }
    let raw: Value = serde_json::from_slice(&bytes).map_err(|_| Error::ReleaseNotFound)?;
    let installed = semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("package version");
    parse_release(raw, keys, &installed, prereleases)
}
fn parse_release(
    raw: Value,
    keys: &TrustedKeys,
    installed: &semver::Version,
    prereleases: bool,
) -> Result<Option<Update>, Error> {
    let version = raw["version"]
        .as_str()
        .ok_or(Error::ReleaseNotFound)?
        .trim_start_matches('v')
        .to_owned();
    let remote = semver::Version::parse(&version).map_err(|_| Error::ReleaseNotFound)?;
    // Whatever its version: a manifest sent for the wrong channel says
    // nothing about this one's releases, while nothing newer would end the
    // check here and withdraw a kept installer.
    if !prereleases && !remote.pre.is_empty() {
        return Err(Error::Prerelease);
    }
    if remote <= *installed {
        return Ok(None);
    }
    let platforms = raw.get("platforms").ok_or(Error::ReleaseNotFound)?;
    let platform = crate::platform::update_targets()
        .iter()
        .find_map(|target| platforms.get(target))
        .ok_or(Error::ReleaseNotFound)?;
    let entry = PlatformEntry::read(platform)?;
    let date = raw["pub_date"].as_str().and_then(|s| {
        time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()
    });
    Ok(Some(Update {
        version,
        date,
        signature: entry.signature,
        pq_signature: entry.pq_signature,
        download_url: entry.url,
        raw_json: raw,
        timeout: None,
        keys: keys.clone(),
        github_release: false,
        portable_zip: false,
        notes: None,
    }))
}

/// Checks GitHub's Releases REST API (`/repos/<owner>/<repo>/releases`) as a
/// clean fallback for repositories that publish standard GitHub Releases
/// without signed `latest.json` manifests (including repositories with 0
/// releases yet, which return `Ok(None)` / up to date).
pub async fn check_github_releases(
    api_url: Url,
    timeout: Duration,
    prereleases: bool,
) -> Result<Option<Update>, Error> {
    let response = client(timeout)?
        .get(api_url)
        .header(reqwest::header::ACCEPT, "application/vnd.github+json")
        .send()
        .await?
        .error_for_status()?;
    if response
        .content_length()
        .is_some_and(|n| n > 2 * 1024 * 1024)
    {
        return Err(Error::ReleaseNotFound);
    }
    let mut bytes = Vec::new();
    let mut stream = response.bytes_stream();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        if bytes.len() + chunk.len() > 2 * 1024 * 1024 {
            return Err(Error::ReleaseNotFound);
        }
        bytes.extend_from_slice(&chunk);
    }
    let raw: Value = serde_json::from_slice(&bytes).map_err(|_| Error::ReleaseNotFound)?;
    let installed = semver::Version::parse(env!("CARGO_PKG_VERSION")).expect("package version");
    parse_github_releases(&raw, &installed, prereleases)
}

fn pick_portable_zip_asset(item: &Value) -> Option<Url> {
    let assets = item["assets"].as_array()?;
    let mut fallback: Option<Url> = None;
    for asset in assets {
        let Some(name) = asset["name"].as_str() else {
            continue;
        };
        let Some(url) = asset["browser_download_url"]
            .as_str()
            .and_then(|s| Url::parse(s).ok())
            .filter(|u| u.scheme() == "https")
        else {
            continue;
        };
        let lower = name.to_ascii_lowercase();
        if lower == "alcor-x64.zip" || lower == "alcor-enhanced-x64.zip" {
            return Some(url);
        }
        if fallback.is_none()
            && lower.ends_with(".zip")
            && (lower.contains("alcor") || lower.contains("x64"))
        {
            fallback = Some(url);
        }
    }
    fallback
}

fn parse_github_releases(
    raw: &Value,
    installed: &semver::Version,
    prereleases: bool,
) -> Result<Option<Update>, Error> {
    let items = raw.as_array().ok_or(Error::ReleaseNotFound)?;
    let mut best: Option<(semver::Version, Update)> = None;
    for item in items {
        if item["draft"].as_bool() == Some(true) {
            continue;
        }
        let is_pre = item["prerelease"].as_bool() == Some(true);
        let Some(tag) = item["tag_name"].as_str() else {
            continue;
        };
        let version = tag.trim().trim_start_matches(['v', 'V']).to_owned();
        let Ok(remote) = semver::Version::parse(&version) else {
            continue;
        };
        if !prereleases && (is_pre || !remote.pre.is_empty()) {
            continue;
        }
        if remote <= *installed {
            continue;
        }
        let zip_url = pick_portable_zip_asset(item);
        let html_url = item["html_url"]
            .as_str()
            .and_then(|s| Url::parse(s).ok())
            .filter(|u| u.scheme() == "https");
        let (download_url, portable_zip) = match (zip_url, html_url) {
            (Some(zip), _) => (zip, true),
            (None, Some(html)) => (html, false),
            (None, None) => continue,
        };
        let date = item["published_at"].as_str().and_then(|s| {
            time::OffsetDateTime::parse(s, &time::format_description::well_known::Rfc3339).ok()
        });
        let notes = item["body"]
            .as_str()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(|s| s.chars().take(262_144).collect::<String>());
        let update = Update {
            version,
            date,
            signature: String::new(),
            pq_signature: None,
            download_url,
            raw_json: Value::Null,
            timeout: None,
            keys: TrustedKeys::default(),
            github_release: true,
            portable_zip,
            notes,
        };
        if best
            .as_ref()
            .is_none_or(|(best_ver, _)| remote > *best_ver)
        {
            best = Some((remote, update));
        }
    }
    Ok(best.map(|(_, u)| u))
}
async fn read_installer<B: AsRef<[u8]>>(
    total: Option<u64>,
    mut stream: impl Stream<Item = Result<B, reqwest::Error>> + Unpin,
    limit: usize,
    mut progress: impl FnMut(usize, Option<u64>),
) -> Result<Vec<u8>, Error> {
    if total.is_some_and(|length| length > limit as u64) {
        return Err(Error::ReleaseNotFound);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = stream.next().await {
        let chunk = chunk?;
        let chunk = chunk.as_ref();
        if chunk.len() > limit - bytes.len() {
            return Err(Error::ReleaseNotFound);
        }
        bytes
            .try_reserve(chunk.len())
            .map_err(|_| Error::ReleaseNotFound)?;
        bytes.extend_from_slice(chunk);
        progress(chunk.len(), total);
    }
    Ok(bytes)
}

impl Update {
    pub async fn download(
        &self,
        progress: impl FnMut(usize, Option<u64>),
        finished: impl FnOnce(),
    ) -> Result<Vec<u8>, Error> {
        let response = client(self.timeout.unwrap_or(Duration::from_secs(300)))?
            .get(self.download_url.clone())
            .send()
            .await?
            .error_for_status()?;
        let total = response.content_length();
        let bytes = read_installer(
            total,
            response.bytes_stream(),
            MAX_INSTALLER_BYTES,
            progress,
        )
        .await?;
        if self.portable_zip {
            // Verify ZIP local file header magic (`PK\x03\x04`) to reject HTML proxy error pages.
            if bytes.len() < 1024 || !bytes.starts_with(b"PK\x03\x04") {
                return Err(Error::ReleaseNotFound);
            }
        } else {
            let signatures = Signatures {
                minisign: &self.signature,
                pq: self.pq_signature.as_deref(),
            };
            let artifact = Artifact::Installer(Arch::current());
            verify_update(&bytes, signatures, &self.keys, artifact, &self.version)
                .map_err(|_| Error::Minisign)?;
        }
        finished();
        Ok(bytes)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn oversized_installer_length_is_rejected_before_reading_the_body() {
        let mut polled = false;
        let stream = futures_util::stream::iter([Ok([1u8])]).inspect(|_| polled = true);
        let result = smol::block_on(read_installer(
            Some(MAX_INSTALLER_BYTES as u64 + 1),
            stream,
            MAX_INSTALLER_BYTES,
            |_, _| {},
        ));
        assert!(matches!(result, Err(Error::ReleaseNotFound)));
        assert!(!polled);
    }

    #[test]
    fn streamed_installer_enforces_the_limit_before_reporting_a_chunk() {
        for total in [None, Some(2)] {
            let chunks = [Ok([1, 2]), Ok([3, 4]), Ok([5, 6])];
            let mut progress = Vec::new();
            let result = smol::block_on(read_installer(
                total,
                futures_util::stream::iter(chunks),
                4,
                |size, advertised| progress.push((size, advertised)),
            ));
            assert!(matches!(result, Err(Error::ReleaseNotFound)));
            assert_eq!(progress, [(2, total), (2, total)]);
        }
        let chunks = futures_util::stream::iter([Ok([1, 2]), Ok([3, 4])]);
        let bytes = smol::block_on(read_installer(Some(4), chunks, 4, |_, _| {})).unwrap();
        assert_eq!(bytes, [1, 2, 3, 4]);
    }

    /// This copy's version, as `check` reads it.
    fn installed() -> semver::Version {
        semver::Version::parse(env!("CARGO_PKG_VERSION")).unwrap()
    }

    #[test]
    fn a_manifest_without_a_signed_artifact_cannot_be_offered() {
        // This machine's own platform: on ARM64 an x86_64 entry is no release at all.
        let [platform, _] = crate::platform::update_targets();
        assert!(matches!(
            parse_release(
                serde_json::json!({"version":"999.0.0","platforms":{platform:{"url":"https://example.invalid/update.exe"}}}),
                &TrustedKeys::default(),
                &installed(),
                false
            ),
            Err(Error::MissingSignedVersion)
        ));
    }

    /// The stable channel's manifest naming a prerelease came for the beta
    /// channel: it fails the source whether that prerelease is below, equal
    /// to or above this copy, never meaning nothing newer. Releases count by
    /// version alone, and the beta channel takes prereleases.
    #[test]
    fn a_prerelease_fails_the_stable_channel_whatever_its_version() {
        let [platform, _] = crate::platform::update_targets();
        let installed = semver::Version::parse("1.2.0-beta.2").unwrap();
        let parse = |version: &str, prereleases: bool| {
            parse_release(
                serde_json::json!({
                    "version": version,
                    "platforms": {
                        &platform: {
                            "url": "https://example.invalid/update.exe",
                            "signature": "signature"
                        }
                    }
                }),
                &TrustedKeys::default(),
                &installed,
                prereleases,
            )
        };
        let (stable, beta) = (false, true);
        for version in ["1.2.0-beta.1", "1.2.0-beta.2", "1.2.0-beta.3"] {
            assert!(
                matches!(parse(version, stable), Err(Error::Prerelease)),
                "{version}"
            );
        }
        assert!(matches!(parse("1.2.0-beta.2", beta), Ok(None)));
        let offered = parse("1.2.0-beta.3", beta).unwrap().unwrap();
        assert_eq!(offered.version, "1.2.0-beta.3");
        for prereleases in [stable, beta] {
            assert!(matches!(parse("1.1.0", prereleases), Ok(None)));
            assert_eq!(
                parse("1.2.0", prereleases).unwrap().unwrap().version,
                "1.2.0"
            );
        }
    }
    #[test]
    fn the_post_quantum_signature_comes_with_the_platform_entry() {
        let [platform, _] = crate::platform::update_targets();
        let entry = |extra: Value| {
            let mut fields = serde_json::json!({
                "url": "https://example.invalid/update.exe",
                "signature": "signature",
            });
            fields
                .as_object_mut()
                .unwrap()
                .extend(extra.as_object().unwrap().clone());
            parse_release(
                serde_json::json!({ "version": "999.0.0", "platforms": { &platform: fields } }),
                &TrustedKeys::default(),
                &installed(),
                false,
            )
            .unwrap()
            .unwrap()
        };
        let signed = entry(serde_json::json!({ "pqSignature": "pq" }));
        assert_eq!(signed.signature, "signature");
        assert_eq!(signed.pq_signature.as_deref(), Some("pq"));
        // Manifests of releases before it have none.
        assert_eq!(entry(serde_json::json!({})).pq_signature, None);
    }
    #[test]
    fn unsafe_download_schemes_are_rejected() {
        let [platform, _] = crate::platform::update_targets();
        for scheme in ["http", "file", "javascript"] {
            assert!(
                parse_release(
                    serde_json::json!({
                        "version": "999.0.0",
                        "platforms": {
                            &platform: {
                                "url": format!("{scheme}://example.invalid/update"),
                                "signature": "signature"
                            }
                        }
                    }),
                    &TrustedKeys::default(),
                    &installed(),
                    false
                )
                .is_err()
            );
        }
    }

    #[test]
    fn github_releases_api_handles_empty_current_and_newer_releases() {
        let installed = semver::Version::parse("1.0.0").unwrap();
        assert!(
            parse_github_releases(&serde_json::json!([]), &installed, false)
                .unwrap()
                .is_none()
        );
        assert!(
            parse_github_releases(
                &serde_json::json!([
                    {"tag_name": "v1.0.0", "draft": false, "prerelease": false, "html_url": "https://github.com/LunarRapids/Alcor/releases/tag/v1.0.0"},
                    {"tag_name": "v1.1.0-beta.1", "draft": false, "prerelease": true, "html_url": "https://github.com/LunarRapids/Alcor/releases/tag/v1.1.0-beta.1"}
                ]),
                &installed,
                false
            )
            .unwrap()
            .is_none()
        );
        let beta = parse_github_releases(
            &serde_json::json!([
                {"tag_name": "v1.1.0-beta.1", "draft": false, "prerelease": true, "html_url": "https://github.com/LunarRapids/Alcor/releases/tag/v1.1.0-beta.1", "body": "Preview"}
            ]),
            &installed,
            true,
        )
        .unwrap()
        .unwrap();
        assert!(beta.github_release);
        assert!(!beta.portable_zip);
        assert_eq!(beta.version, "1.1.0-beta.1");
        assert_eq!(beta.notes.as_deref(), Some("Preview"));

        // Releases with `Alcor-x64.zip` enable one-click portable hot-update.
        let portable = parse_github_releases(
            &serde_json::json!([
                {
                    "tag_name": "v1.1.0",
                    "draft": false,
                    "prerelease": false,
                    "html_url": "https://github.com/LunarRapids/Alcor/releases/tag/v1.1.0",
                    "body": "Hot update release",
                    "assets": [
                        {
                            "name": "Alcor-x64.zip",
                            "browser_download_url": "https://github.com/LunarRapids/Alcor/releases/download/v1.1.0/Alcor-x64.zip"
                        }
                    ]
                }
            ]),
            &installed,
            false,
        )
        .unwrap()
        .unwrap();
        assert!(portable.github_release);
        assert!(portable.portable_zip);
        assert_eq!(portable.version, "1.1.0");
        assert_eq!(
            portable.download_url.as_str(),
            "https://github.com/LunarRapids/Alcor/releases/download/v1.1.0/Alcor-x64.zip"
        );
    }
}
