// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings and About on the phone (page 5): the grouped list, search and
//! the About links, from the structure every client shares
//! (`opnterm_core::settings_nav`, `opnterm_core::about_app`). Kotlin draws
//! it; the per-row summary lines ("Nord · text 15") come from the settings
//! Kotlin already holds.

use opnterm_core::about_app::{self, IssueKind};
use opnterm_core::settings_nav::{self, Client, SettingsGroup, SettingsPage};

/// One page of the list. `key` is the stable id ("host-defaults").
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingsPageInfo {
    pub key: String,
    pub label: String,
    pub intro: String,
}

/// A group of the list with its pages: "This phone", "Synced".
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingsGroupInfo {
    pub key: String,
    pub label: String,
    pub help: String,
    /// "This device only", "Synced to all devices".
    pub tag: String,
    pub pages: Vec<SettingsPageInfo>,
}

/// A search hit: the page to open and the row on it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SettingsSearchHit {
    pub page_key: String,
    pub page_label: String,
    pub row_key: String,
    pub label: String,
    /// "This device only" when the row is kept on this phone.
    pub note: Option<String>,
}

/// A link on the About page.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AboutLink {
    pub label: String,
    pub url: String,
}

/// Everything About shows: texts, the version and platform line, and the
/// links (open them with `Intent.ACTION_VIEW`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AboutInfo {
    pub version: String,
    /// "Android 15, Pixel 8".
    pub platform: String,
    /// "0.5.0 (Android 15, Pixel 8)", what Copy puts on the clipboard.
    pub version_line: String,
    pub star_title: String,
    pub star_text: String,
    pub star_button: String,
    pub star_url: String,
    pub report_title: String,
    pub report_text: String,
    pub report_button: String,
    pub report_url: String,
    pub feature_title: String,
    pub feature_text: String,
    pub feature_button: String,
    pub feature_url: String,
    pub note: String,
    pub links: Vec<AboutLink>,
}

fn page_info(p: SettingsPage) -> SettingsPageInfo {
    SettingsPageInfo {
        key: p.key().into(),
        label: p.label_for(Client::Android).into(),
        intro: p.intro().into(),
    }
}

/// The phone's Settings list: This phone (General, Appearance, Terminal &
/// keyboard, Unlock), Synced (Workspaces, Host defaults, Networks, Servers,
/// Credentials). About goes below, from [`about_info`].
#[uniffi::export]
pub fn settings_groups() -> Vec<SettingsGroupInfo> {
    settings_nav::nav(false, false, Client::Android)
        .into_iter()
        .map(
            |(g, pages): (SettingsGroup, Vec<SettingsPage>)| SettingsGroupInfo {
                key: g.key().into(),
                label: g.label(Client::Android).into(),
                help: g.help().into(),
                tag: g.tag().into(),
                pages: pages.into_iter().map(page_info).collect(),
            },
        )
        .collect()
}

/// The About row of the list.
#[uniffi::export]
pub fn settings_about_page() -> SettingsPageInfo {
    page_info(SettingsPage::About)
}

/// The Host defaults page's intro.
#[uniffi::export]
pub fn host_defaults_intro() -> String {
    settings_nav::HOST_DEFAULTS_INTRO.into()
}

/// "Search settings".
#[uniffi::export]
pub fn settings_search_placeholder() -> String {
    settings_nav::SEARCH_PLACEHOLDER.into()
}

/// "No settings match".
#[uniffi::export]
pub fn settings_no_match() -> String {
    settings_nav::NO_MATCH.into()
}

/// The rows matching `query`, label matches first. Empty for a blank query.
#[uniffi::export]
pub fn settings_search(query: String) -> Vec<SettingsSearchHit> {
    settings_nav::search(&query, false, Client::Android)
        .into_iter()
        .map(|h| SettingsSearchHit {
            page_key: h.page.key().into(),
            page_label: h.page.label_for(Client::Android).into(),
            row_key: h.row_key,
            label: h.label,
            note: h.note.map(Into::into),
        })
        .collect()
}

/// The platform for an issue: "Android 15, Pixel 8" from `Build.VERSION.RELEASE`
/// and `Build.MODEL`.
#[uniffi::export]
pub fn about_platform_label(os_version: String, model: String) -> String {
    about_app::android_platform_label(&os_version, &model)
}

/// The prefilled new-issue link. `kind` is "bug" or "feature". Carries the
/// version, the platform and "Android" only.
#[uniffi::export]
pub fn about_issue_url(kind: String, os_version: String, model: String) -> String {
    let kind = if kind == "feature" {
        IssueKind::Feature
    } else {
        IssueKind::Bug
    };
    about_app::issue_url(
        kind,
        env!("CARGO_PKG_VERSION"),
        &about_app::android_platform_label(&os_version, &model),
        Client::Android.app_label(),
    )
}

/// The About page for this phone.
#[uniffi::export]
pub fn about_info(os_version: String, model: String) -> AboutInfo {
    let version = env!("CARGO_PKG_VERSION").to_string();
    let platform = about_app::android_platform_label(&os_version, &model);
    AboutInfo {
        version_line: format!("{version} ({platform})"),
        star_title: about_app::STAR_TITLE.into(),
        star_text: about_app::STAR_TEXT.into(),
        star_button: about_app::STAR_BUTTON.into(),
        star_url: about_app::star_url(),
        report_title: about_app::REPORT_TITLE.into(),
        report_text: about_app::REPORT_TEXT.into(),
        report_button: about_app::REPORT_BUTTON.into(),
        report_url: about_issue_url("bug".into(), os_version.clone(), model.clone()),
        feature_title: about_app::FEATURE_TITLE.into(),
        feature_text: about_app::FEATURE_TEXT.into(),
        feature_button: about_app::FEATURE_BUTTON.into(),
        feature_url: about_issue_url("feature".into(), os_version, model),
        note: about_app::PHONE_NOTE.into(),
        links: about_app::source_links()
            .into_iter()
            .map(|(label, url)| AboutLink {
                label: label.into(),
                url,
            })
            .collect(),
        version,
        platform,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_phone_list_and_about() {
        let g = settings_groups();
        let labels: Vec<_> = g.iter().map(|g| g.label.as_str()).collect();
        assert_eq!(labels, ["This phone", "Synced"]);
        let first: Vec<_> = g[0].pages.iter().map(|p| p.label.as_str()).collect();
        assert_eq!(
            first,
            ["General", "Appearance", "Terminal & keyboard", "Unlock"]
        );
        let synced: Vec<_> = g[1].pages.iter().map(|p| p.key.as_str()).collect();
        assert_eq!(
            synced,
            [
                "workspaces",
                "host-defaults",
                "networks",
                "servers",
                "credentials"
            ]
        );
        assert_eq!(settings_search("fingerprint".into())[0].page_key, "unlock");
        assert!(settings_search("invite".into()).is_empty());
        let a = about_info("15".into(), "Pixel 8".into());
        assert_eq!(a.platform, "Android 15, Pixel 8");
        assert!(
            a.report_url
                .ends_with("&platform=Android%2015%2C%20Pixel%208&app=Android")
        );
        assert!(a.report_url.contains("template=bug.yml"));
        assert!(a.feature_url.contains("template=feature.yml"));
        assert_eq!(a.links.len(), 4);
    }
}
