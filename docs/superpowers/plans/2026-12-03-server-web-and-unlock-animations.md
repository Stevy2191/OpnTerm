# Server Web Page, Unlock Animations and Copper Circuit Plan

**Goal:** OpnTerm works two ways, neither depending on the other:

- **App alone:** someone who doesn't want a server installs the app and uses it,
  with Local workspaces and nothing to set up.
- **App with a server:** someone who wants central management sets up the
  server, manages it from the server's own web page, and links their apps to it
  by signing in. Linked apps keep working fully when the server can't be
  reached, as they do today.

The server's web page becomes the place to set up and run the server. The app
keeps its own Settings and admin page for app-side things. Signing in or
unlocking plays a short animation (the owner's request of 2026-12-03). The
Copper skin becomes "Copper Circuit".

**Design references:** the owner-approved mock-ups (artifact "OpnTerm Server
Sign-in"), as follows. They are drawn in OpnTerm's own skins and are not a copy
of any other product.

| Board | Use |
|---|---|
| 1 · Torn open | Selectable |
| 3 · Molten pour | Default |
| 4 · Steampunk: pressure release | Steampunk skin |
| 6 · Cursed: real blood | Cursed skin |
| 7 · Copper: live wire | Copper Circuit skin |
| Copper Circuit skin (app) | Copper Circuit look |

Not used: "2 · Oxidise" and "5 · Cursed: bleeds through".

## Progress (keep this up to date)

**Rule for everyone working on this plan, people and agents:**

- Whenever a part is finished, tick it here in the same push that lands it.
- Add the date, the commit and who did it.
- If you start a part, mark it "in progress (name, date)" before you begin, so
  two people don't build the same thing.
- If you change a decision or the scope, write it under "Changes to the plan"
  with the date and why.
- Read this section first before starting.

| Part | Status | Done (date · commit · who) |
|---|---|---|
| Plan written and approved by the owner | Done | 2026-12-03 · fa530bf · Stevy2191 (Claude) |
| Phase 1a: first set-up on the server's web page | Not started | |
| Phase 1b: sign-in page with animation and per-user choice | Not started | |
| Phase 1c: admin area on the web page | Not started | |
| Phase 1d: web client always behind sign-in | Not started | |
| Phase 2a: app "Connect to a server" signs in to an existing account | Not started | |
| Phase 2b: app server-admin replaced by "Manage server…"; older servers still work | Not started | |
| Phase 3a: shared animation list (names, timings) | Done | 2026-12-03 · 22e8440 · Stevy2191 (Claude) |
| Phase 3b: app Unlock animation setting and the five animations | Done | 2026-12-03 · 22e8440 · Stevy2191 (Claude) |
| Phase 3c: the same animations on the server's web page | Not started | |
| Phase 4a: new skin variants (circuit, pad, connector, component, silkscreen) | Done | 2026-12-03 · 22e8440 · Stevy2191 (Claude) |
| Phase 4b: Copper renamed Copper Circuit, using the new variants | Done | 2026-12-03 · 22e8440 · Stevy2191 (Claude) |
| Docs updated (FEATURES, SERVER, CUSTOMIZING, design doc) | Not started | |

### Changes to the plan

- 2026-12-03 (Phases 3 and 4):
  - Added `button = "connector"` (gold primary buttons, as in the mock-up).
  - The gold active tab puts status lights and warnings on a small dark chip so they stay visible.
  - Skins choose their unlock animation with a new `[variants] unlock` key. Older apps ignore the key, so Steampunk and Cursed keep `min_app_version` 0.1.8.
  - Copper Circuit's `min_app_version` stays 0.3.0 until the next release. A test fails at the 0.3.1 bump until it is raised.
  - Real blood was shortened from the mock-up's 4.0 s to 3.4 s.
  - The animation also plays when unlocking from the sidebar after an auto-lock.
  - The metrics page has no circuit traces yet.
  - The reduced-motion check on macOS is compiled only in CI so far.

## Owner decisions (2026-12-03)

1. **Server and app roles.**
   - The server is managed from its own web page: first set-up, accounts,
     invites, two-factor rules, backups and server features.
   - The app links to a server by signing in to an account. It never needs the
     server, and the server never needs the app.
   - The app keeps an admin page for app-side changes: skins, terminal,
     Dashboard, the app's own backup, and which servers it is linked to.
2. **Animations.**
   - **Default:** Molten pour.
   - **Selectable:** Torn open, in both the server and the app.
   - **Skin animations:** Steampunk "Pressure release", Cursed "Real blood",
     Copper Circuit "Live wire".
3. **Copper becomes Copper Circuit.** It is a rebrand of the existing Copper
   skin, not a new skin. It keeps a warm copper-brown board (not green) with
   gold/brass traces on top.

## Global constraints

- **The app works on its own.** Nothing in this plan makes the app need a
  server. Server workspaces keep their offline copy and sync as today.
- **Encryption stays on the device and in the browser tab.**
  - The server never sees master passwords or vault keys.
  - Creating an account on the web page derives keys in the tab, as the web
    client already does.
  - Server-held sessions and credentials (level 2) stay opt-in per host, as
    already built.
- **Animations:**
  - at most about 3.5 s;
  - skippable with a click or a key;
  - skipped when the operating system or browser asks for reduced motion;
  - never block input once the dashboard is shown;
  - never delay unlocking or signing in: the animation plays over the
    transition and is not in the way of the work.
- **Skins stay data only.** New decoration styles are named variants in
  `skin.toml`. Skins people make can use them too. An unknown variant keeps
  today's compatibility rules.
- **Repo rules:**
  - SPDX headers;
  - the server's code stays AGPL;
  - the three checks before every push;
  - other developers' files are touched as little as possible. The server and
    web client are mostly the coworker's code, so that work is coordinated with
    them.

## Phases

### Phase 1: the server's own web page (set-up and admin)

- **First set-up on the web page.**
  - The installer prints the server's address. Opening it while the server has
    no accounts shows "Create the admin account": email, master password,
    recovery key and two-factor.
  - Keys are derived in the browser tab, as the web client does today.
  - The setup token from the installer is still required, so a stranger can't
    claim a new server.
- **Sign-in page:**
  - email and master password, or a passkey;
  - the sign-in animation, then the dashboard;
  - an admin-set default animation, which each person can override.
- **Admin area,** for admins only:
  - users: list, disable, reset two-factor;
  - invite links;
  - "Allow new users to register" and "Require two-factor";
  - backups: key, where and when, Back up now;
  - server features: web client, server sessions, monitoring;
  - the sign-in animation default;
  - server version and update notice.

  Each setting the desktop app can change today moves here.
- **Web client:** the existing browser client lives behind this sign-in and is
  always available, no longer a switch. The admin can turn browser terminals
  off.
- **Tests:**
  - set-up only works with the token and only while there are no accounts;
  - admin endpoints refuse non-admins;
  - each admin action matches what the app did before;
  - browser smoke tests of set-up, sign-in and admin.

### Phase 2: the app links by signing in; its admin page is app-side

- **"Connect to a server"** becomes signing in with an existing account. The
  app no longer creates the first account or accepts a setup link. Joining with
  an invite link stays, for users the admin invited.
- **Server administration** in the app's Settings > Workspaces becomes a
  "Manage server…" link that opens the server's web page. The app's own
  settings stay: skins, terminal, Dashboard, backup and restore, linked
  servers, sign out.
- **Older servers:** a server older than this release still works with the app
  as today, read-only for admin, with the link offered when the server supports
  it.
- **Tests:**
  - sign-in with an existing account;
  - offline use after linking;
  - an app-only install never shows server screens.

### Phase 3: unlock and sign-in animations

- **App:** Settings > Appearance > **Unlock animation**:
  - Match skin (default)
  - Molten pour
  - Torn open
  - Pressure release
  - Real blood
  - Live wire
  - Off
- **What Match skin plays:**

  | Skin | Animation |
  |---|---|
  | Steampunk | Pressure release |
  | Cursed | Real blood |
  | Copper Circuit | Live wire |
  | All others | Molten pour |

- **When it plays:** after the vault unlocks, over the change from the unlock
  screen to the Dashboard.
  - Drawn with the app's own drawing and animation code, no web view.
  - The Dashboard is built underneath, so it is ready when the animation ends.
- **Server web page:** the same animations in the browser, with the admin
  default and a per-user choice.
- **Shared description:** the animation names and timings live in one shared
  list, so the app and the web page offer the same choices.
- **Tests:**
  - the setting is saved and Match skin resolves correctly;
  - reduced motion skips the animation;
  - skipping works;
  - an xvfb smoke of each animation in the app, with screenshots of each phase.

### Phase 4: Copper becomes Copper Circuit

- **New decoration variants,** usable by any skin:
  - `frame = "circuit"`: the board texture of faint gold traces and solder
    points behind the window.
  - `status_dot = "pad"`: square solder-pad status lights.
  - `tab = "connector"`: gold-plated connector tabs.
  - `terminal_frame = "component"`: a gold border with corner solder points.
  - `title = "silkscreen"`: the silkscreen title bar label.
  - Optional colours: `gold`, `gold.dark`, `trace`.
- **The Copper skin** is renamed "Copper Circuit" with the same id, so
  existing users keep it. It keeps its warm copper-brown colours, adds gold
  traces and uses the new variants, the `current` status bar and the Live wire
  animation.
- **Docs:** the skin format README and `docs/CUSTOMIZING.md` list the new
  variants.
- **Tests and checks:**
  - every built-in skin loads;
  - the README lists every variant;
  - screenshots of Copper Circuit, and of the other skins to show they are
    unchanged.

## Build order

1. **Phase 3 (app part) and Phase 4:** app only, independent of the server.
2. **Phase 1:** server and web, coordinated with the coworker.
3. **Phase 2:** app linking, after Phase 1 is on main.
4. **Phase 3 (web part):** with Phase 1.

Each phase gets a review, fixes, the three checks and a push to main. Release
when the owner asks.
