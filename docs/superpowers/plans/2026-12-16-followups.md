<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Follow-ups before 0.6.0 Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Close the small items the page 2 review left open, which Sean approved
2026-12-16. Leave out the Touch ID items that need a signed build: the review's minor 3
(changed fingerprint set) and minor 5 (prompt reason). Sean is not signing the app yet.

**Background:** Page 2 fixed #127 for changes made on the host itself. When a host is kept
on the server (level-2 server sessions), the server keeps its own copy of the host's
`metrics` flag and `ignore_mounts`. That copy is updated by
`PUT /v1/server-sessions/stored/{host}/scope` (`level2::set_scope`). Today only these push
it:
- the desktop Dashboard row menu;
- the desktop host editor save;
- the web host editor save.

## Global Constraints

- Commit to `main` as the repo owner (see `CLAUDE.md`), with conventional messages and no
  Claude trailers. `cargo fmt --check`, workspace clippy with `-D warnings`, and the tests
  must pass.
- The scope push must be fire-and-forget. A failure (offline, or an old server answering
  404 or 405) is logged and retried at the next level-2 start, exactly as today. It never
  blocks a save or shows an error wall.

## Review Focus

1. Metrics turned off on a folder, or in Host defaults, reaches the server for every kept
   host that inherits it. A host that overrides it is not pushed.
2. A metrics or ignore-list change made on the phone reaches the server.
3. The server refuses an ignore list longer than 64 entries or with an entry longer than
   4096 bytes, with a 400 and a clear message.

---

### Task 1: Push the scope from every place it can change

**Files:**
- Modify:
  - `crates/opnterm-ui/src/folder_panel.rs` and the desktop Host defaults save
    (`crates/opnterm-ui/src/host_editor.rs` `save_defaults`);
  - the web folder settings and Host defaults saves (`apps/opnterm-web/src/editors.rs`);
  - the phone host editor, folder and Host defaults saves (`crates/opnterm-mobile`).
- Create: a shared helper in `opnterm-state` (desktop) or `opnterm-core` (pure). Given a
  workspace snapshot before and after a save, it returns the kept hosts whose effective
  `metrics` or `ignore_mounts` changed (resolved through `inherit`).
- Test: the helper (folder change, Host defaults change, host override not pushed).

**Steps:**
- [ ] Write the helper test first. Then call `set_scope` for each host it returns, on all
  three clients.
- [ ] Commit: `fix: metrics off and ignored disks reach the server from folders, Host defaults and the phone`.

### Task 2: The small review notes

These are the page 2 review's "minor" items. Locally the review is at
`.superpowers/sdd/2026-12-14-page2-dashboard/final-review.md`; that folder is not in git,
so everything needed is here.

1. **Stale Touch ID item after other password changes.**
   - `crates/opnterm-ui/src/account_dialogs.rs:~194` (the server account's password
     change) and the local sibling workspaces that `AppData::set_vault_header` re-keys
     together (`appdata.rs:~1110-1129`) don't forget the saved biometric item.
   - Call the same `forget` the local password change uses.
2. **The keychain is read on every Settings render.**
   - `touch_id_rows` (`crates/opnterm-ui/src/settings.rs`) calls `biometric::has()` per
     workspace on every render.
   - Cache it: refresh on open and after the switch. Also refresh the Dashboard's
     `touch_id_available` when the switch is turned off.
3. **The Touch ID fallbacks are silent.**
   - When Touch ID fails and the dialog falls back to the password (`touch_id_failed`,
     and the `WrongPassword if via_touch_id` arm in `vault_dialogs.rs`), show one line:
     "Touch ID needs your password again."
4. **Plan wording (docs only).**
   - In `docs/superpowers/plans/2026-12-14-page2-dashboard.md`, change the definition of
     "metrics off" to the Collect metrics setting (`settings.metrics`).
   - Not `Features.metrics`, which only picks the phone's Host Metrics list.
5. **Unused function.**
   - Remove `inherit::metrics_on` (`crates/opnterm-core/src/inherit.rs`), which has no
     production caller and ignores workspace defaults, and its test.
6. **Cap the server's stored ignore list.**
   - Server side (`apps/opnterm-server/src/sessions/stored.rs:~121`): at most 64 entries
     of at most 4096 bytes each, else 400. Add a test.
7. **Disk-type ignore entries.**
   - The probe runs `df -P -k` without `-T`, so an entry like `squashfs` matches nothing
     yet.
   - Say so in the host editor's Ignore mounts help text on all three clients ("Mount
     paths, like /rom. Disk types aren't matched yet."). The text should come from
     shared `opnterm_core::host_editor` if that's where the help lives.

- [ ] Do 1–7, with tests where code changes.
- [ ] Commit: `fix: page 2 review notes: Touch ID housekeeping, ignore-list limits, help text`.

### Task 3: Review and CI

- [ ] One review with the top model over both commits, then push and wait for CI to go
  green.
