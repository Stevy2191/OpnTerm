// SPDX-License-Identifier: AGPL-3.0-or-later
//! Tiny static pages for the setup and invite links. No JS, no external
//! resources. They never say whether a token is valid: that is checked when
//! the app registers.

use crate::api::State;
use axum::extract::{Path, State as S};
use axum::http::header;
use axum::response::{IntoResponse, Response};

const CSP: &str = "default-src 'none'; style-src 'unsafe-inline'";

pub async fn setup(S(state): S<State>, Path(token): Path<String>) -> Response {
    page(&state.public_url, "setup", &token)
}

pub async fn invite(S(state): S<State>, Path(token): Path<String>) -> Response {
    page(&state.public_url, "invite", &token)
}

fn page(public_url: &str, kind: &str, token: &str) -> Response {
    let (title, intro, what) = if kind == "setup" {
        (
            "Set up your OpnTerm server",
            "This link creates the first account on this server, which becomes the admin.",
            "setup link",
        )
    } else {
        (
            "You're invited to an OpnTerm server",
            "This link lets you create an account on this server.",
            "invite link",
        )
    };
    let url = escape(public_url);
    let link = escape(&format!("{public_url}/{kind}/{token}"));
    let body = format!(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<meta name="referrer" content="no-referrer">
<title>{title}</title>
<style>
body {{ font: 16px/1.5 -apple-system, system-ui, sans-serif; max-width: 36rem; margin: 3rem auto; padding: 0 1rem; color: #1d1d1f; background: #fff; }}
code {{ display: block; padding: .6rem .8rem; background: #f2f2f4; border-radius: 6px; word-break: break-all; }}
@media (prefers-color-scheme: dark) {{ body {{ color: #e8e8ea; background: #1c1c1e; }} code {{ background: #2c2c2e; }} }}
</style>
</head>
<body>
<h1>{title}</h1>
<p>{intro} Accounts are created in the OpnTerm app, which derives your keys on your
computer; this server never sees your master password.</p>
<ol>
<li>Open OpnTerm and choose <b>Add workspace</b> &rarr; <b>Connect to a server</b>.</li>
<li>Paste the server address:<code>{url}</code></li>
<li>Choose <b>Create account</b> and paste this {what} when asked:<code>{link}</code></li>
</ol>
</body>
</html>
"#
    );
    (
        [
            (header::CONTENT_TYPE, "text/html; charset=utf-8"),
            (header::CONTENT_SECURITY_POLICY, CSP),
            (header::CACHE_CONTROL, "no-store"),
            (header::REFERRER_POLICY, "no-referrer"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
            (header::X_FRAME_OPTIONS, "DENY"),
        ],
        body,
    )
        .into_response()
}

fn escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn escapes_html() {
        assert_eq!(
            super::escape("<a href='x'>&\""),
            "&lt;a href=&#39;x&#39;&gt;&amp;&quot;"
        );
    }
}
