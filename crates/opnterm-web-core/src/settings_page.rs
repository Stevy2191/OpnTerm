// SPDX-License-Identifier: GPL-3.0-or-later
//! The Settings page (page 5) for the web client: the shared groups, pages,
//! search and About links, with this client's version and browser filled in.
//! The logic is `opnterm_core::settings_nav` and `opnterm_core::about_app`;
//! nothing here is web-specific except the platform string.

pub use opnterm_core::about_app::{
    FEATURE_BUTTON, FEATURE_TEXT, FEATURE_TITLE, FOOTNOTE, IssueKind, REPO_URL, REPORT_BUTTON,
    REPORT_TEXT, REPORT_TITLE, STAR_BUTTON, STAR_TEXT, STAR_TITLE, browser_family, source_links,
    star_url,
};
pub use opnterm_core::settings_nav::{
    Client, DEVICE_ONLY_NOTE, HOST_DEFAULTS_INTRO, NO_MATCH, SEARCH_PLACEHOLDER, SearchHit,
    SettingsGroup, SettingsPage, available, host_defaults_sections, resolve_page,
};

/// The web client, for the shared calls.
pub const CLIENT: Client = Client::Web;

/// The nav for the web client.
pub fn nav(is_admin: bool, has_server: bool) -> Vec<(SettingsGroup, Vec<SettingsPage>)> {
    opnterm_core::settings_nav::nav(is_admin, has_server, CLIENT)
}

/// Search the web client's settings; admin pages only match for an admin of
/// a reachable server.
pub fn search(query: &str, is_admin: bool, has_server: bool) -> Vec<SearchHit> {
    opnterm_core::settings_nav::search_with(query, is_admin, has_server, CLIENT)
}

/// The platform for an issue: the browser family from the user agent.
pub fn platform_label(user_agent: &str) -> String {
    opnterm_core::about_app::web_platform_label(browser_family(user_agent))
}

/// "Report a problem" / "Suggest a feature": version, browser family and
/// "Web" only.
pub fn issue_url(kind: IssueKind, user_agent: &str) -> String {
    opnterm_core::about_app::issue_url(
        kind,
        crate::VERSION,
        &platform_label(user_agent),
        CLIENT.app_label(),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_nav_and_issue_link() {
        assert!(
            nav(false, true)
                .iter()
                .all(|(g, _)| *g != SettingsGroup::ServerAdmin)
        );
        assert!(
            nav(true, true)
                .iter()
                .any(|(g, _)| *g == SettingsGroup::ServerAdmin)
        );
        assert!(search("invite", true, false).is_empty());
        assert_eq!(
            search("scrollback", false, true)[0].page,
            SettingsPage::Terminal
        );
        let u = issue_url(
            IssueKind::Bug,
            "Mozilla/5.0 (X11; Linux x86_64; rv:130.0) Gecko/20100101 Firefox/130.0",
        );
        assert_eq!(
            u,
            format!(
                "https://github.com/Stevy2191/OpnTerm/issues/new?template=bug.yml&version={}&platform=Firefox&app=Web",
                crate::VERSION
            )
        );
    }
}
