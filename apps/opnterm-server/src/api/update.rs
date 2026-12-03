// SPDX-License-Identifier: AGPL-3.0-or-later
//! `GET /v1/admin/update`: the server's version and, only while the admin
//! turned the update check on, the newest release on GitHub. The server asks
//! at most once a day (and again after a failed check, at most once an
//! hour), and only when an admin opens the admin area: it never calls out
//! on its own. It sends nothing about the server but a generic User-Agent.

use super::admin::UPDATE_CHECK_SETTING;
use super::{AdminUser, State};
use crate::{db, error::AppError, now};
use axum::Json;
use axum::extract::State as S;
use opnterm_proto::UpdateStatus;
use std::time::Duration;

pub(crate) const RELEASES_URL: &str =
    "https://api.github.com/repos/stevy2191/opnterm/releases/latest";
const DAY: i64 = 24 * 60 * 60;
const RETRY: i64 = 60 * 60;

/// The last check, kept in memory.
#[derive(Default)]
pub(crate) struct Updates {
    url: String,
    last: tokio::sync::Mutex<Option<Checked>>,
}

#[derive(Clone)]
struct Checked {
    at: i64,
    found: Result<(String, String), String>,
}

impl Updates {
    pub(crate) fn new(url: Option<String>) -> Self {
        Self {
            url: url.unwrap_or_else(|| RELEASES_URL.into()),
            last: Default::default(),
        }
    }
}

pub async fn status(S(state): S<State>, _admin: AdminUser) -> Result<Json<UpdateStatus>, AppError> {
    let check = state
        .db
        .call(|c| db::get_setting(c, UPDATE_CHECK_SETTING))
        .await?;
    let current = env!("CARGO_PKG_VERSION").to_string();
    let mut out = UpdateStatus {
        current: current.clone(),
        check,
        ..UpdateStatus::default()
    };
    if !check {
        return Ok(Json(out));
    }
    // One check at a time; others wait for its answer.
    let mut last = state.updates.last.lock().await;
    let t = now();
    let due = match &*last {
        None => true,
        Some(c) => {
            let wait = if c.found.is_ok() { DAY } else { RETRY };
            t - c.at >= wait || c.at > t
        }
    };
    if due {
        *last = Some(Checked {
            at: t,
            found: fetch(&state.updates.url).await,
        });
    }
    if let Some(c) = last.clone() {
        out.checked_at = Some(c.at);
        match c.found {
            Ok((tag, url)) => {
                out.newer = is_newer(&current, &tag);
                out.latest = Some(tag);
                out.url = Some(url);
            }
            Err(e) => out.problem = Some(e),
        }
    }
    Ok(Json(out))
}

/// The newest release's tag and page.
async fn fetch(url: &str) -> Result<(String, String), String> {
    #[derive(serde::Deserialize)]
    struct Release {
        tag_name: String,
        html_url: String,
    }
    let failed = |e: reqwest::Error| {
        tracing::warn!("update check failed: {e}");
        "the server could not reach GitHub".to_string()
    };
    let client = reqwest::Client::builder()
        .user_agent(concat!("OpnTerm-Server/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(10))
        .build()
        .map_err(failed)?;
    let r: Release = client
        .get(url)
        .header("Accept", "application/vnd.github+json")
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(failed)?
        .json()
        .await
        .map_err(failed)?;
    if !r.html_url.starts_with("https://") {
        return Err("GitHub's answer was not understood".into());
    }
    Ok((r.tag_name, r.html_url))
}

fn version(s: &str) -> Option<semver::Version> {
    let s = s.trim();
    semver::Version::parse(s.strip_prefix('v').unwrap_or(s)).ok()
}

/// `tag` is a newer release than `current` (never a pre-release over a
/// release; never anything unreadable).
pub(crate) fn is_newer(current: &str, tag: &str) -> bool {
    match (version(current), version(tag)) {
        (Some(c), Some(n)) => (c.pre.is_empty() <= n.pre.is_empty()) && n > c,
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::is_newer;

    #[test]
    fn newer_releases_only() {
        assert!(is_newer("3.4.0", "v3.5.0"));
        assert!(is_newer("3.4.0", "3.4.1"));
        assert!(!is_newer("3.4.0", "v3.4.0"));
        assert!(!is_newer("3.4.0", "v3.3.9"));
        assert!(!is_newer("3.4.0", "v3.5.0-beta.1"));
        assert!(is_newer("3.5.0-beta.1", "v3.5.0"));
        assert!(!is_newer("3.4.0", "nonsense"));
    }
}
