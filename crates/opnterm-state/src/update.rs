// SPDX-License-Identifier: GPL-3.0-or-later
use semver::Version;
use serde::Deserialize;
use std::time::{Duration, SystemTime};

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub url: String,
    pub notes: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    body: Option<String>,
}

pub fn parse_latest_release(json: &str) -> Result<UpdateInfo, String> {
    let r: Release = serde_json::from_str(json).map_err(|e| e.to_string())?;
    Ok(UpdateInfo {
        version: r.tag_name,
        url: r.html_url,
        notes: r.body.unwrap_or_default(),
    })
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
