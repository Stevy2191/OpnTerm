// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_state::*;

#[test]
fn session_names() {
    assert_eq!(tmux_session_name("core-sw01", &[]), "opnterm-core-sw01");
    assert_eq!(
        tmux_session_name("Web Server (prod)", &[]),
        "opnterm-web-server-prod"
    );
    assert_eq!(tmux_session_name("!!!", &[]), "opnterm");
    let taken = ["opnterm-nas", "opnterm-nas-2"];
    assert_eq!(tmux_session_name("nas", &taken), "opnterm-nas-3");
    assert_eq!(tmux_session_name("NAS", &["opnterm-nas"]), "opnterm-nas-2");
    let long = tmux_session_name(&"x".repeat(100), &[]);
    assert!(long.len() <= 48);
}

#[test]
fn command_attaches_or_falls_back() {
    let c = tmux_command("opnterm-nas");
    assert!(c.starts_with("sh -c '"));
    assert!(c.contains("new-session -A -s"));
    assert!(c.contains(TMUX_TAG_OPTION));
    assert!(c.contains("attach-session"));
    assert!(c.contains(NO_TMUX_NOTE));
}

/// A name with quotes and shell syntax reaches tmux unchanged and runs
/// nothing: `sh` sees one quoted argument.
#[cfg(unix)]
#[test]
fn command_quotes_odd_names() {
    let c = tmux_command("x'; touch /tmp/opnterm-pwned; '");
    let inner = c.strip_prefix("sh -c ").unwrap();
    // Ask sh to print the argument it would receive instead of running it.
    let out = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(format!("printf %s {inner}"))
        .output()
        .unwrap();
    let script = String::from_utf8_lossy(&out.stdout);
    assert!(
        script.contains(r#"-s 'x'\''; touch /tmp/opnterm-pwned; '\'''"#),
        "{script}"
    );
    assert!(!std::path::Path::new("/tmp/opnterm-pwned").exists());
}

#[test]
fn command_runs_without_tmux() {
    let dir = tempfile::tempdir().unwrap();
    let fake_shell = dir.path().join("fakeshell");
    std::fs::write(&fake_shell, "#!/bin/sh\necho SHELL_STARTED\n").unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&fake_shell, std::fs::Permissions::from_mode(0o755)).unwrap();
    let out = std::process::Command::new("/bin/sh")
        .arg("-c")
        .arg(tmux_command("opnterm-test"))
        .env("PATH", "/usr/bin/nonexistent:/bin")
        .env("SHELL", &fake_shell)
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    if std::path::Path::new("/bin/tmux").exists() {
        return; // tmux is reachable through /bin on this machine
    }
    assert!(text.contains(NO_TMUX_NOTE), "{text}");
    assert!(text.contains("SHELL_STARTED"), "{text}");
}

const SAMPLE: &str = "$0~|~work~|~1~|~@0~|~0~|~editor~|~1~|~%0~|~0~|~1~|~vim~|~120~|~40~|~/srv/app
$0~|~work~|~1~|~@0~|~0~|~editor~|~1~|~%1~|~1~|~0~|~bash~|~60~|~40~|~/srv/a~|~b
$0~|~work~|~1~|~@1~|~1~|~logs~|~0~|~%2~|~0~|~1~|~tail~|~120~|~40~|~/var/log
$3~|~opnterm-nas~|~0~|~@4~|~0~|~bash~|~1~|~%5~|~0~|~1~|~bash~|~80~|~24~|~/home/me
garbage line
";

#[test]
fn parses_sessions_windows_panes() {
    let s = parse_tmux_list(SAMPLE);
    assert_eq!(s.len(), 2);
    assert_eq!(s[0].name, "work");
    assert_eq!(s[0].attached, 1);
    assert_eq!(s[0].windows.len(), 2);
    assert_eq!(s[0].windows[0].panes.len(), 2);
    assert_eq!(s[0].windows[0].panes[0].command, "vim");
    assert_eq!(s[0].windows[0].panes[1].path, "/srv/a~|~b");
    assert_eq!(s[0].windows[0].panes[0].width, 120);
    assert!(s[0].windows[0].active && !s[0].windows[1].active);
    assert_eq!(s[1].windows[0].panes[0].id, "%5");
    assert_eq!(tmux_session_summary(&s[0]), "2 windows \u{b7} attached");
    assert_eq!(tmux_session_summary(&s[1]), "1 window");
    assert!(parse_tmux_list("").is_empty());
}

#[test]
fn names_and_quoting() {
    assert_eq!(
        clean_tmux_name("  my.session:1 "),
        Some("my-session-1".into())
    );
    assert_eq!(clean_tmux_name("   "), None);
    assert_eq!(shell_quote("it's"), "'it'\\''s'");
    // Ids start with `$`, which must not expand.
    let c = tmux_op_command(&TmuxOp::KillSession("$3".into()));
    assert!(c.contains("kill-session -t '\\''$3'\\''"), "{c}");
}

/// Runs the browser's commands against a real tmux, when one is installed.
#[cfg(unix)]
#[test]
fn commands_work_with_real_tmux() {
    if std::process::Command::new("tmux")
        .arg("-V")
        .output()
        .is_err()
    {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    // A private tmux server for this test (TMUX_TMPDIR picks the socket dir).
    // Output goes to a file, not a pipe: the tmux server a command starts
    // would keep a pipe open and `output()` would never return.
    let run = |cmd: &str| {
        let out_path = dir.path().join("out");
        let file = std::fs::File::create(&out_path).unwrap();
        let status = std::process::Command::new("/bin/sh")
            .arg("-c")
            .arg(cmd)
            .env("TMUX_TMPDIR", dir.path())
            .env_remove("TMUX")
            .stdin(std::process::Stdio::null())
            .stdout(file)
            .stderr(std::process::Stdio::null())
            .status()
            .unwrap();
        (std::fs::read_to_string(&out_path).unwrap(), status.code())
    };
    // No server yet: an empty list, not an error.
    let (text, code) = run(&tmux_list_command());
    assert_eq!(code, Some(0));
    assert!(parse_tmux_list(&text).is_empty());
    run(&tmux_op_command(&TmuxOp::NewSession("it's mine".into())));
    let s = parse_tmux_list(&run(&tmux_list_command()).0);
    assert_eq!(s.len(), 1);
    assert_eq!(s[0].name, "it's mine");
    let sid = s[0].id.clone();
    let pane = s[0].windows[0].panes[0].id.clone();
    run(&tmux_op_command(&TmuxOp::Split {
        pane: pane.clone(),
        right: true,
    }));
    run(&tmux_op_command(&TmuxOp::NewWindow(sid.clone())));
    run(&tmux_op_command(&TmuxOp::RenameSession {
        id: sid.clone(),
        name: "renamed".into(),
    }));
    let s = parse_tmux_list(&run(&tmux_list_command()).0);
    assert_eq!(s[0].name, "renamed");
    assert_eq!(s[0].windows.len(), 2);
    assert_eq!(s[0].windows[0].panes.len(), 2);
    let (cap, code) = run(&tmux_capture_command(&pane));
    assert_eq!(code, Some(0), "{cap}");
    run(&tmux_op_command(&TmuxOp::KillSession(sid)));
    assert!(parse_tmux_list(&run(&tmux_list_command()).0).is_empty());
}

#[test]
fn the_session_browser_command_opens_tmuxs_tree_or_says_there_is_none() {
    let c = opnterm_core::tmux::tmux_browse_command();
    assert!(c.starts_with("sh -c "), "{c}");
    // Every session, with its windows and panes, previewed; Enter attaches.
    assert!(c.contains("choose-tree -Zs"), "{c}");
    assert!(c.contains("has-session"), "{c}");
    assert!(c.contains("No tmux sessions run on this host."), "{c}");
    // Without tmux: the note, then the login shell.
    assert!(c.contains("command -v tmux"), "{c}");
}
