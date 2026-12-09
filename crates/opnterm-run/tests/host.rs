// SPDX-License-Identifier: GPL-3.0-or-later
//! Host script plans.

use std::collections::BTreeMap;

use opnterm_core::ids::WorkspaceId;
use opnterm_core::scripts::{Script, ScriptEncoding, ScriptKind, new_script};
use opnterm_run::host::{HostOs, PlanError, file_name, plan, sudo_refused};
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
    assert_eq!(
        p.command,
        "sh -c 'exec env '\\''image=nginx:1'\\'' bash ./.opnterm-run-ab12cd34.sh </dev/null'"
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
