// SPDX-License-Identifier: GPL-3.0-or-later
//! Scheduled jobs (page 6, task 1). Review Focus 1-4 of the plan:
//! the rest of a crontab stays byte for byte; `%`, quotes, `$`, `;` and
//! newlines; hosts without a journal, with BusyBox cron, without a
//! crontab, or for a user without sudo; failed jobs and alerts.
//!
//! The writes run for real: the generated command goes to `sh` with a
//! stand-in `crontab` and the host's `awk`, so what lands in the crontab
//! file is what is asserted.

use opnterm_core::scheduled_jobs::*;

use std::path::{Path, PathBuf};
use std::process::Command;

// ----- fixtures -----

fn fixture(name: &str) -> String {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/fixtures/scheduled_jobs")
        .join(name);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}

fn list(name: &str) -> JobList {
    parse_list(&fixture(name))
}

/// A command as OpnTerm writes it into a crontab line (the failure record
/// around it), for the marker id `id` (with its `!` when alerts are off).
fn w(command: &str, id: &str) -> String {
    format!("( {command}{}", tail(id))
}

fn job<'a>(l: &'a JobList, name: &str) -> &'a Job {
    l.jobs.iter().find(|j| j.name == name).unwrap_or_else(|| {
        panic!(
            "no job {name}: {:?}",
            l.jobs.iter().map(|j| &j.name).collect::<Vec<_>>()
        )
    })
}

// ----- running the write commands for real -----

/// A stand-in `crontab` over a file (`-l`, `-`, `-u USER`), on the PATH of
/// the shell the command runs in.
struct Host {
    dir: tempfile::TempDir,
}

impl Host {
    fn new(crontab: &[u8]) -> Host {
        let dir = tempfile::tempdir().unwrap();
        let shim = dir.path().join("crontab");
        std::fs::write(
            &shim,
            "#!/bin/sh\n\
             f=\"$FAKE_DIR/crontab.store\"; mode=\n\
             while [ $# -gt 0 ]; do case \"$1\" in\n\
               -u) f=\"$FAKE_DIR/crontab.store.$2\"; shift 2;;\n\
               -l) mode=l; shift;; -) mode=w; shift;; *) shift;; esac; done\n\
             case \"$mode\" in\n\
               l) [ -f \"$FAKE_DIR/crontab.broken\" ] && { echo 'crontab: cannot read the spool: Permission denied' >&2; exit 1; }; \
                  [ -f \"$f\" ] || { echo \"no crontab for $(id -un)\" >&2; exit 1; }; cat \"$f\";;\n\
               w) cat > \"$f.tmp\" && mv \"$f.tmp\" \"$f\";;\n\
             esac\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&shim, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        // The jobs here are root's (`user_jobs`), as when signed in as
        // root: a stand-in `id` says so, so the commands never reach the
        // real `sudo` and `crontab` of a test runner signed in as someone
        // else (CI).
        let id = dir.path().join("id");
        std::fs::write(
            &id,
            "#!/bin/sh\n\
             case \"$1\" in -un) echo root;; -u) echo 0;; *) echo 'uid=0(root) gid=0(root)';; esac\n",
        )
        .unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&id, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        std::fs::write(dir.path().join("crontab.store"), crontab).unwrap();
        Host { dir }
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn crontab(&self) -> Vec<u8> {
        std::fs::read(self.path("crontab.store")).unwrap()
    }

    fn run(&self, command: &str) -> (i32, String) {
        let path = format!(
            "{}:{}",
            self.dir.path().display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let out = Command::new("sh")
            .arg("-c")
            .arg(command)
            .env("PATH", path)
            .env("FAKE_DIR", self.dir.path())
            .current_dir(self.dir.path())
            .output()
            .unwrap();
        (
            out.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned(),
        )
    }
}

fn user_jobs(text: &[u8]) -> Vec<Job> {
    let out = format!(
        "@@opnterm-now\n1797437796 +0000\n@@opnterm-crontab root\n{}\n@@opnterm-rc 0\n",
        String::from_utf8_lossy(text).trim_end_matches('\n')
    );
    parse_list(&out).jobs
}

const MESSY: &str = "# m h dom mon dow command\n\
MAILTO=ops@example.com\n\
SHELL=/bin/bash\n\
\n\
# nightly\n\
0 2 * * * /usr/local/bin/backup.sh\n\
\t*/15\t*\t*\t*\t*\trsync -a /data nas:/backup\n\
@reboot /usr/local/bin/on-boot.sh\n\
#0 5 * * * commented-out job\n\
0 3 * * 0 docker system prune -f # keep disk free\n\
0 3 * * 0 docker system prune -f # keep disk free\n\
PATH=/usr/local/bin:/usr/bin\n\
30 6 * * 1-5 echo 100\\% done\n";

fn draft(name: &str, command: &str) -> JobDraft {
    JobDraft {
        name: name.into(),
        command: command.into(),
        schedule: ScheduleDraft {
            kind: DraftKind::Weekly,
            days: vec![0],
            hour: 4,
            minute: 0,
            ..ScheduleDraft::default()
        },
        run_as: RunAs::User,
        alert: true,
    }
}

/// Lines of `bytes` as slices (keeping the bytes exact).
fn lines(bytes: &[u8]) -> Vec<&[u8]> {
    bytes.split_inclusive(|b| *b == b'\n').collect()
}

// ===== Review Focus 1: the rest of the crontab stays byte for byte =====

#[test]
fn add_appends_one_line_and_keeps_every_byte_before_it() {
    let h = Host::new(MESSY.as_bytes());
    let d = draft("Weekly report", "/opt/report.sh --all");
    let cmd = add_command(&d, "ab12cd34", Access::User).unwrap();
    let (status, out) = h.run(&cmd);
    assert_eq!(status, 0, "{out}");
    let after = h.crontab();
    assert!(after.starts_with(MESSY.as_bytes()), "old bytes changed");
    assert_eq!(
        String::from_utf8(after[MESSY.len()..].to_vec()).unwrap(),
        format!(
            "0 4 * * 0 {} # opnterm:ab12cd34 Weekly report\n",
            w("/opt/report.sh --all", "ab12cd34")
        )
    );
}

#[test]
fn add_to_a_crontab_without_a_final_newline_starts_a_new_line() {
    let h = Host::new(b"0 1 * * * a.sh");
    let cmd = add_command(&draft("B", "b.sh"), "00000001", Access::User).unwrap();
    assert_eq!(h.run(&cmd).0, 0);
    assert_eq!(
        String::from_utf8(h.crontab()).unwrap(),
        format!(
            "0 1 * * * a.sh\n0 4 * * 0 {} # opnterm:00000001 B\n",
            w("b.sh", "00000001")
        )
    );
}

#[test]
fn add_creates_the_crontab_when_the_user_has_none() {
    let h = Host::new(b"");
    std::fs::remove_file(h.path("crontab.store")).unwrap();
    let cmd = add_command(&draft("A", "a.sh"), "00000002", Access::User).unwrap();
    let (status, out) = h.run(&cmd);
    assert_eq!(status, 0, "{out}");
    assert_eq!(
        String::from_utf8(h.crontab()).unwrap(),
        format!("0 4 * * 0 {} # opnterm:00000002 A\n", w("a.sh", "00000002"))
    );
}

/// Every line of `before` and `after` is the same but the one at `at`,
/// which `check` accepts (`Some`) or which is gone (`None`).
fn only_line_changed(before: &[u8], after: &[u8], at: usize, check: Option<&dyn Fn(&str) -> bool>) {
    let (b, a) = (lines(before), lines(after));
    match check {
        Some(check) => {
            assert_eq!(a.len(), b.len(), "line count");
            for (i, (x, y)) in b.iter().zip(&a).enumerate() {
                if i == at {
                    let y = String::from_utf8_lossy(y);
                    assert!(check(y.trim_end_matches('\n')), "line {i}: {y}");
                } else {
                    assert_eq!(x, y, "line {i} changed");
                }
            }
        }
        None => {
            assert_eq!(a.len(), b.len() - 1, "one line gone");
            let kept = b
                .iter()
                .enumerate()
                .filter(|(i, _)| *i != at)
                .map(|(_, l)| l);
            for (x, y) in kept.zip(&a) {
                assert_eq!(x, y);
            }
        }
    }
}

#[test]
fn edit_changes_exactly_one_line() {
    let h = Host::new(MESSY.as_bytes());
    let jobs = user_jobs(MESSY.as_bytes());
    let j = jobs.iter().find(|j| j.name == "backup.sh").unwrap();
    assert!(j.editable());
    let cmd = edit_command(
        j,
        &draft("Nightly backup", "/usr/local/bin/backup.sh --fast"),
        Access::User,
    )
    .unwrap();
    let (status, out) = h.run(&cmd);
    assert_eq!(status, 0, "{out}");
    only_line_changed(
        MESSY.as_bytes(),
        &h.crontab(),
        5,
        Some(&|l| {
            l.starts_with("0 4 * * 0 ( /usr/local/bin/backup.sh --fast ); s=$?;")
                && l.contains(" # opnterm:")
                && l.ends_with(" Nightly backup")
        }),
    )
}

#[test]
fn edit_keeps_the_marker_id_and_a_paused_line_paused() {
    let text = "#opnterm-paused 0 3 * * * old.sh # opnterm:aa11bb22 Old\n0 1 * * * keep.sh\n";
    let h = Host::new(text.as_bytes());
    let jobs = user_jobs(text.as_bytes());
    let j = &jobs[0];
    assert!(j.paused);
    assert_eq!(j.id, "opnterm:aa11bb22");
    let cmd = edit_command(j, &draft("New name", "new.sh"), Access::User).unwrap();
    assert_eq!(h.run(&cmd).0, 0);
    assert_eq!(
        String::from_utf8(h.crontab()).unwrap(),
        format!(
            "#opnterm-paused 0 4 * * 0 {} # opnterm:aa11bb22 New name\n0 1 * * * keep.sh\n",
            w("new.sh", "aa11bb22")
        )
    );
}

#[test]
fn pause_then_resume_restores_every_byte() {
    let h = Host::new(MESSY.as_bytes());
    for (i, name) in [
        (5, "backup.sh"),
        (6, "rsync"),
        (7, "on-boot.sh"),
        (9, "docker"),
        (12, "echo"),
    ] {
        let jobs = user_jobs(&h.crontab());
        let j = jobs
            .iter()
            .find(|j| j.name == name && !j.paused)
            .unwrap_or_else(|| panic!("{name}"));
        let before = h.crontab();
        let (st, out) = h.run(&pause_command(j, Access::User).unwrap());
        assert_eq!(st, 0, "{out}");
        let paused = h.crontab();
        only_line_changed(
            &before,
            &paused,
            i,
            Some(&|l| l.starts_with("#opnterm-paused ")),
        );
        let jobs = user_jobs(&paused);
        let pj = jobs
            .iter()
            .find(|j| j.paused && j.name == name)
            .expect("paused job is read back");
        assert_eq!(pj.next_text(0), "\u{2014}");
        let (st, out) = h.run(&resume_command(pj, Access::User).unwrap());
        assert_eq!(st, 0, "{out}");
        assert_eq!(h.crontab(), before, "{name}: resume is not exact");
    }
}

#[test]
fn delete_removes_exactly_one_line() {
    let h = Host::new(MESSY.as_bytes());
    let jobs = user_jobs(MESSY.as_bytes());
    let j = jobs.iter().find(|j| j.name == "rsync").unwrap();
    let before = h.crontab();
    let (st, out) = h.run(&delete_command(j, Access::User).unwrap());
    assert_eq!(st, 0, "{out}");
    only_line_changed(&before, &h.crontab(), 6, None);
}

#[test]
fn identical_lines_are_told_apart_by_which_one_it_is() {
    let h = Host::new(MESSY.as_bytes());
    let jobs = user_jobs(MESSY.as_bytes());
    let twins: Vec<&Job> = jobs.iter().filter(|j| j.name == "docker").collect();
    assert_eq!(twins.len(), 2);
    assert_eq!((twins[0].occurrence, twins[1].occurrence), (1, 2));
    let before = h.crontab();
    let (st, out) = h.run(&delete_command(twins[1], Access::User).unwrap());
    assert_eq!(st, 0, "{out}");
    only_line_changed(&before, &h.crontab(), 10, None);
}

#[test]
fn a_line_that_changed_on_the_host_is_not_touched() {
    let h = Host::new(MESSY.as_bytes());
    let jobs = user_jobs(MESSY.as_bytes());
    let j = jobs.iter().find(|j| j.name == "backup.sh").unwrap();
    let changed = MESSY.replace("0 2 * * *", "0 9 * * *");
    std::fs::write(h.path("crontab.store"), &changed).unwrap();
    let (st, out) = h.run(&delete_command(j, Access::User).unwrap());
    assert_ne!(st, 0);
    assert!(out.contains("changed on the host"), "{out}");
    assert_eq!(h.crontab(), changed.as_bytes());
}

#[test]
fn another_users_crontab_goes_through_crontab_u_as_root() {
    let h = Host::new(b"");
    std::fs::write(
        h.path("crontab.store.sysadmin"),
        "0 1 * * * x.sh\n30 4 * * * /usr/bin/true\n",
    )
    .unwrap();
    let jobs = parse_jobs(
        "@@opnterm-now\n1797437796 +0000\n@@opnterm-crontab sysadmin\n0 1 * * * x.sh\n30 4 * * * /usr/bin/true\n@@opnterm-rc 0\n",
        0,
    );
    let (st, out) = h.run(&pause_command(&jobs[1], Access::Sudo { password: None }).unwrap());
    assert_eq!(st, 0, "{out}");
    assert_eq!(
        std::fs::read_to_string(h.path("crontab.store.sysadmin")).unwrap(),
        "0 1 * * * x.sh\n#opnterm-paused 30 4 * * * /usr/bin/true\n"
    );
}

#[test]
fn only_crontab_jobs_are_edited_or_deleted() {
    let l = list("read-ubuntu-24.04-systemd.txt");
    let cron_d = job(&l, "logrotate");
    let timer = job(&l, "Run certbot twice daily");
    for j in [cron_d, timer] {
        assert!(!j.editable());
        assert_eq!(delete_command(j, Access::User), Err(JobError::NotCrontab));
        assert_eq!(
            edit_command(j, &draft("x", "y"), Access::User),
            Err(JobError::NotCrontab)
        );
    }
}

#[test]
fn cron_d_and_timer_jobs_get_pause_resume_and_run_now() {
    let l = list("read-ubuntu-24.04-systemd.txt");
    let cron_d = job(&l, "logrotate");
    let pause = pause_command(cron_d, Access::User).unwrap();
    assert!(pause.contains("/etc/cron.d/logrotate") && pause.contains("cat \"$T\" >"));
    // The file is edited in place through root (its owner and mode stay).
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("logrotate");
    std::fs::write(
        &file,
        "SHELL=/bin/sh\n0 0 * * * root logrotate /etc/logrotate.conf\n",
    )
    .unwrap();
    let local = Job {
        source: Source::CronD {
            file: file.display().to_string(),
        },
        ..cron_d.clone()
    };
    let h = Host::new(b"");
    let (st, out) = h.run(&pause_command(&local, Access::User).unwrap());
    assert_eq!(st, 0, "{out}");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "SHELL=/bin/sh\n#opnterm-paused 0 0 * * * root logrotate /etc/logrotate.conf\n"
    );
    let paused = Job {
        paused: true,
        raw: Some("#opnterm-paused 0 0 * * * root logrotate /etc/logrotate.conf".into()),
        ..local
    };
    let (st, out) = h.run(&resume_command(&paused, Access::User).unwrap());
    assert_eq!(st, 0, "{out}");
    assert_eq!(
        std::fs::read_to_string(&file).unwrap(),
        "SHELL=/bin/sh\n0 0 * * * root logrotate /etc/logrotate.conf\n"
    );
    // Timers: systemctl stop/disable, enable --now, start the service.
    let timer = job(&l, "Run certbot twice daily");
    let p = pause_command(timer, Access::User).unwrap();
    assert!(
        p.contains("systemctl stop")
            && p.contains("systemctl disable")
            && p.contains("certbot.timer")
    );
    assert!(
        resume_command(timer, Access::User)
            .unwrap()
            .contains("systemctl enable --now")
    );
    assert!(
        run_now_command(timer, Access::User)
            .unwrap()
            .contains("systemctl start --no-block")
    );
}

// ===== Review Focus 2: %, quotes, $, newline, ; =====

const NASTY: &str = r#"echo "100%" 'it'\''s' $(touch CANARY) `touch CANARY` ; touch CANARY && echo $HOME \n | tee 'a b'"#;

#[test]
fn percent_is_escaped_and_nothing_reaches_the_shell() {
    let h = Host::new(b"");
    let d = draft("Name with 'quotes' $(touch CANARY); `x` 5%", NASTY);
    let cmd = add_command(&d, "deadbeef", Access::User).unwrap();
    let (st, out) = h.run(&cmd);
    assert_eq!(st, 0, "{out}");
    assert!(!h.path("CANARY").exists(), "the command ran in our shell");
    let stored = String::from_utf8(h.crontab()).unwrap();
    assert_eq!(stored.lines().count(), 1);
    let expect_cmd = NASTY.replace('%', "\\%");
    assert!(
        stored.starts_with(&format!(
            "0 4 * * 0 {} # opnterm:deadbeef ",
            w(&expect_cmd, "deadbeef")
        )),
        "{stored}"
    );
    assert!(stored.contains("5\\%"), "name's % is escaped too");
    assert!(!stored.replace("\\%", "").contains('%'), "a bare % is left");
    // And it reads back as typed.
    let jobs = user_jobs(stored.as_bytes());
    assert_eq!(jobs.len(), 1);
    assert_eq!(jobs[0].command, NASTY);
    assert_eq!(jobs[0].name, "Name with 'quotes' $(touch CANARY); `x` 5%");
    assert_eq!(jobs[0].id, "opnterm:deadbeef");
}

#[test]
fn a_hostile_command_cannot_break_out_of_any_write() {
    // Add, edit, pause, resume, delete and run now with quotes, $ and ;
    // in the text, through the real shell: no canary appears.
    let h = Host::new(b"0 1 * * * ls\n");
    let jobs = user_jobs(b"0 1 * * * ls\n");
    let evil = "'; touch CANARY; echo '";
    let d = draft(evil, &format!("echo {evil} $(touch CANARY)"));
    let steps = [
        add_command(&d, "0badc0de", Access::User).unwrap(),
        edit_command(&jobs[0], &d, Access::User).unwrap(),
    ];
    for c in &steps {
        let (st, out) = h.run(c);
        assert_eq!(st, 0, "{out}");
    }
    let now = user_jobs(&h.crontab());
    for j in &now {
        for c in [
            pause_command(j, Access::User).unwrap(),
            resume_command(
                &Job {
                    paused: true,
                    raw: Some(format!("{PAUSED}{}", j.raw.clone().unwrap())),
                    ..j.clone()
                },
                Access::User,
            )
            .unwrap(),
            delete_command(j, Access::User).unwrap(),
            run_now_command(j, Access::User).unwrap(),
        ] {
            // Not run (the line may be gone): only quoted, never shell.
            assert!(
                !c.contains("touch CANARY; echo") || c.contains("'\\''"),
                "{c}"
            );
        }
    }
    assert!(!h.path("CANARY").exists());
}

#[test]
fn newlines_and_other_control_characters_are_refused() {
    for bad in ["a\nb", "a\r\nb", "a\u{0}b", "a\u{1b}[31m"] {
        assert!(
            matches!(
                add_command(&draft("n", bad), "00000001", Access::User),
                Err(JobError::Control(_))
            ),
            "{bad:?}"
        );
        assert!(
            matches!(
                add_command(&draft(bad, "ls"), "00000001", Access::User),
                Err(JobError::Control(_))
            ),
            "{bad:?}"
        );
    }
    // A tab is fine.
    assert!(add_command(&draft("n", "ls\t-l"), "00000001", Access::User).is_ok());
    // Empty, trailing backslash (it would swallow the marker), too long.
    assert_eq!(
        add_command(&draft("n", "   "), "00000001", Access::User),
        Err(JobError::EmptyCommand)
    );
    assert_eq!(
        add_command(&draft("n", "echo \\"), "00000001", Access::User),
        Err(JobError::TrailingBackslash)
    );
    assert!(matches!(
        add_command(&draft("n", &"x".repeat(5000)), "00000001", Access::User),
        Err(JobError::TooLong(_))
    ));
    // A job line with a newline in it (a damaged read) is never sent.
    let mut j = user_jobs(b"0 1 * * * ls\n").remove(0);
    j.raw = Some("0 1 * * * ls\n* * * * * evil".into());
    assert!(delete_command(&j, Access::User).is_err());
    // A bad id never reaches a line.
    assert!(add_command(&draft("n", "ls"), "a b; rm -rf /", Access::User).is_err());
}

#[test]
fn the_sudo_password_goes_by_printf_into_sudo_s_never_as_sudo_arguments() {
    let pw = "p'w d$x";
    let cmd = add_command(
        &JobDraft {
            run_as: RunAs::Root,
            ..draft("n", "ls")
        },
        "00000001",
        Access::Sudo { password: Some(pw) },
    )
    .unwrap();
    // On the shell's own printf into `sudo -S`, quoted; never `sudo ... pw`.
    assert!(cmd.contains("| sudo -S -p ''"));
    assert!(!cmd.contains(&format!("sudo {pw}")));
    let none = read_command(Access::Sudo { password: None });
    assert!(none.contains("sudo -n"));
    assert!(!read_command(Access::User).contains("sudo"));
}

// ===== schedules in plain words =====

#[test]
fn schedules_in_plain_words() {
    let words = |s: &str| Schedule::parse(s).unwrap().words();
    assert_eq!(words("0 2 * * *"), "every day at 2:00");
    assert_eq!(words("0 0 * * *"), "every day at 0:00");
    assert_eq!(words("0 3 * * 0"), "Sundays at 3:00");
    assert_eq!(words("0 3 * * 7"), "Sundays at 3:00");
    assert_eq!(words("0 3 * * sun"), "Sundays at 3:00");
    assert_eq!(words("*/15 * * * *"), "every 15 minutes");
    assert_eq!(words("0,15,30,45 * * * *"), "every 15 minutes");
    assert_eq!(words("* * * * *"), "every minute");
    assert_eq!(words("0 * * * *"), "every hour");
    assert_eq!(words("30 * * * *"), "every hour at :30");
    assert_eq!(words("0 0,12 * * *"), "twice a day");
    assert_eq!(words("0 9 * * 1-5"), "weekdays at 9:00");
    assert_eq!(words("0 9 * * 6,0"), "weekends at 9:00");
    assert_eq!(words("0 9 * * 1,3"), "Mon, Wed at 9:00");
    assert_eq!(words("0 3 1 * *"), "on the 1st of every month at 3:00");
    assert_eq!(words("0 3 15 * *"), "on day 15 of every month at 3:00");
    assert_eq!(words("0 3 25 12 *"), "on 25 Dec at 3:00");
    assert_eq!(words("@hourly"), "every hour");
    assert_eq!(words("@daily"), "every day at 0:00");
    assert_eq!(words("@weekly"), "Sundays at 0:00");
    assert_eq!(words("@monthly"), "on the 1st of every month at 0:00");
    assert_eq!(words("@reboot"), "at startup");
}

#[test]
fn schedules_that_are_not_cron_are_refused_not_guessed() {
    for bad in [
        "",
        "* * * *",
        "61 * * * *",
        "* 24 * * *",
        "* * 0 * *",
        "* * * 13 *",
        "*/0 * * * *",
        "a b c d e",
        "@sometimes",
        "5-1 * * * *",
    ] {
        assert!(Schedule::parse(bad).is_err(), "{bad:?}");
    }
    // Words of a schedule that is valid but plain-word-less: shown as cron.
    assert_eq!(
        Schedule::parse("*/5 9-17 * * 1-5").unwrap().words(),
        "cron */5 9-17 * * 1-5"
    );
}

#[test]
fn next_run_is_the_first_matching_minute_after_now() {
    let t = |y, mo, d, h, mi| wall(y, mo, d, h, mi, 0);
    let next = |s: &str, from: i64| Schedule::parse(s).unwrap().next_after(from);
    let wed_1616 = t(2026, 12, 16, 16, 16);
    assert_eq!(next("0 2 * * *", wed_1616), Some(t(2026, 12, 17, 2, 0)));
    assert_eq!(
        next("*/15 * * * *", wed_1616),
        Some(t(2026, 12, 16, 16, 30))
    );
    assert_eq!(
        next("16 16 * * *", wed_1616),
        Some(t(2026, 12, 17, 16, 16)),
        "after, not at"
    );
    assert_eq!(next("0 3 * * 0", wed_1616), Some(t(2026, 12, 20, 3, 0)));
    assert_eq!(next("0 3 1 * *", wed_1616), Some(t(2027, 1, 1, 3, 0)));
    assert_eq!(next("0 0 29 2 *", wed_1616), Some(t(2028, 2, 29, 0, 0)));
    // Day of month and weekday both given: either.
    assert_eq!(next("0 0 17 * 0", wed_1616), Some(t(2026, 12, 17, 0, 0)));
    assert_eq!(next("0 0 20 * 1", wed_1616), Some(t(2026, 12, 20, 0, 0)));
    assert_eq!(next("@reboot", wed_1616), None);
    assert_eq!(days_from_civil(1970, 1, 1), 0);
    assert_eq!(
        civil_from_days(days_from_civil(2026, 12, 16)),
        (2026, 12, 16)
    );
    assert_eq!(when_text(t(2026, 12, 17, 2, 0), wed_1616), "Tomorrow 2:00");
    assert_eq!(when_text(t(2026, 12, 16, 2, 0), wed_1616), "Today 2:00");
    assert_eq!(when_text(t(2026, 12, 20, 3, 0), wed_1616), "Sun 3:00");
    assert_eq!(when_text(t(2027, 1, 20, 3, 0), wed_1616), "Jan 20 3:00");
}

#[test]
fn the_new_job_panel_builds_the_cron_line() {
    let d = |kind, days: &[u8]| ScheduleDraft {
        kind,
        days: days.to_vec(),
        hour: 4,
        minute: 0,
        ..ScheduleDraft::default()
    };
    assert_eq!(d(DraftKind::Weekly, &[0]).cron().unwrap(), "0 4 * * 0");
    assert_eq!(
        d(DraftKind::Weekly, &[0, 1, 5]).cron().unwrap(),
        "0 4 * * 1,5,0",
        "Monday first"
    );
    assert_eq!(d(DraftKind::Hourly, &[]).cron().unwrap(), "0 * * * *");
    assert_eq!(d(DraftKind::Daily, &[]).cron().unwrap(), "0 4 * * *");
    assert_eq!(d(DraftKind::Monthly, &[]).cron().unwrap(), "0 4 1 * *");
    assert_eq!(d(DraftKind::Weekly, &[]).cron(), Err(JobError::NoDays));
    let custom = ScheduleDraft {
        kind: DraftKind::Custom,
        custom: " */5   * * * * ".into(),
        ..ScheduleDraft::default()
    };
    assert_eq!(custom.cron().unwrap(), "*/5 * * * *");
    assert!(
        ScheduleDraft {
            custom: "nope".into(),
            ..custom.clone()
        }
        .cron()
        .is_err()
    );
    // Editing: the preset that fits, else Custom.
    for (expr, kind) in [
        ("0 4 * * 0", DraftKind::Weekly),
        ("0 * * * *", DraftKind::Hourly),
        ("30 2 * * *", DraftKind::Daily),
        ("0 4 7 * *", DraftKind::Monthly),
        ("*/5 9-17 * * 1-5", DraftKind::Custom),
    ] {
        let s = Schedule::parse(expr).unwrap();
        let back = ScheduleDraft::from_schedule(&s);
        assert_eq!(back.kind, kind, "{expr}");
        assert_eq!(back.cron().unwrap(), expr, "{expr}");
    }
}

// ===== reading: the recorded outputs =====

#[test]
fn ubuntu_debian_and_rocky_root_crontabs_are_read_with_their_other_lines_left_alone() {
    for f in ["ubuntu-24.04", "debian-12", "rocky-9"] {
        let l = list(&format!("read-{f}-root-user.txt"));
        let names: Vec<&str> = l.jobs.iter().map(|j| j.name.as_str()).collect();
        for want in ["backup.sh", "rsync", "docker"] {
            assert!(names.contains(&want), "{f}: {names:?}");
        }
        let b = job(&l, "backup.sh");
        assert_eq!(b.schedule.words(), "every day at 2:00");
        assert_eq!(
            b.source,
            Source::Crontab {
                user: "root".into()
            }
        );
        assert_eq!(b.source.label(), "root · crontab");
        assert_eq!(job(&l, "rsync").schedule.words(), "every 15 minutes");
        assert_eq!(job(&l, "docker").schedule.words(), "Sundays at 3:00");
        // MAILTO / SHELL / comments are not jobs.
        assert!(l.jobs.iter().all(|j| !j.command.contains("MAILTO")), "{f}");
        assert!(l.now > 0 && b.next.is_some());
    }
}

#[test]
fn debian_lists_etc_crontab_and_cron_d_files() {
    let l = list("read-debian-12-root-user.txt");
    let e2 = job(&l, "e2scrub_all");
    assert_eq!(
        e2.source,
        Source::CronD {
            file: "/etc/cron.d/e2scrub_all".into()
        }
    );
    assert_eq!(e2.source.label(), "/etc/cron.d");
    assert_eq!(e2.run_as, "root");
    let hourly = l
        .jobs
        .iter()
        .find(|j| j.command.contains("cron.hourly"))
        .unwrap();
    assert_eq!(hourly.source.label(), "/etc/crontab");
    assert_eq!(hourly.schedule.words(), "every hour at :17");
    // Tabs between fields (as /etc/crontab is written) read fine; weekday 7.
    let weekly = l
        .jobs
        .iter()
        .find(|j| j.command.contains("cron.weekly"))
        .unwrap();
    assert_eq!(weekly.schedule.words(), "Sundays at 6:47");
}

#[test]
fn busybox_cron_on_alpine_reads_tab_separated_lines() {
    let l = list("read-alpine-3.20-root-user.txt");
    assert_eq!(l.jobs.len(), 3);
    assert_eq!(job(&l, "backup.sh").schedule.words(), "every day at 2:00");
    assert!(!l.needs_sudo);
    assert!(!l.last_known, "BusyBox crond logs nowhere we can read here");
    // The raw crontab of the image (tab-separated `run-parts` lines).
    let raw = fixture("raw-alpine-3.20.txt");
    let jobs = parse_jobs(
        &format!(
            "@@opnterm-now\n1797437796 +0000\n@@opnterm-crontab root\n{}\n@@opnterm-rc 0\n",
            raw.split("rc=0")
                .next()
                .unwrap()
                .trim_start_matches("== no crontab (root)\n")
        ),
        0,
    );
    assert!(
        jobs.iter()
            .any(|j| j.command == "run-parts /etc/periodic/15min"
                && j.schedule.words() == "every 15 minutes")
    );
    assert!(
        jobs.iter()
            .any(|j| j.command == "run-parts /etc/periodic/weekly"
                && j.schedule.words() == "Saturdays at 3:00")
    );
    // The sudo read lists one spool twice (Alpine links them): once.
    let sudo = list("read-alpine-3.20-root-sudo.txt");
    assert_eq!(sudo.jobs.len(), 3);
}

#[test]
fn a_user_with_no_crontab_still_sees_the_rest_and_no_error() {
    for f in ["ubuntu-24.04", "debian-12", "alpine-3.20", "rocky-9"] {
        let l = list(&format!("read-{f}-root-no-crontab.txt"));
        assert!(
            l.jobs
                .iter()
                .all(|j| !matches!(j.source, Source::Crontab { .. })),
            "{f}"
        );
        assert!(!l.needs_sudo, "{f}: no crontab is not a permission problem");
    }
    let l = list("read-debian-12-root-no-crontab.txt");
    assert!(!l.jobs.is_empty(), "cron.d jobs stay");
}

#[test]
fn a_user_without_sudo_sees_what_it_can_and_is_told_what_it_cannot() {
    for f in ["ubuntu-24.04", "debian-12", "rocky-9", "alpine-3.20"] {
        let l = list(&format!("read-{f}-sysadmin-user.txt"));
        assert!(l.needs_sudo, "{f}: other users' crontabs need sudo");
        assert!(!l.last_known);
    }
    let l = list("read-debian-12-sysadmin-user.txt");
    let j = job(&l, "true");
    assert_eq!(
        j.source,
        Source::Crontab {
            user: "sysadmin".into()
        }
    );
    assert_eq!(j.last_text(l.now), "unknown");
    assert_eq!(j.next_text(l.now), when_text(j.next.unwrap(), l.now));
    // As root through sudo: both users' crontabs, nothing flagged.
    let l = list("read-debian-12-root-sudo.txt");
    assert!(!l.needs_sudo);
    assert!(
        l.jobs.iter().any(|j| j.run_as == "sysadmin") && l.jobs.iter().any(|j| j.run_as == "root")
    );
    // sudo asked for a password and got none: a note, not an error.
    let denied = "@@opnterm-now\n1797437796 +0000\n@@opnterm-crontab root\nsudo: a password is required\n@@opnterm-rc 0\n";
    let l = parse_list(denied);
    assert!(l.needs_sudo && l.jobs.is_empty());
}

#[test]
fn a_host_without_a_journal_shows_last_run_unknown_never_an_error() {
    let l = list("read-ubuntu-24.04-root-user.txt");
    assert!(!l.last_known && !l.has_timers);
    for j in &l.jobs {
        assert_eq!(j.last, None);
        assert_eq!(j.last_text(l.now), "unknown");
        assert!(!j.failed());
    }
}

#[test]
fn garbage_output_gives_an_empty_list_not_a_panic() {
    for out in [
        "",
        "\n\n",
        "bash: crontab: command not found",
        "@@opnterm-crontab\n@@opnterm-rc x\n@@opnterm-timer\n@@opnterm-log",
        "\u{0}\u{1}@@opnterm-now\nabc",
    ] {
        let l = parse_list(out);
        assert!(l.jobs.is_empty(), "{out:?}");
    }
}

#[test]
fn the_journal_gives_last_runs_and_systemd_timers_give_their_results() {
    let l = list("read-ubuntu-24.04-systemd.txt");
    assert!(l.last_known && l.has_timers && !l.needs_sudo);
    let now = l.now;
    // A cron job: ran at 2:00 today (the marker stays in what cron logs).
    let b = job(&l, "Nightly backup");
    assert_eq!(b.id, "opnterm:ab12cd34");
    assert_eq!(b.last_text(now), "Today 2:00");
    assert_eq!(b.next_text(now), "Tomorrow 2:00");
    let d = job(&l, "docker");
    assert_eq!(d.last_text(now), "Sun 3:00");
    let rot = job(&l, "logrotate");
    assert_eq!(rot.last_text(now), "Today 0:00");
    // A paused one: no next run.
    let old = job(&l, "Old sync job");
    assert!(old.paused);
    assert_eq!(old.next_text(now), "\u{2014}");
    assert_eq!(old.id, "opnterm:ee55aa66");
    // Timers.
    let c = job(&l, "Run certbot twice daily");
    assert_eq!(c.schedule.words(), "twice a day");
    assert_eq!(c.source.label(), "systemd timer");
    assert_eq!(c.last_text(now), "Today 12:00 · failed (exit 1)");
    assert!(c.failed());
    assert_eq!(c.next_text(now), "Today 18:00");
    let lr = job(&l, "Daily rotation of log files");
    assert_eq!(lr.schedule.words(), "every day at 0:00");
    assert_eq!(lr.last_text(now), "Today 0:00 · ok 1s");
    assert_eq!(
        job(&l, "Discard unused filesystem blocks once a week")
            .schedule
            .words(),
        "Mondays at 0:00"
    );
    let paused_timer = job(&l, "Old report");
    assert!(paused_timer.paused);
    assert_eq!(paused_timer.schedule.words(), "every 15 minutes");
    // Filters and counts, as the header shows them.
    assert_eq!(counts_text(&l.jobs), "1 failed \u{b7} 2 paused");
    assert_eq!(shown_jobs(&l.jobs, JobFilter::Failed, "").len(), 1);
    assert_eq!(shown_jobs(&l.jobs, JobFilter::Paused, "").len(), 2);
    assert_eq!(shown_jobs(&l.jobs, JobFilter::All, "NIGHTLY").len(), 1);
    assert_eq!(
        shown_jobs(&l.jobs, JobFilter::All, "sundays").len(),
        1,
        "search reads the plain words"
    );
}

#[test]
fn syslog_gives_last_runs_and_a_failure_when_the_log_says_so() {
    let l = list("read-debian-12-syslog.txt");
    assert!(l.last_known && l.needs_sudo);
    let t = job(&l, "true");
    // Dec 16 04:30: ran; the 15th's run logged exit status 2 but a later
    // one ran fine: the last run is what counts.
    assert_eq!(t.last_text(l.now), "Today 4:30");
    assert!(!t.failed());
    let docker = job(&l, "docker");
    assert_eq!(docker.last_text(l.now), "Sun 3:00");
    // The year is the host's (syslog stamps have none).
    let only_fail = "@@opnterm-now\n1797437796 +0000\n@@opnterm-crontab u\n30 4 * * * /usr/bin/true\n@@opnterm-rc 0\n@@opnterm-log syslog\nDec 15 04:30:01 h CRON[7]: (u) CMD (/usr/bin/true)\nDec 15 04:30:02 h CRON[7]: (u) /usr/bin/true exited with status 2\n";
    let l = parse_list(only_fail);
    assert_eq!(
        l.jobs[0].last_text(l.now),
        "Yesterday 4:30 · failed (exit 2)"
    );
    assert!(l.jobs[0].failed());
}

// ===== Review Focus 4: failures and alerts =====

#[test]
fn failed_jobs_are_one_entry_each() {
    let f = parse_failed(&fixture("failed-jobs.txt"));
    assert_eq!(
        f,
        vec![
            FailedJob {
                name: "certbot".into(),
                exit: Some(1)
            },
            FailedJob {
                name: "backup-offsite".into(),
                exit: None
            },
            FailedJob {
                name: "/usr/local/bin/sync.sh".into(),
                exit: Some(23)
            },
        ]
    );
    // The same one twice is one alert; nothing failing is none.
    assert_eq!(parse_failed("@@opnterm-failed a.timer\nResult=exit-code\n@@opnterm-failed a.timer\nResult=exit-code\n").len(), 1);
    assert!(parse_failed("").is_empty());
    assert!(parse_failed("not our output\n").is_empty());
    // The probe is read-only and quiet when all is well.
    let p = failed_jobs_probe();
    assert!(
        p.starts_with("sh -c ") && !p.contains("sudo") && !p.contains(" rm ") && !p.contains(">>")
    );
}

#[test]
fn the_probe_runs_to_nothing_on_a_host_without_systemd_or_logs() {
    // In this sandbox there is no systemd: the real command prints nothing
    // that parses as a failure, and exits 0.
    let out = Command::new("sh")
        .arg("-c")
        .arg(failed_jobs_probe())
        .output()
        .unwrap();
    assert!(out.status.success());
    assert!(parse_failed(&String::from_utf8_lossy(&out.stdout)).is_empty());
}

#[test]
fn the_read_command_runs_anywhere_and_exits_zero() {
    let out = Command::new("sh")
        .arg("-c")
        .arg(read_command(Access::User))
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let l = parse_list(&String::from_utf8_lossy(&out.stdout));
    assert!(l.now > 1_700_000_000);
}

#[test]
fn tool_ids_are_short_and_safe() {
    let id = new_job_id();
    assert_eq!(id.len(), 8);
    assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
}
/// Not a test: writes the read command to `$OPNTERM_DUMP_JOBS_CMD`, to
/// record `tests/fixtures/scheduled_jobs/read-*.txt` in containers.
#[test]
#[ignore]
fn dump_read_command() {
    if let Ok(path) = std::env::var("OPNTERM_DUMP_JOBS_CMD") {
        std::fs::write(&path, read_command(Access::User)).unwrap();
        std::fs::write(format!("{path}-probe"), failed_jobs_probe()).unwrap();
        std::fs::write(
            format!("{path}-sudo"),
            read_command(Access::Sudo { password: None }),
        )
        .unwrap();
    }
}

#[test]
fn a_job_can_turn_its_own_alerts_off_in_its_marker() {
    // Off: a `!` on the id; the rest of the line is as before.
    let h = Host::new(MESSY.as_bytes());
    let d = JobDraft {
        alert: false,
        ..draft("Quiet", "q.sh")
    };
    let (st, out) = h.run(&add_command(&d, "0a0b0c0d", Access::User).unwrap());
    assert_eq!(st, 0, "{out}");
    let after = h.crontab();
    assert!(after.starts_with(MESSY.as_bytes()));
    assert!(
        String::from_utf8(after.clone())
            .unwrap()
            .ends_with(&format!(
                "0 4 * * 0 {} # opnterm:0a0b0c0d! Quiet\n",
                w("q.sh", "0a0b0c0d!")
            ))
    );
    let jobs = user_jobs(&after);
    let q = jobs.iter().find(|j| j.name == "Quiet").unwrap();
    assert!(!q.alert);
    assert_eq!(q.id, "opnterm:0a0b0c0d");
    // On is the default for new lines, foreign lines and cron.d.
    assert!(jobs.iter().filter(|j| j.name != "Quiet").all(|j| j.alert));
    assert!(draft("x", "y").alert);
    // Pause and resume keep it, byte for byte.
    let (st, _) = h.run(&pause_command(q, Access::User).unwrap());
    assert_eq!(st, 0);
    let jobs = user_jobs(&h.crontab());
    let p = jobs.iter().find(|j| j.name == "Quiet").unwrap();
    assert!(p.paused && !p.alert);
    let (st, _) = h.run(&resume_command(p, Access::User).unwrap());
    assert_eq!(st, 0);
    assert_eq!(h.crontab(), after);
    // Edit writes the new switch back (one line changes).
    let jobs = user_jobs(&h.crontab());
    let q = jobs.iter().find(|j| j.name == "Quiet").unwrap();
    let on = JobDraft {
        alert: true,
        ..draft("Quiet", "q.sh")
    };
    let (st, _) = h.run(&edit_command(q, &on, Access::User).unwrap());
    assert_eq!(st, 0);
    assert!(
        String::from_utf8(h.crontab())
            .unwrap()
            .ends_with("# opnterm:0a0b0c0d Quiet\n")
    );
}

#[test]
fn failures_of_a_job_with_alerts_off_are_not_reported() {
    let out = "@@opnterm-failed a.timer\nResult=exit-code\nExecMainStatus=1\n\
        @@opnterm-cron (u) /bin/q.sh # opnterm:0a0b0c0d! Quiet exited with status 2\n\
        @@opnterm-cron (u) /bin/l.sh # opnterm:1a1b1c1d Loud exited with status 3\n";
    let f = parse_failed(out);
    assert_eq!(
        f.iter().map(|x| x.exit).collect::<Vec<_>>(),
        vec![Some(1), Some(3)]
    );
    // A cron log line is read the same through the full list.
    let l = parse_list(
        "@@opnterm-now\n1797437796 +0000\n@@opnterm-crontab u\n0 1 * * * /bin/q.sh # opnterm:0a0b0c0d! Quiet\n@@opnterm-rc 0\n@@opnterm-log syslog\nDec 16 01:00:01 h CRON[9]: (u) CMD (/bin/q.sh # opnterm:0a0b0c0d! Quiet)\n",
    );
    assert_eq!(l.jobs[0].last_text(l.now), "Today 1:00");
}

// ===== the page 6 review =====

#[test]
fn a_refused_sudo_read_keeps_the_users_own_jobs_and_says_needs_sudo() {
    // As the sign-in user, then root: the root part's marker never printed
    // (wrong or stale sudo password, or no sudo): the own crontab and
    // /etc/cron.d stay, needs_sudo is set.
    let refused = "@@opnterm-now\n1797437796 +0000\n\
        @@opnterm-crontab sysadmin\n30 4 * * * /usr/bin/true\n@@opnterm-rc 0\n\
        @@opnterm-asked-root\n\
        @@opnterm-crond /etc/cron.d/x\n17 * * * * root /usr/bin/x\n";
    let l = parse_list(refused);
    assert!(l.needs_sudo);
    assert_eq!(
        l.jobs.iter().map(|j| j.name.as_str()).collect::<Vec<_>>(),
        ["true", "x"]
    );
    // Root's part ran: nothing flagged, the user's crontab is not listed twice.
    let ok = "@@opnterm-now\n1797437796 +0000\n\
        @@opnterm-crontab sysadmin\n30 4 * * * /usr/bin/true\n@@opnterm-rc 0\n\
        @@opnterm-asked-root\n@@opnterm-rooted\n\
        @@opnterm-crontab root\n0 2 * * * /usr/local/bin/backup.sh\n@@opnterm-rc 0\n\
        @@opnterm-crontab sysadmin\n30 4 * * * /usr/bin/true\n@@opnterm-rc 0\n";
    let l = parse_list(ok);
    assert!(!l.needs_sudo);
    assert_eq!(l.jobs.len(), 2, "{:?}", l.jobs);
    // The command reads the user's own crontab first, as the user, and the
    // marker is printed inside the part that goes through sudo.
    let cmd = read_command(Access::Sudo {
        password: Some("pw"),
    });
    let own = cmd.find("crontab -l").unwrap();
    let asked = cmd.find("@@opnterm-asked-root").unwrap();
    let sudo = cmd.find("sudo -S").unwrap();
    assert!(own < asked && asked < sudo);
    assert!(cmd.contains("echo @@opnterm-rooted"));
    // A user read has neither marker.
    let user = read_command(Access::User);
    assert!(!user.contains("opnterm-asked-root") && !user.contains("opnterm-rooted"));
    // Old recordings (no markers) are read as before.
    assert!(!list("read-debian-12-root-sudo.txt").needs_sudo);
}

#[test]
fn the_sudo_read_really_runs_and_a_refusing_sudo_only_sets_needs_sudo() {
    // Run it here as a user that is not root (`id` is a stand-in), with a
    // sudo that refuses and one that runs the command.
    let dir = tempfile::tempdir().unwrap();
    let put = |name: &str, body: &str| {
        let f = dir.path().join(name);
        std::fs::write(&f, body).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    };
    put(
        "id",
        "#!/bin/sh\ncase \"$1\" in -u) echo 1000;; -un) echo sysadmin;; esac\n",
    );
    put("crontab", "#!/bin/sh\necho '30 4 * * * /usr/bin/true'\n");
    let run = |sudo: &str| {
        put("sudo", sudo);
        let path = format!(
            "{}:{}",
            dir.path().display(),
            std::env::var("PATH").unwrap_or_default()
        );
        let out = Command::new("sh")
            .arg("-c")
            .arg(read_command(Access::Sudo {
                password: Some("pw"),
            }))
            .env("PATH", path)
            .output()
            .unwrap();
        assert!(out.status.success());
        String::from_utf8_lossy(&out.stdout).into_owned()
    };
    let text = run("#!/bin/sh\necho 'Sorry, try again.' >&2\nexit 1\n");
    let l = parse_list(&text);
    assert!(l.needs_sudo, "{text}");
    assert!(!text.contains("Sorry"));
    assert!(
        l.jobs.iter().any(|j| j.name == "true"),
        "the user's own crontab is still listed: {text}"
    );
    // A sudo that works (here: runs the script itself).
    let text = run("#!/bin/sh\ncat >/dev/null; shift 3; exec \"$@\"\n");
    assert!(!parse_list(&text).needs_sudo, "{text}");
}

#[test]
fn add_never_wipes_a_crontab_it_could_not_read() {
    let h = Host::new(MESSY.as_bytes());
    std::fs::write(h.path("crontab.broken"), "").unwrap();
    let (st, out) = h.run(&add_command(&draft("n", "x.sh"), "00000009", Access::User).unwrap());
    assert_eq!(st, 4, "{out}");
    assert!(out.contains("Permission denied") && out.contains("nothing was changed"));
    assert_eq!(h.crontab(), MESSY.as_bytes());
    // Edits and deletes stop the same way.
    let j = user_jobs(MESSY.as_bytes()).remove(0);
    for cmd in [
        pause_command(&j, Access::User).unwrap(),
        delete_command(&j, Access::User).unwrap(),
    ] {
        assert_eq!(h.run(&cmd).0, 4);
        assert_eq!(h.crontab(), MESSY.as_bytes());
    }
    // "no crontab for" still means an empty one.
    std::fs::remove_file(h.path("crontab.broken")).unwrap();
    std::fs::remove_file(h.path("crontab.store")).unwrap();
    assert_eq!(
        h.run(&add_command(&draft("n", "x.sh"), "00000009", Access::User).unwrap())
            .0,
        0
    );
}

#[test]
fn approvers_see_the_cron_line_never_the_shell_command() {
    let d = draft("Nightly", "echo hi");
    let t = draft_approval_text(&d, "0a0b0c0d");
    assert_eq!(
        t,
        format!(
            "0 4 * * 0 {} # opnterm:0a0b0c0d Nightly",
            w("echo hi", "0a0b0c0d")
        )
    );
    let jobs = user_jobs(MESSY.as_bytes());
    assert_eq!(
        job_approval_text(&jobs[0]),
        "0 2 * * * /usr/local/bin/backup.sh"
    );
    let cmd = add_command(
        &JobDraft {
            run_as: RunAs::Root,
            ..d
        },
        "0a0b0c0d",
        Access::Sudo {
            password: Some("hunter2"),
        },
    )
    .unwrap();
    assert!(cmd.contains("hunter2") && !t.contains("hunter2"));
}

#[test]
fn names_and_commands_cannot_hold_the_marker() {
    for (n, c) in [
        ("a # opnterm:deadbeef b", "ls"),
        ("a", "ls # opnterm:deadbeef"),
    ] {
        assert!(matches!(
            add_command(&draft(n, c), "00000001", Access::User),
            Err(JobError::Marker(_))
        ));
    }
}

#[test]
fn editing_the_schedule_keeps_a_foreign_commands_bytes() {
    let crontab = "0 1 * * * echo 50% done\n0 2 * * * date +%Y\\%m\n";
    let h = Host::new(crontab.as_bytes());
    let jobs = user_jobs(crontab.as_bytes());
    assert_eq!(jobs[0].command, "echo 50% done");
    let same = JobDraft {
        name: "Echo".into(),
        command: jobs[0].command.clone(),
        schedule: ScheduleDraft {
            kind: DraftKind::Hourly,
            minute: 5,
            ..ScheduleDraft::default()
        },
        run_as: RunAs::User,
        alert: true,
    };
    let (st, out) = h.run(&edit_command(&jobs[0], &same, Access::User).unwrap());
    assert_eq!(st, 0, "{out}");
    let after = String::from_utf8(h.crontab()).unwrap();
    assert!(
        after.starts_with("5 * * * * echo 50% done # opnterm:"),
        "{after}"
    );
    assert!(after.ends_with("0 2 * * * date +%Y\\%m\n"));
    // A changed command is escaped as before.
    let jobs = user_jobs(after.as_bytes());
    let changed = JobDraft {
        command: "echo 60% done".into(),
        ..same
    };
    let (st, _) = h.run(&edit_command(&jobs[0], &changed, Access::User).unwrap());
    assert_eq!(st, 0);
    assert!(
        String::from_utf8(h.crontab())
            .unwrap()
            .starts_with("5 * * * * ( echo 60\\% done ); s=$?;")
    );
}

#[test]
fn a_custom_schedule_ignores_the_hidden_clock_fields() {
    let d = ScheduleDraft {
        kind: DraftKind::Custom,
        custom: "0 4 * * 0".into(),
        hour: 99,
        minute: 99,
        day_of_month: 99,
        ..ScheduleDraft::default()
    };
    assert_eq!(d.cron().unwrap(), "0 4 * * 0");
    let hourly = ScheduleDraft {
        kind: DraftKind::Hourly,
        hour: 99,
        minute: 5,
        ..ScheduleDraft::default()
    };
    assert_eq!(hourly.cron().unwrap(), "5 * * * *");
    let daily = ScheduleDraft {
        kind: DraftKind::Daily,
        hour: 24,
        ..ScheduleDraft::default()
    };
    assert!(daily.cron().is_err());
}

#[test]
fn real_debian_cron_failures_are_one_generic_job_not_one_alert_per_run() {
    // Debian's cron logs `(CRON) error (grandchild #PID failed with exit
    // status N)`: no job named, a new pid every run.
    let out = "@@opnterm-cron Dec 16 10:00:01 web-01 CRON[8812]: (CRON) error (grandchild #8813 failed with exit status 1)\n\
        @@opnterm-cron Dec 16 10:30:01 web-01 CRON[9001]: (CRON) error (grandchild #9002 failed with exit status 1)\n\
        @@opnterm-cron 2026-12-16T10:45:01+0000 web-01 CRON[9100]: (CRON) error (grandchild #9101 failed with exit status 0)\n";
    let f = parse_failed(out);
    assert_eq!(
        f,
        vec![FailedJob {
            name: UNNAMED_CRON_JOB.into(),
            exit: Some(1)
        }]
    );
    // A line that names its job (and the job's own switch) still does.
    let named = "@@opnterm-cron (u) /bin/q.sh # opnterm:0a0b0c0d! Quiet exited with status 2\n\
        @@opnterm-cron (u) /bin/l.sh exited with status 3\n";
    assert_eq!(parse_failed(named).len(), 1);
    // The probe also asks for the signal form.
    assert!(failed_jobs_probe().contains("died with signal"));
}

#[test]
fn timers_are_probed_with_two_systemctl_calls_whatever_their_number() {
    let p = failed_jobs_probe();
    assert_eq!(p.matches("systemctl show").count(), 2, "{p}");
    let out = "@@opnterm-units\nId=certbot.timer\nUnit=certbot.service\n\n\
        Id=backup.timer\nUnit=backup.service\n\nId=apt.timer\nUnit=apt.service\n\n\
        @@opnterm-results\nId=apt.service\nResult=success\nExecMainStatus=0\n\n\
        Id=backup.service\nResult=timeout\nExecMainStatus=0\n\n\
        Id=certbot.service\nResult=exit-code\nExecMainStatus=1\n\n\
        @@opnterm-cron (u) /bin/l.sh exited with status 3\n";
    assert_eq!(
        parse_failed(out),
        vec![
            FailedJob {
                name: "certbot".into(),
                exit: Some(1)
            },
            FailedJob {
                name: "backup".into(),
                exit: None
            },
            FailedJob {
                name: "/bin/l.sh".into(),
                exit: Some(3)
            },
        ]
    );
}

// ===== cron failures recorded in the system log =====

/// A stand-in `logger` that appends "<tag>: <message>" to `logger.out`.
fn with_logger(h: &Host) {
    let p = h.path("logger");
    std::fs::write(
        &p,
        "#!/bin/sh\n[ \"$1\" = -t ] || exit 9\necho \"$2: $3\" >> \"$FAKE_DIR/logger.out\"\n",
    )
    .unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn stored_line(h: &Host) -> String {
    String::from_utf8(h.crontab())
        .unwrap()
        .lines()
        .last()
        .unwrap()
        .to_string()
}

/// The command part of a stored line (what cron hands `sh`, `%` as cron
/// reads it: only the text before the first unescaped one).
fn cron_command(line: &str) -> String {
    let rest = line.splitn(6, ' ').nth(5).unwrap();
    let at = rest.rfind(" # opnterm:").unwrap();
    rest[..at].replace("\\%", "%")
}

#[test]
fn the_tail_is_added_once_on_add_and_on_every_edit() {
    let h = Host::new(b"");
    let d = draft("Job", "echo hi");
    assert_eq!(
        h.run(&add_command(&d, "0a0b0c0d", Access::User).unwrap()).0,
        0
    );
    let line = stored_line(&h);
    assert_eq!(line.matches("opnterm-job").count(), 1, "{line}");
    assert!(line.contains(&tail("0a0b0c0d")));
    for round in 0..3 {
        let jobs = user_jobs(&h.crontab());
        let edited = JobDraft {
            command: jobs[0].command.clone(),
            ..draft("Job", "x")
        };
        assert_eq!(edited.command, "echo hi", "round {round}");
        assert_eq!(
            h.run(&edit_command(&jobs[0], &edited, Access::User).unwrap())
                .0,
            0
        );
        assert_eq!(stored_line(&h), line, "saving unchanged keeps one tail");
    }
    // A changed command is wrapped once too.
    let jobs = user_jobs(&h.crontab());
    let changed = draft("Job", "echo bye");
    assert_eq!(
        h.run(&edit_command(&jobs[0], &changed, Access::User).unwrap())
            .0,
        0
    );
    let line = stored_line(&h);
    assert_eq!(line.matches("opnterm-job").count(), 1, "{line}");
    assert!(line.contains(&w("echo bye", "0a0b0c0d")));
}

#[test]
fn the_tail_is_stripped_for_display_and_edit() {
    let line = format!(
        "0 4 * * 0 {} # opnterm:aa11bb22 Nightly",
        w("backup.sh --all", "aa11bb22")
    );
    let jobs = user_jobs(format!("{line}\n").as_bytes());
    assert_eq!(jobs[0].command, "backup.sh --all");
    assert_eq!(jobs[0].name, "Nightly");
    assert_eq!(
        jobs[0].raw.as_deref(),
        Some(line.as_str()),
        "raw stays as written"
    );
    // Alerts off: the tail carries the `!`.
    let line = format!("0 4 * * 0 {} # opnterm:aa11bb22! Q", w("q.sh", "aa11bb22!"));
    let jobs = user_jobs(format!("{line}\n").as_bytes());
    assert_eq!(jobs[0].command, "q.sh");
    assert!(!jobs[0].alert);
}

#[test]
fn only_the_exact_form_is_stripped() {
    // No marker: never touched, even with the exact tail.
    let bare = format!("0 4 * * 0 {}", w("x.sh", "aa11bb22"));
    assert_eq!(
        user_jobs(format!("{bare}\n").as_bytes())[0].command,
        w("x.sh", "aa11bb22")
    );
    // A marker whose id differs from the tail's.
    let other = format!("0 4 * * 0 {} # opnterm:cc33dd44 X", w("x.sh", "aa11bb22"));
    assert_eq!(
        user_jobs(format!("{other}\n").as_bytes())[0].command,
        w("x.sh", "aa11bb22")
    );
    // A marker without the alert `!` the tail has.
    let off = format!("0 4 * * 0 {} # opnterm:aa11bb22! X", w("x.sh", "aa11bb22"));
    assert_eq!(
        user_jobs(format!("{off}\n").as_bytes())[0].command,
        w("x.sh", "aa11bb22")
    );
    // A tail altered by hand.
    let edited = format!("0 4 * * 0 {} # opnterm:aa11bb22 X", w("x.sh", "aa11bb22"))
        .replace("exit $s\"", "exit 1\"");
    assert!(
        user_jobs(format!("{edited}\n").as_bytes())[0]
            .command
            .starts_with("( x.sh )")
    );
    // Only a prefix of the form.
    let half = "0 4 * * 0 ( x.sh ) # opnterm:aa11bb22 X\n";
    assert_eq!(user_jobs(half.as_bytes())[0].command, "( x.sh )");
}

#[test]
fn a_hand_written_line_is_untouched_until_it_is_saved() {
    let text = "0 1 * * * /opt/a.sh # opnterm:aa11bb22 Hand\n0 2 * * * b.sh\n";
    let h = Host::new(text.as_bytes());
    // Reading rewrites nothing (the list is parsed, the crontab is as it was).
    let jobs = user_jobs(&h.crontab());
    assert_eq!(jobs[0].command, "/opt/a.sh");
    assert_eq!(h.crontab(), text.as_bytes());
    // Pause and Resume: byte for byte.
    let paused = pause_command(&jobs[0], Access::User).unwrap();
    assert_eq!(h.run(&paused).0, 0);
    assert_eq!(
        String::from_utf8(h.crontab()).unwrap(),
        format!("{PAUSED}0 1 * * * /opt/a.sh # opnterm:aa11bb22 Hand\n0 2 * * * b.sh\n")
    );
    let jobs = user_jobs(&h.crontab());
    assert_eq!(h.run(&resume_command(&jobs[0], Access::User).unwrap()).0, 0);
    assert_eq!(h.crontab(), text.as_bytes());
    // Saved through OpnTerm: it gets the tail.
    let jobs = user_jobs(&h.crontab());
    let d = JobDraft {
        command: jobs[0].command.clone(),
        ..draft("Hand", "x")
    };
    assert_eq!(
        h.run(&edit_command(&jobs[0], &d, Access::User).unwrap()).0,
        0
    );
    let now = String::from_utf8(h.crontab()).unwrap();
    assert!(now.contains(&w("/opt/a.sh", "aa11bb22")), "{now}");
    assert!(now.ends_with("0 2 * * * b.sh\n"));
}

#[test]
fn pause_and_resume_keep_a_wrapped_line_byte_for_byte() {
    let h = Host::new(b"");
    assert_eq!(
        h.run(&add_command(&draft("J", "echo 100%"), "0a0b0c0d", Access::User).unwrap())
            .0,
        0
    );
    let before = h.crontab();
    let jobs = user_jobs(&before);
    assert_eq!(h.run(&pause_command(&jobs[0], Access::User).unwrap()).0, 0);
    let jobs = user_jobs(&h.crontab());
    assert!(jobs[0].paused);
    assert_eq!(jobs[0].command, "echo 100%");
    assert_eq!(h.run(&resume_command(&jobs[0], Access::User).unwrap()).0, 0);
    assert_eq!(h.crontab(), before);
}

#[test]
fn a_foreign_percent_or_comment_is_written_as_typed() {
    // A bare % would cut the wrapper, a # comment would swallow its `)`.
    let text = "0 1 * * * echo 50% done # opnterm:aa11bb22 P\n0 2 * * * b.sh # keep me # opnterm:bb22cc33 C\n";
    let h = Host::new(text.as_bytes());
    let jobs = user_jobs(&h.crontab());
    for j in &jobs {
        let d = JobDraft {
            command: j.command.clone(),
            ..draft("n", "x")
        };
        assert_eq!(h.run(&edit_command(j, &d, Access::User).unwrap()).0, 0);
    }
    assert!(
        !String::from_utf8(h.crontab())
            .unwrap()
            .contains("opnterm-job")
    );
}

#[test]
fn a_wrapped_command_behaves_as_the_plain_one_and_logs_only_failures() {
    // `%`, quotes, `;` and `&&`: run through sh as cron would run them.
    let h = Host::new(b"");
    with_logger(&h);
    let cmds = [
        ("echo 'a b' && echo \"it's 50%\"; echo err >&2", 0),
        ("echo out; exit 3", 3),
        ("false && echo no; true", 0),
        ("echo x | grep -q y", 1),
        ("printf '%s\\n' \"a;b\"", 0),
    ];
    for (i, (cmd, code)) in cmds.iter().enumerate() {
        let id = format!("0000000{i}");
        let ctab = Host::new(b"");
        assert_eq!(
            ctab.run(&add_command(&draft("n", cmd), &id, Access::User).unwrap())
                .0,
            0
        );
        let line = stored_line(&ctab);
        let wrapped = cron_command(&line);
        let run = |c: &str| {
            let p = format!(
                "{}:{}",
                h.dir.path().display(),
                std::env::var("PATH").unwrap()
            );
            let o = Command::new("sh")
                .arg("-c")
                .arg(c)
                .env("PATH", p)
                .env("FAKE_DIR", h.dir.path())
                .output()
                .unwrap();
            (o.status.code().unwrap(), o.stdout, o.stderr)
        };
        let plain = run(cmd);
        let _ = std::fs::remove_file(h.path("logger.out"));
        let tailed = run(&wrapped);
        assert_eq!(plain, tailed, "{cmd}: output and status are the same");
        assert_eq!(tailed.0, *code);
        let logged = std::fs::read_to_string(h.path("logger.out")).unwrap_or_default();
        if *code == 0 {
            assert_eq!(logged, "", "{cmd}: nothing logged on success");
        } else {
            assert_eq!(logged, format!("opnterm-job: {id} exit {code}\n"), "{cmd}");
        }
    }
}

#[test]
fn a_host_without_logger_does_not_break_the_job() {
    let line = w("echo hi; exit 4", "0a0b0c0d");
    let o = Command::new("/bin/sh")
        .arg("-c")
        .arg(&line)
        .env("PATH", "/nonexistent")
        .output()
        .unwrap_or_else(|_| panic!("sh"));
    // No PATH at all: sh builtins only (echo), no logger, status kept.
    assert_eq!(o.status.code(), Some(4));
}

fn log_with(tag_lines: &str) -> String {
    format!(
        "@@opnterm-now\n1797437796 +0000\n@@opnterm-crontab root\n{}\n@@opnterm-rc 0\n@@opnterm-log syslog\n{tag_lines}",
        format_args!(
            "0 1 * * * {} # opnterm:aa11bb22 Backup\n0 2 * * * {} # opnterm:cc33dd44! Quiet\n0 3 * * * c.sh # opnterm:ee55ff66 Plain",
            w("b.sh", "aa11bb22"),
            w("q.sh", "cc33dd44!")
        )
    )
}

#[test]
fn failure_log_lines_make_the_last_run_failed_with_the_exit_code() {
    let ran = format!(
        "Dec 16 01:00:01 web CRON[10]: (root) CMD ({})",
        w("b.sh", "aa11bb22")
    );
    let l = parse_list(&log_with(&format!(
        "{ran}\nDec 16 01:00:02 web opnterm-job[11]: aa11bb22 exit 2\n"
    )));
    let j = l.jobs.iter().find(|j| j.name == "Backup").unwrap();
    let last = j.last.as_ref().unwrap();
    assert_eq!((last.ok, last.exit), (Some(false), Some(2)));
    assert!(j.failed());
    assert!(j.last_text(l.now).contains("failed (exit 2)"));
    // BusyBox puts the facility before the tag; no pid.
    let l = parse_list(&log_with(&format!(
        "{ran}\nDec 16 01:00:02 web user.notice opnterm-job: aa11bb22 exit 7\n"
    )));
    assert_eq!(
        l.jobs
            .iter()
            .find(|j| j.name == "Backup")
            .unwrap()
            .last
            .as_ref()
            .unwrap()
            .exit,
        Some(7)
    );
    // A failure with no run line in the log still shows.
    let l = parse_list(&log_with(
        "2026-12-16T01:00:02+0000 web opnterm-job[11]: aa11bb22 exit 5\n",
    ));
    assert_eq!(
        l.jobs
            .iter()
            .find(|j| j.name == "Backup")
            .unwrap()
            .last
            .as_ref()
            .unwrap()
            .exit,
        Some(5)
    );
    // The muted job's id carries the `!`: still its failure.
    let l = parse_list(&log_with(
        "2026-12-16T02:00:02+0000 web opnterm-job[11]: cc33dd44! exit 1\n",
    ));
    assert!(l.jobs.iter().find(|j| j.name == "Quiet").unwrap().failed());
    // An earlier failure belongs to an earlier run; another job is not hit.
    let later = format!(
        "Dec 16 01:30:00 web CRON[12]: (root) CMD ({})",
        w("b.sh", "aa11bb22")
    );
    let l = parse_list(&log_with(&format!(
        "{ran}\nDec 16 01:00:02 web opnterm-job[11]: aa11bb22 exit 2\n{later}\n"
    )));
    let j = l.jobs.iter().find(|j| j.name == "Backup").unwrap();
    assert!(!j.failed(), "a later run started: not the failed one");
    assert!(!l.jobs.iter().find(|j| j.name == "Plain").unwrap().failed());
    // The run line of a wrapped job is found by its plain command.
    assert!(j.last.is_some());
}

#[test]
fn the_read_command_reads_the_opnterm_job_lines() {
    let c = read_command(Access::User);
    assert!(c.contains("journalctl -t opnterm-job"));
    assert!(c.contains("/var/log/messages"));
}

#[test]
fn the_probe_reports_wrapper_failures_and_respects_the_alert_switch() {
    let p = failed_jobs_probe();
    assert!(p.contains("journalctl -t opnterm-job") && p.contains("@@opnterm-tail"));
    assert_eq!(
        p.matches("journalctl").count(),
        3,
        "one more journalctl call, no more"
    );
    let out = "@@opnterm-tail aa11bb22 exit 2\n@@opnterm-tail cc33dd44! exit 1\n\
               @@opnterm-mark 0 1 * * * x # opnterm:aa11bb22 Backup 50\\%\n\
               @@opnterm-mark 0 2 * * * y # opnterm:cc33dd44! Quiet\n";
    let f = parse_failed(out);
    assert_eq!(
        f,
        vec![FailedJob {
            name: "Backup 50%".into(),
            exit: Some(2)
        }]
    );
    // A job nobody can name (root's, the probe is not root) still alerts.
    let f = parse_failed("@@opnterm-tail 99999999 exit 3\n");
    assert_eq!(
        f,
        vec![FailedJob {
            name: "cron job 99999999".into(),
            exit: Some(3)
        }]
    );
    // Exit 0 and malformed lines are not failures.
    assert!(parse_failed("@@opnterm-tail aa11bb22 exit 0\n@@opnterm-tail junk\n").is_empty());
    // Debian's unnamed line for the same failure is not a second alert.
    let f = parse_failed(
        "@@opnterm-cron 2026-12-16T01:00:03+0000 h CRON[1]: (CRON) error (grandchild #2 failed with exit status 2)\n\
         @@opnterm-tail aa11bb22 exit 2\n",
    );
    assert_eq!(f.len(), 1);
}
