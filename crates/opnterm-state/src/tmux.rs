// SPDX-License-Identifier: GPL-3.0-or-later
//! "Start in tmux": the session a tab attaches to, and the command that
//! attaches to it (or creates it) on the server.

/// The tmux session for a new tab on `host_name`: `opnterm-<host>`, or
/// `opnterm-<host>-2`, `-3`… when another open tab already uses that one.
/// Only `[a-z0-9-]`, so it needs no quoting and tmux accepts it.
pub fn tmux_session_name(host_name: &str, taken: &[&str]) -> String {
    let mut slug = String::new();
    for c in host_name.chars() {
        if c.is_ascii_alphanumeric() {
            slug.push(c.to_ascii_lowercase());
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug: String = slug.trim_matches('-').chars().take(40).collect();
    let base = if slug.is_empty() {
        "opnterm".to_string()
    } else {
        format!("opnterm-{}", slug.trim_end_matches('-'))
    };
    if !taken.contains(&base.as_str()) {
        return base;
    }
    (2..)
        .map(|n| format!("{base}-{n}"))
        .find(|n| !taken.contains(&n.as_str()))
        .unwrap_or(base)
}

/// The note shown when the server has no tmux.
pub const NO_TMUX_NOTE: &str =
    "OpnTerm: tmux is not installed on this server, so this is a plain shell.";

/// The command run instead of the login shell: attach to `session` or
/// create it, with tmux's mouse mode on for that session (the wheel
/// scrolls tmux's history, clicks pick panes, drags select and copy). Without tmux on the server, prints [`NO_TMUX_NOTE`] and
/// starts the login shell. Runs under `sh` so it works whatever the user's
/// shell is; Homebrew's folders are added for Macs used as servers.
pub fn tmux_command(session: &str) -> String {
    // Session names come from `tmux_session_name`; drop anything else so
    // the name can never break out of the quoting.
    let name: String = session
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_')
        .collect();
    format!(
        "sh -c 'PATH=\"$PATH:/usr/local/bin:/opt/homebrew/bin\"; \
         if command -v tmux >/dev/null 2>&1; then exec tmux new-session -A -s {name} \\; set-option -t {name} mouse on; \
         else printf \"%s\\r\\n\" \"{NO_TMUX_NOTE}\"; exec \"${{SHELL:-/bin/sh}}\" -l; fi'"
    )
}
