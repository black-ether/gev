//! Public GitHub release transport, separate from all provider configuration.

use super::{read_limited, version_channel, Channel, Target};
use semver::Version;
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::time::Duration;
use ureq::http::Uri;

const LIST: &str = "https://api.github.com/repos/black-ether/gev/releases";
const DOWNLOAD: &str = "https://github.com/black-ether/gev/releases/download";
const PAGE_SIZE: usize = 100;
const MAX_LIST_BYTES: u64 = 8 * 1024 * 1024;
pub(super) const MAX_SUMS_BYTES: u64 = 1024 * 1024;
pub(super) const MAX_ARCHIVE_BYTES: u64 = 256 * 1024 * 1024;

pub(super) struct Client {
    agent: ureq::Agent,
    #[cfg(test)]
    fixture: Option<String>,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    draft: bool,
    prerelease: bool,
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
pub(super) struct Asset {
    pub name: String,
    pub size: u64,
    browser_download_url: String,
}

pub(super) struct Candidate {
    pub version: Version,
    /// The archives to download, each tagged with its release.toml
    /// kind. A bundle-only release yields the single `bundle` part;
    /// a component release yields exactly the parts the installed
    /// component set needs (A9.3b) — never more.
    pub parts: Vec<Part>,
    pub sums: Asset,
}

pub(super) struct Part {
    pub kind: &'static str,
    pub asset: Asset,
}

impl Client {
    pub(super) fn new() -> Self {
        let agent = ureq::Agent::config_builder()
            .https_only(true)
            .max_redirects(0)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_global(Some(Duration::from_secs(120)))
            .build()
            .into();
        Self {
            agent,
            #[cfg(test)]
            fixture: None,
        }
    }

    #[cfg(test)]
    pub(super) fn fixture(origin: String) -> Self {
        let mut client = Self::new();
        client.agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .proxy(None)
            .timeout_global(Some(Duration::from_secs(10)))
            .build()
            .into();
        client.fixture = Some(origin);
        client
    }

    pub(super) fn select(
        &self,
        channel: Channel,
        current: &Version,
        target: Target,
        companion: bool,
        editor: bool,
    ) -> Result<Option<Candidate>, String> {
        let Some((version, release)) = self.newest(channel)? else {
            return Ok(None);
        };
        if version <= *current {
            return Ok(None);
        }
        let mut names = BTreeSet::new();
        let mut assets = BTreeMap::new();
        for asset in release.assets {
            if !names.insert(asset.name.to_ascii_lowercase()) {
                return Err("release contains duplicate asset names".into());
            }
            assets.insert(asset.name.clone(), asset);
        }
        // Component mode when the release ships the per-component
        // archives: select exactly the installed set's components.
        // Otherwise the bundle is the release's only form and is
        // selected whole, as before A9.3b.
        let core_name = target.component_archive_name("gev", &version);
        let parts = if assets.contains_key(&core_name) {
            let mut kinds = vec!["gev"];
            if companion {
                kinds.push("rrg");
            }
            if editor {
                kinds.push("gev-editor");
            }
            let mut parts = Vec::new();
            for kind in kinds {
                let name = target.component_archive_name(kind, &version);
                let asset =
                    self.asset(&mut assets, &release.tag_name, &name, MAX_ARCHIVE_BYTES)?;
                parts.push(Part { kind, asset });
            }
            parts
        } else {
            let name = target.archive_name(&version);
            let asset = self.asset(&mut assets, &release.tag_name, &name, MAX_ARCHIVE_BYTES)?;
            vec![Part {
                kind: "bundle",
                asset,
            }]
        };
        let sums = self.asset(&mut assets, &release.tag_name, "SHA256SUMS", MAX_SUMS_BYTES)?;
        Ok(Some(Candidate {
            version,
            parts,
            sums,
        }))
    }

    fn newest(&self, channel: Channel) -> Result<Option<(Version, Release)>, String> {
        let mut best: Option<(Version, Release)> = None;
        let mut seen = BTreeSet::new();
        for page in 1..=20 {
            let url = format!("{}?per_page={PAGE_SIZE}&page={page}", self.endpoint(LIST));
            let mut body = self.get(&url, false)?;
            let bytes = read_limited(&mut body, MAX_LIST_BYTES, "release list")?;
            let releases: Vec<Release> = serde_json::from_slice(&bytes)
                .map_err(|e| format!("invalid GitHub release list: {e}"))?;
            let count = releases.len();
            if count > PAGE_SIZE {
                return Err("GitHub release list exceeds the requested page size".into());
            }
            for release in releases.into_iter().filter(|release| !release.draft) {
                let (version, actual) = release_version(&release.tag_name)?;
                if release.prerelease != (actual == Channel::Dev) {
                    return Err(format!(
                        "prerelease flag disagrees with {}",
                        release.tag_name
                    ));
                }
                if !seen.insert(version.clone()) {
                    return Err(format!("duplicate release version {version}"));
                }
                if actual == channel
                    && best
                        .as_ref()
                        .is_none_or(|(previous, _)| version > *previous)
                {
                    best = Some((version, release));
                }
            }
            if count < PAGE_SIZE {
                return Ok(best);
            }
        }
        Err("GitHub release list exceeds the pagination limit".into())
    }

    fn asset(
        &self,
        assets: &mut BTreeMap<String, Asset>,
        tag: &str,
        name: &str,
        limit: u64,
    ) -> Result<Asset, String> {
        let asset = assets
            .remove(name)
            .ok_or_else(|| format!("release {tag} is missing {name}"))?;
        let expected = format!("{}/{tag}/{name}", self.endpoint(DOWNLOAD));
        if asset.browser_download_url != expected || !(1..=limit).contains(&asset.size) {
            return Err(format!("release {tag} has invalid metadata for {name}"));
        }
        Ok(asset)
    }

    pub(super) fn download(&self, asset: &Asset) -> Result<impl Read, String> {
        self.get(&asset.browser_download_url, true)
    }

    fn endpoint(&self, url: &str) -> String {
        #[cfg(test)]
        if let Some(origin) = &self.fixture {
            let path = url
                .strip_prefix("https://")
                .unwrap()
                .split_once('/')
                .unwrap()
                .1;
            return format!("{origin}/{path}");
        }
        url.into()
    }

    fn get(&self, url: &str, asset: bool) -> Result<ureq::BodyReader<'static>, String> {
        let mut url = url.to_owned();
        for _ in 0..=3 {
            // No auth headers, cookie jar, or provider-derived URL. Error text
            // omits URLs because GitHub CDN locations carry temporary tokens.
            let response = self
                .agent
                .get(url.as_str())
                .header("User-Agent", concat!("gev/", env!("CARGO_PKG_VERSION")))
                .header(
                    "Accept",
                    if asset {
                        "application/octet-stream"
                    } else {
                        "application/vnd.github+json"
                    },
                )
                .call()
                .map_err(|err| match err {
                    ureq::Error::StatusCode(status) => {
                        format!("GitHub release request returned HTTP {status}")
                    }
                    _ => "GitHub release request failed (network or TLS error)".into(),
                })?;
            match response.status().as_u16() {
                200 => return Ok(response.into_body().into_reader()),
                301 | 302 | 303 | 307 | 308 if asset => {
                    let location = response
                        .headers()
                        .get("Location")
                        .and_then(|value| value.to_str().ok())
                        .filter(|url| allowed_asset_redirect(url))
                        .ok_or("release asset redirected outside the permitted GitHub CDN")?;
                    url = location.to_owned();
                }
                status => return Err(format!("unexpected HTTP {status} from GitHub releases")),
            }
        }
        Err("too many release asset redirects".into())
    }
}

fn release_version(tag: &str) -> Result<(Version, Channel), String> {
    if let Some((version, channel)) = tag
        .strip_prefix('v')
        .filter(|text| text.len() <= 64)
        .and_then(|text| Version::parse(text).ok())
        .and_then(|version| version_channel(&version).map(|channel| (version, channel)))
    {
        return Ok((version, channel));
    }
    Err(format!("invalid release version tag {tag:?}"))
}

pub(super) fn allowed_asset_redirect(url: &str) -> bool {
    url.parse::<Uri>().is_ok_and(|uri| {
        uri.scheme_str() == Some("https")
            && uri.authority().is_some_and(|authority| {
                matches!(
                    authority.as_str(),
                    "release-assets.githubusercontent.com" | "objects.githubusercontent.com"
                )
            })
            && !url.contains('#')
    })
}

pub(super) fn expected_digest(bytes: &[u8], archive: &str) -> Result<[u8; 32], String> {
    let text = std::str::from_utf8(bytes).map_err(|_| "SHA256SUMS is not UTF-8")?;
    let mut expected = None;
    let mut seen = BTreeSet::new();
    for line in text.lines() {
        let (hash, name) = line.split_once("  ").ok_or("invalid SHA256SUMS line")?;
        if hash.len() != 64
            || !hash.bytes().all(|byte| byte.is_ascii_hexdigit())
            || !crate::extensions::valid_component(name)
            || !seen.insert(name.to_ascii_lowercase())
        {
            return Err("invalid or duplicate SHA256SUMS entry".into());
        }
        if name == archive {
            let mut digest = [0; 32];
            for (index, value) in digest.iter_mut().enumerate() {
                *value = u8::from_str_radix(&hash[index * 2..index * 2 + 2], 16)
                    .map_err(|_| "invalid SHA256SUMS digest")?;
            }
            expected = Some(digest);
        }
    }
    expected.ok_or_else(|| format!("SHA256SUMS has no entry for {archive}"))
}
