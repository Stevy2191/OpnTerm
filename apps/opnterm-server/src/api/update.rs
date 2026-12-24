// SPDX-License-Identifier: AGPL-3.0-or-later
//! `GET /v1/admin/update`: the server's version and, only while the admin
//! turned the update check on, the newest release on GitHub. The server asks
//! at most once an hour (after a failed check, every 15 minutes; with
//! `?refresh=1`, "Check now", at most every 30 seconds), and only when an
//! admin's web page asks (the version beside the OpnTerm name, hourly, and
//! the admin area): it never calls out on its own. It sends
//! nothing about the server but a generic User-Agent.
//!
//! `POST /v1/admin/update/run`: updating from the web page. The server runs
//! unprivileged in its container and never touches Docker: it only writes
//! `update/request` (the version) in its data folder. The installer's
//! updater on the host (a systemd path unit running `opnterm-server
//! apply-update`) sees it, takes only a newer official release, pulls it,
//! restarts the container and writes `update/status`. It also writes
//! `update/updater`, which tells the server it is there.
//!
//! An update runs only an image whose digest is verified (#120): before it
//! writes the request, the server downloads the release's signed
//! `server-image.json`, checks it against the release key (see
//! [`crate::release`]) and refuses a release without one. The updater checks
//! the same signature again on the host and pins the deployment to
//! `ghcr.io/stevy2191/opnterm-server@sha256:...`, never to a tag.
//!
//! `POST /v1/admin/update/rollback`: going back to before the last update.
//! The host names the backup it made in `update/rollback`; the server only
//! asks for that one, and the host puts back only a backup whose checksum it
//! kept itself.

use super::admin::UPDATE_CHECK_SETTING;
use super::{AdminUser, State};
use crate::{db, error::AppError, now};
use axum::Json;
use axum::extract::{Query, State as S};
use opnterm_proto::{Empty, ErrorCode, RollbackPoint, UpdateRequest, UpdateRun, UpdateStatus};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub(crate) const RELEASES_URL: &str =
    "https://api.github.com/repos/stevy2191/opnterm/releases/latest";
/// Where a release's files are: `<base>/v<version>/<file>`.
const DOWNLOAD_BASE: &str = "https://github.com/stevy2191/opnterm/releases/download";
/// The manifest and its signature are tiny: anything bigger is not one.
const MANIFEST_MAX: usize = 64 * 1024;
const EVERY: i64 = 60 * 60;
const RETRY: i64 = 15 * 60;
/// "Check now" asks GitHub at most this often.
const REFRESH_MIN: i64 = 30;
/// A request or run older than this is taken as lost (the updater did not
/// pick it up, or died): a new one may be made.
const STALE: i64 = 15 * 60;
const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// The last check, kept in memory.
#[derive(Default)]
pub(crate) struct Updates {
    url: String,
    last: tokio::sync::Mutex<Option<Checked>>,
    /// `<data>/update`: the updater's files.
    dir: PathBuf,
    /// Where releases' files are downloaded from (tests point it elsewhere).
    download_base: String,
    /// The key the image manifest is checked against: the release key, or
    /// a test key in debug builds' tests.
    release_key: String,
}

#[derive(Clone)]
struct Checked {
    at: i64,
    found: Result<(String, String), String>,
}

impl Updates {
    pub(crate) fn new(url: Option<String>, data_dir: &Path) -> Self {
        Self {
            url: url.unwrap_or_else(|| RELEASES_URL.into()),
            last: Default::default(),
            dir: data_dir.join("update"),
            download_base: DOWNLOAD_BASE.into(),
            release_key: crate::release::RELEASE_PUBLIC_KEY.into(),
        }
    }

    /// Tests (debug builds only, see `Config::test_release_files`): another
    /// download base and release key.
    pub(crate) fn with_test_release_files(mut self, files: Option<(String, String)>) -> Self {
        if let Some((base, key)) = files {
            self.download_base = base;
            self.release_key = key;
        }
        self
    }

    fn can_update(&self) -> bool {
        self.dir.join("updater").is_file()
    }

    /// The last time this server's data was put back to an older state.
    pub(crate) async fn rolled_back(&self) -> Option<opnterm_proto::RolledBack> {
        crate::rolled_back::read(self.dir.parent()?).await
    }

    /// What the host can go back to, unless this version is it.
    async fn rollback(&self) -> Option<RollbackPoint> {
        if !self.can_update() {
            return None;
        }
        let b = tokio::fs::read(self.dir.join("rollback")).await.ok()?;
        serde_json::from_slice::<RollbackPoint>(&b)
            .ok()
            .filter(|p| version(&p.version).is_some_and(|v| Some(v) != version(CURRENT)))
    }

    /// Whether the host is at work, or was just asked to be.
    async fn busy(&self, t: i64) -> bool {
        self.run().await.is_some_and(|run| {
            matches!(run.state.as_str(), "requested" | "running" | "going_back")
                && t - run.at < STALE
        })
    }

    /// The updater's last word, or the request it has not picked up yet.
    async fn run(&self) -> Option<UpdateRun> {
        let status = tokio::fs::read(self.dir.join("status"))
            .await
            .ok()
            .and_then(|b| serde_json::from_slice::<UpdateRun>(&b).ok());
        let request = tokio::fs::read(self.dir.join("request"))
            .await
            .ok()
            .and_then(|b| serde_json::from_slice::<Requested>(&b).ok());
        match (status, request) {
            (s, Some(r)) if s.as_ref().is_none_or(|s| s.at < r.at) => Some(UpdateRun {
                state: match r.what {
                    Asked::Update { .. } => "requested".into(),
                    Asked::Rollback { .. } => "going_back".into(),
                },
                version: match r.what {
                    Asked::Update { version, .. } => version,
                    Asked::Rollback { rollback } => rollback,
                },
                at: r.at,
                message: None,
            }),
            (s, _) => s,
        }
    }
}

/// What `update/request` holds.
#[derive(serde::Serialize, serde::Deserialize)]
struct Requested {
    at: i64,
    #[serde(flatten)]
    what: Asked,
}

#[derive(serde::Serialize, serde::Deserialize)]
#[serde(untagged)]
enum Asked {
    Rollback {
        rollback: String,
    },
    Update {
        version: String,
        /// The verified image digest (`sha256:...`). Informational: the host
        /// updater verifies the release's signature itself and ignores this.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        digest: Option<String>,
    },
}

#[derive(serde::Deserialize)]
pub struct StatusQuery {
    /// "Check now": ask GitHub again (at most every 30 seconds).
    refresh: Option<String>,
}

pub async fn status(
    S(state): S<State>,
    _admin: AdminUser,
    Query(q): Query<StatusQuery>,
) -> Result<Json<UpdateStatus>, AppError> {
    let check = state
        .db
        .call(|c| db::get_setting(c, UPDATE_CHECK_SETTING))
        .await?;
    let current = CURRENT.to_string();
    let mut out = UpdateStatus {
        current: current.clone(),
        check,
        can_update: state.updates.can_update(),
        update: state.updates.run().await,
        rollback: state.updates.rollback().await,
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
            let wait = match (q.refresh.is_some(), c.found.is_ok()) {
                (true, _) => REFRESH_MIN,
                (false, true) => EVERY,
                (false, false) => RETRY,
            };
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

/// Asks the host's updater for `req.version`: only the newer release the
/// last check found, only with the updater there, and one at a time.
pub async fn run(
    S(state): S<State>,
    _admin: AdminUser,
    super::ApiJson(req): super::ApiJson<UpdateRequest>,
) -> Result<Json<Empty>, AppError> {
    let u = &state.updates;
    if !u.can_update() {
        return Err(AppError::bad_request(
            "this server's host has no updater: run \"opnterm-server upgrade\" there",
        ));
    }
    let want = req.version.trim().trim_start_matches('v').to_string();
    let found = u.last.lock().await.clone().and_then(|c| c.found.ok());
    match found {
        Some((tag, _)) if tag.trim().trim_start_matches('v') == want && is_newer(CURRENT, &tag) => {
        }
        _ => {
            return Err(AppError::bad_request(
                "that is not the newer release the last check found: check again",
            ));
        }
    }
    // Refuse a release whose image digest is not signed, before anything is
    // asked of the host.
    let image = verified_image(&u.download_base, &u.release_key, &want)
        .await
        .map_err(|e| {
            tracing::warn!("update to {want} refused: {e}");
            AppError::bad_request(
                "that release has no verified signed image (see the server log): \
                 the server updates only to a release whose image digest is signed",
            )
        })?;
    let t = now();
    if u.busy(t).await {
        return Err(AppError::code(ErrorCode::RateLimited));
    }
    let what = Asked::Update {
        version: want.clone(),
        digest: Some(image.digest.clone()),
    };
    ask(&u.dir, &Requested { at: t, what }).await?;
    tracing::info!("admin asked to update the server to {want} ({image})");
    Ok(Json(Empty {}))
}

/// Asks the host to go back to before the last update: only to the version
/// it offered.
pub async fn rollback(
    S(state): S<State>,
    _admin: AdminUser,
    super::ApiJson(req): super::ApiJson<UpdateRequest>,
) -> Result<Json<Empty>, AppError> {
    let u = &state.updates;
    let to = match u.rollback().await {
        Some(p) if p.version == req.version => p.version,
        _ => {
            return Err(AppError::bad_request(
                "there is no backup from before an update to that version: reload the page",
            ));
        }
    };
    let t = now();
    if u.busy(t).await {
        return Err(AppError::code(ErrorCode::RateLimited));
    }
    tracing::info!("admin asked to go back to {to}, as before the last update");
    let what = Asked::Rollback { rollback: to };
    ask(&u.dir, &Requested { at: t, what }).await?;
    Ok(Json(Empty {}))
}

async fn ask(dir: &Path, r: &Requested) -> Result<(), AppError> {
    let body = serde_json::to_vec(r).map_err(|e| AppError::Internal(e.to_string()))?;
    write_atomically(dir, "request", &body)
        .await
        .map_err(|e| AppError::Internal(format!("cannot write the update request: {e}")))
}

/// The release's signed image manifest, downloaded and verified.
async fn verified_image(
    base: &str,
    key: &str,
    version: &str,
) -> Result<crate::release::VerifiedImage, String> {
    let failed = |what: &str, e: reqwest::Error| {
        tracing::warn!("update: cannot download {what}: {e}");
        format!(
            "{version} has no signed image manifest ({what}) that could be downloaded: \
             the server only updates to a release whose image is signed"
        )
    };
    let client = reqwest::Client::builder()
        .user_agent(concat!("OpnTerm-Server/", env!("CARGO_PKG_VERSION")))
        .timeout(Duration::from_secs(15))
        .redirect(reqwest::redirect::Policy::limited(5))
        .build()
        .map_err(|e| failed("client", e))?;
    let get = |file: &'static str| {
        let url = format!("{base}/v{version}/{file}");
        let client = client.clone();
        async move {
            let r = client
                .get(url)
                .send()
                .await
                .and_then(|r| r.error_for_status())
                .map_err(|e| failed(file, e))?;
            let b = r.bytes().await.map_err(|e| failed(file, e))?;
            if b.len() > MANIFEST_MAX {
                return Err(format!("{file} is too big to be an image manifest"));
            }
            Ok::<_, String>(b)
        }
    };
    let manifest = get(crate::release::MANIFEST_FILE).await?;
    let sig = get(crate::release::MANIFEST_SIG_FILE).await?;
    let sig =
        String::from_utf8(sig.to_vec()).map_err(|_| "the signature is not text".to_string())?;
    crate::release::verify_with(key, &manifest, &sig, version)
}

/// Writes `name` in `dir` through a temporary file, so the updater never
/// reads half of it.
async fn write_atomically(dir: &Path, name: &str, body: &[u8]) -> std::io::Result<()> {
    tokio::fs::create_dir_all(dir).await?;
    let tmp = dir.join(format!(".{name}.tmp"));
    tokio::fs::write(&tmp, body).await?;
    tokio::fs::rename(&tmp, dir.join(name)).await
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
