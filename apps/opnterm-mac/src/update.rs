// SPDX-License-Identifier: GPL-3.0-or-later
//! The update check at launch: at most once a day (`should_check`), it asks
//! GitHub for the latest release and shows a banner when it is newer.
//! Failures are silent (logged in debug builds only).

use std::time::{Duration, SystemTime};

use opnterm_state::{UpdateInfo, is_newer, parse_latest_release};

pub const RELEASES_URL: &str = "https://api.github.com/repos/stevy2191/opnterm/releases/latest";

/// A generic User-Agent (GitHub's API requires one).
pub fn user_agent() -> String {
    format!("OpnTerm/{}", env!("CARGO_PKG_VERSION"))
}

/// The banner to show for `info`, if it is newer than this build.
pub fn banner_for(current: &str, info: UpdateInfo) -> Option<UpdateInfo> {
    is_newer(current, &info.version).then_some(info)
}

/// Fetches the latest release (on the tokio runtime).
pub async fn fetch_latest() -> Result<UpdateInfo, String> {
    fetch(RELEASES_URL).await
}

/// Where the release of `version` is described.
fn release_url(version: &str) -> String {
    let base = RELEASES_URL.trim_end_matches("latest");
    format!("{base}tags/v{}", version.trim_start_matches('v'))
}

/// Fetches the release of `version`, to go back to it.
pub async fn fetch_version(version: &str) -> Result<UpdateInfo, String> {
    let info = fetch(&release_url(version)).await?;
    if info.version.trim_start_matches('v') != version.trim_start_matches('v') {
        return Err(format!("GitHub answered with {} instead", info.version));
    }
    Ok(info)
}

async fn fetch(url: &str) -> Result<UpdateInfo, String> {
    let client = reqwest::Client::builder()
        .user_agent(user_agent())
        .timeout(Duration::from_secs(15))
        .build()
        .map_err(|e| e.to_string())?;
    let resp = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .map_err(|e| e.to_string())?
        .error_for_status()
        .map_err(|e| e.to_string())?;
    let body = resp.text().await.map_err(|e| e.to_string())?;
    parse_latest_release(&body)
}

/// Debug-only log line for a failed check.
pub fn log_failure(e: &str) {
    if cfg!(debug_assertions) {
        eprintln!("OpnTerm: update check failed: {e}");
    }
}

/// Now, for `should_check`.
pub fn now() -> SystemTime {
    SystemTime::now()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(v: &str) -> UpdateInfo {
        UpdateInfo {
            version: v.into(),
            url: "https://example.invalid/r".into(),
            ..UpdateInfo::default()
        }
    }

    #[test]
    fn banner_only_for_newer_releases() {
        assert!(banner_for("0.1.0", info("v0.2.0")).is_some());
        assert!(banner_for("0.1.0", info("v0.1.0")).is_none());
        assert!(banner_for("0.1.0", info("garbage")).is_none());
        assert!(release_url("0.7.1").ends_with("/opnterm/releases/tags/v0.7.1"));
        assert!(user_agent().starts_with("OpnTerm/"));
        assert!(RELEASES_URL.starts_with("https://api.github.com/"));
    }
}
