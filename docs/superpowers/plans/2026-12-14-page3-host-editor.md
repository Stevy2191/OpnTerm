<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Page 3 (Host editor) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Rebuild the host editor on the desktop, the web and Android with seven sections:
Connection, Look & features, Terminal, Monitoring, Forwarding, Routing, Security. Each
section has rows, inline "from X" inheritance and search. Add the new synced host settings
from the spec, and make each one actually change how OpnTerm behaves.

**Architecture:**
- The new settings are fields on the synced `HostSettings` / `HostSettingsRecord` in
  `opnterm-core`. They are resolved by `inherit::resolve` (host, then folder, then
  workspace Host defaults, then the app default).
- The editor's structure lives in a new `opnterm_core::host_editor` module, because the
  web links `opnterm-core` but not `opnterm-state`. That structure is the sections, rows,
  labels, help text, "from X" text, search and the phone summary lines. The desktop, the
  web (through `opnterm-web-core`) and Android (through `opnterm-mobile`) all draw from it,
  so no client keeps its own copy.
- Behaviour lands where each setting acts: `opnterm-ssh` / `opnterm-connect` for SSH
  options, the terminal tab code for reconnect, exit, startup snippet, su fill, history
  and quick actions, and `opnterm-metrics` plus the server's monitor for the Monitoring
  section.

**Tech Stack:** Rust workspace (GPUI desktop, Leptos/wasm web, UniFFI + Jetpack Compose
Android), russh.

**Spec:** `docs/superpowers/specs/2026-12-13-pages2-6-layout-design.md`, sections "Page
3: Host editor", "Sync rule" and "Left to the builder". The mockups are in
`docs/superpowers/mockups/page3/`:
- HostEditor (Connection)
- HostEditorLook
- HostEditorTerminal
- HostEditorMonitoring
- HostEditorForwarding
- HostEditorRouting
- HostEditorSecurity
- PhoneHostEditor
- PhoneHostEditorMonitoring

## Global Constraints

- **Themes do not change.** New UI uses skin tokens and existing variants only, never hex
  colours in code. Every existing host-editor feature keeps working. Nothing is removed;
  it only moves into a section.
- **Every new setting is synced.** It goes on `HostSettings` and round-trips through
  `HostSettingsRecord`. Older records without the field read as Inherit, or as the empty
  default for host-only lists. The sync merge keeps it. No new setting lives in an app's
  local store.
- **Never add a variant to an existing synced enum.** An older client would fail to parse
  the record. "Sign in with SSH agent" is a new field, `use_agent: Inheritable<bool>`,
  not a `CredentialChoice` variant.
- **Inheritance is resolved only in `opnterm-core::inherit`.** Each new inheritable field
  gets an `InheritField` variant, a line in `resolve`, and a line in `clear_override`.
  Host-only fields are `quick_actions`, `env` and `watch_paths`; folders do not pass them
  down.
- **Parity:** one shared fixture workspace (host, two nested folders, workspace defaults,
  with the folder sudo-fill case) is resolved through the desktop path
  (`opnterm-state`), the mobile path (`opnterm-mobile`) and `opnterm-web-core`. The
  effective settings must be equal field by field.
- **Copy, verbatim:**
  - section names "Connection", "Look & features", "Terminal", "Monitoring",
    "Forwarding", "Routing", "Security"
  - the inherited value as "from <folder name>", "from Host defaults" or "from app
    default"
  - the dropdown item "Use inherited"
  - "Search settings"
  - the footer buttons "Test connection", "Cancel", "Save"
  - "When the connection drops": "Show Reconnect" / "Reconnect on its own"
  - "When the shell exits": "Close the tab" / "Keep the tab (Enter reconnects)"
  - the legacy algorithm tag "Insecure"
- **Sizes:** the editor modal is 900×640 on the desktop and the web, and smaller windows
  clamp it. Every content pane scrolls. On the phone, each section is a full screen.
- Commit to `main` as `Stevy2191 <sstevens117@protonmail.com>` with conventional messages
  and no Claude trailers. Every new file has an SPDX header; server files are
  AGPL-3.0-or-later. `cargo fmt --check`, workspace clippy with `-D warnings` and the
  tests must pass. Locally, GPUI crates need `--features gpui_platform/runtime_shaders`.
- Update `tests/web` and the Android `EndToEndTest` in the same task that changes the UI
  they drive. Grep them for every label you move or rename.

## Review Focus

1. **A record saved by OpnTerm 0.5 (no new fields) opens in the new editor.** It shows
   every new row as inherited, and saving without changes writes no new override.
   (Task 1 test.)
2. **A new setting is set on a folder and a host in it is opened on the phone.** The
   phone shows the same value and the same "from <folder>" as the desktop. (Task 1
   parity test, Task 2 test.)
3. **An environment variable named in a way the server refuses** (sshd `AcceptEnv`) does
   not fail the connection. It is skipped and noted once in the tab. (Task 3 test.)
4. **"Reconnect on its own" when the host is gone for good.** Retries back off (2 s, 4 s,
   8 s … capped at 60 s), stop after 10 tries, and keep the scrollback. Closing the tab
   stops them. (Task 4 test.)
5. **Search settings with a term that matches nothing** shows "No settings match" and
   leaves the section nav usable. A match inside a collapsed section opens that section.
   (Task 2 test.)

---

### Task 1: New synced host settings and parity

**Files:**
- Modify: `crates/opnterm-core/src/model.rs`, `src/inherit.rs` and `src/about.rs` (if
  `quick_actions` goes in `HostAbout`; prefer `HostSettings`).
- Modify: `crates/opnterm-state/src/folder_settings.rs` (`field_is_set` covers the new
  fields).
- Test: `crates/opnterm-core/tests/inherit.rs` and `tests/record.rs` (or the existing
  record tests), and the new `crates/opnterm-state/tests/parity.rs`. That parity test
  includes a dev-dependency use of `opnterm-mobile` and `opnterm-web-core`, if their
  crate types allow it. Otherwise put one fixture JSON in `crates/opnterm-core/tests/fixtures/parity.json`
  with a test in each crate asserting the same expected JSON.

**Interfaces (Produces), new `HostSettings` fields. Inheritable unless marked host-only:**
- `keepalive_max_misses: Inheritable<u32>`, app default 3.
- `agent_forwarding: Inheritable<bool>`, default false.
- `use_agent: Inheritable<bool>`, default false. Sign in with the SSH agent before the
  credential.
- `env: Vec<(String, String)>`, host-only.
- `command_history: Inheritable<bool>`, default true.
- `on_drop: Inheritable<OnDrop>` with `enum OnDrop { ShowReconnect, Reconnect }`,
  default ShowReconnect.
- `on_exit: Inheritable<OnExit>` with `enum OnExit { CloseTab, KeepTab }`, default
  CloseTab.
- `startup_snippet: Inheritable<Option<SnippetId>>`, default None.
- `su_autofill: Inheritable<bool>`, default false.
- `quick_actions: Vec<QuickAction>`, host-only, with
  `struct QuickAction { label: String, command: String }`.
- `status_check_secs: Inheritable<Option<u32>>`, default None (off). Allowed values are
  30, 60, 300, 900 and 3600.
- `main_mount: Inheritable<Option<String>>`, default None (the fullest mount).
- `watch_paths: Vec<String>`, host-only.
- `container_alerts: Inheritable<bool>`, default true.
- `job_alerts: Inheritable<bool>`, default false. Page 6 uses it; this page only stores
  and edits it.
- The matching `InheritField` variants, `EffectiveSettings` fields and `clear_override`
  arms. `ignore_mounts` (from page 2) also gets `InheritField::IgnoreMounts`.

- [ ] **Step 1: Write failing tests.**
  - `old_record_reads_new_fields_as_inherit`: a page 2 era record JSON gives every new
    inheritable field `Inherit`, empty host-only lists, and re-serialises without the new
    keys' overrides.
  - `new_fields_round_trip`: set every field and check that record → settings → record
    is equal.
  - `new_fields_inherit_folder_then_defaults`: for each inheritable field, a folder value
    beats a workspace default, and a host value beats both. Write it as one table-driven
    test.
  - `host_only_lists_do_not_inherit`: `env`, `quick_actions` and `watch_paths` on a
    folder do not reach the host.
  - `merge_keeps_new_fields`: an older device's record (missing the keys) merged with a
    newer one keeps the newer values.
  - Parity: `the_three_paths_resolve_alike` on the fixture, including the folder
    sudo-fill case.
- [ ] **Step 2:** Run `cargo test -p opnterm-core -p opnterm-state`. It FAILS to compile.
- [ ] **Step 3:** Implement. Use serde `default` on every new field. `OnDrop` and `OnExit`
  serialise as snake_case strings.
- [ ] **Step 4:** PASS. Run workspace fmt, clippy and test.
- [ ] **Step 5:** Commit `feat: new synced host settings for the host editor`.

### Task 2: Shared editor model (sections, rows, inheritance text, search)

**Files:**
- Create: `crates/opnterm-core/src/host_editor.rs` (and register it in `lib.rs`).
- Modify: `crates/opnterm-mobile/src/host_sections.rs`, so it is built from the new
  model and the UniFFI types follow it.
- Modify: `crates/opnterm-web-core` (re-export or thin wrapper).
- Test: `crates/opnterm-core/tests/host_editor.rs`.

**Interfaces (Produces):**
- `enum Section { Connection, Look, Terminal, Monitoring, Forwarding, Routing, Security }`,
  with `ALL` and `label()`.
- `struct Row { id: RowId, section: Section, label: &'static str, help: &'static str, field: Option<InheritField> }`.
- `fn rows() -> &'static [Row]`: every row of every section, in the mockups' order.
- `fn from_text(source: &Source, folders: &[Folder]) -> String`, giving
  "from <folder name>", "from Host defaults" or "from app default". Reuse
  `inherit::source_label` where it already says this.
- `fn search(term: &str) -> Vec<RowId>`: case-insensitive over label and help. An empty
  term gives everything.
- `fn section_summary(section, host, eff: &EffectiveSettings, …) -> String`: the phone's
  one-line summary, for example "SSH · admin@10.0.4.21 · key 'lab'" or "Metrics on ·
  ignores /rom".

- [ ] **Step 1: Write failing tests.**
  - `every_inherit_field_has_a_row`: each `InheritField` appears in exactly one row.
  - `search_matches_label_and_help`: "keep" finds the keepalive rows and "Keep the tab".
    "zzz" finds nothing.
  - `from_text_names_the_folder`.
  - `summaries_for_fixture`: give the expected strings for the Task 1 fixture host.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** PASS, then fmt and clippy.
- [ ] **Step 5:** Commit `feat: shared host editor sections and rows`.

### Task 3: SSH options take effect

**Files:**
- Modify: `crates/opnterm-ssh/src/` (session setup, `agent.rs` and `auth.rs`) and
  `crates/opnterm-connect` (where effective settings become connect options).
- Test: the crate's existing tests against the compose `sshd-modern` fixture, if the
  suite uses it (follow `tests/fixtures/compose.yml`). Otherwise use unit tests on the
  option mapping.

**Interfaces:**
- Consumes the Task 1 fields `keepalive_secs`, `keepalive_max_misses`,
  `agent_forwarding`, `use_agent` and `env`.

- [ ] **Step 1: Write failing tests.**
  - `keepalive_options_map`: secs and misses reach the russh config.
  - `env_refused_is_skipped`: a `set_env` failure produces a notice "Server refused
    environment variable NAME", not an error.
  - `agent_first_then_credential`: with `use_agent`, auth tries agent identities, then
    the saved credential.
  - `agent_forwarding_requested_only_when_on`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. Agent forwarding answers the server's
  agent channel from the local `SSH_AUTH_SOCK`. On a phone or the web there is no local
  agent: the toggle shows but says "Needs an SSH agent on this device".
- [ ] **Step 4:** PASS, then workspace checks. **Step 5:** Commit `feat: keepalive misses, agent sign-in, agent forwarding and environment for SSH hosts`.

### Task 4: Terminal behaviours

**Files:**
- Modify: the desktop terminal tab code in `crates/opnterm-ui` (find it from
  `log_session` / `sudo_autofill` usage) and `crates/opnterm-core` tab state if the
  reconnect state is shared.
- Modify: Android `TerminalScreen.kt` and `opnterm-mobile` session code, for the same
  behaviours where the phone has a terminal.
- Test: unit tests in `opnterm-core` for the pure parts.

**Interfaces:**
- Produces `pub fn reconnect_delays() -> impl Iterator<Item = Duration>` in
  `opnterm-core`: 2, 4, 8, 16, 32, 60, 60, 60, 60, 60 seconds, then the iterator ends.

- [ ] **Step 1: Write failing tests.**
  - `reconnect_backoff_sequence`.
  - `keep_tab_enter_reconnects`: the tab state on exit with KeepTab shows "Session ended.
    Press Enter to reconnect", and Enter triggers reconnect.
  - `startup_snippet_sent_once_after_prompt`: the snippet is sent once per connection,
    not on reconnect within the same tab.
  - `su_fill_offers_password_at_su_prompt` (mirror the sudo-fill matcher with `su`'s
    "Password:" after an `su` command).
  - `history_off_records_nothing`.
- [ ] **Step 2:** FAIL. **Step 3: Implement.**
  - Quick actions show as a small button strip at the top right of the terminal pane,
    using the page 1 pane-header style, and as chips on the host card. Clicking one sends
    the command and Enter.
  - Command history is the existing per-host history, if there is one. Otherwise it is a
    per-host list of entered lines kept in the synced workspace. Check what exists first,
    and say in the report which applied.
- [ ] **Step 4:** PASS. Build the mac app. Compile Android (JDK 17; download Temurin 17
  into a scratch directory if it's missing, and say so).
- [ ] **Step 5:** Commit `feat: reconnect, keep tab, startup snippet, su fill, history and quick actions`.

### Task 5: Monitoring section takes effect

**Files:**
- Modify: `crates/opnterm-metrics` (`probe.rs`: watch paths and `df -P -k -T` with a
  fallback to `-P -k` when `-T` fails; `attention.rs`: `AlertScope` gains
  `containers: bool` and `main_mount`).
- Modify: `crates/opnterm-state/src/dashboard.rs` (DISK ring uses `main_mount` when it is
  set).
- Modify: `apps/opnterm-server/src/sessions/monitor.rs` (status-check interval).
- Modify: the scope handoff from page 2 (`PUT …/stored/{host}/scope` and `ScopeRequest`
  get the new optional fields; old clients keep working).
- Test: metrics and server tests.

- [ ] **Step 1: Write failing tests.**
  - `df_t_fallback`: the probe output without a type column still parses.
  - `fs_type_ignore_now_matches`: `squashfs` from `df -T` is ignored.
  - `containers_off_no_container_alerts`.
  - `main_mount_drives_disk_ring`.
  - `watch_path_reported`: a watched path's usage appears in the sample.
  - `status_interval_respected` (server monitor schedules the host at its interval).
  - `scope_request_old_body_ok`.
- [ ] **Step 2:** FAIL. **Step 3:** Implement. **Step 4:** PASS, then workspace checks.
- [ ] **Step 5:** Commit `feat: monitoring settings: main disk, watched paths, container alerts, status interval, typed mounts`.

### Task 6: Desktop host editor

**Files:**
- Modify: `crates/opnterm-ui/src/host_editor.rs` and `host_editor/about.rs`. Split the new
  sections into `host_editor/<section>.rs` files so no file grows.
- Modify: the folder and workspace defaults editors that reuse these rows.

- [ ] **Step 1:** A failing test for a pure helper `fn modal_size(window: Size) -> Size`
  (900×640, clamped to the window minus a 24 px margin each side).
- [ ] **Step 2:** Build it to match the mockups.
  - Left nav from `Section::ALL`, with search at the top driven by
    `host_editor::search`.
  - Each row has label and help on the left and the control on the right. An inherited
    value is a compact dropdown showing "from X", with "Use inherited" as its last item.
  - Feature toggles are the page 1 icon chips (lit or dashed).
  - Forwarding is one row per forward with its own switch.
  - Security has the fingerprint and "Forget key", legacy algorithms tagged "Insecure",
    and the algorithm lists as "Use defaults" / "Override".
  - The footer has "Test connection" with an inline result, then "Cancel" and "Save".
  - Every pane scrolls.
- [ ] **Step 3:** Build the mac app, then fmt, clippy and `cargo test -p opnterm-ui`.
  List the things that need an on-screen look.
- [ ] **Step 4:** Commit `feat: host editor with sections, search and inline inheritance on the desktop`.

### Task 7: Web host editor

**Files:**
- Modify: `apps/opnterm-web/src/editors.rs` (split the host editor into
  `apps/opnterm-web/src/host_editor/*.rs`) and `static/style.css`.
- Modify: every `tests/web/*.py` that drives the host editor. Find them with
  `grep -ln "editor\|Save\|host-edit" tests/web/*.py`.

- [ ] **Step 1:** Mirror Task 6 from the shared model. The web has no Test connection
  if it can't reach hosts directly; in that case Test goes through the server session
  route that already exists, or the button is hidden. Check first.
- [ ] **Step 2:** Update the web tests for the moved fields. Add one test that saves an
  `on_exit` = KeepTab override and reopens the editor to see it.
- [ ] **Step 3:** wasm check with no warnings, `build.sh` within the size budget (raise
  it only with a ledger ruling), and `py_compile`.
- [ ] **Step 4:** Commit `feat: host editor with sections on the web`.

### Task 8: Android host editor

**Files:**
- Modify: `HostEditor.kt`, `HostSections.kt` and `HostLook.kt`. Create
  `HostEditorSection.kt` for the per-section screen.
- Modify: `crates/opnterm-mobile` (UniFFI for the rows and summaries from Task 2), and
  `EndToEndTest.kt`.

- [ ] **Step 1:** The section list screen: the seven sections with Task 2's summaries,
  "Search settings" at the top, Save in the top bar, and "Test connection" at the
  bottom. Tapping a section opens a screen with stacked rows and full-size switches. An
  inherited value shows "from X" with "Use inherited".
- [ ] **Step 2:** Run `crates/opnterm-mobile` tests for the new UniFFI calls, including
  the folder sudo-fill parity case through the mobile path.
- [ ] **Step 3:** `EndToEndTest` opens a host, goes into Terminal, sets "Keep the tab",
  saves and reopens. Compile with `:app:compileDebugKotlin :app:compileDebugAndroidTestKotlin`
  (JDK 17).
- [ ] **Step 4:** Commit `feat: phone host editor with sections`.
