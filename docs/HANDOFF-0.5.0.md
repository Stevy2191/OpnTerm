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
| #19, #21 (automation tier 4, #24) | Next, in that order, then #108. Open questions for the owner (below). |
| #108 run history | **Not started.** Blocked on two decisions from the owner (below). Must also record Docker, Services, tunnels, snippet runs and script runs. |
| #113, #111, #110 (needs #108 and #111), #105, #101, #104, #109, #102, #114, #99 | Not started. |

#112's summary was posted on the issue when it was closed.

### #19 and #21: open questions (ask the owner)

- #19 Run a script: add the Rhai engine now (design doc section 6.11 puts it in phase 7)?
  How does #19's device-local history of the last 100 runs relate to #108's
  cross-device history? Which clients first: desktop, web, phone?
- #21 Backup destinations: how should SMB be done (which crate, or mounted shares only)?

### #108: open decisions (ask the owner)

The server already keeps **scheduled-snippet runs**, encrypted at rest with its own
sessions key (`apps/opnterm-server/src/sessions/schedules.rs`). That is server-readable
and needs server sessions turned on. Normal sync data is end-to-end encrypted per
account, and the server can't read it.

1. **Storage.**
   - Option A, proposed: a new end-to-end log. Devices encrypt each entry with the
     account's key, and the server stores opaque blobs with a timestamp, dropping them
     after N days (a server setting, 90 by default). Scheduled runs are merged in from
     the server's run list.
   - Option B: the server reads the entries and encrypts them at rest with the sessions
     key, as it does for scheduled runs.
2. **Who sees what.**
   - Proposed: each account sees only its own runs, from any of its devices. This fits
     option A.
   - Alternative: everyone on the server sees everyone's runs (or admins see all), which
     needs option B.

When asked, the owner answered "Read last comment", but #108 had no comments on
2026-12-08. Check the issue for a newer comment before starting.

Not open: Docker and Services actions (#106, #107) exist now, so #108 should add their
run-history entries along with tunnels and snippet runs.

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
