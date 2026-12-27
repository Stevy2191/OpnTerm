// SPDX-License-Identifier: GPL-3.0-or-later
//! The page's wording, kept apart from the browser code so it is tested
//! natively.

use opnterm_web_core::core::sync_store::ConflictReason;
use opnterm_web_core::core::winrm_text;
use opnterm_web_core::lock::CLIPBOARD_CLEAR_MS;
use opnterm_web_core::proto::{ErrorCode, InfoResponse};
use opnterm_web_core::view::CopyWhat;

/// What the server says about itself.
#[derive(Clone, Debug, PartialEq)]
pub enum ServerState {
    Checking,
    Ready(InfoResponse),
    Failed(String),
}

/// The status line for `state`.
pub fn status_text(state: &ServerState) -> String {
    match state {
        ServerState::Checking => "Connecting to the server\u{2026}".into(),
        ServerState::Ready(info) => format!("Connected to OpnTerm server {}", info.server_version),
        ServerState::Failed(why) => format!("Could not reach the server: {why}"),
    }
}

impl ServerState {
    /// The server answers, so the page can open sessions and files.
    pub fn is_ready(&self) -> bool {
        matches!(self, ServerState::Ready(_))
    }
}

/// How to check, from outside, that a server serves an official build of
/// this page (`deploy/check-web.sh`). A check the server showed about
/// itself would prove nothing, so this only points to the script.
pub const CHECK_PAGE_URL: &str = "https://github.com/Stevy2191/OpnTerm/blob/main/docs/SERVER.md#checking-the-page-your-server-serves";

/// The check, as typed on one's own computer, for the server at `origin`.
pub fn check_page_command(origin: &str) -> String {
    format!("deploy/check-web.sh {origin}")
}

/// Whether the host is updating the server or going back.
pub fn update_busy(state: &str) -> bool {
    matches!(state, "requested" | "running" | "going_back")
}

/// Asked before the server goes back to before its last update, made `at`.
pub fn go_back_question(version: &str, at: &str) -> String {
    format!(
        "Go back to {version}, as it was before the update?\n\nThe version and all data on the \
         server go back to how they were on {at}. Anything changed since then, by anyone on \
         this server, is undone: accounts, hosts, passwords and settings. The host keeps a copy \
         of the data from before going back.\n\nThe server stops for a minute and open sessions \
         on it end. Apps on other devices ask before they follow; some may need to sign in again."
    )
}

/// Why Connect and Files are missing.
pub const NOT_READY: &str = "The server can't be reached now, so this page can't open sessions or \
     files. It connects again by itself.";

/// Passwords and keys leave the clipboard again after a while.
pub fn clears(what: CopyWhat) -> bool {
    matches!(what, CopyWhat::Password | CopyWhat::PrivateKey)
}

pub fn copied_note(what: CopyWhat) -> String {
    let thing = match what {
        CopyWhat::Address => "the address",
        CopyWhat::Username => "the username",
        CopyWhat::Password => "the password",
        CopyWhat::PrivateKey => "the private key",
    };
    if clears(what) {
        format!(
            "Copied {thing}. It is cleared from the clipboard in {} seconds.",
            CLIPBOARD_CLEAR_MS / 1000
        )
    } else {
        format!("Copied {thing}.")
    }
}

/// Notes under the host list about items it could not show.
pub fn notices(unreadable: usize, newer: usize) -> Vec<String> {
    let items = |n: usize| {
        if n == 1 {
            "1 item".to_string()
        } else {
            format!("{n} items")
        }
    };
    let mut out = Vec::new();
    if newer > 0 {
        out.push(format!(
            "{} saved by a newer OpnTerm {} not shown. Update the server to see them.",
            items(newer),
            if newer == 1 { "is" } else { "are" }
        ));
    }
    if unreadable > 0 {
        out.push(format!(
            "{} could not be read and {} not shown.",
            items(unreadable),
            if unreadable == 1 { "is" } else { "are" }
        ));
    }
    out
}

/// "host:port", or just the host when it has no port (serial).
pub fn address_text(address: &str, port: Option<u16>) -> String {
    match port {
        Some(p) if address.contains(':') => format!("[{address}]:{p}"),
        Some(p) => format!("{address}:{p}"),
        None => address.to_string(),
    }
}

/// The host key question: a title and the lines under it.
pub fn host_key_text(
    hop: &str,
    host: &str,
    port: u16,
    algorithm: &str,
    fingerprint: &str,
    other_key_types: &[String],
) -> (String, Vec<String>) {
    let at = address_text(host, Some(port));
    if winrm_text::is_certificate(algorithm) {
        let (title, mut lines) = winrm_text::certificate_text(hop, &at, fingerprint);
        lines.push(winrm_text::CERTIFICATE_NOTE.into());
        return (title, lines);
    }
    let key = format!("{algorithm} {fingerprint}");
    if other_key_types.is_empty() {
        (
            format!("First connection to {hop}"),
            vec![
                format!("{at} identifies itself with this key:"),
                key,
                "Check it against the host's real key (ask its admin, or run ssh-keygen -lf                  on the host). Once trusted, it is saved for all your devices and checked                  every time."
                    .into(),
            ],
        )
    } else {
        (
            format!("{hop} shows a different kind of key"),
            vec![
                format!(
                    "OpnTerm trusts a {} key for {at}, but it now shows this key instead:",
                    other_key_types.join(" or ")
                ),
                key,
                "Someone intercepting the connection would do exactly this. Trust it only if                  you know the host's keys were changed."
                    .into(),
            ],
        )
    }
}

/// The changed-host-key warning: the title, and its lines (true: shown in
/// monospace).
pub fn host_key_changed_text(
    hop: &str,
    host: &str,
    port: u16,
    algorithm: &str,
    expected: &str,
    got: &str,
) -> (String, Vec<(String, bool)>) {
    if winrm_text::is_certificate(algorithm) {
        let (title, text) = winrm_text::certificate_changed_text();
        return (
            title.into(),
            vec![
                (text.into(), false),
                (format!("Saved: {}", winrm_text::grouped(expected)), true),
                (format!("Now: {}", winrm_text::grouped(got)), true),
            ],
        );
    }
    let at = address_text(host, Some(port));
    (
        format!("The host key of {hop} has changed"),
        vec![
            (
                format!(
                    "{at} sent a different {algorithm} key than the one you trusted before. Someone \
                     may be intercepting the connection, or the host was reinstalled. OpnTerm \
                     did not connect."
                ),
                false,
            ),
            (format!("Saved key: {expected}"), true),
            (format!("New key: {got}"), true),
        ],
    )
}

/// Asked before a Telnet connection straight from the relay.
pub fn telnet_warning(host: &str) -> (String, Vec<String>) {
    (
        "Telnet is not encrypted".into(),
        vec![
            format!(
                "Everything sent to and from {host}, passwords included, can be read by this                  OpnTerm server and by anyone on the network between it and the host."
            ),
            "Use SSH if the host has it, or connect through a jump host (the connection is              then encrypted up to the jump host)."
                .into(),
        ],
    )
}

/// The line written in a terminal when it starts connecting.
pub fn connecting_line(name: &str, address: &str, port: u16, via: &[String]) -> String {
    let at = address_text(address, Some(port));
    if via.is_empty() {
        format!("Connecting to {name} ({at}) through the OpnTerm server\u{2026}")
    } else {
        format!(
            "Connecting to {name} ({at}) through the OpnTerm server and {}\u{2026}",
            via.join(", then ")
        )
    }
}

fn count(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// Why a conflict notice was kept (the apps' words).
pub fn conflict_reason_text(reason: ConflictReason) -> &'static str {
    match reason {
        ConflictReason::BothEdited => "changed on two devices; this version lost",
        ConflictReason::DeletedElsewhere => "deleted on another device; your edit was kept",
        ConflictReason::ReadOnly => {
            "your role in the workspace no longer allows it; your edit was undone"
        }
    }
}

/// The button that undoes what sync chose.
pub fn restore_label(reason: ConflictReason) -> &'static str {
    match reason {
        ConflictReason::BothEdited | ConflictReason::ReadOnly => "Restore",
        ConflictReason::DeletedElsewhere => "Delete",
    }
}

/// The banner when the server kept some changes out.
pub fn rejected_text(codes: &[ErrorCode]) -> String {
    let why = |c: &ErrorCode| match c {
        ErrorCode::PayloadTooLarge => "too large to sync",
        ErrorCode::QuotaExceeded => "over the server\u{2019}s limit for your account",
        _ => "refused by the server",
    };
    let mut reasons: Vec<&str> = codes.iter().map(why).collect();
    reasons.dedup();
    format!(
        "{} not saved on the server ({}). {} kept in this browser until you sign out.",
        count(codes.len(), "change was", "changes were"),
        reasons.join(", "),
        if codes.len() == 1 {
            "It is"
        } else {
            "They are"
        }
    )
}

/// Under the host list while changes wait for the server.
pub fn unsynced_note(n: usize) -> Option<String> {
    (n > 0).then(|| format!("{} not synced yet.", count(n, "change", "changes")))
}

/// Asked before signing out would drop changes the server does not have.
pub fn unsynced_sign_out(n: usize) -> String {
    format!(
        "{} could not be sent to the server and will be lost. Sign out anyway?",
        count(n, "change", "changes")
    )
}

/// Asked before deleting a folder.
pub fn delete_folder_text(name: &str, folders: usize, hosts: usize) -> String {
    let mut inside = Vec::new();
    if folders > 0 {
        inside.push(count(folders, "folder", "folders"));
    }
    if hosts > 0 {
        inside.push(count(hosts, "host", "hosts"));
    }
    if inside.is_empty() {
        format!("Delete the folder \u{201c}{name}\u{201d}?")
    } else {
        format!(
            "Delete the folder \u{201c}{name}\u{201d} and the {} inside it, on every device?",
            inside.join(" and ")
        )
    }
}

/// Asked before deleting a workspace (#96): what goes with it.
pub fn delete_workspace_text(name: &str, hosts: usize, folders: usize, snippets: usize) -> String {
    let mut inside = Vec::new();
    if hosts > 0 {
        inside.push(count(hosts, "host", "hosts"));
    }
    if folders > 0 {
        inside.push(count(folders, "folder", "folders"));
    }
    if snippets > 0 {
        inside.push(count(snippets, "snippet", "snippets"));
    }
    let with = match inside.len() {
        0 => String::new(),
        1 => format!(" with its {}", inside[0]),
        _ => {
            let last = inside.pop().unwrap_or_default();
            format!(" with its {} and {last}", inside.join(", "))
        }
    };
    format!(
        "Delete the workspace \u{201c}{name}\u{201d}{with}, and its credentials, on every \
         device signed in to this account? This can\u{2019}t be undone."
    )
}

/// Asked before deleting a saved credential.
pub fn delete_credential_text(name: &str, used_by: &str, hosts: usize) -> String {
    if hosts == 0 {
        format!("Delete the credential \u{201c}{name}\u{201d} on every device?")
    } else {
        format!(
            "Delete the credential \u{201c}{name}\u{201d}? It is used by {used_by}. Those hosts \
             will have no credential until you pick another."
        )
    }
}

/// Asked before deleting a host or a snippet.
pub fn delete_text(what: &str, name: &str) -> String {
    format!("Delete the {what} \u{201c}{name}\u{201d} on every device?")
}

/// The server's version beside the OpnTerm name: `v0.4.4`, or
/// `v0.4.4 \u{2192} v0.4.5` when `newer` is out.
pub fn version_badge(current: &str, newer: Option<&str>) -> String {
    let v = |s: &str| format!("v{}", s.trim().trim_start_matches('v'));
    match newer {
        Some(n) => format!("{} \u{2192} {}", v(current), v(n)),
        None => v(current),
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_certificate_is_called_one() {
        use opnterm_web_core::core::winrm_text::CERT_ALGORITHM;
        let (a, b) = ("ab12".repeat(16), "cd34".repeat(16));
        let (title, lines) = host_key_text("win-01", "win.lan", 5986, CERT_ALGORITHM, &a, &[]);
        assert_eq!(title, "First connection to win-01");
        assert_eq!(
            lines[0],
            "win.lan:5986 identifies itself with this certificate (SHA-256):"
        );
        assert!(lines[1].starts_with("ab12 ab12"), "{}", lines[1]);
        assert!(!lines.join(" ").contains("ssh-keygen"));
        let (title, lines) =
            host_key_changed_text("win-01", "win.lan", 5986, CERT_ALGORITHM, &a, &b);
        assert!(title.contains("certificate"), "{title}");
        assert!(lines[1].0.starts_with("Saved: ab12") && lines[2].0.starts_with("Now: cd34"));
    }

    #[test]
    fn version_badge_shows_the_update() {
        assert_eq!(super::version_badge("0.4.4", None), "v0.4.4");
        assert_eq!(super::version_badge("v0.4.4", None), "v0.4.4");
        assert_eq!(
            super::version_badge("0.4.4", Some("v0.4.5")),
            "v0.4.4 \u{2192} v0.4.5"
        );
    }

    use super::*;

    #[test]
    fn going_back_says_what_is_undone() {
        let q = go_back_question("0.7.0", "23 Dec, 14:05");
        assert!(q.starts_with("Go back to 0.7.0, "));
        assert!(q.contains("on 23 Dec, 14:05. Anything changed since then, by anyone"));
        assert!(update_busy("going_back") && !update_busy("rolled_back"));
    }

    #[test]
    fn connect_wording() {
        let (title, lines) = host_key_text("web", "web.lan", 22, "ssh-ed25519", "SHA256:x", &[]);
        assert_eq!(title, "First connection to web");
        assert_eq!(lines[0], "web.lan:22 identifies itself with this key:");
        assert_eq!(lines[1], "ssh-ed25519 SHA256:x");
        let (title, lines) = host_key_text(
            "web",
            "fe80::1",
            2222,
            "ssh-rsa",
            "SHA256:y",
            &["ssh-ed25519".into()],
        );
        assert_eq!(title, "web shows a different kind of key");
        assert!(lines[0].starts_with("OpnTerm trusts a ssh-ed25519 key for [fe80::1]:2222"));
        let (title, lines) =
            host_key_changed_text("web", "web.lan", 22, "ssh-ed25519", "SHA256:a", "SHA256:b");
        assert_eq!(title, "The host key of web has changed");
        assert!(
            lines[0]
                .0
                .starts_with("web.lan:22 sent a different ssh-ed25519 key")
        );
        assert_eq!(lines[1], ("Saved key: SHA256:a".to_string(), true));
        assert_eq!(lines[2], ("New key: SHA256:b".to_string(), true));
        assert!(telnet_warning("switch").1[0].contains("switch"));
        assert_eq!(
            connecting_line("db", "10.0.0.5", 22, &[]),
            "Connecting to db (10.0.0.5:22) through the OpnTerm server\u{2026}"
        );
        assert!(
            connecting_line("db", "db", 22, &["bastion".into(), "edge".into()])
                .contains("server and bastion, then edge")
        );
    }

    #[test]
    fn status_lines() {
        assert_eq!(
            status_text(&ServerState::Checking),
            "Connecting to the server\u{2026}"
        );
        let info = InfoResponse {
            account_unlock: None,
            history_days: None,
            server_version: "0.3.0".into(),
            api_version: 1,
            registration_open: false,
            setup_needed: false,
            require_2fa: false,
            sessions_key: None,
            browser_terminals: None,
            remember_days: None,
            monitoring: None,
            device_unlock: None,
        };
        assert_eq!(
            status_text(&ServerState::Ready(info)),
            "Connected to OpnTerm server 0.3.0"
        );
        assert!(status_text(&ServerState::Failed("offline".into())).ends_with("offline"));
    }

    #[test]
    fn sessions_open_once_the_server_answers() {
        assert!(!ServerState::Checking.is_ready());
        assert!(!ServerState::Failed("x".into()).is_ready());
    }

    #[test]
    fn copy_notes() {
        assert_eq!(copied_note(CopyWhat::Username), "Copied the username.");
        assert_eq!(
            copied_note(CopyWhat::Password),
            "Copied the password. It is cleared from the clipboard in 30 seconds."
        );
        assert!(clears(CopyWhat::PrivateKey) && !clears(CopyWhat::Address));
    }

    #[test]
    fn notice_lines() {
        assert!(notices(0, 0).is_empty());
        assert_eq!(
            notices(2, 1),
            [
                "1 item saved by a newer OpnTerm is not shown. Update the server to see them.",
                "2 items could not be read and are not shown."
            ]
        );
    }

    #[test]
    fn editing_wording() {
        assert_eq!(
            rejected_text(&[ErrorCode::PayloadTooLarge]),
            "1 change was not saved on the server (too large to sync). It is kept in this \
             browser until you sign out."
        );
        assert!(
            rejected_text(&[ErrorCode::QuotaExceeded, ErrorCode::QuotaExceeded]).starts_with(
                "2 changes were not saved on the server (over the server\u{2019}s limit"
            )
        );
        assert_eq!(unsynced_note(0), None);
        assert_eq!(unsynced_note(1).unwrap(), "1 change not synced yet.");
        assert!(unsynced_sign_out(3).starts_with("3 changes could not be sent"));
        assert_eq!(
            delete_folder_text("Lab", 1, 2),
            "Delete the folder \u{201c}Lab\u{201d} and the 1 folder and 2 hosts inside it, on \
             every device?"
        );
        assert_eq!(
            delete_folder_text("Empty", 0, 0),
            "Delete the folder \u{201c}Empty\u{201d}?"
        );
        assert!(delete_credential_text("Admin", "3 hosts", 3).contains("used by 3 hosts"));
        assert_eq!(
            delete_workspace_text("Lab", 3, 1, 2),
            "Delete the workspace \u{201c}Lab\u{201d} with its 3 hosts, 1 folder and 2 \
             snippets, and its credentials, on every device signed in to this account? This \
             can\u{2019}t be undone."
        );
        assert!(
            delete_workspace_text("New", 0, 0, 0)
                .starts_with("Delete the workspace \u{201c}New\u{201d}, and")
        );
        assert!(delete_workspace_text("One", 1, 0, 0).contains("with its 1 host, and"));
        assert_eq!(restore_label(ConflictReason::DeletedElsewhere), "Delete");
        assert!(conflict_reason_text(ConflictReason::BothEdited).contains("this version lost"));
    }

    #[test]
    fn addresses() {
        assert_eq!(address_text("box.lan", Some(22)), "box.lan:22");
        assert_eq!(address_text("fe80::1", Some(22)), "[fe80::1]:22");
        assert_eq!(address_text("/dev/ttyUSB0", None), "/dev/ttyUSB0");
    }
}
