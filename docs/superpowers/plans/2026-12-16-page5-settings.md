<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Page 5 (Settings and About) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Settings becomes a page with search and a nav in three groups, each page tagged
with where it applies:
- **This device:** "This device only".
- **Synced:** "Synced to all devices".
- **Server · admin:** "Applies to everyone on this server".
- **About** sits at the bottom of the nav.

Add a **Host defaults** page, built from the host editor's rows, and an About page with
Star on GitHub, Report a problem and Suggest a feature. Add GitHub issue templates.
Android gets the same groups as a list.

**Architecture:**
- The structure lives in a new `opnterm_core::settings_nav` module, so no client keeps
  its own copy. It covers:
  - the groups, the pages in each, their tags, intros and phone summaries;
  - which pages are admin-only;
  - the search index (each setting row's label and keywords → page).
- About's text and links come from a new `opnterm_core::about_app` module. It holds the
  repo URL, the issue URLs with prefill, and the platform string.
- The web reaches both through `opnterm-web-core`, Android through `opnterm-mobile`.
- Host defaults reuses `opnterm_core::host_editor` with the workspace level as the target.
  Page 3 already supports that level: the rows show "set in Host defaults". It's the same
  rows and inheritance as the host editor, grouped Connection / Terminal / Monitoring /
  Routing / Security, and saved to the synced workspace record. No new setting is added.
- The existing settings code moves into the new pages; it is not rewritten. Each client's
  section bodies stay where they are and are only re-homed.

**Tech Stack:** Rust workspace (GPUI desktop, Leptos/wasm web, UniFFI + Jetpack Compose
Android).

**Spec:** `docs/superpowers/specs/2026-12-13-pages2-6-layout-design.md`, section "Page
5: Settings", plus "Sync rule" and "Skins". Copy the mockups from
`.superpowers/sdd/2026-12-13-page1-layout/mockups/` to `docs/superpowers/mockups/page5/`
in Task 1:
- DesktopSettings (General)
- DesktopSettingsDefaults (Host defaults)
- DesktopSettingsServer (Users & invites)
- DesktopSettingsAbout
- PhoneSettings
- PhoneAbout

## Where every existing setting goes

Every setting OpnTerm has today keeps working. This table is the contract. The
implementer of each client lists any item it finds that the table misses, and puts it on
the closest page.

| Today | New page | Group |
|---|---|---|
| Desktop General, web General | General | This device |
| Web Notifications, phone Notifications (ntfy) | General › Notifications | This device |
| Appearance & highlighting, phone Theme / Terminal theme | Appearance | This device |
| Desktop Terminal, phone Keyboard / Paste images / server-tab close | Terminal (phone: Terminal & keyboard) | This device |
| Desktop Dashboard, phone Host stats | Dashboard (phone: Appearance) | This device |
| Phone Security (Lock now, Auto-lock, fingerprint) | Phone: Unlock | This phone |
| Desktop Workspaces pane (list, account, sign-in, 2FA, master password, sign out), web Account and security + Workspace | Workspaces | Synced |
| Workspace defaults (the web's `WorkspaceDefaults` form, and the desktop's workspace defaults dialog) | Host defaults | Synced |
| Networks | Networks | Synced |
| Backup destinations | Backups | Synced |
| Desktop Security (lock timing, Touch ID, vault) | Security | Synced (local-only rows get a "This device only" note) |
| Phone Servers | Servers | Synced (phone only) |
| Phone Credentials (from page 4) | Credentials | Synced (phone only; the desktop and web keep the rail) |
| Admin: users, invites, sign-in rules, recovery | Users & invites | Server · admin |
| Admin: features, push | Features | Server · admin |
| Admin: activity, server sessions | Server sessions | Server · admin |
| Admin: info, server backups, updates | Server & updates | Server · admin |
| About, colour theme licences, Check for updates | About (Check now also in General › Updates) | — |

## Global Constraints

- **Themes do not change.**
  - New UI uses skin tokens and existing variants only, with no hex colours in code.
  - Panels draw their edge with `border`.
  - The group tags use muted text with an accent dot, as in the mockup.
- **Per-device or synced, unchanged.**
  - This device pages keep reading and writing the per-device app preferences.
  - Synced pages keep writing synced records.
  - Nothing moves from one store to the other.
  - The tag on each page must be true for every row on it. A row that breaks the rule
    gets its own note ("This device only") rather than moving stores.
- **Admin-only pages are hidden from non-admins and when there's no server.** The same
  calls guard them as today, so hiding the nav is not the only check.
- **Report a problem** builds a URL
  `https://github.com/Stevy2191/OpnTerm/issues/new?template=bug.yml&version=…&platform=…&app=…`.
  - It carries only the version, the platform (for example "macOS, Apple silicon",
    "Android 15, Pixel 8", or the browser family) and the app type (Desktop / Web /
    Android).
  - It never adds host names, addresses, usernames or logs. A unit test asserts the query
    keys.
  - It opens in the system browser (desktop, Android) or a new tab (web).
- **Copy, verbatim:**
  - the groups "This device", "Synced", "Server · admin" (phone: "This phone");
  - the group help lines "Only here. Each device keeps its own.", "Same on every device.",
    "Your OpnTerm server.";
  - the tags "This device only", "Synced to all devices", "Applies to everyone on this
    server";
  - the page names "General", "Appearance", "Terminal", "Dashboard", "Workspaces", "Host
    defaults", "Networks", "Backups", "Security", "Users & invites", "Features", "Server
    sessions", "Server & updates", "About" (phone adds "Terminal & keyboard", "Unlock",
    "Servers");
  - "Search settings";
  - the Host defaults intro "What every host in this workspace starts with. Folders and
    hosts show "from Host defaults" until they override it.";
  - About: "Star on GitHub", "Like OpnTerm? A star helps other people find it.", "Report
    a problem", "Opens a new GitHub issue with your version, platform and app type filled
    in. Nothing else is sent.", "Report an issue", "Suggest a feature", "Ideas and
    requests, also on GitHub.", and the footnote line from the mockup;
  - phone About "Opens in your browser. Nothing about your hosts is sent."
- **Logo:** `packaging/logo/opnterm-icon.svg` on every client. The desktop and web
  already bundle SVGs; Android uses a vector drawable converted from it.
- Commit to `main` as `Stevy2191 <sstevens117@protonmail.com>`, with conventional
  messages and no Claude trailers. SPDX headers on new files; YAML issue templates get
  `# SPDX-License-Identifier: GPL-3.0-or-later`. `cargo fmt --check`, workspace clippy
  with `-D warnings`, and the tests must pass. Locally, GPUI needs
  `--features gpui_platform/runtime_shaders`.
- Update `tests/web` and the Android `EndToEndTest` in the same task that changes the UI
  they drive. Grep them for every section label you rename ("Account and security",
  "Workspace", "Backup destinations", "Notifications", and so on).

## Review Focus

1. **No setting lost.** For every row in the table above, the setting can be found on
   its new page, by search, and still saves to the same store. (Task 1 index test, plus
   each client's report listing its moved items.)
2. **Host defaults equals the host editor.**
   - A value set there shows on a host as "from Host defaults" on all three clients.
   - "Use inherited" on a host returns to it.
   - Saving Host defaults with no change writes nothing.
   (Task 1 test through `inherit::resolve`.)
3. **Report a problem leaks nothing.** The URL has exactly the keys `template`,
   `version`, `platform` and `app`, and is percent-encoded. (Task 1 test.)
4. **A non-admin, or a Local workspace only,** sees no Server · admin group, and a
   deep link or palette entry to an admin page lands on General.
5. **Search** matches row labels and keywords across pages. A hit opens the page and
   scrolls to the row; no match shows "No settings match".
6. **The unsaved-changes guard** (web #80, "leaving the section saves") still works when
   leaving Host defaults by nav, search or closing the tab.

---

### Task 1: Shared settings nav, About model, issue templates

**Files:**
- Create: `crates/opnterm-core/src/settings_nav.rs` and `src/about_app.rs`, with tests in
  `crates/opnterm-core/tests/`.
- Modify: `crates/opnterm-core/src/host_editor.rs`, only if the workspace-level row set
  or its grouping needs a helper (`host_defaults_sections()`).
- Modify: the `opnterm-web-core` and `opnterm-mobile` exports.
- Create: `.github/ISSUE_TEMPLATE/bug.yml`, `feature.yml` and `config.yml` (blank issues
  allowed). The bug form has `version`, `platform` and `app` inputs, so the prefill
  lands, and a "What happened" textarea that warns not to paste host names or secrets.

**Produces:**
- `SettingsGroup { ThisDevice, Synced, ServerAdmin }`, with `label`, `help` and `tag`.
- `SettingsPage`, one variant per page in the table, with `label`, `group`, `intro`,
  `admin_only` and `phone_only` / `desktop_web_only`.
- `nav(is_admin, has_server, client) -> Vec<(SettingsGroup, Vec<SettingsPage>)>`.
- `search(query, is_admin, client) -> Vec<SearchHit { page, row_key, label }>`.
- `host_defaults_sections() -> Vec<(section_name, Vec<row_key>)>`, for Connection /
  Terminal / Monitoring / Routing / Security.
- `about_app::{REPO_URL, issue_url(IssueKind::{Bug, Feature}, version, platform, app), source_links()}`.
- `about_app::platform_label()`, per target (the web passes the browser family in).

- [ ] Write failing tests:
  - every table row has a page;
  - admin pages are hidden for non-admins;
  - search hits;
  - `issue_url` keys and encoding;
  - Host defaults via `inherit::resolve` shows "from Host defaults", and a no-change save
    writes nothing.
- [ ] Implement the modules, export them, add the templates, and copy the mockups.
- [ ] Commit: `feat: shared settings groups, search, About links and issue templates`.

### Task 2: Desktop Settings page

**Files:**
- Modify: `crates/opnterm-ui/src/settings.rs` (from modal to page, with the grouped nav
  and search), `workspace_settings.rs` (split into Workspaces and the four admin pages),
  and the workspace defaults dialog's caller (Host defaults becomes a page with the host
  editor rows).
- Modify: `apps/opnterm-mac/src/app.rs`. Add `TabKind::Settings`. The rail gear and ⌘,
  open or focus it; `open_settings(section)` keeps working for existing deep links (for
  example from Dashboard and Credentials).

**Steps:**
- [ ] Build the page per the DesktopSettings mockups:
  - the nav column (groups, help lines, active row);
  - the page header with the tag chip and intro;
  - sections with uppercase small labels;
  - a scrolling content column with a max width.
- [ ] Move each existing section body under its new page, per the table.
- [ ] Build Host defaults from the host editor's row widgets, with workspace as the
  target.
- [ ] Build About: logo, version line, the three cards, Details (Version with Copy,
  Server, Links), and the footnote.
- [ ] Run the app, open every page, and check it by eye against the mockups in Nord,
  Default Light and Cursed. Save screenshots, or say why you couldn't.
- [ ] Commit: `feat: settings page with groups, search, Host defaults and About on the desktop`.

### Task 3: Web Settings page

**Files:**
- Modify: `apps/opnterm-web/src/settings.rs` (sections become the new pages), `admin.rs`
  (`Server` sub-sections regrouped into the four admin pages), `editors.rs`
  (`WorkspaceDefaults` becomes the Host defaults page from the host editor rows),
  `frame.rs` (Settings is a page; the rail gear menu keeps Lock and Sign out, and its
  "Settings…" opens the page) and `static/style.css`.
- Test: `tests/web` settings and admin specs.

**Steps:**
- [ ] Build the same page as Task 2 from the shared nav and search. On a narrow screen,
  the nav is a list and each page is pushed with a back arrow.
- [ ] Keep the #80 "save on leave" guard for Host defaults.
- [ ] Update the specs for the renamed sections, and add one spec for search and one
  for About links (assert the issue URL's keys).
- [ ] Commit: `feat(web): settings page with groups, search, Host defaults and About`.

### Task 4: Android Settings and About

**Files:**
- Modify: `.../ui/TabScreens.kt` (`SettingsScreen` becomes the grouped list), with new
  screens `SettingsGeneral`, `SettingsAppearance`, `SettingsTerminal`, `SettingsUnlock`,
  `HostDefaultsScreen` (reusing the phone host editor sections at workspace level) and
  `AboutScreen`.
- Modify: `Screen`, `HomeScreen.kt` (`tabOf` maps each to Settings) and `AppRoot.kt`.
  Add the logo vector drawable from `packaging/logo/opnterm-icon.svg`.
- Test: `EndToEndTest.kt`.

**Steps:**
- [ ] Build the list per PhoneSettings, with a summary line under each row from
  `opnterm-mobile` (for example "Nord · text 15", "Fingerprint on · lock after 5 min").
  - This phone: General, Appearance, Terminal & keyboard, Unlock.
  - Synced: Workspaces, Host defaults, Networks, Servers, Credentials.
  - About.
- [ ] Move each existing item per the table. Build About per PhoneAbout, with links
  through `Intent.ACTION_VIEW`.
- [ ] Update `EndToEndTest`. Render previews on the AVD in Nord and Default Light for
  the list, General, Host defaults and About, and put them in front of Sean.
- [ ] Commit: `feat(android): settings grouped by device and synced, Host defaults and About`.

### Task 5: Page review and CI

- [ ] One review of the page's whole diff with the top model, against this plan and its
  Review Focus.
- [ ] Fix what it finds in one commit.
- [ ] Push to `main` and wait for CI to go green.
- [ ] Update `.superpowers/sdd/2026-12-16-page5-settings/progress.md` and the memory
  note.
