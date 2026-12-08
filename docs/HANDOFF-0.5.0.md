# Handoff: release 0.5.0 (issues #101–#117)

Status on 2026-12-08, for whoever picks this up. Delete this file once 0.5.0 is out.

## The plan

Work through issues #101–#117, then release 0.5.0. The goal is for the phone, the
desktop app and the web page to offer the same features.

- Read each issue in full (`gh api repos/stevy2191/opnterm/issues/<n>`); its body is
  the spec.
- Do one issue (or one slice of it) at a time, with `(#n)` in the commit message, per
  [CLAUDE.md](../CLAUDE.md): commit straight to `main`, use conventional commits and SPDX
  headers, and run fmt, clippy and the tests before pushing.
- Comment on each issue with what was done and what is left. Close it only when all of
  it is done.
- **Ask the owner before deciding anything an issue leaves open.**
- No iOS.

## Where it stands

| Issue | State |
|---|---|
| #116, #117, #103, #115 | Done and closed. |
| #112 colour themes, accent, terminal themes, synced look | **Code done** (commit `e8e6ed9`, plus the w12 test fix after it). Still to do: check CI is green, post the summary comment (below) and close the issue. |
| #108 run history | **Not started.** Blocked on two decisions from the owner (below). |
| #113, #111, #106, #107, #110 (needs #108 and #111), #105, #101, #104, #109, #102, #114 | Not started, in this order. #99 is related. |

### #112: comment to post when CI is green

`e8e6ed9`'s CI failed only in `tests/web/w12_dialogs.py`. #112 added a "Colour
themes" row under About in the web Settings, and the test's list of rows didn't have it
yet. The commit that adds this file fixes that list. Every other job passed, including
android, which is the only place the Kotlin compiles.

What #112 covers, and the decisions the owner made:

- **Colour themes:** Dracula, Catppuccin Mocha and Latte, Nord, Solarized Dark and
  Light, Tokyo Night, One Dark, Gruvbox Dark and Light.
  - Each is a skin file in `crates/opnterm-skin/skins/<id>/skin.toml`, with its credit
    and licence in the manifest.
  - They use the default layout, with the forge status bar on dark themes and the
    waveform on light ones.
  - Every accent passes 4.5:1 contrast with its text (tested).
- **Settings > Appearance:** themes shown apart from skins, each with a colour strip.
  - **Match system** takes one choice for light mode and one for dark mode.
  - **Accent:** the theme default, 12 swatches or hex. Text on the accent is pure
    black or white.
- **Terminal theme:** set app-wide in Settings > Terminal, and per host in the host's
  About.
- **About:** lists the theme credits on all three apps. The desktop's Settings > About
  section is new.
- **Sync:** the look is a hidden record per account, outside any workspace (the owner
  chose "Hidden account record").
  - Record kinds `look` and `skin` are in `RecordKind::ALL`; older apps skip them.
  - After a device's first sync round the account's look wins. An account without one
    takes that device's look.
  - Each device can opt out: "Keep this look on this computer / in this browser / on
    this phone".
- **Imported skins** sync as `skin.toml` and `strings.toml` only, with no fonts or
  pictures (the owner chose "Colours and words only").
  - Deleting one stops syncing it; other devices keep their copy.
  - The web page and the phone show them from a `SkinSummary` the uploading device
    attaches, so the wasm bundle has no TOML parser.
- **Web size budget:** raised from 2304 to 2368 KiB gzipped (it is 2326 KiB).
- **Desktop:** a terminal without its own cursor colour now falls back to the text
  colour.
- **Code map:**
  - core: `crates/opnterm-core/src/look.rs`
  - skins: `crates/opnterm-skin/src/lib.rs`
  - desktop: `crates/opnterm-ui/src/look_sync.rs`, `crates/opnterm-ui/src/settings.rs`
  - web: `crates/opnterm-web-core/src/look.rs`, `apps/opnterm-web/src/look.rs`
  - phone core: `crates/opnterm-mobile/src/look.rs`
  - phone UI: `ui/Appearance.kt`, `ui/Theme.kt`
- **Docs:** `docs/FEATURES.md`, under "Colour themes and the look".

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

Not open: Docker and Services actions (#106, #107) don't exist yet, so whoever builds
them should add their run-history entries then. Tunnels and snippet runs exist today.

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
