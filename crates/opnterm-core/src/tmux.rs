// SPDX-License-Identifier: GPL-3.0-or-later
//! "Start in tmux": the session a tab attaches to, and the command that
//! attaches to it (or creates it) on the server. Shared by the apps and the
//! web client.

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

/// The tmux option that marks the session a tab belongs to, so a reconnect
/// finds it again even after it was renamed.
pub const TMUX_TAG_OPTION: &str = "@opnterm_tab";

/// The command run instead of the login shell for a tab whose tmux session
/// is `session`:
/// - a session tagged with [`TMUX_TAG_OPTION`] = `session` (the tab's, even
///   if renamed since) is attached;
/// - otherwise the session named `session` is attached, or created, and
///   tagged;
/// - tmux's mouse mode is turned on for it (the wheel scrolls tmux's
///   history, clicks pick panes, drags select and copy);
/// - without tmux on the server, [`NO_TMUX_NOTE`] is printed and the login
///   shell starts.
///
/// Runs under `sh` so it works whatever the user's shell is; Homebrew's
/// folders are added for Macs used as servers.
pub fn tmux_command(session: &str) -> String {
    let n = shell_quote(session);
    let tag = TMUX_TAG_OPTION;
    let script = format!(
        "PATH=\"$PATH:/usr/local/bin:/opt/homebrew/bin\"; \
         if ! command -v tmux >/dev/null 2>&1; then \
           printf \"%s\\r\\n\" {note}; exec \"${{SHELL:-/bin/sh}}\" -l; fi; \
         t=$(tmux list-sessions -F \"#{{session_id}} #{{{tag}}}\" 2>/dev/null \
           | while read -r id k; do [ \"$k\" = {n} ] && {{ echo \"$id\"; break; }}; done); \
         if [ -n \"$t\" ]; then exec tmux attach-session -t \"$t\" \\; set-option mouse on; fi; \
         exec tmux new-session -A -s {n} \\; set-option {tag} {n} \\; set-option mouse on",
        note = shell_quote(NO_TMUX_NOTE),
    );
    format!("sh -c {}", shell_quote(&script))
}

/// The command for a terminal that browses the host's tmux sessions
/// (#85, the web page): tmux's own tree of every session with its windows
/// and panes, previewed (Enter attaches, x kills, and once attached the
/// usual prefix-$ renames). With no session it says so and starts the
/// login shell; without tmux, [`NO_TMUX_NOTE`].
pub fn tmux_browse_command() -> String {
    let script = format!(
        "PATH=\"$PATH:/usr/local/bin:/opt/homebrew/bin\"; \
         if ! command -v tmux >/dev/null 2>&1; then \
           printf \"%s\\r\\n\" {note}; exec \"${{SHELL:-/bin/sh}}\" -l; fi; \
         if ! tmux has-session 2>/dev/null; then \
           printf \"%s\\r\\n\" {none}; exec \"${{SHELL:-/bin/sh}}\" -l; fi; \
         exec tmux attach-session \\; set-option mouse on \\; choose-tree -Zs",
        note = shell_quote(NO_TMUX_NOTE),
        none = shell_quote("No tmux sessions run on this host."),
    );
    format!("sh -c {}", shell_quote(&script))
}

// ----- session browser -----

/// One pane of a tmux window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TmuxPane {
    /// `%3`.
    pub id: String,
    pub index: u32,
    pub active: bool,
    /// The program running in it ("bash", "vim").
    pub command: String,
    pub path: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TmuxWindow {
    /// `@2`.
    pub id: String,
    pub index: u32,
    pub name: String,
    pub active: bool,
    pub panes: Vec<TmuxPane>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TmuxSession {
    /// `$1`.
    pub id: String,
    pub name: String,
    /// How many clients are attached.
    pub attached: u32,
    pub windows: Vec<TmuxWindow>,
}

/// Fields of `tmux list-panes -a`, joined by [`LIST_SEP`]. The path is last
/// so a path that happens to contain the separator still parses.
const LIST_FIELDS: &[&str] = &[
    "session_id",
    "session_name",
    "session_attached",
    "window_id",
    "window_index",
    "window_name",
    "window_active",
    "pane_id",
    "pane_index",
    "pane_active",
    "pane_current_command",
    "pane_width",
    "pane_height",
    "pane_current_path",
];

/// Field separator. tmux prints control characters such as tabs as `_`, so
/// it has to be printable.
const LIST_SEP: &str = "~|~";

/// Quotes `s` for a POSIX shell.
pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// Runs `script` under `sh` with Homebrew's folders on the PATH, whatever
/// the user's login shell is.
fn sh(script: &str) -> String {
    let full = format!("PATH=\"$PATH:/usr/local/bin:/opt/homebrew/bin\"; {script}");
    format!("sh -c {}", shell_quote(&full))
}

/// Exit status when tmux is not installed (`command -v` failed).
pub const TMUX_MISSING_STATUS: u32 = 127;

/// Lists every pane of every session. Prints nothing (exit 0) when no tmux
/// server is running, and exits [`TMUX_MISSING_STATUS`] without tmux.
pub fn tmux_list_command() -> String {
    let fmt = LIST_FIELDS
        .iter()
        .map(|f| format!("#{{{f}}}"))
        .collect::<Vec<_>>()
        .join(LIST_SEP);
    sh(&format!(
        "command -v tmux >/dev/null 2>&1 || exit {TMUX_MISSING_STATUS}; \
         tmux list-panes -a -F {} 2>/dev/null; exit 0",
        shell_quote(&fmt)
    ))
}

/// Parses the output of [`tmux_list_command`] into sessions, windows and
/// panes, in tmux's order. Malformed lines are skipped.
pub fn parse_tmux_list(text: &str) -> Vec<TmuxSession> {
    let mut out: Vec<TmuxSession> = Vec::new();
    for line in text.lines() {
        let f: Vec<&str> = line.splitn(LIST_FIELDS.len(), LIST_SEP).collect();
        if f.len() != LIST_FIELDS.len() {
            continue;
        }
        let num = |s: &str| s.trim().parse::<u32>().unwrap_or(0);
        let pane = TmuxPane {
            id: f[7].into(),
            index: num(f[8]),
            active: f[9] == "1",
            command: f[10].into(),
            width: num(f[11]),
            height: num(f[12]),
            path: f[13].into(),
        };
        let session = match out.iter_mut().position(|s| s.id == f[0]) {
            Some(i) => &mut out[i],
            None => {
                out.push(TmuxSession {
                    id: f[0].into(),
                    name: f[1].into(),
                    attached: num(f[2]),
                    windows: Vec::new(),
                });
                out.last_mut().expect("just pushed")
            }
        };
        let window = match session.windows.iter_mut().position(|w| w.id == f[3]) {
            Some(i) => &mut session.windows[i],
            None => {
                session.windows.push(TmuxWindow {
                    id: f[3].into(),
                    index: num(f[4]),
                    name: f[5].into(),
                    active: f[6] == "1",
                    panes: Vec::new(),
                });
                session.windows.last_mut().expect("just pushed")
            }
        };
        window.panes.push(pane);
    }
    out
}

/// A session or window name tmux accepts: trimmed, with `.` and `:`
/// (target separators) replaced. `None` when nothing is left.
pub fn clean_tmux_name(name: &str) -> Option<String> {
    let n: String = name
        .trim()
        .chars()
        .map(|c| if c == '.' || c == ':' { '-' } else { c })
        .filter(|c| !c.is_control())
        .collect();
    (!n.is_empty()).then_some(n)
}

/// Something the browser asks tmux to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TmuxOp {
    NewSession(String),
    RenameSession {
        id: String,
        name: String,
    },
    KillSession(String),
    NewWindow(String),
    RenameWindow {
        id: String,
        name: String,
    },
    KillWindow(String),
    /// Split a pane: `right` puts the new pane beside it, else below.
    Split {
        pane: String,
        right: bool,
    },
    KillPane(String),
    /// Make this window and pane the ones a client sees when it attaches.
    Select {
        window: String,
        pane: String,
    },
}

/// The command for `op`. Targets are tmux ids (`$1`, `@2`, `%3`), quoted.
pub fn tmux_op_command(op: &TmuxOp) -> String {
    let q = |s: &str| shell_quote(s);
    let script = match op {
        TmuxOp::NewSession(name) => format!("tmux new-session -d -s {}", q(name)),
        TmuxOp::RenameSession { id, name } => {
            format!("tmux rename-session -t {} {}", q(id), q(name))
        }
        TmuxOp::KillSession(id) => format!("tmux kill-session -t {}", q(id)),
        TmuxOp::NewWindow(session) => format!("tmux new-window -d -t {}:", q(session)),
        TmuxOp::RenameWindow { id, name } => {
            format!("tmux rename-window -t {} {}", q(id), q(name))
        }
        TmuxOp::KillWindow(id) => format!("tmux kill-window -t {}", q(id)),
        TmuxOp::Split { pane, right } => format!(
            "tmux split-window -d {} -t {}",
            if *right { "-h" } else { "-v" },
            q(pane)
        ),
        TmuxOp::KillPane(id) => format!("tmux kill-pane -t {}", q(id)),
        TmuxOp::Select { window, pane } => format!(
            "tmux select-window -t {} \\; select-pane -t {}",
            q(window),
            q(pane)
        ),
    };
    sh(&script)
}

/// The visible text of a pane, for the preview.
pub fn tmux_capture_command(pane: &str) -> String {
    sh(&format!("tmux capture-pane -p -J -t {}", shell_quote(pane)))
}

/// "2 windows · attached", "1 window".
pub fn tmux_session_summary(s: &TmuxSession) -> String {
    let w = s.windows.len();
    let mut out = format!("{w} window{}", if w == 1 { "" } else { "s" });
    if s.attached > 0 {
        out.push_str(" \u{b7} attached");
    }
    out
}
