// SPDX-License-Identifier: GPL-3.0-or-later
//! The update check (is there a newer release?) and the pure parts of
//! installing one: which release files to fetch, the checksum to expect,
//! where the running app bundle lives, and what the banner says.
use semver::Version;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The checksum file every release carries next to the dmg.
pub const CHECKSUMS_FILE: &str = "SHA256SUMS";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub url: String,
    pub notes: String,
    /// The release's Apple Silicon dmg, when it has one.
    pub dmg: Option<ReleaseFile>,
    /// The release's `SHA256SUMS`, when it has one.
    pub checksums: Option<ReleaseFile>,
}

impl UpdateInfo {
    /// Whether "Update now" can install this release (it has a dmg and a
    /// checksum file); otherwise only "View release" is offered.
    pub fn installable(&self) -> bool {
        self.dmg.is_some() && self.checksums.is_some()
    }
}

/// One downloadable file of a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseFile {
    pub name: String,
    pub url: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

pub fn parse_latest_release(json: &str) -> Result<UpdateInfo, String> {
    let r: Release = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let file = |a: &Asset| ReleaseFile {
        name: a.name.clone(),
        url: a.browser_download_url.clone(),
    };
    let dmg = r
        .assets
        .iter()
        .find(|a| a.name.starts_with("OpnTerm_") && a.name.ends_with("_aarch64.dmg"))
        .map(file);
    let checksums = r.assets.iter().find(|a| a.name == CHECKSUMS_FILE).map(file);
    Ok(UpdateInfo {
        version: r.tag_name,
        url: r.html_url,
        notes: r.body.unwrap_or_default(),
        dmg,
        checksums,
    })
}

/// The SHA-256 (lowercase hex) that a `SHA256SUMS` file lists for `file`.
/// Lines are `<hex>  <name>` (or `<hex> *<name>`, binary mode).
pub fn checksum_for(sums: &str, file: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, name) = line.trim().split_once(char::is_whitespace)?;
        let name = name.trim_start().trim_start_matches('*');
        let ok = name == file && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
        ok.then(|| hash.to_ascii_lowercase())
    })
}

/// The `.app` bundle the running executable is in
/// (`OpnTerm.app/Contents/MacOS/opnterm-mac`), or `None` when it is not in
/// one (a development build), where updating in place is not possible.
pub fn app_bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let is_app = bundle.extension().is_some_and(|e| e == "app");
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && is_app)
        .then(|| bundle.to_path_buf())
}

/// Where an update stands, for the banner.
#[derive(Clone, Debug, PartialEq)]
pub enum UpdatePhase {
    /// A newer release exists; nothing started.
    Available,
    /// Downloading, with the fraction done when the size is known.
    Downloading(Option<f32>),
    /// Checking the download and replacing the app.
    Installing,
    /// Installed; OpnTerm restarts.
    Restarting,
    /// It failed; the text says why. "View release" stays as a fallback.
    Failed(String),
}

/// The banner's message for `version` (a tag such as `v0.1.2`) in `phase`.
pub fn banner_text(version: &str, phase: &UpdatePhase) -> String {
    let v = version.trim_start_matches('v');
    match phase {
        UpdatePhase::Available => format!("OpnTerm {v} is available."),
        UpdatePhase::Downloading(Some(f)) => {
            let pct = (f.clamp(0.0, 1.0) * 100.0).round() as u32;
            format!("Downloading OpnTerm {v}\u{2026} {pct}%")
        }
        UpdatePhase::Downloading(None) => format!("Downloading OpnTerm {v}\u{2026}"),
        UpdatePhase::Installing => format!("Installing OpnTerm {v}\u{2026}"),
        UpdatePhase::Restarting => format!("OpnTerm {v} is installed. Restarting\u{2026}"),
        UpdatePhase::Failed(why) => format!("Could not update to {v}: {why}"),
    }
}

/// The question asked before updating while sessions are open, or `None`
/// when nothing is connected.
pub fn update_confirm_text(open_sessions: usize) -> Option<String> {
    match open_sessions {
        0 => None,
        1 => Some("Updating restarts OpnTerm and closes 1 open session.".into()),
        n => Some(format!(
            "Updating restarts OpnTerm and closes {n} open sessions."
        )),
    }
}

fn parse_version(s: &str) -> Option<Version> {
    let s = s.trim();
    Version::parse(s.strip_prefix('v').unwrap_or(s)).ok()
}

/// True when `tag` is a newer release than `current`. Unparseable input is never
/// newer; a pre-release tag is never newer than a stable current version.
pub fn is_newer(current: &str, tag: &str) -> bool {
    let (Some(cur), Some(new)) = (parse_version(current), parse_version(tag)) else {
        return false;
    };
    if cur.pre.is_empty() && !new.pre.is_empty() {
        return false;
    }
    new > cur
}

const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// At most one check per 24 hours; a `last` in the future counts as due.
pub fn should_check(last: Option<SystemTime>, now: SystemTime, enabled: bool) -> bool {
    if !enabled {
        return false;
    }
    match last {
        None => true,
        Some(l) => match now.duration_since(l) {
            Ok(d) => d >= CHECK_INTERVAL,
            Err(_) => true,
        },
    }
}

/// Where a "Check now" (from Settings) stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CheckStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    /// A newer release, by tag.
    Available(String),
    Failed(String),
}

/// The line shown next to "Check now", or `None` before the first check.
pub fn check_status_text(status: &CheckStatus, current: &str) -> Option<String> {
    match status {
        CheckStatus::Idle => None,
        CheckStatus::Checking => Some("Checking\u{2026}".into()),
        CheckStatus::UpToDate => Some(format!("OpnTerm {current} is the latest version.")),
        CheckStatus::Available(tag) => Some(format!(
            "OpnTerm {} is available. Use Update now in the banner.",
            tag.trim_start_matches('v')
        )),
        CheckStatus::Failed(why) => Some(format!("Could not check: {why}")),
    }
}
