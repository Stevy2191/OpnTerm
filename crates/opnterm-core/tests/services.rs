// SPDX-License-Identifier: GPL-3.0-or-later
//! The Services tool (#107): recorded `systemctl` and `journalctl` output,
//! the list's order, actions and the commands' shell safety.

use opnterm_core::services::*;

const LIST: &str = "\
cron.service                 loaded active   running Regular background program processing daemon
\u{25cf} nginx.service        loaded failed   failed  A high performance web server
ssh.service                  loaded active   running OpenBSD Secure Shell server
systemd-tmpfiles-setup.service loaded active exited  Create Volatile Files and Directories
apt-daily.service            loaded inactive dead    Daily apt download activities
@@opnterm-unit-files@@
apt-daily.service            static          -
cron.service                 enabled         enabled
getty@.service               enabled         enabled
nginx.service                enabled         enabled
ssh.service                  enabled         enabled
systemd-tmpfiles-setup.service static        -
docker.service               disabled        enabled
";

fn find<'a>(l: &'a [Service], unit: &str) -> &'a Service {
    l.iter().find(|s| s.unit == unit).unwrap()
}

#[test]
fn the_list_merges_loaded_units_and_unit_files() {
    let l = parse_services(LIST);
    assert_eq!(l.len(), 6, "{l:?}");
    let nginx = find(&l, "nginx.service");
    assert_eq!(nginx.state, ServiceState::Failed);
    assert_eq!(nginx.description, "A high performance web server");
    assert!(nginx.enabled());
    assert_eq!(nginx.name(), "nginx");
    assert_eq!(
        find(&l, "systemd-tmpfiles-setup.service").state,
        ServiceState::Exited
    );
    // A unit file that is not loaded: inactive, disabled.
    let docker = find(&l, "docker.service");
    assert_eq!(docker.state, ServiceState::Inactive);
    assert_eq!(docker.boot.as_deref(), Some("disabled"));
    // Templates are left out.
    assert!(l.iter().all(|s| !s.unit.ends_with("@.service")));
}

#[test]
fn pinned_then_failed_then_by_name_and_filters() {
    let l = parse_services(LIST);
    let pinned = vec!["ssh.service".to_string()];
    let shown: Vec<&str> = shown_services(&l, ServiceFilter::All, "", &pinned)
        .iter()
        .map(|s| s.unit.as_str())
        .collect();
    assert_eq!(
        &shown[..3],
        ["ssh.service", "nginx.service", "apt-daily.service"]
    );
    let running = shown_services(&l, ServiceFilter::Running, "", &[]);
    assert_eq!(running.len(), 2);
    assert_eq!(shown_services(&l, ServiceFilter::Failed, "", &[]).len(), 1);
    assert_eq!(shown_services(&l, ServiceFilter::Enabled, "", &[]).len(), 3);
    // Search by name or description.
    assert_eq!(
        shown_services(&l, ServiceFilter::All, "WEB SERVER", &[]).len(),
        1
    );
    assert_eq!(shown_services(&l, ServiceFilter::All, "cron", &[]).len(), 1);
    // Pins toggle.
    let p = toggle_pin(&pinned, "cron.service");
    assert_eq!(p, ["ssh.service", "cron.service"]);
    assert_eq!(toggle_pin(&p, "ssh.service"), ["cron.service"]);
    assert_eq!(toggle_pin(&[], "bad; name"), Vec::<String>::new());
}

#[test]
fn which_actions_fit_and_which_ask_first() {
    let l = parse_services(LIST);
    let ssh = find(&l, "ssh.service");
    let fits: Vec<ServiceAction> = ServiceAction::ALL
        .into_iter()
        .filter(|a| a.fits(ssh))
        .collect();
    assert_eq!(
        fits,
        [
            ServiceAction::Stop,
            ServiceAction::Restart,
            ServiceAction::Reload,
            ServiceAction::Disable
        ]
    );
    let docker = find(&l, "docker.service");
    assert!(ServiceAction::Start.fits(docker));
    assert!(ServiceAction::Enable.fits(docker));
    assert!(!ServiceAction::Stop.fits(docker));
    // A static unit cannot be enabled.
    assert!(!ServiceAction::Enable.fits(find(&l, "apt-daily.service")));
    assert_eq!(ServiceAction::Stop.confirm(ssh).unwrap().0, "Stop ssh?");
    assert!(ServiceAction::Restart.confirm(ssh).is_none());
    assert_eq!(
        ServiceAction::Enable.done_text(docker),
        "docker now starts at boot."
    );
}

#[test]
fn actions_run_as_root_safely() {
    let with = action_command(ServiceAction::Restart, "nginx.service", Some("p'w $x")).unwrap();
    assert!(with.starts_with("sh -c "));
    assert!(with.contains("sudo -S -p"));
    // The password is quoted for the inner shell, never left bare.
    assert!(!with.contains("p'w $x"));
    let without = action_command(ServiceAction::Stop, "nginx.service", None).unwrap();
    assert!(without.contains("sudo -n systemctl stop"));
    assert!(action_command(ServiceAction::Stop, "x;reboot", None).is_none());
}

#[test]
fn failures_read_as_one_line() {
    assert_eq!(
        action_error("sudo: a password is required\n", Some(1)),
        NEEDS_SUDO_TEXT
    );
    assert_eq!(action_error("", Some(NO_SYSTEMD_STATUS)), NO_SYSTEMD_TEXT);
    assert_eq!(
        action_error(
            "Failed to start nginx.service: Unit nginx.service not found.\n",
            Some(5)
        ),
        "Failed to start nginx.service: Unit nginx.service not found."
    );
}

#[test]
fn detail_reads_systemctl_show() {
    let d = parse_detail(
        "Description=A high performance web server\n\
         ActiveState=active\nSubState=running\nUnitFileState=enabled\n\
         ActiveEnterTimestamp=Tue 2026-12-08 10:40:38 CST\nMainPID=812\n\
         MemoryCurrent=12345678\nCPUUsageNSec=[not set]\nNRestarts=2\n\
         FragmentPath=/lib/systemd/system/nginx.service\n",
    );
    assert_eq!(d.main_pid, Some(812));
    assert_eq!(d.memory_bytes.map(bytes_text).as_deref(), Some("12.3 MB"));
    assert_eq!(d.cpu_ns, None);
    assert_eq!(d.restarts, Some(2));
    assert_eq!(d.since.as_deref(), Some("Tue 2026-12-08 10:40:38 CST"));
    let stopped = parse_detail("MainPID=0\nMemoryCurrent=18446744073709551615\n");
    assert_eq!(stopped.main_pid, None);
    assert_eq!(stopped.memory_bytes, None);
}

#[test]
fn logs_with_a_cursor_and_hints_dropped() {
    let out = "\
2026-12-08T10:40:38-0600 web nginx[812]: started
2026-12-08T10:41:00-0600 web nginx[812]: GET / 200
Hint: You are currently not seeing messages from other users and the system.
      Users in groups 'adm', 'systemd-journal' can see all messages.
      Pass -q to turn off this notice.
-- cursor: s=abc;i=12
";
    let l = parse_logs(out);
    assert_eq!(l.lines.len(), 2);
    assert!(l.partial);
    assert_eq!(l.cursor.as_deref(), Some("s=abc;i=12"));
    assert_eq!(search_logs(&l.lines, "get").len(), 1);
    assert!(parse_logs("-- No entries --\n").lines.is_empty());

    let q = LogQuery {
        since: Some("-1h".into()),
        ..LogQuery::default()
    };
    let c = logs_command("nginx.service", &q).unwrap();
    assert!(c.contains("-n 200") && c.contains("--since"));
    let follow = LogQuery {
        after: Some("s=abc;i=12".into()),
        ..LogQuery::default()
    };
    assert!(
        logs_command("nginx.service", &follow)
            .unwrap()
            .contains("--after-cursor")
    );
    let bad = LogQuery {
        until: Some("$(reboot)".into()),
        ..LogQuery::default()
    };
    assert!(logs_command("nginx.service", &bad).is_none());
}

/// The commands run in a real shell, with fake `sudo`, `systemctl` and `id`
/// that record what they were given: the password reaches sudo on its
/// input, never in its arguments, and quotes in names and passwords
/// survive.
#[cfg(unix)]
#[test]
fn the_action_command_runs_in_a_shell() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("opnterm-services-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let log = dir.join("log");
    let tool = |name: &str, body: &str| {
        let p = dir.join(name);
        std::fs::write(&p, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
    };
    let l = log.display();
    tool("id", "echo 1000");
    tool("systemctl", &format!("echo \"systemctl $*\" >> {l}"));
    tool(
        "sudo",
        &format!(
            "echo \"sudo args: $*\" >> {l}; read -r pw; echo \"sudo stdin: $pw\" >> {l}; shift 3; \"$@\""
        ),
    );
    let run = |cmd: String| {
        std::process::Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .env("PATH", format!("{}:/usr/bin:/bin", dir.display()))
            .output()
            .unwrap()
    };
    let out =
        run(action_command(ServiceAction::Restart, "nginx.service", Some("it's $HOME")).unwrap());
    assert!(out.status.success(), "{out:?}");
    let got = std::fs::read_to_string(&log).unwrap();
    assert!(got.contains("sudo stdin: it's $HOME"), "{got}");
    assert!(
        !got.lines()
            .any(|l| l.starts_with("sudo args") && l.contains("HOME")),
        "{got}"
    );
    assert!(got.contains("systemctl restart nginx.service"), "{got}");
    std::fs::remove_dir_all(&dir).ok();
}

/// Runs the read-only commands on this computer, when it uses systemd:
/// `cargo test -p opnterm-core --test services -- --ignored --nocapture`.
#[test]
#[ignore = "reads this computer's services"]
fn this_computer() {
    let run = |cmd: String| {
        let out = std::process::Command::new("sh")
            .arg("-c")
            .arg(cmd)
            .output()
            .unwrap();
        (
            String::from_utf8_lossy(&out.stdout).into_owned(),
            out.status.code(),
        )
    };
    let (out, status) = run(list_command());
    let list = parse_services(&out);
    println!("status {status:?}, {} services", list.len());
    let failed: Vec<&str> = shown_services(&list, ServiceFilter::Failed, "", &[])
        .iter()
        .map(|s| s.unit.as_str())
        .collect();
    println!("failed: {failed:?}");
    let first = shown_services(&list, ServiceFilter::Running, "", &[])[0]
        .unit
        .clone();
    println!(
        "{first}: {:?}",
        parse_detail(&run(detail_command(&first).unwrap()).0)
    );
    let logs = parse_logs(
        &run(logs_command(
            &first,
            &LogQuery {
                lines: 3,
                ..Default::default()
            },
        )
        .unwrap())
        .0,
    );
    println!("logs: {logs:?}");
    println!(
        "{}",
        run(unit_file_command(&first).unwrap())
            .0
            .lines()
            .take(3)
            .collect::<Vec<_>>()
            .join("\n")
    );
}
