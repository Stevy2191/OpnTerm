# Scheduled jobs fixtures

Output of `opnterm_core::scheduled_jobs::read_command` (and of the plain tools it
wraps), as the tests in `crates/opnterm-core/tests/scheduled_jobs.rs` read it.

## Recorded for real (2026-12-16, in Docker containers)

Run with `docker run` on the image named, cron installed from the image's own
repositories (`cron` on Ubuntu and Debian, `cronie` on Rocky, BusyBox `crond` on Alpine),
with a root crontab (`MAILTO`, comments, a blank line, three jobs) and a `sysadmin`
user (Alpine: none, as its BusyBox `crontab` refuses non-root users in a container).

- `raw-<distro>.txt`: the plain tools: `crontab -l` with and without a crontab, the spool
  directory, `/etc/cron.d`, and the same as a user without sudo.
- `read-<distro>-root-sudo.txt` and the others were recorded before `read_command` printed the
  `@@opnterm-asked-root` / `@@opnterm-rooted` markers (and read the user's own crontab first when
  asked for root). They are still read correctly (no markers: nothing asked, nothing refused), but
  they are not what the command prints now. The sudo-refused and sudo-ran cases of the new command
  are checked in `scheduled_jobs.rs` with hand-written output and with the real command run in a
  sandbox against stand-in `sudo`, `id` and `crontab`; they were not recorded in the containers.
- `read-<distro>-root-user.txt`, `-root-sudo.txt`, `-sysadmin-user.txt`,
  `-root-no-crontab.txt`: the real output of `read_command(Access::User)` /
  `read_command(Access::Sudo{..})` run by that user (the command is dumped by the ignored
  test `dump_read_command`).
- Distros: `ubuntu-24.04`, `debian-12`, `alpine-3.20` (BusyBox cron), `rocky-9`.

These containers have no systemd and no journal, so they show those hosts' "no
journal / no timers" case for real (last run "unknown").

## Written by hand

A container has no systemd, journal or running cron, so these are samples in the exact
format of each tool, not recordings:

- `read-ubuntu-24.04-systemd.txt`: a host with systemd timers (`systemctl list-timers`,
  `systemctl show`) and the journal's cron lines (`journalctl -o short-iso`).
- `read-debian-12-syslog.txt`: a user without sudo, with classic syslog lines
  (`grep CRON /var/log/syslog`). The "exited with status" line is invented: real cron
  daemons rarely log an exit status, which is why cron jobs mostly show "ran" with no
  result.
- `failed-jobs.txt`: output of `failed_jobs_probe()` in the first format (one
  `@@opnterm-failed` block per timer). The probe now prints one `@@opnterm-units` and one
  `@@opnterm-results` block for all timers (two `systemctl show` calls); that output is
  hand-written in the test, in the format of `systemctl show -p Id -p Unit` and
  `-p Id -p Result -p ExecMainStatus` with several units. `parse_failed` reads both.
- Debian's cron logs a failed job as `(CRON) error (grandchild #PID failed with exit status N)`
  (and `died with signal N`); it names no job. The lines in the tests are written from the
  cron source's format strings, not recorded (a container has no running cron). They are
  reported as one "cron job" failure, whatever the pid.
