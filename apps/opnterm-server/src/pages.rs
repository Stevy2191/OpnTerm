// SPDX-License-Identifier: AGPL-3.0-or-later
//! Tiny static pages: the setup and invite links in their older form
//! (`/setup/<token>`, `/invite/<token>`, which apps before the server's web
//! page take), and the page shown when the server has no web page files.
//! No JS, no external resources. They never say whether a token is valid:
//! that is checked when the account is created.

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
    // The same token after `#`: the web page reads it there.
    let web = escape(&format!("{public_url}/app/#{kind}={token}"));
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
@media (prefers-color-scheme: dark) {{ body {{ color: #e8e8ea; background: #1c1c1e; }} code {{ background: #2c2c2e; }} a {{ color: #8ab4f8; }} }}
</style>
</head>
<body>
<h1>{title}</h1>
<p>{intro} Your keys are made on your own device; this server never sees your
master password.</p>
<p>So that it can connect for you, also with your devices off, this server can read the
hosts and logins in server workspaces, once you hand them to it. Local workspaces stay
on your device.</p>
<p><a href="{web}">Create the account in this browser</a></p>
<p>Or in the OpnTerm app:</p>
<ol>
<li>Open OpnTerm and choose <b>Add workspace</b> &rarr; <b>Connect to a server</b>.</li>
<li>Paste the server address:<code>{url}</code></li>
<li>Choose <b>Create account</b> and paste this {what} when asked:<code>{link}</code></li>
</ol>
</body>
</html>
"#
    );
    html(body)
}

/// `/app/` on a server started without the web page's files.
pub fn no_web_files() -> Response {
    html(
        r#"<!doctype html>
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>OpnTerm server</title>
<style>
body { font: 16px/1.5 -apple-system, system-ui, sans-serif; max-width: 36rem; margin: 3rem auto; padding: 0 1rem; color: #1d1d1f; background: #fff; }
@media (prefers-color-scheme: dark) { body { color: #e8e8ea; background: #1c1c1e; } }
</style>
</head>
<body>
<h1>OpnTerm server</h1>
<p>This server was started without its web page files, so it cannot be set up or
managed in a browser. The server image includes them; a server built by hand
needs <code>apps/opnterm-web/build.sh</code> and <code>OPNTERM_WEB_DIR</code> pointing at
its output.</p>
<p>The OpnTerm apps still connect to it as usual.</p>
</body>
</html>
"#
        .to_string(),
    )
}

fn html(body: String) -> Response {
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

    #[tokio::test]
    async fn the_setup_page_says_what_the_server_can_read() {
        for kind in ["setup", "invite"] {
            let b = super::page("https://opnterm.example.net", kind, "abc").into_body();
            let b = axum::body::to_bytes(b, 1 << 20).await.unwrap();
            let t = String::from_utf8(b.to_vec()).unwrap().replace('\n', " ");
            assert!(t.contains("never sees your master password"));
            assert!(t.contains(
                "can read the hosts and logins in server workspaces, once you hand them to it"
            ));
            assert!(t.contains("Local workspaces stay on your device"));
            // Links are readable on the dark page too.
            let dark = t.split("prefers-color-scheme: dark").nth(1).unwrap();
            assert!(
                dark.split("</style>")
                    .next()
                    .unwrap()
                    .contains("a { color: ")
            );
        }
    }
}
