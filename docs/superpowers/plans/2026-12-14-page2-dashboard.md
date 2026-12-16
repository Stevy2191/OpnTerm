<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Page 2 (Dashboard) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Make Blocks (host cards with CPU, MEM and DISK rings) the default Dashboard on the
desktop, the web and Android. Add a View menu, an "attention first" view and a calm locked
state with Touch ID. Stop hosts with metrics off, and ignored mounts, from raising alerts
(#127).

**Architecture:** The rules live in shared Rust:
- the alert rule in `opnterm-metrics::attention`;
- the card, view and summary model in `opnterm-state::dashboard`;
- the synced `ignore_mounts` host setting in `opnterm-core`, resolved through `inherit`.

Each client draws what the model says: the desktop (`crates/opnterm-ui/src/dashboard.rs`),
the web (`apps/opnterm-web/src/dashboard.rs`) and Android (through a new `opnterm-mobile`
call that builds the same model from the server's metrics). Touch ID (#126) comes last
because it is the riskiest piece.

**Tech Stack:** Rust workspace (GPUI desktop, Leptos/wasm web, UniFFI + Jetpack Compose
Android), macOS Security framework for Touch ID.

**Spec:** `docs/superpowers/specs/2026-12-13-pages2-6-layout-design.md`, section "Page 2:
Dashboard", the "Sync rule", and the "Skins" rule for new UI. Mockups, which the controller
copies into the plan workspace as `mockups/`:
- DesktopDashboardBlocks
- DesktopDashboardView
- DesktopDashboardAttention
- DesktopDashboardLocked
- PhoneDashboard

## Global Constraints

- Themes do not change. New UI uses skin tokens and existing variants only; there are no
  hex colours in code. Cards and panels draw their edge with `border`, never with
  `bg.panel`.
- Every existing Dashboard feature keeps working: List (table) view, filter box, All /
  Needs attention chips, grouping, sorting, folds, Compact, recent activity, row menus,
  and the offline and "Last known" rules.
- The Dashboard view choice (Blocks / List / Attention first) is an app preference, kept
  **per device**, under the key `view` in the `dashboard` settings object (desktop and
  Android) or in browser storage (web).
- `ignore_mounts` is a **synced** host setting. It is inherited host, then folder, then
  workspace defaults. It is resolved in `opnterm-core::inherit`, never in an app.
- A host with metrics off (the Collect metrics setting, `settings.metrics == false` after resolving; not `Features.metrics`, which only picks the phone's Host Metrics list) is checked
  for up/down only. It raises no CPU, memory, disk or container alert anywhere: desktop,
  web, the server's monitor, or the Android server card.
- Copy, verbatim:
  - "Not answering" for a down host;
  - "Docker N" (no wrap);
  - View menu labels "Group by", "Sort by", "Compact rows", "Start groups collapsed",
    "Collapse all", "Expand all", "Columns…";
  - views "Blocks", "List", "Attention first";
  - locked title "<Workspace> is locked";
  - locked body "Unlock it to see its hosts, metrics and alerts. This Mac's local shell
    works without unlocking." (the web and Android drop the second sentence);
  - buttons "Unlock", "Use Touch ID" (Android: "Use fingerprint"), "Switch workspace".
- Commit to `main` as `Stevy2191 <sstevens117@protonmail.com>` with conventional messages
  and no Claude trailers. Every new file carries the SPDX header (the server's are
  AGPL-3.0-or-later). `cargo fmt --check`, workspace clippy with `-D warnings`, and the
  tests must pass. Locally, GPUI crates need `--features gpui_platform/runtime_shaders`.
- Update the web browser tests (`tests/web`) and the Android `EndToEndTest` in the same
  task that changes the UI they drive.

## Review Focus

1. **A user whose saved web layout was "Cards" or "Table"** gets Blocks or List, not an
   error or an empty page. (Task 2 test; Task 4 reads the old key.)
2. **A host with metrics off that has an old stored sample of 100 % disk** shows no alert
   and is not counted in "need attention". Any alert it already had clears on the next
   build. (Task 1 test.)
3. **An ignore entry with a trailing slash, or a different case for an fs type**
   (`/rom/`, `SquashFS`) still matches. A path entry never matches a longer sibling
   (`/rom` does not hide `/romdata`). (Task 1 test.)
4. **A host with no metrics yet** shows empty rings marked "—", not 0 %. (Task 2 test.)
5. **Touch ID is enrolled, then the Mac's fingerprints change.** The button disappears,
   the password still works, and nothing crashes. (Task 6 test of the stored-item check.)

---

### Task 1: Alerts follow metrics off and ignored mounts (#127)

**Files:**
- Modify: `crates/opnterm-metrics/src/attention.rs` and `src/probe.rs` (add the optional
  `fs_type` to `Disk`, serde default, filled where the probe already parses it).
- Modify: `crates/opnterm-core/src/model.rs` (add
  `ignore_mounts: Inheritable<Vec<String>>` to `HostSettings` and `HostSettingsRecord`)
  and `crates/opnterm-core/src/inherit.rs`.
- Modify every caller of `attention(…)`:
  - `crates/opnterm-state/src/dashboard.rs` (`build_from_history`);
  - `apps/opnterm-server/src/sessions/monitor.rs`;
  - plus any other caller that `grep -rn "attention(" --include=*.rs` finds.
- Test: `crates/opnterm-metrics/tests/attention.rs` (or the crate's existing attention
  tests) and `crates/opnterm-core/tests/inherit.rs`.

**Interfaces:**
- Produces:
  - `pub struct AlertScope<'a> { pub probe: bool, pub ignore_mounts: &'a [String] }` with
    `AlertScope::ALL` (probe on, nothing ignored).
  - `pub fn attention_in(sample, history, now_ms, scope: &AlertScope) -> Vec<Attention>`.
    The old `attention` becomes `attention_in(.., &AlertScope::ALL)`.
  - `pub fn mount_ignored(mount: &str, fs_type: Option<&str>, ignore: &[String]) -> bool`.
  - `inherit::ignore_mounts(host: &Host, folders: &[Folder], defaults: &HostSettings) -> Vec<String>`.
  - `inherit::metrics_on(host, folders) -> bool`, which resolves the Collect metrics setting
    (`settings.metrics`). (Removed later: `inherit::monitor_scope` resolves it, with the rest.)

- [ ] **Step 1: Write failing tests.**
  - `metrics_off_raises_only_reachability`: an Up sample at 100 % disk, 95 % memory and
    CPU high for 5 minutes, with scope `probe: false`. Expect `[]`. With the sample Down
    twice, expect `[Down]`.
  - `ignored_mount_never_alerts`: disks `/rom` 100 % and `/data` 96 %, ignoring
    `["/rom/"]`. Expect only `DiskHigh{mount:"/data",percent:96,critical:true}`.
  - `ignore_matches_fs_type_case_insensitively`: `fs_type` `"squashfs"` with ignore
    `["SquashFS"]` is ignored.
  - `path_entry_is_not_a_prefix_of_siblings`: `mount_ignored("/romdata", None, &["/rom".into()]) == false`
    and `mount_ignored("/rom/sub", None, &["/rom".into()]) == true`.
  - In `inherit` tests, `ignore_mounts_inherit_host_folder_defaults`: host Inherit, folder
    Set `["/rom"]`, defaults Set `["/boot"]` gives `["/rom"]`. With everything Inherit and
    defaults Set, it gives `["/boot"]`.
- [ ] **Step 2:** `cargo test -p opnterm-metrics -p opnterm-core` must FAIL to compile
  (the items are missing).
- [ ] **Step 3:** Implement. Rules:
  - An entry starting with `/` is a path. It matches the mount exactly, or as a parent
    directory, after trimming trailing slashes.
  - Any other entry is an fs type, compared ignoring case.
  - `HostSettingsRecord` round-trips the new field. Older records without it read as
    Inherit, and the sync merge keeps it.
  - Each caller builds its `AlertScope` from the resolved host settings. The server's
    monitor has the host only as the client handed it over. Find how the client tells the
    server per-host monitoring settings (search `monitoring_off`, `not_checking` and the
    handoff in `opnterm-proto`), and carry metrics-on plus the ignore list the same way,
    as an optional field so old clients keep working.
- [ ] **Step 4:** The tests PASS. Run the workspace fmt, clippy and test.
- [ ] **Step 5:** Commit `fix: hosts with metrics off or ignored mounts raise no alerts (#127)`.

### Task 2: Dashboard model: views, cards, attention first, summary line, View menu

**Files:**
- Modify: `crates/opnterm-state/src/dashboard.rs`.
- Test: `crates/opnterm-state/tests/dashboard.rs` (existing, extend).

**Interfaces:**
- Consumes: `HostRow`, `DashboardModel`, `DashboardPrefs`, `HostSort`, `Grouping`, `Folds`;
  `opnterm_core::main_layout::{card_actions, HostAction}` from page 1.
- Produces:
  - `pub enum DashboardView { Blocks, List, Attention }` with `ALL`, `label()`, `key()`
    and `from_key()`. Keys are `"blocks"`, `"list"`, `"attention"`; the default is Blocks.
    `from_key` also accepts the web's old `"cards"` (gives Blocks) and `"table"` (gives
    List).
  - `DashboardPrefs.view: DashboardView`, read and written as `view` in `from_json` and
    `to_json`.
  - `pub struct Ring { pub label: &'static str, pub percent: Option<u8> }`. The labels are
    `"CPU"`, `"MEM"`, `"DISK"`. DISK uses the fullest mount (`disk_worst`).
  - `pub struct HostCard { pub host: HostId, pub name: String, pub address: String,
    pub rings: [Ring; 3], pub status_text: String, pub attention: bool,
    pub docker_text: Option<String>, pub uptime_text: Option<String>,
    pub actions: Vec<HostAction> }`.
  - `pub fn host_card(row: &HostRow, actions: Vec<HostAction>) -> HostCard`.
  - `pub fn attention_first(model: &DashboardModel) -> (Vec<HostRow>, Vec<HostGroup>)`:
    the hosts that need attention, most urgent first, then the rest grouped as the model
    groups them, without those hosts.
  - `pub fn summary_line(s: &Summary, since: Option<Duration>) -> String`.
  - `pub enum ViewMenuItem { View(DashboardView), Group(Grouping), Sort(HostSort),
    Compact(bool), StartCollapsed(bool), CollapseAll, ExpandAll, Columns }` and
    `pub fn view_menu(prefs: &DashboardPrefs) -> Vec<(ViewMenuItem, bool /*checked*/)>`.
    The items come in the order of the View menu labels in Global Constraints, with the
    three views first.

- [ ] **Step 1: Write failing tests.**
  - `view_keys_round_trip_and_read_old_web_values`: for every view,
    `from_key(key()) == v`. `from_key("cards") == Blocks`, `from_key("table") == List`,
    and `from_key("x") == Blocks`.
  - `prefs_keep_view`: `to_json` then `from_json` keeps `List`, and a missing key gives
    Blocks.
  - `card_rings_and_texts`:
    - A row at cpu 12.7, mem 23 %, worst disk `("/",42)` and docker `(2,2)` gives rings
      `[12,23,42]`, `docker_text == Some("Docker 2")` and `status_text == "Up"`.
    - A Down row gives `status_text == "Not answering"`.
    - A row with no metrics gives every ring at `percent == None`.
  - `attention_first_moves_hosts_out_of_groups`: two hosts need attention and three are
    fine. The first list has the two, the groups hold only the three, and the order
    follows `HostSort::Status`.
  - `summary_line_text`: 16 total, 14 online, 4 attention, since 12 s gives
    `"14 / 16 hosts online · 4 need attention · 12 s since last update"`.
  - `view_menu_marks_current`: the current view, group and sort are checked, and the item
    order matches.
- [ ] **Step 2:** Run `cargo test -p opnterm-state --test dashboard`. Expect FAIL.
- [ ] **Step 3:** Implement. `docker_text` is "Docker N", where N is the containers that
  are up. Rounding floors, as `attention` does.
- [ ] **Step 4:** PASS. Run fmt and clippy.
- [ ] **Step 5:** Commit `feat: dashboard views, host cards and the View menu in the shared model`.

### Task 3: Desktop Dashboard: Blocks, View menu, Attention first, locked

**Files:**
- Modify: `crates/opnterm-ui/src/dashboard.rs`. Put the new card drawing in a new file,
  `crates/opnterm-ui/src/dashboard_cards.rs`, so `dashboard.rs` does not grow past its
  current size.
- Modify: `crates/opnterm-ui/src/lib.rs`.

**Interfaces:**
- Consumes: everything Task 2 produces, and `card_actions` from page 1.
- Produces: `DashboardEvent::UseTouchId`, emitted by the locked state's button (Task 6
  handles it). The button shows only when `touch_id_available` is true, a field the shell
  sets (false until Task 6).

- [ ] **Step 1:** Write a failing test in `crates/opnterm-ui` (the crate's existing
  `#[cfg(test)]` pattern) for a pure helper
  `fn card_columns(width: f32) -> usize` (`width / 240` floored, clamped to 1..=6), with
  cases 230→1, 500→2 and 2000→6.
- [ ] **Step 2: Build the screens to match the mockups.**
  - **Summary line:** one line in place of the four summary cards. The Sync card goes.
  - **Toolbar:** the toolbar holds the filter box, the All N / Needs attention N chips,
    List and Blocks toggles, and a "View: …" button that opens the View menu.
  - **Blocks:**
    - group headers, then a grid of `HostCard`s;
    - each card shows the name, the address, a ⋯ menu (the existing row menu), and three
      rings drawn with the `meter` colour, which falls back to `accent` (page 1 has no
      `meter` token yet, so use `accent`);
    - the status pill uses the existing badge colours;
    - "Docker N" does not wrap, and uptime shows;
    - the page 1 icon buttons come from `actions`;
    - a card that needs attention gets a coloured left edge.
  - **List:** the existing table, unchanged.
  - **Attention first:**
    - the top section, "N hosts need attention", lists those hosts with the reason and
      the value ("Last seen …" for down hosts);
    - then compact groups with small CPU/MEM/DSK bars;
    - then Recent activity.
  - **Locked:** the centred panel from DesktopDashboardLocked, with "Unlock" (the existing
    unlock dialog) and "Switch workspace" (the page 1 workspace picker).
- [ ] **Step 3:** Run `cargo build -p opnterm-mac --features "$OPN_FEAT"`, then fmt,
  clippy and `cargo test -p opnterm-ui`.
- [ ] **Step 4:** Commit `feat: blocks dashboard, view menu and attention view on the desktop`.

### Task 4: Web Dashboard: same views

**Files:**
- Modify: `apps/opnterm-web/src/dashboard.rs` and `apps/opnterm-web/static/style.css`.
- Modify: the `tests/web` scripts that drive the Dashboard. Find them with
  `grep -ln "dashboard\|host-cards\|Cards\|Table" tests/web/*.py`.

**Interfaces:**
- Consumes: everything Task 2 produces. Reads the old `opnterm.dashboard-layout` value
  through `DashboardView::from_key` and from then on writes the new key `view`.

- [ ] **Step 1: Mirror Task 3.**
  - Rename Cards to Blocks and Table to List.
  - Add rings (CSS conic or SVG, using skin variables only), the summary line, the View
    menu, Attention first, and the locked panel. The web's existing passkey unlock, if
    the account has one, appears as "Use Touch ID"; otherwise the button is hidden.
  - Keep the hook classes the tests use (`.host-cards .host-card`, the row buttons).
- [ ] **Step 2:** Update `tests/web` for the renamed views. Add one check that
  Attention first lists a host needing attention above the groups.
- [ ] **Step 3:** Run `cargo check -p opnterm-web --target wasm32-unknown-unknown` (no
  warnings), `apps/opnterm-web/build.sh` (within the size budget) and `python3 -m
  py_compile` on the changed tests.
- [ ] **Step 4:** Commit `feat: blocks dashboard, view menu and attention view on the web`.

### Task 5: Android Dashboard

**Files:**
- Create: `crates/opnterm-mobile/src/dashboard.rs` (UniFFI) and
  `apps/opnterm-android/app/src/main/java/io/github/stevy2191/opnterm/ui/DashboardScreen.kt`.
- Modify: `crates/opnterm-mobile/src/lib.rs`, `server.rs` (the alert list now goes
  through Task 1's scope), the Android navigation (`AppRoot.kt` / `HomeScreen.kt` tab bar)
  and `EndToEndTest.kt`.
- Test: `crates/opnterm-mobile/tests/dashboard.rs`.

**Interfaces:**
- Consumes: Task 2's `build_from_history`, `host_card`, `attention_first` and
  `summary_line`; and the server's stored metrics, which `host_metrics_history` already
  reads.
- Produces: `Core::dashboard(view: String) -> Result<PhoneDashboard, MobileError>`, where
  `PhoneDashboard { summary: String, attention: Vec<PhoneAttention{host_id,name,reason}>,
  cards: Vec<PhoneCard{host_id,name,address,cpu:Option<u8>,mem:Option<u8>,disk:Option<u8>,status:String,docker:Option<String>}> }`.
  The data covers the shown workspace's hosts that a signed-in server monitors. Hosts it
  doesn't monitor get status "Not checked" and no rings.

- [ ] **Step 1:** Write the failing Rust test `dashboard_from_server_samples`. Seed a
  workspace with 2 hosts and stored samples (one at 93 % disk, one with metrics off at
  100 % disk). Expect one attention entry ("nas"), and the metrics-off host's card
  without an alert.
- [ ] **Step 2:** Implement, and confirm the test passes.
- [ ] **Step 3: Kotlin.** Build the Dashboard tab from PhoneDashboard:
  - the summary line;
  - the NEEDS ATTENTION list (tap opens the host);
  - HOSTS cards in one column with three small rings;
  - "Filter · Sort" chips;
  - Recent activity.
  The view choice is saved in `uiPrefs`. Locked shows "Use fingerprint" first (the
  existing `BiometricVault`), then the password and "Switch workspace".
- [ ] **Step 4:** `EndToEndTest` opens the Dashboard tab and checks for the summary line.
  Compile with `:app:compileDebugKotlin :app:compileDebugAndroidTestKotlin`. This needs
  JDK 17 and an off-OneDrive `--project-cache-dir`. If no JDK 17 is present, download
  Temurin 17 into the scratchpad and say so.
- [ ] **Step 5:** Commit `feat: phone dashboard with cards and needs attention`.

### Task 6: Touch ID unlock on the Mac (#126)

**Files:**
- Create: `crates/opnterm-vault/src/biometric.rs`, behind `#[cfg(target_os = "macos")]`
  with a stub on other platforms.
- Modify: `crates/opnterm-vault/Cargo.toml` (add `security-framework` with the
  access-control features, or call the Security framework through the bindings the
  workspace already has; check `cargo tree` first), the unlock dialog and Settings →
  Security in `crates/opnterm-ui`, and `crates/opnterm-ui/src/dashboard.rs`, which sets
  `touch_id_available`.

**Interfaces:**
- Produces:
  - `pub fn store(workspace: WorkspaceId, key: &Secret) -> Result<(), BioError>`. It keeps
    the vault key as a keychain item whose access control is
    `kSecAccessControlBiometryCurrentSet`.
  - `pub fn has(workspace) -> bool`.
  - `pub fn unlock(workspace, reason: &str) -> Result<Secret, BioError>`, which prompts
    for Touch ID.
  - `pub fn forget(workspace)`.
  - `BioError::{NotAvailable, Cancelled, Invalidated, Other(String)}`.

- [ ] **Step 1:** Write failing unit tests for the pure parts. The keychain service and
  account names are `io.github.stevy2191.opnterm.vault` / the workspace id. Every OS
  status code must map to the right `BioError`. `errSecItemNotFound` and an invalidated
  biometry set both give `Invalidated`, and `has()` then returns false.
- [ ] **Step 2: Implement the flow.**
  - After a password unlock, offer "Use Touch ID next time" (a checkbox in the unlock
    dialog).
  - Turning it off in Settings → Security calls `forget`.
  - On `Invalidated`, forget the item and fall back to the password silently.
  - The locked Dashboard's "Use Touch ID" calls `unlock`.
- [ ] **Step 3:** Build the mac app. An unsigned dev build may be refused keychain
  access-control items (`errSecMissingEntitlement`). In that case
  `touch_id_available` stays false and the error is logged once; nothing else changes.
  Say in the report which of these happened locally.
- [ ] **Step 4:** Run fmt, clippy and tests. Commit `feat: unlock a workspace with Touch ID on the Mac (#126)`.
