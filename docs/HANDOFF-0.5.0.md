# Handoff: release 0.5.0 (issues #101–#117)

Status on 2026-12-09, for whoever picks this up. Delete this file once 0.5.0 is out.

## The plan

Work through issues #101–#117, then release 0.5.0. The goal is for the phone, the
desktop app and the web page to offer the same features.

- Read each issue in full (`gh api repos/stevy2191/opnterm/issues/<n>`); its body is
  the spec.
- Do one issue (or one slice of it) at a time, with `(#n)` in the commit title and
  `Closes #n` in the body when it finishes the issue (a bare `(#n)` closes nothing), per
  [CLAUDE.md](../CLAUDE.md): commit straight to `main`, use conventional commits and SPDX
  headers, and run fmt, clippy and the tests before pushing.
- Comment on each issue with what was done and what is left. Close it only when all of
  it is done.
- **Ask the owner before deciding anything an issue leaves open.**
- No iOS.

## Where it stands

| Issue | State |
|---|---|
| #116, #117, #103, #115, #112, #106, #107, #18 | Done and closed. |
| #30, #17, #100, #96, #119, #95, #13, #14 | Done and closed (outside the #101 to #117 range, but on main). |
| #54 | Mostly done (`1cbff05`). Left: MAC from mDNS `_device-info`/HomeKit `id=`, and UPnP `<serialNumber>`. |
| #55 | Mostly done (`7dcec1d`). Left: keep `osxvers=`/`srcvers=` for the OS version. |
| #19 | Done and closed: desktop, web and phone (Runs). |
| #21 (automation tier 4, #24) | Done and closed: the destinations, saving (folder, SFTP, SMB), and their screens on the desktop, web page and phone; Save output and Runs pick one. Jobs (#20) will use them. |
| #108 run history | **Not started.** Decided (below). #19 already writes its entries (`opnterm_core::run_history`) and keeps them on the device. |
| #113, #111, #110 (needs #108 and #111), #105, #101, #104, #109, #102, #114, #99 | Not started. |

#112's summary was posted on the issue when it was closed.

### #19: where the code is

- `crates/opnterm-core/src/run_history.rs`: the run entry (#108's format) and the
  device's history (last 100 runs, 3 MiB of logs).
- `crates/opnterm-run`: no I/O. `host.rs` plans a host script (file, command, sudo,
  Cancel), `device.rs` runs Rhai by replay (the script re-runs with every answer so far
  when `send` needs a new one; this works in the browser, where nothing can block).
- I/O: `opnterm-connect/src/script.rs` (desktop and phone, tokio),
  `opnterm-web-core/src/script.rs` (browser). `SshClient::exec_streamed` streams output
  and stops on Cancel.
- UIs: `opnterm-ui` `runs.rs`, `run_dialog.rs`, `runs_view.rs`; web `runs.rs`
  (`Pane::Runs`); phone `opnterm-mobile/src/runs.rs` and `RunsScreen.kt`.
- Tests: `opnterm-connect/tests/script.rs` and the phone's `session.rs` (docker),
  browser `tests/web/w31_runs.py`.

### #21: where the code is

- `crates/opnterm-core/src/destinations.rs`: the destination (Folder, SFTP, SMB), its
  checks, retention and "only when changed", and `save`, written once over the
  `DestFs` trait. `output_name` has `{job}` and `{file}` for it.
- `opnterm-ssh` `sftp.rs` `SftpDest`: SFTP (apps and web). `opnterm-connect` `dest.rs`:
  `open` and `DestConn::save` for the apps (folder, SFTP, SMB with the `smb2` crate).
- UIs: `opnterm-ui` `destinations.rs` (Settings pane and dialog; folders in
  `Settings.folder_destinations`), Save output (`snippet_dialogs.rs`, `app.rs`
  `capture_done`) and Runs (`runs.rs`, `run_dialog.rs`). Web: `destinations.rs`
  (Settings section, `Dialog::Destination`), `snippets.rs`, `runs.rs`, saving through
  `opnterm-web-core` `dest.rs`. Phone: `opnterm-mobile/src/destinations.rs` (folders in
  `folder-destinations.json`), `runs.rs`, `DestinationsScreen.kt`, `RunsScreen.kt`.
- Tests: `opnterm-connect/tests/dest.rs` against the `samba` fixture (port 4445; the
  share `full` is a 256 KiB disk) and sshd 2222; the phone's `session.rs`
  `runs_save_to_backup_destinations`; sync `destinations_reach_a_second_device`;
  browser `tests/web/w32_destinations.py`.
- The desktop's GPUI screens were not looked at here (no GPU in the cloud sandbox).
- Local docker builds here need `--network host`, the proxy and its CA (see
  `/root/.ccr/README.md`); CI builds the fixtures as they are.
- SMB connects straight over TCP (a NAS on the LAN or the OS's VPN); not yet through
  OpnTerm's WireGuard networks or jump hosts (`smb2` takes a custom transport).

### #19, #21 and #108: the owner's decisions (2026-12-09)

- #19 Run a script:
  - Add the Rhai engine now, so device scripts run.
  - The run history uses #108's entry format, kept on the device until #108 syncs it.
  - Desktop, web and phone together.
- #21 Backup destinations:
  - SMB through a pure-Rust SMB client (`smb2`) in the app, so it works without mounting
    a share and from the phone.
  - The web lists and edits every destination and saves to SFTP ones; Folder and SMB are
    for the desktop and the phone.
  - An SFTP destination is a saved host plus a path.
  - Folder destinations are kept on the device; SFTP and SMB ones in the vault (synced).
  - Save output (#17) and a run's files (#19) can go to a destination; jobs (#20) later.
- #108 Run history:
  - Storage, option A: a new end-to-end log. Devices encrypt each entry with the
    account's key, and the server stores opaque blobs with a timestamp, dropping them
    after N days (a server setting, 90 by default). Scheduled-snippet runs (kept by the
    server in `apps/opnterm-server/src/sessions/schedules.rs`) are merged in from the
    server's run list.
  - Each account sees only its own runs, from any of its devices.
  - Record Docker and Services actions, tunnels, snippet runs and script runs.

## Release 0.5.0 (only when every issue is closed)

1. Bump `version` in the root `Cargo.toml` and run `cargo update -w`.
2. Commit `chore(release): 0.5.0` and push.
3. Wait for green CI.
4. Run the **Release** workflow (`release.yml`) with `version` = `0.5.0`.
5. Check that the GitHub Release has the dmg and `SHA256SUMS.minisig`.
6. Check that `ghcr.io/stevy2191/opnterm-server:0.5.0` and `:latest` exist.

## Working notes

- **Disk:** the debug build folder grows past 60 GB over time (stale builds), and the
  disk filled up twice. Watch `df -h`.
  - Building with `CARGO_INCREMENTAL=0` saves about 10 GB.
  - Deleting `target/debug` is safe; it gets rebuilt.
- **Known local-only failures:** relay `tickets_need_the_web_client_a_session_and_an_allowed_target`
  and wg `throughput_bounded_memory`. Run tests with `--no-fail-fast`; CI decides.
- **Kotlin:** without an Android SDK locally, CI's `android` job is the only check.
- **Web:**
  - lint: `cargo clippy -p opnterm-web-core -p opnterm-web --target wasm32-unknown-unknown -- -D warnings`
  - build and size check: `apps/opnterm-web/build.sh <out>`
  - one browser test: `OPNTERM_OUT=<out> tests/web/run.sh <name>`, with `CHROME` set to a
    Chromium binary
- **Python edit scripts:** use raw strings (`r"""..."""`), because Rust's `\u{2019}`
  breaks ordinary Python strings.
