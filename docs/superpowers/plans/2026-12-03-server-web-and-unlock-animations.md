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
| Phase 1a: first set-up on the server's web page | Done | 2026-12-03 · branch AO_server-web · AbyssalOath (Claude) |
| Phase 1b: sign-in page with animation and per-user choice | Done | 2026-12-03 · branch AO_server-web · AbyssalOath (Claude) |
| Phase 1c: admin area on the web page | Done | 2026-12-03 · branch AO_server-web · AbyssalOath (Claude) |
| Phase 1d: web client always behind sign-in | Done | 2026-12-03 · branch AO_server-web · AbyssalOath (Claude) |
| Phase 2a: app "Connect to a server" signs in to an existing account | Not started | |
| Phase 2b: app server-admin replaced by "Manage server…"; older servers still work | Not started | |
| Phase 3a: shared animation list (names, timings) | In progress (Stevy2191 / Claude, 2026-12-03) | |
| Phase 3b: app Unlock animation setting and the five animations | In progress (Stevy2191 / Claude, 2026-12-03) | |
| Phase 3c: the same animations on the server's web page | Not started | |
| Phase 4a: new skin variants (circuit, pad, connector, component, silkscreen) | In progress (Stevy2191 / Claude, 2026-12-03) | |
| Phase 4b: Copper renamed Copper Circuit, using the new variants | In progress (Stevy2191 / Claude, 2026-12-03) | |
| Docs updated (FEATURES, SERVER, CUSTOMIZING, design doc) | Not started | |

### Changes to the plan

**2026-12-03 (AbyssalOath, Phase 1).** Questions raised before building Phase 1,
answered by the owner (through AbyssalOath). Why: details the plan left open, found
in the server and web client code.

1. **Setup link.** The server prints `https://<server>/#setup=<token>`: the part after
   `#` never reaches the server or a reverse proxy's logs. The `/setup/<token>` link
   still works for apps that predate Phase 2 (printed on a second line).
2. **The web client ships with every server.** First set-up needs its WebAssembly to
   derive keys in the tab. A server started without the files shows a short page
   saying so.
3. **Two-factor at set-up** is offered with a Skip, and required only when "Require
   two-factor" is on. The admin area reminds an admin who has none.
4. **Older apps** can still create the first account with the setup link until
   Phase 2.
5. **Passkey** on the sign-in page is the existing per-browser passkey, not server
   passkey accounts.
6. **Each user's sign-in animation** is saved on their account (a small endpoint),
   so it follows them to other browsers.
7. **1b and 3c:** 1b builds the sign-in transition, the admin default and the
   per-user choice, with a short placeholder transition per animation id. 3c
   replaces the placeholders with the real Molten pour and Torn open drawings. The
   server accepts any short animation id, so 3a's shared list decides the names.
8. **The admin area also covers** the relay connection log, the server-sessions log,
   allowing server sessions per user, and publishing tunnels (all things the app can
   do today).
9. **Reset two-factor** (new endpoint) also signs the user out everywhere and is
   logged. No "delete user" or "make admin" in this plan.
10. **Update notice** is opt-in (admin setting, off by default). Only then does the
    server ask GitHub for the latest release.
11. **Monitoring** has no separate switch: it is part of server sessions (level 2).
12. **`web_client` becomes the "Browser terminals" switch** (the relay only). The page
    is always served; with terminals off it still shows and edits hosts. Older apps
    that change `web_client` still do the right thing.
13. **One bundle at `/app/`.** `/` redirects to `/app/` (existing links, bookmarks and
    the installed web app keep working). The web client was 1315 KiB gzipped after
    1a, under its 1728 KiB budget; the budget is raised only if the admin area needs it.
14. **First workspace.** An account created on the web page gets its first workspace
    (named after the email, as the app names it), so hosts can be added at once. For
    Phase 2: an app signing in to an account that already has workspaces should not
    add an empty one of its own.

**2026-12-03 (AbyssalOath, Phase 1b).** How 1b was built, for 3a and 3c:

1. **Ids.** The web page uses `molten_pour` (the default, `DEFAULT_SIGNIN_ANIMATION`
   in `opnterm-proto`), `torn_open` and `off`. The server accepts any id that
   `valid_animation_id` allows and stores it, so 3a's shared list can add ids
   without a server change; the page plays the default for an id it does not know.
2. **Where the list lives for now:** `crates/opnterm-web-core/src/anim.rs` (names,
   lengths, which one plays). 3a can replace it with the shared list.
3. **Drawings:** short CSS placeholders in `apps/opnterm-web/static/style.css`
   (`.anim-molten_pour`, `.anim-torn_open`). 3c replaces them, keeping the ids,
   the `.signin-anim` overlay and its rules (a click or key ends it, nothing with
   reduced motion, the vault already underneath).
4. **Per-user choice:** a new "Account" dialog in the web page's header (sign-in
   animation and two-factor). Kept on the account (`GET`/`PUT
   /v1/account/preferences`, server migration 8), so it follows the person to every
   browser. It plays after signing in and after unlocking.
5. **Admin default:** `AdminSettings.signin_animation` on the server; the admin
   area's control for it comes in 1c. `AdminSettings.update_check` was added at the
   same time for 1c's update notice.

**2026-12-03 (AbyssalOath, Phase 1c).** How 1c was built, for Phase 2b ("Manage
server..." in the app) and the docs:

1. **Where it is:** an "Admin" button in the web page's header, for admins only,
   shows the admin area in place of the hosts (`apps/opnterm-web/src/admin.rs`).
   Tabs: Users, Invites, Sign-in, Features, Backups, Logs, Tunnels, Server. It
   reminds an admin who has no two-factor, with a "Set up two-factor" button.
2. **Reset two-factor** is `POST /v1/admin/users/{id}/reset-2fa`: two-factor off,
   recovery codes deleted, every session of the account ended (access tokens stop
   working at once). Not for the admin's own account (400). Logged without the
   account's address. Sessions running on the server are left alone: only a
   disabled account loses them.
3. **Invite links:** the page shows two links for each invite: the web page's
   (`{public_url}/#invite=<token>`, made from the app's link the server returns)
   and the app's (`/invite/<token>`, unchanged).
4. **Update notice:** `GET /v1/admin/update` (`UpdateStatus` in `opnterm-proto`)
   gives the server's version, and the newest release only while the admin's
   `update_check` is on. The server asks GitHub only then, when an admin opens the
   Server tab, at most once a day (once an hour after a failure), with a generic
   User-Agent. The answer is kept in memory. This needed an HTTP client on the
   server (`reqwest` with rustls, already in the workspace) and `semver`.
   `OPNTERM_TEST_RELEASES_URL` (debug builds only) points tests at a stand-in.
5. **Backups** need the admin's master password to save settings or make a key,
   as in the app. It is checked in the tab and never sent.
6. **Size:** the web client is 1430 KiB gzipped with the admin area, under its
   1728 KiB budget.

**2026-12-03 (AbyssalOath, Phase 1d).** How 1d was built:

1. **The page is always served** (since 1a) and everything in it is behind
   sign-in. `web_client` is now only the "Browser terminals" switch: it stops the
   relay (tickets are refused with "browser terminals are turned off on this
   server", and open connections end, as before).
2. **The page knows the switch:** `GET /v1/info` has an optional
   `browser_terminals` (on, and the server has the web page's files). `None` from an
   older server counts as on, since such a server served the page only when it was
   on. The page asks again on signing in and unlocking, and follows at once when
   the admin changes it in the admin area.
3. **When it is off,** the host details show a short note instead of Connect and
   Files. Hosts can still be seen and edited. Opening a terminal or files by any
   other path (split panes) is refused with the same note.
4. **The app's admin switch** is now labelled "Browser terminals", with text that
   is right for new and older servers. That is the only change to the app; Phase
   2b replaces that page.
5. **For 3c:** the ids main's shared list uses (`opnterm-skin`'s `UnlockStyle`,
   snake_case) match the ids the web page and server already use. 3c can switch
   `opnterm-web-core/src/anim.rs` to that list with no server change.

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
