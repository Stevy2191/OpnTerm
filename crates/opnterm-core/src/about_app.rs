// SPDX-License-Identifier: GPL-3.0-or-later
//! The About page's text and links, shared by every client: the repository,
//! the issue links with prefill, and the platform string.
//!
//! "Report a problem" opens `issues/new` with exactly four query keys,
//! `template`, `version`, `platform` and `app`. Nothing else is ever added:
//! no host names, addresses, usernames or logs.

/// OpnTerm's repository.
pub const REPO_URL: &str = "https://github.com/Stevy2191/OpnTerm";

pub const STAR_TITLE: &str = "Star on GitHub";
pub const STAR_TEXT: &str = "Like OpnTerm? A star helps other people find it.";
pub const STAR_BUTTON: &str = "Star Stevy2191/OpnTerm";
pub const REPORT_TITLE: &str = "Report a problem";
pub const REPORT_TEXT: &str = "Opens a new GitHub issue with your version, platform and app type filled in. Nothing else is sent.";
pub const REPORT_BUTTON: &str = "Report an issue";
pub const FEATURE_TITLE: &str = "Suggest a feature";
pub const FEATURE_TEXT: &str = "Ideas and requests, also on GitHub.";
pub const FEATURE_BUTTON: &str = "Suggest a feature";
/// The line under the Details block.
pub const FOOTNOTE: &str = "\u{201c}Report an issue\u{201d} fills in the version and platform only. It never adds host names, addresses or logs. You see everything on GitHub before you submit.";
/// Phone About, under the cards.
pub const PHONE_NOTE: &str = "Opens in your browser. Nothing about your hosts is sent.";

/// What a new issue is for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum IssueKind {
    Bug,
    Feature,
}

impl IssueKind {
    /// The issue form's file name under `.github/ISSUE_TEMPLATE/`.
    pub fn template(self) -> &'static str {
        match self {
            IssueKind::Bug => "bug.yml",
            IssueKind::Feature => "feature.yml",
        }
    }
}

/// The app types `app` can be.
pub const APP_DESKTOP: &str = "Desktop";
pub const APP_WEB: &str = "Web";
pub const APP_ANDROID: &str = "Android";

/// Percent-encodes `s` for a query value: everything but the unreserved
/// characters (letters, digits, `-`, `.`, `_`, `~`) as `%XX` of its UTF-8.
pub fn percent_encode(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                out.push(b as char)
            }
            _ => out.push_str(&format!("%{b:02X}")),
        }
    }
    out
}

/// The new-issue link, prefilled: `template`, `version`, `platform` and
/// `app`, in that order, percent-encoded, and nothing else.
pub fn issue_url(kind: IssueKind, version: &str, platform: &str, app: &str) -> String {
    format!(
        "{REPO_URL}/issues/new?template={}&version={}&platform={}&app={}",
        percent_encode(kind.template()),
        percent_encode(version),
        percent_encode(platform),
        percent_encode(app),
    )
}

/// "Star on GitHub" opens the repository.
pub fn star_url() -> String {
    REPO_URL.to_string()
}

/// The About page's Links row: (label, url).
pub fn source_links() -> Vec<(&'static str, String)> {
    vec![
        ("Source code", REPO_URL.to_string()),
        ("Release notes", format!("{REPO_URL}/releases")),
        ("Documentation", format!("{REPO_URL}#readme")),
        ("Licenses", format!("{REPO_URL}/blob/main/LICENSE")),
    ]
}

/// "macOS, Apple silicon", "macOS, Intel", "Linux, x86_64", "Windows" for a
/// target. Other combinations read "<OS>, <arch>".
pub fn desktop_platform_label(os: &str, arch: &str) -> String {
    match (os, arch) {
        ("macos", "aarch64") => "macOS, Apple silicon".into(),
        ("macos", "x86_64") => "macOS, Intel".into(),
        ("macos", a) => format!("macOS, {a}"),
        ("windows", _) => "Windows".into(),
        ("linux", a) => format!("Linux, {a}"),
        (o, a) => format!("{o}, {a}"),
    }
}

/// This build's platform, as the desktop reports it. Android and the web
/// pass their own (see [`android_platform_label`], [`web_platform_label`]);
/// those targets read "Android" and "Web" here.
pub fn platform_label() -> String {
    if cfg!(target_os = "android") {
        "Android".into()
    } else if cfg!(target_arch = "wasm32") {
        "Web".into()
    } else {
        desktop_platform_label(std::env::consts::OS, std::env::consts::ARCH)
    }
}

/// "Android 15, Pixel 8", from what Kotlin reads (`Build.VERSION.RELEASE`,
/// `Build.MODEL`).
pub fn android_platform_label(os_version: &str, model: &str) -> String {
    let (v, m) = (os_version.trim(), model.trim());
    match (v.is_empty(), m.is_empty()) {
        (true, true) => "Android".into(),
        (false, true) => format!("Android {v}"),
        (true, false) => format!("Android, {m}"),
        (false, false) => format!("Android {v}, {m}"),
    }
}

/// The browser family, as the web passes it in ("Firefox"); "Browser" when
/// unknown.
pub fn web_platform_label(browser: &str) -> String {
    let b = browser.trim();
    if b.is_empty() {
        "Browser".into()
    } else {
        b.to_string()
    }
}

/// The browser family from a user-agent string: Edge, Opera, Firefox,
/// Chrome, Safari, else "Browser". Only the family; never the version.
pub fn browser_family(user_agent: &str) -> &'static str {
    let ua = user_agent;
    if ua.contains("Edg/") || ua.contains("Edge/") {
        "Edge"
    } else if ua.contains("OPR/") || ua.contains("Opera") {
        "Opera"
    } else if ua.contains("Firefox/") || ua.contains("FxiOS/") {
        "Firefox"
    } else if ua.contains("Chrome/") || ua.contains("CriOS/") {
        "Chrome"
    } else if ua.contains("Safari/") {
        "Safari"
    } else {
        "Browser"
    }
}
