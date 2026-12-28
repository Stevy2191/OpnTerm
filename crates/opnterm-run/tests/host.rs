// SPDX-License-Identifier: GPL-3.0-or-later
//! Host script plans.

use std::collections::BTreeMap;

use opnterm_core::ids::WorkspaceId;
use opnterm_core::scripts::{Script, ScriptEncoding, ScriptKind, new_script};
use opnterm_run::host::{HostOs, PlanError, file_name, plan, sudo_refused, winrm_plan};
use zeroize::Zeroizing;

fn script(kind: ScriptKind, body: &str) -> Script {
    let mut s = new_script(WorkspaceId::new(), "s", kind);
    s.body = body.into();
    s
}

fn values(v: &[(&str, &str)]) -> BTreeMap<String, String> {
    v.iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect()
}

#[test]
fn the_os_comes_from_the_sftp_home() {
    assert_eq!(HostOs::from_home("/home/steve"), HostOs::Posix);
    assert_eq!(HostOs::from_home("/Users/steve"), HostOs::Posix);
    assert_eq!(HostOs::from_home("/C:/Users/steve"), HostOs::Windows);
    assert_eq!(HostOs::from_home("C:\\Users\\steve"), HostOs::Windows);
}

#[test]
fn a_bash_script_with_a_placeholder_and_a_param() {
    let s = script(
        ScriptKind::Bash,
        "#!/bin/bash\n# @param image The image\ndocker pull {image}\n",
    );
    let p = plan(
        &s,
        &values(&[("image", "nginx:1")]),
        HostOs::Posix,
        None,
        "ab12cd34",
    )
    .unwrap();
    assert_eq!(p.file, ".opnterm-run-ab12cd34.sh");
    assert_eq!(p.file, file_name(ScriptKind::Bash, "ab12-cd34"));
    assert_eq!(
        String::from_utf8(p.bytes).unwrap(),
        "#!/bin/bash\n# @param image The image\ndocker pull nginx:1\n"
    );
    assert!(
        p.command.starts_with("sh -c 'g=$(ps -o pgid= -p $$"),
        "{}",
        p.command
    );
    assert!(
        p.command.ends_with(
            "; exec env '\\''image=nginx:1'\\'' bash ./.opnterm-run-ab12cd34.sh </dev/null'"
        ),
        "{}",
        p.command
    );
    assert!(p.stdin.is_none());
}

#[test]
fn sudo_sends_the_password_on_stdin_only() {
    let s = script(ScriptKind::Shell, "id\n");
    let pw = Zeroizing::new("s3cret'x".to_string());
    let p = plan(&s, &BTreeMap::new(), HostOs::Posix, Some(&pw), "1").unwrap();
    assert!(!p.command.contains("s3cret"));
    assert!(p.command.contains("exec sudo -S -p "), "{}", p.command);
    assert!(p.command.contains("id -u"));
    assert_eq!(p.stdin.as_deref().map(|s| s.as_str()), Some("s3cret'x\n"));
}

#[test]
fn python_gets_env_and_powershell_named_args() {
    let s = script(ScriptKind::Python, "# @param dry-run\nimport os\n");
    let p = plan(&s, &values(&[("dry-run", "1")]), HostOs::Posix, None, "1").unwrap();
    assert!(
        p.command
            .contains("env '\\''dry_run=1'\\'' python3 ./.opnterm-run-1.py"),
        "{}",
        p.command
    );

    let s = script(
        ScriptKind::PowerShell,
        "# @param Name\nparam($Name)\nWrite-Host $Name {Name}\n",
    );
    let p = plan(
        &s,
        &values(&[("Name", "a \"b\"")]),
        HostOs::Windows,
        None,
        "1",
    )
    .unwrap();
    assert_eq!(
        p.command,
        "powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File .opnterm-run-1.ps1 -Name \"a \"\"b\"\"\""
    );
    let p = plan(&s, &values(&[("Name", "x")]), HostOs::Posix, None, "1").unwrap();
    assert!(
        p.command.contains(
            "pwsh -NoProfile -NonInteractive -File ./.opnterm-run-1.ps1 -Name '\\''x'\\''"
        ),
        "{}",
        p.command
    );
}

#[test]
fn the_encoding_is_kept() {
    let mut s = script(ScriptKind::PowerShell, "Write-Host hi\r\n");
    s.encoding = ScriptEncoding::Utf16Le;
    let p = plan(&s, &BTreeMap::new(), HostOs::Windows, None, "1").unwrap();
    assert_eq!(&p.bytes[..2], &[0xFF, 0xFE]);
}

#[test]
fn what_is_refused() {
    let r = script(ScriptKind::Rhai, "send(\"x\");");
    assert_eq!(
        plan(&r, &BTreeMap::new(), HostOs::Posix, None, "1").err(),
        Some(PlanError::NotAHostScript)
    );
    let b = script(ScriptKind::Bash, "echo {who}\n");
    assert_eq!(
        plan(&b, &BTreeMap::new(), HostOs::Posix, None, "1").err(),
        Some(PlanError::MissingValue("who".into()))
    );
    let b = script(ScriptKind::Bash, "echo hi\n");
    assert_eq!(
        plan(&b, &BTreeMap::new(), HostOs::Windows, None, "1").err(),
        Some(PlanError::NeedsPosix(ScriptKind::Bash))
    );
    let ps = script(ScriptKind::PowerShell, "dir\n");
    let pw = Zeroizing::new("x".to_string());
    assert_eq!(
        plan(&ps, &BTreeMap::new(), HostOs::Windows, Some(&pw), "1").err(),
        Some(PlanError::SudoOnWindows)
    );
}

#[test]
fn sudo_refusals_are_recognised() {
    assert!(sudo_refused(
        "Sorry, try again.\nsudo: 3 incorrect password attempts"
    ));
    assert!(sudo_refused("steve is not in the sudoers file."));
    assert!(!sudo_refused("Pulling nginx"));
}

#[test]
fn the_pid_line_is_taken_off_the_output() {
    use opnterm_run::host::HostOutput;
    let mut o = HostOutput::default();
    assert_eq!(o.feed(b"@@opnterm-"), "");
    assert_eq!(o.feed(b"pid 4242 4240\nhello \xc3"), "hello ");
    assert_eq!(o.pid, Some(4242));
    assert_eq!(o.group, Some(4240));
    assert_eq!(o.feed(b"\xa9\n"), "\u{e9}\n");
    assert_eq!(o.finish(), "");

    // Windows: no marker, all output.
    let mut o = HostOutput::new(HostOs::Windows);
    assert_eq!(o.feed(b"@@x"), "@@x");
    assert_eq!(o.pid, None);

    // sudo's lecture on a first sudo comes before the line: dropped.
    let mut o = HostOutput::new(HostOs::Posix);
    assert_eq!(
        o.feed(b"We trust you have received the usual lecture\n\n"),
        ""
    );
    assert_eq!(o.feed(b"@@opnterm-pid 7 6\n0\n"), "0\n");
    assert_eq!(o.group, Some(6));

    // No line at all (sudo refused the password): all of it at the end.
    let mut o = HostOutput::new(HostOs::Posix);
    assert_eq!(o.feed(b"Sorry, try again.\n"), "");
    assert_eq!(o.finish(), "Sorry, try again.\n");
}

#[test]
fn cancel_kills_the_process_group_and_removes_the_file() {
    use opnterm_run::host::cancel_command;
    let c = cancel_command(".opnterm-run-1.sh", Some(77), false);
    assert!(c.contains("kill -TERM -- -77 "), "{c}");
    assert!(c.contains("rm -f"), "{c}");
    assert!(!c.contains("sudo"));
    let c = cancel_command(".opnterm-run-1.sh", None, true);
    assert!(c.contains("pkill -TERM -f"), "{c}");
    assert!(c.contains("sudo -S -p"), "{c}");
}

#[test]
fn the_command_prints_its_pid_first() {
    let s = script(ScriptKind::Shell, "true\n");
    let p = plan(&s, &BTreeMap::new(), HostOs::Posix, None, "1").unwrap();
    assert!(
        p.command.contains("echo \"@@opnterm-pid $$ $g\"; exec sh"),
        "{}",
        p.command
    );
    // Under sudo, the pid comes from the shell sudo starts.
    let pw = Zeroizing::new("x".to_string());
    let p = plan(&s, &BTreeMap::new(), HostOs::Posix, Some(&pw), "1").unwrap();
    assert!(p.command.contains("then g="), "{}", p.command);
    assert!(p.command.contains("sh -c '\\''g="), "{}", p.command);
}

#[test]
fn a_powershell_host_gets_the_script_and_its_values_as_they_are() {
    let odd = "it's \"$(whoami)\" `n\nnext";
    let s = script(
        ScriptKind::PowerShell,
        "# @param Name Who\nparam($Name)\nGet-Service {service}; $Name\n",
    );
    let v = values(&[("Name", odd), ("service", "Spooler"), ("other", "x")]);
    let (body, named) = winrm_plan(&s, &v, false).unwrap();
    assert_eq!(
        body,
        "# @param Name Who\nparam($Name)\nGet-Service Spooler; $Name\n"
    );
    assert_eq!(named, values(&[("Name", odd), ("service", "Spooler")]));

    assert_eq!(
        winrm_plan(&s, &values(&[("Name", odd)]), false),
        Err(PlanError::MissingValue("service".into()))
    );
    assert_eq!(winrm_plan(&s, &v, true), Err(PlanError::SudoOnWindows));
    let sh = script(ScriptKind::Bash, "true");
    assert_eq!(
        winrm_plan(&sh, &v, false),
        Err(PlanError::NeedsPowerShell(ScriptKind::Bash))
    );
}
