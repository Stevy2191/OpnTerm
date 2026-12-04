// SPDX-License-Identifier: AGPL-3.0-or-later
//! The browser client's files, served at `/app/`.
//!
//! The client is a static bundle (HTML, JS, WebAssembly) built from
//! `apps/opnterm-web`; it talks to this server's API from the browser like the
//! desktop app does. It is the server's own web page (first set-up, sign-in,
//! the admin area and the vault), so it is always served when the folder
//! holds an `index.html`; without the files, `/app/` says so. The admin's
//! `web_client` setting ("Browser terminals") only decides whether the page
//! may reach hosts through the relay (`crate::relay`).

use crate::api::State;
use crate::error::AppError;
use axum::extract::{Path, State as S};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Redirect, Response};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use opnterm_proto::ErrorCode;
use sha2::{Digest, Sha256};
use std::path::{Path as FsPath, PathBuf};

/// `'wasm-unsafe-eval'` lets the page compile its own WebAssembly; it does not
/// allow `eval` of JS. Everything else is same-origin only, with no inline
/// script or style.
const CSP: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; \
                   style-src 'self'; connect-src 'self'; img-src 'self' data:; \
                   object-src 'none'; base-uri 'none'; frame-ancestors 'none'; \
                   form-action 'self'";

/// The bundle folder, if it holds an `index.html`. Logged once at startup.
pub(crate) fn bundle_dir(dir: &FsPath) -> Option<PathBuf> {
    if dir.join("index.html").is_file() {
        tracing::info!("web client files found in {}", dir.display());
        Some(dir.to_path_buf())
    } else {
        None
    }
}

/// `/app` -> `/app/`, so the page's relative URLs resolve under `/app/`.
pub async fn redirect() -> Redirect {
    Redirect::permanent("/app/")
}

/// `/` -> the web page. Relative, so a server behind a proxy under a path
/// prefix lands on its own page; a `#setup=` or `#invite=` part of the link
/// stays with the browser across the redirect.
pub async fn root() -> Redirect {
    Redirect::to("app/")
}

pub async fn index(state: S<State>, headers: HeaderMap) -> Result<Response, AppError> {
    serve(state, headers, String::new()).await
}

pub async fn file(
    state: S<State>,
    headers: HeaderMap,
    Path(path): Path<String>,
) -> Result<Response, AppError> {
    serve(state, headers, path).await
}

async fn serve(S(state): S<State>, headers: HeaderMap, path: String) -> Result<Response, AppError> {
    let not_found = || AppError::code(ErrorCode::NotFound);
    let Some(dir) = state.web_dir.clone() else {
        return if path.is_empty() {
            Ok(crate::pages::no_web_files())
        } else {
            Err(not_found())
        };
    };
    let rel = if path.is_empty() {
        "index.html"
    } else {
        path.as_str()
    };
    let Some(full) = safe_join(&dir, rel) else {
        return Err(not_found());
    };
    let body = match tokio::fs::metadata(&full).await {
        Ok(m) if m.is_file() => tokio::fs::read(&full).await.map_err(|_| not_found())?,
        _ => return Err(not_found()),
    };
    let etag = format!(
        "\"{}\"",
        URL_SAFE_NO_PAD.encode(&Sha256::digest(&body)[..16])
    );
    let fresh = headers
        .get(header::IF_NONE_MATCH)
        .and_then(|v| v.to_str().ok())
        .is_some_and(|v| v.split(',').any(|t| t.trim() == etag));
    let mut res = if fresh {
        StatusCode::NOT_MODIFIED.into_response()
    } else {
        ([(header::CONTENT_TYPE, content_type(rel))], body).into_response()
    };
    let h = res.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&etag) {
        h.insert(header::ETAG, v);
    }
    // File names are not content-hashed: always revalidate (cheap, with the ETag).
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    h.insert(
        header::CONTENT_SECURITY_POLICY,
        HeaderValue::from_static(CSP),
    );
    h.insert(
        header::X_CONTENT_TYPE_OPTIONS,
        HeaderValue::from_static("nosniff"),
    );
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert(
        header::REFERRER_POLICY,
        HeaderValue::from_static("no-referrer"),
    );
    h.insert(
        "cross-origin-opener-policy",
        HeaderValue::from_static("same-origin"),
    );
    h.insert(
        "cross-origin-resource-policy",
        HeaderValue::from_static("same-origin"),
    );
    Ok(res)
}

/// `rel` joined to `dir`, or `None` if any segment is empty, hidden (starts
/// with a dot, which also rules out `.` and `..`) or holds anything but
/// ASCII letters, digits, `-`, `_` and `.`.
fn safe_join(dir: &FsPath, rel: &str) -> Option<PathBuf> {
    let mut out = dir.to_path_buf();
    for seg in rel.split('/') {
        let ok = !seg.is_empty()
            && !seg.starts_with('.')
            && seg
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b));
        if !ok {
            return None;
        }
        out.push(seg);
    }
    Some(out)
}

fn content_type(rel: &str) -> &'static str {
    match rel.rsplit_once('.').map(|(_, ext)| ext) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("wasm") => "application/wasm",
        Some("json") => "application/json",
        Some("webmanifest") => "application/manifest+json",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("txt") => "text/plain; charset=utf-8",
        Some("woff2") => "font/woff2",
        _ => "application/octet-stream",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_plain_paths_join() {
        let d = FsPath::new("/w");
        assert_eq!(
            safe_join(d, "pkg/opnterm-web_bg.wasm"),
            Some(PathBuf::from("/w/pkg/opnterm-web_bg.wasm"))
        );
        for bad in [
            "",
            "../etc/passwd",
            "pkg/../../x",
            "./index.html",
            ".hidden",
            "a//b",
            "a/",
            "/abs",
            "a\\b",
            "a%2e%2e",
            "a b",
            "caf\u{e9}.js",
        ] {
            assert_eq!(safe_join(d, bad), None, "{bad:?}");
        }
    }

    #[test]
    fn types() {
        assert_eq!(content_type("pkg/x_bg.wasm"), "application/wasm");
        assert_eq!(content_type("index.html"), "text/html; charset=utf-8");
        assert_eq!(content_type("fonts/Inter-Regular.woff2"), "font/woff2");
        assert_eq!(content_type("main.js"), "text/javascript; charset=utf-8");
        assert_eq!(
            content_type("vendor/xterm.mjs"),
            "text/javascript; charset=utf-8"
        );
        assert_eq!(
            content_type("manifest.webmanifest"),
            "application/manifest+json"
        );
        assert_eq!(content_type("icons/opnterm-32.png"), "image/png");
        assert_eq!(content_type("LICENSE"), "application/octet-stream");
    }
}
