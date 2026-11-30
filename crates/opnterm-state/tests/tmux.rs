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
    assert!(c.contains(
        "exec tmux new-session -A -s opnterm-nas \\; set-option -t opnterm-nas mouse on;"
    ));
    assert!(c.contains(NO_TMUX_NOTE));
    assert!(c.contains("exec \"${SHELL:-/bin/sh}\" -l"));
    // Nothing in a name can break out of the quotes.
    let evil = tmux_command("x'; rm -rf ~; '");
    assert!(evil.contains("-s xrm-rf \\;"));
    assert_eq!(evil.matches('\'').count(), 2);
}

/// Runs the command with `sh` and no tmux on the PATH: it prints the note
/// and starts the shell.
#[cfg(unix)]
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
