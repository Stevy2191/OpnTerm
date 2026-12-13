<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Page 1 Layout (Main Window and Terminal) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Give the terminal most of the window on the desktop app, the web UI and Android,
with thin chrome, a collapsible host drawer, card-style split panes, a layout picker and a
shared keyboard, without losing any existing feature.

**Architecture:** Every rule that more than one client needs lives in `opnterm-core`, which
the desktop (`opnterm-ui`), the web (`opnterm-web-core`, `apps/opnterm-web`) and Android
(`opnterm-mobile` over UniFFI) already share. That covers pane presets, the shared keyboard
group, which host buttons apply, the workspace menu and the key-row pages. The three clients
only draw. Chrome sizes are one set of constants, and a test checks that the web CSS uses
the same numbers.

**Tech Stack:** Rust workspace; GPUI (desktop); Leptos + xterm.js (web); Jetpack Compose +
UniFFI (Android).

**Spec:** `docs/superpowers/specs/2026-12-13-page1-layout-design.md`. Mockups are on the
canvas at https://claude.ai/artifact/2QzUPUFykZRBMMLjmvvCWo (boards Main, HostButtons,
ServicesOptions and the Phone boards).

**Later plans:** pages 2–6 and the skin changes
(`docs/superpowers/specs/2026-12-13-pages2-6-layout-design.md`) get one plan each, written
when this one has shipped. They build on the rail, drawer and pane cards from this plan.

## Global Constraints

- No skin or theme changes in this plan. Colours come from the skin's tokens (`bg.sidebar`,
  `bg.panel`, `accent`, `border`, `text`), never hex literals.
- Title bar 40px, icon rail 52px, host drawer 280px, tab row 36px, status bar 24px.
- Panes: at most 4. Each is a card with 8px corners and a 6px gap on `bg.sidebar`, plus a
  24px header showing the host name and ×. The focused pane has a 1px `accent` border and a
  `bg.panel` header.
- Every existing feature still works. Some move, none disappear. Sidebar features such as
  drag and drop, folders, Custom/A–Z, the context menu and New host move into the drawer.
- Host icons are monochrome in the theme's text colour, in this order: terminal, files,
  tmux, metrics, docker, services, tunnels, more.
- Every source file starts with `// SPDX-License-Identifier: GPL-3.0-or-later`. Kotlin uses
  the same line. Use conventional commits and push to `main`.
- Before every push: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`,
  `cargo test --workspace`.

## Review Focus

1. **Closing a pane that's in the shared keyboard group.** The group drops that pane. If
   fewer than 2 terminal panes remain, shared keyboard turns off and the reminder strip goes
   away. Typed keys must never go to a closed tab. Covered in Task 2.
2. **Applying a layout preset with 1 pane, or with 4.** With 1 pane, a preset does nothing
   and leaves the tabs alone. With 4, it rearranges the panes without dropping a tab and
   keeps the focus on the same pane. Covered in Task 1.
3. **Telnet, Serial, RDP and VNC hosts in the drawer.** They show only the buttons that work
   for them. A Telnet host shows no Files button. Covered in Task 3.
4. **A saved workspace that no longer exists, or a locked server workspace.** The switcher
   falls back to Local, or to the first workspace, without asking to unlock twice. Covered in
   Task 4.
5. **Fill sudo on a host whose sudo password is inherited from its folder.** The key shows
   (this is the folder sudo bug). Covered in Task 5 through the shared inheritance
   resolution.

---

### Task 1: Pane presets and the 4-pane limit

**Files:**
- Modify: `crates/opnterm-core/src/tabs.rs`
- Test: `crates/opnterm-state/tests/tabs.rs`

**Interfaces:**
- Produces:
  - `pub const MAX_PANES: usize = 4;`
  - `pub enum LayoutPreset { SideBySide, Stacked, Grid, OneBigRest }`, with
    `LayoutPreset::ALL: [LayoutPreset; 4]` and `fn label(self) -> &'static str`. The labels
    are "Side by side", "Stacked", "Grid" and "One big with the rest stacked".
  - `Workbench::pane_count(&self) -> usize`
  - `Workbench::can_split(&self) -> bool`
  - `Workbench::apply_preset(&mut self, preset: LayoutPreset)`
  - `split` and `split_with` return the focused pane and `None` (unchanged) once
    `pane_count() == MAX_PANES`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn split_stops_at_four_panes() {
    let mut wb = Workbench::new();
    for _ in 0..3 { let p = wb.focused(); wb.split(p, SplitDir::Horizontal); }
    assert_eq!(wb.pane_count(), 4);
    assert!(!wb.can_split());
    assert!(wb.split_with(wb.focused(), SplitDir::Vertical, TabKind::Local, "x".into()).is_none());
    assert_eq!(wb.pane_count(), 4);
}

#[test]
fn preset_keeps_every_tab_and_the_focus() {
    let mut wb = Workbench::new();
    for _ in 0..3 { let p = wb.focused(); wb.split(p, SplitDir::Horizontal); }
    let before: Vec<_> = { let mut v: Vec<_> = wb.tabs().map(|t| t.id).collect(); v.sort_by_key(|t| t.0); v };
    let focus = wb.focused();
    for p in LayoutPreset::ALL {
        wb.apply_preset(p);
        let mut after: Vec<_> = wb.tabs().map(|t| t.id).collect(); after.sort_by_key(|t| t.0);
        assert_eq!(after, before);
        assert_eq!(wb.focused(), focus);
        assert_eq!(wb.pane_count(), 4);
    }
}

#[test]
fn grid_of_four_is_two_rows_of_two() {
    let mut wb = Workbench::new();
    for _ in 0..3 { let p = wb.focused(); wb.split(p, SplitDir::Horizontal); }
    wb.apply_preset(LayoutPreset::Grid);
    let Layout::Split { dir: SplitDir::Vertical, ratio, a, b } = wb.layout() else { panic!() };
    assert_eq!(*ratio, 0.5);
    assert!(matches!(**a, Layout::Split { dir: SplitDir::Horizontal, .. }));
    assert!(matches!(**b, Layout::Split { dir: SplitDir::Horizontal, .. }));
}

#[test]
fn preset_on_one_pane_changes_nothing() {
    let mut wb = Workbench::new();
    let before = wb.layout().clone();
    wb.apply_preset(LayoutPreset::Grid);
    assert_eq!(wb.layout(), &before);
}
```

The `grid_of_four_is_two_rows_of_two` test asserts on the shape of `layout()`: the root is a
`Vertical` split at 0.5, and each child is a `Horizontal` split at 0.5. `OneBigRest` is a
`Horizontal` split at 0.6, with the focused pane on the left and the rest stacked on the
right in `Vertical` splits of equal size.

- [ ] **Step 2: Run them and see them fail**

Run: `cargo test -p opnterm-state --test tabs`
Expected: FAIL. `LayoutPreset` and `pane_count` don't exist yet.

- [ ] **Step 3: Implement it in `tabs.rs`**

`apply_preset` collects the panes in reading order (`first_pane` order) with their tabs,
then rebuilds `layout` from the preset with the same `PaneId`s. Ratios are equal splits.
Keep `focused`.

- [ ] **Step 4: Run them and see them pass**

Run: `cargo test -p opnterm-state --test tabs`. Expected: PASS.

- [ ] **Step 5: Commit**: `feat: pane layout presets and a four-pane limit`

---

### Task 2: Shared keyboard group (#122) and "Send to"

**Files:**
- Modify: `crates/opnterm-core/src/tabs.rs`, `crates/opnterm-core/src/snippets.rs`
- Test: `crates/opnterm-state/tests/snippets.rs`, `crates/opnterm-state/tests/tabs.rs`

**Interfaces:**
- Consumes: `Workbench::pane_count` (Task 1).
- Produces:
  - `Workbench::terminal_panes_shown(&self, is_terminal: &dyn Fn(TabId) -> bool) -> Vec<PaneId>`
    gives the panes whose active tab is a terminal.
  - `Workbench::shared_available(&self, is_terminal: &dyn Fn(TabId) -> bool) -> bool` is true
    when that list has 2 or more panes.
  - `Workbench::set_shared(&mut self, on: bool)` turns sharing on with every shown terminal
    pane in the group, and turns it off with an empty group.
  - `Workbench::shared_on(&self) -> bool`
  - `Workbench::toggle_shared_pane(&mut self, pane: PaneId)`
  - `Workbench::shared_panes(&self) -> Vec<PaneId>`
  - `Workbench::input_targets(&self, from: TabId) -> Vec<TabId>` gives where a typed key
    goes: just `[from]` unless sharing is on and `from`'s pane is in the group, and then
    the active tab of every pane in the group.
  - `SendTarget::Selected` is renamed `SendTarget::Shared`. It resolves to the group's
    active tabs. The ⌘-click tab selection (`toggle_selected`, `selected`) is removed. The
    shared group replaces it.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn shared_needs_two_terminal_panes() { /* one pane: shared_available false; after split: true */ }
#[test] fn typed_keys_reach_every_pane_in_the_group() {
    // 3 panes, set_shared(true), toggle_shared_pane(third) -> input_targets(tab_in_first) == [first, second] active tabs
}
#[test] fn closing_a_shared_pane_leaves_the_group() {
    // 2 panes shared; close the second's only tab -> shared_on() == false, input_targets(first) == [first]
}
#[test] fn send_to_shared_counts_the_group() {
    // plan_send(&wb, SendTarget::Shared, &|_| true).send_to.len() == shared_panes().len()
}
```

Rewrite the existing test at `crates/opnterm-state/tests/snippets.rs:75`, which uses
`toggle_selected`, so it uses the shared group.

- [ ] **Step 2: Run it and see it fail**: `cargo test -p opnterm-state --test snippets --test tabs`

- [ ] **Step 3: Implement it**

Every place that removes a pane (`drop_pane`, `close`, `move_tab` emptying a pane) also
removes that pane from the group. Turn sharing off when fewer than 2 panes stay in it. Then
remove the ⌘-click selection's callers: `crates/opnterm-ui/src/tabs.rs:421` and the web's
equivalent, found with `grep -rn toggle_selected`.

- [ ] **Step 4: Run it and see it pass**: the same command, then `cargo build --workspace`.

- [ ] **Step 5: Commit**: `feat: shared keyboard group for split panes (#122)`

---

### Task 3: Host buttons that apply, the rail, the drawer and the chrome sizes

**Files:**
- Create: `crates/opnterm-core/src/main_layout.rs`, and add `pub mod main_layout;` to
  `crates/opnterm-core/src/lib.rs`
- Test: `crates/opnterm-core/tests/main_layout.rs`

**Interfaces:**
- Produces:
  - Chrome sizes, used by the desktop and checked against the web CSS:
    - `pub const TITLE_BAR: f32 = 40.0;`
    - `pub const RAIL: f32 = 52.0;`
    - `pub const DRAWER: f32 = 280.0;`
    - `pub const TAB_ROW: f32 = 36.0;`
    - `pub const STATUS_BAR: f32 = 24.0;`
    - `pub const PANE_GAP: f32 = 6.0;`
    - `pub const PANE_RADIUS: f32 = 8.0;`
    - `pub const PANE_HEADER: f32 = 24.0;`
  - `pub enum RailItem { Hosts, Dashboard, Discovery, Credentials, Settings }`, with
    `RailItem::TOP: [RailItem; 4]` (Settings sits at the bottom).
  - `pub struct Drawer { pub open: bool }` with these methods:
    - `fn toggle(&mut self)`
    - `fn on_terminal_focus(&mut self)`, which closes the drawer
    - `fn on_rail(&mut self, item: RailItem)`. Hosts toggles the drawer. Any other item
      closes it.
  - `pub enum HostAction { Terminal, Files, Tmux, Metrics, Docker, Services, Tunnels, More }`,
    with `HostAction::ORDER: [HostAction; 8]` in the locked icon order.
  - `pub fn host_actions(protocol: Protocol) -> Vec<HostAction>`, which returns actions in
    `ORDER`:
    - Ssh: all 8.
    - Telnet and Serial: Terminal and More.
    - Rdp and Vnc: More only. The card itself opens the session.
  - `pub const MORE_MENU: [&str; 7] = ["Edit", "Duplicate", "Move to workspace", "New host", "Rename", "Delete", "Export"];`
  - `pub const LOCAL_LABEL: &str = "local shell · always here";`

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn ssh_hosts_get_every_button_in_order() { assert_eq!(host_actions(Protocol::Ssh), HostAction::ORDER.to_vec()); }
#[test] fn telnet_has_no_files_or_tunnels() { assert_eq!(host_actions(Protocol::Telnet), vec![HostAction::Terminal, HostAction::More]); }
#[test] fn rdp_and_vnc_only_more() { assert_eq!(host_actions(Protocol::Rdp), vec![HostAction::More]); assert_eq!(host_actions(Protocol::Vnc), vec![HostAction::More]); }
#[test] fn drawer_closes_when_a_terminal_takes_focus() { let mut d = Drawer { open: true }; d.on_terminal_focus(); assert!(!d.open); }
#[test] fn hosts_icon_toggles_other_rail_items_close() { /* on_rail(Hosts) twice: open then closed; open + on_rail(Dashboard): closed */ }
```

- [ ] **Step 2: Run them and see them fail**: `cargo test -p opnterm-core --test main_layout`
- [ ] **Step 3: Implement `main_layout.rs`**
- [ ] **Step 4: Run them and see them pass**: the same command
- [ ] **Step 5: Commit**: `feat: shared main-window layout rules`

---

### Task 4: One workspace at a time

**Files:**
- Modify: `crates/opnterm-state/src/sidebar.rs`, `crates/opnterm-state/src/settings.rs`
- Test: `crates/opnterm-state/tests/sidebar.rs`, `crates/opnterm-state/tests/settings.rs`

**Interfaces:**
- Consumes: `WorkspaceView`, `shown_workspace` (both exist).
- Produces:
  - `pub enum WorkspaceMenuItem { Local, Workspace { id: WorkspaceId, name: String, locked: bool }, NewWorkspace, Manage }`
  - `pub fn workspace_menu(views: &[WorkspaceView]) -> Vec<WorkspaceMenuItem>` returns
    Local first, then the workspaces in their order, then NewWorkspace and Manage.
  - The `one_workspace` setting is removed. Reading an old settings file that has it is
    fine: the key is ignored and kept, as merge.rs does. `sidebar_workspace` stays as the
    workspace that is open. `shown_workspace` falls back to Local when the saved id is gone.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn menu_lists_local_workspaces_then_actions() { /* 2 views -> [Local, ws1, ws2, NewWorkspace, Manage] */ }
#[test] fn missing_saved_workspace_falls_back() { /* shown_workspace(views, Some(gone_id)) == first view's id */ }
#[test] fn old_one_workspace_key_still_loads() { /* parse settings JSON containing "one_workspace": true -> Ok */ }
```

- [ ] **Step 2: Run them and see them fail**: `cargo test -p opnterm-state --test sidebar --test settings`
- [ ] **Step 3: Implement it**. Remove the "Show one workspace at a time" row from desktop
  and web Settings › General.
- [ ] **Step 4: Run them and see them pass**: the same command, then `cargo build --workspace`
- [ ] **Step 5: Commit**: `feat: one open workspace at a time with a switcher`

---

### Task 5: Android key-row pages and the `+` panel content

**Files:**
- Create: `crates/opnterm-core/src/key_pages.rs`, registered in `lib.rs`
- Modify: `crates/opnterm-mobile/src/session.rs`, `crates/opnterm-mobile/src/lib.rs`
- Test: `crates/opnterm-core/tests/key_pages.rs`

**Interfaces:**
- Produces:
  - `pub enum KeyPage { Main, Nav, Symbols, Ctrl, Tmux }` with `fn next(self) -> KeyPage`,
    which wraps from Tmux back to Main.
  - `pub struct KeyDef { pub label: String, pub action: KeyAction }`
  - `pub enum KeyAction { Text(String), Key(String), Modifier(String), FillSudo, Paste, Find, TmuxPrefix(String) }`
  - `pub fn default_keys(page: KeyPage, sudo_offer: bool) -> Vec<KeyDef>`, with labels in
    this exact order:
    - Main: `Fill sudo` (only when `sudo_offer`), `Esc Tab Ctrl Alt ← ↑ ↓ → | ~ / - $ Paste Find { }`
    - Nav: `Home End PgUp PgDn Ins Del F1 … F12`
    - Symbols: `( ) [ ] < > ; : ' " ` = + * & ! ? # % @ \ ^ _ ,`
    - Ctrl: `^C ^D ^Z ^L ^R ^A ^E ^W ^U ^K`
    - Tmux: `Prefix`, `New window`, `Next window`, `Prev window`, `Split ⎯`, `Split |`,
      `Pane ←`, `Pane ↑`, `Pane ↓`, `Pane →`, `Zoom`, `Kill pane`, `Copy mode`,
      `Paste buffer`, `Detach`
  - The key rows are stored as JSON `{"pages":{"main":[label…],…}}` under the device setting
    `key_rows`. That key is per-device, so it never syncs. `None` means the defaults.
  - Exported over UniFFI: `Session::key_page(page: KeyPage) -> Vec<KeyDef>`, which uses the
    session's own `sudo_offer()`, and `Session::press(action: KeyAction)`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn pages_cycle_back_to_main() { assert_eq!(KeyPage::Tmux.next(), KeyPage::Main); }
#[test] fn fill_sudo_only_with_a_sudo_password() {
    assert_eq!(default_keys(KeyPage::Main, true)[0].label, "Fill sudo");
    assert_ne!(default_keys(KeyPage::Main, false)[0].label, "Fill sudo");
}
#[test] fn ctrl_page_sends_control_codes() { /* ^C -> KeyAction::Text("\u{3}") */ }
```

Also add a test in `crates/opnterm-mobile/tests/` for a host with no sudo password whose
folder has one. That host's `sudo_offer()` must be true. This is Review Focus 5. If it
fails, fix it here by resolving through `opnterm_core::inherit`, which is the folder sudo bug.

- [ ] **Step 2: Run it and see it fail**: `cargo test -p opnterm-core --test key_pages && cargo test -p opnterm-mobile`
- [ ] **Step 3: Implement it**
- [ ] **Step 4: Run it and see it pass**: the same commands
- [ ] **Step 5: Commit**: `feat: paged extra-key rows for the phone`

---

### Task 6: Host icon set

**Files:**
- Create: `crates/opnterm-ui/assets/icons/host/{terminal,files,tmux,metrics,docker,services,tunnels,more}.svg`
- Create: `apps/opnterm-web/static/icons/host/` with the same 8 files, copied by the existing build
- Create: `apps/opnterm-android/app/src/main/res/drawable/host_{…}.xml`, converted from the SVGs
- Test: `crates/opnterm-core/tests/main_layout.rs` (one more test)

The SVG paths come from the HostButtons and ServicesOptions boards on the canvas, in the
order the spec locks. Every path uses `currentColor`. There are no fills except the tmux
status bar and the docker container rows.

- [ ] **Step 1: Write a failing test**: `icon_files_exist_for_every_action`. For each
  `HostAction::ORDER` item, its lowercase name `.svg` exists in both icon folders, and the
  file has no `#` colour.
- [ ] **Step 2: Run it and see it fail**: `cargo test -p opnterm-core --test main_layout`
- [ ] **Step 3: Add the files**
- [ ] **Step 4: Run it and see it pass**
- [ ] **Step 5: Commit**: `feat: monochrome host icon set`

---

### Task 7: Desktop window: title bar, rail, drawer and status bar

**Files:**
- Modify:
  - `crates/opnterm-ui/src/titlebar.rs`: 40px; workspace picker on the left, connect box in
    the centre, version on the right
  - `crates/opnterm-ui/src/sidebar.rs`: drawn inside the drawer; host rows become cards
  - `crates/opnterm-ui/src/status_bar.rs`: 24px, one line
  - `apps/opnterm-mac/src/app.rs`: assembles the window
- Create: `crates/opnterm-ui/src/rail.rs`

**Interfaces:**
- Consumes:
  - From Task 3: `main_layout::{TITLE_BAR, RAIL, DRAWER, STATUS_BAR, RailItem, Drawer, host_actions, HostAction, MORE_MENU, LOCAL_LABEL}`
  - From Task 4: `workspace_menu`
  - Task 6's icons
- Produces: `pub struct Rail` (a GPUI view), which emits `RailEvent::Picked(RailItem)`.

The drawer overlays the terminal area. It doesn't push it. It closes on
`Drawer::on_terminal_focus` from `terminal_view` focus-in.

- "This Mac" is pinned above the filter.
- Each host card has two lines, the name and then `host_address_line`. Under them is a
  button row from `host_actions(host.protocol)`, which falls back to nothing on a narrow
  card.
- The connect box opens the existing palette (`palette.rs`) with ⌘K.
- The sidebar's drag and drop, folders, sort toggle, context menu and New host keep working
  unchanged inside the drawer.

- [ ] **Step 1:** Build and run the app (`cargo run -p opnterm-mac`). Check every item in
  the spec's "Desktop and web" list against the Main board, with Nord and one light skin.
- [ ] **Step 2:** Check that a terminal is at least 85% of the window width with the drawer
  closed at 1280×800.
- [ ] **Step 3:** Run the project checks. **Commit:** `feat: thin chrome, icon rail and host drawer on the desktop`

---

### Task 8: Desktop tab row, pane cards, layout picker, snippets "Send to" and shared keyboard

**Files:**
- Modify:
  - `crates/opnterm-ui/src/tabs.rs`: moves to its own 36px row under the title bar, plus a
    layout picker, a Snippets button and a Shared keyboard button
  - `crates/opnterm-ui/src/panes.rs`: card panes with headers
  - `crates/opnterm-ui/src/snippets_panel.rs`: "Send to" is This pane, Shared (n) or All
  - `crates/opnterm-ui/src/terminal_view.rs`: typed input goes to `input_targets`

**Interfaces:**
- Consumes:
  - From Task 1: `LayoutPreset::ALL`, `LayoutPreset::label`, `Workbench::apply_preset`,
    `can_split`
  - From Task 2: `shared_available`, `set_shared`, `toggle_shared_pane`, `shared_panes`,
    `input_targets`, `SendTarget::Shared`
  - From Task 3: `PANE_GAP`, `PANE_RADIUS`, `PANE_HEADER`, `TAB_ROW`

What changes on screen:
- The Shared keyboard button is hidden unless `shared_available`.
- Pane headers show a keyboard badge that toggles the group, only with more than 2 panes.
- While sharing is on, a strip above the panes reads "Shared keyboard is on · typing goes
  to n panes" with a "Turn off" link.
- Split commands are disabled when `!can_split()`.

- [ ] **Step 1:** Run the app. Split to 4 panes, try each preset, turn the shared keyboard
  on, type into one pane and check that it reaches the group, toggle a badge, close a shared
  pane (Review Focus 1), and send a snippet to Shared.
- [ ] **Step 2:** Run the project checks. **Commit:** `feat: pane cards, layout picker and shared keyboard on the desktop`

---

### Task 9: Web: same layout

**Files:**
- Modify:
  - `apps/opnterm-web/src/frame.rs`: rail, drawer, title bar, workspace picker, status bar
  - `apps/opnterm-web/src/terminal.rs`: tab row, pane cards, picker, shared keyboard
  - `apps/opnterm-web/src/snippets.rs`: Send to
  - `apps/opnterm-web/static/style.css`
  - `crates/opnterm-web-core/src/panes.rs`
- Test: `apps/opnterm-web/tests/chrome_sizes.rs` (new)

**Interfaces:** the same shared items as Tasks 7 and 8, from `opnterm_web_core::core`.

- [ ] **Step 1: Write the failing test**: `css_uses_the_shared_chrome_sizes`. It reads
  `static/style.css` and asserts that `--titlebar-h: 40px`, `--rail-w: 52px`,
  `--drawer-w: 280px`, `--tabrow-h: 36px`, `--statusbar-h: 24px`, `--pane-gap: 6px`,
  `--pane-radius: 8px` and `--pane-header-h: 24px` each equal the matching `main_layout`
  constant.
- [ ] **Step 2: Run it and see it fail**: `cargo test -p opnterm-web --test chrome_sizes`
- [ ] **Step 3: Implement it.** Below `720px` wide (the builder's breakpoint, which the spec
  leaves open), the page keeps its existing one-pane phone layout (`panes` `one`).
- [ ] **Step 4:** Run the test and see it pass. Build with `apps/opnterm-web/build.sh`,
  serve it through a local server and check it against the Main board, as in Task 7 Step 1
  and Task 8 Step 1.
- [ ] **Step 5: Commit**: `feat: main-window redesign on the web`

---

### Task 10: Android: host list, session bar, paged keys and the `+` panel

**Files:**
- Modify:
  - `apps/opnterm-android/.../ui/HostsList.kt`: cards and icons; the header names the open
    workspace
  - `apps/opnterm-android/.../ui/TerminalScreen.kt`: no title bar; the session bar; the
    paged key row replaces `ExtraKeys`
  - `apps/opnterm-android/.../ui/WorkspaceSwitch.kt`: uses `workspace_menu`
- Create:
  - `apps/opnterm-android/.../ui/SessionBar.kt`
  - `apps/opnterm-android/.../ui/KeyRow.kt`
  - `apps/opnterm-android/.../ui/PlusPanel.kt`

**Interfaces:**
- Consumes:
  - From Task 5 (UniFFI): `KeyPage`, `KeyDef`, `KeyAction`, `Session.keyPage`,
    `Session.press`, `Session.sudoOffer`
  - From Task 3: `host_actions` (exported through `opnterm-mobile` as
    `hostActions(protocol)`)
  - The existing `snippets()`, `send_snippet` and command history

What it shows:
- **Session bar, left to right:** sessions list (with Close all), Back, session tabs with ×,
  show/hide keyboard, `+`.
- **Key row:** the key row stays when the keyboard is hidden, and tapping the page label
  calls `next()`.
- **The `+` panel** replaces the soft keyboard. It has three tabs:
  - Keyboard: all pages as a grid.
  - Snippets: search, with Send to This session or All open.
  - History: search and Clear.
- **Settings › Keyboard** edits the `key_rows` device setting.

- [ ] **Step 1:** Regenerate the bindings (`cargo run -p opnterm-mobile --bin uniffi-bindgen -- generate …`
  as in `crates/opnterm-mobile/Cargo.toml`) and build (`./gradlew assembleDebug` in
  `apps/opnterm-android`).
- [ ] **Step 2:** Run it on the emulator. Check it against the PhoneHosts and PhoneTerminal
  boards. Cycle every key page, confirm Fill sudo shows only on a host with a sudo password
  (including one set on its folder), and send a snippet to All open.
- [ ] **Step 3:** Run the `EndToEndTest` instrumentation test and the project checks.
  **Commit:** `feat: phone terminal with session bar, paged keys and plus panel`
