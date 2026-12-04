# The Web Page Looks and Works Like the App (0.4.1)

**Goal:** someone who knows the desktop app finds their way around the server's
web page without thinking, and the other way round. The web page takes the
app's layout, controls, fonts and density. It is not a new design: where the
two differ, the app is right. (The owner's coworker's request of 2026-12-04:
"it just needs to look and function like the desktop app".)

**Design reference:** the app itself, and its screenshots in
`docs/screenshots/` (`main.png`, `host-editor.png`, `settings.png`,
`dashboard.png`). The sizes come from `crates/opnterm-ui/src/theme.rs`
(`metrics`) and the sidebar, tabs, status bar and dialogs in
`crates/opnterm-ui/src/`.

**Not in this release:** new features. Everything the web page does today keeps
working; only where it lives and how it looks changes. Phase 2 (importing,
restoring a backup, discovery) is 0.4.2 and is built in this layout.

## Progress (keep this up to date)

**Rule for everyone working on this plan, people and agents:**

- Whenever a part is finished, tick it here in the same push that lands it.
- Add the date, the commit and who did it.
- If you start a part, mark it "in progress (name, date)" before you begin.
- If you change a decision or the scope, write it under "Changes to the plan"
  with the date and why.

| Part | Status | Done (date · commit · who) |
|---|---|---|
| Plan written | Done | 2026-12-04 · LordSodomiser (Claude) |
| 1: the window: sidebar, title bar with tabs, status bar, fonts | Done | 2026-12-04 · see the commit · LordSodomiser (Claude) |
| 2: the host tree in the sidebar, row buttons and right-click menus | Done | 2026-12-04 · see the commit · LordSodomiser (Claude) |
| 3: dialogs: host editor, folder settings, credentials, snippets, confirmations | Done | 2026-12-04 · see the commit · LordSodomiser (Claude) |
| 4: the Settings dialog, with the server's admin sections | Done | 2026-12-04 · see the commit · LordSodomiser (Claude) |
| 5: tabs and panes: Dashboard and Metrics tabs, Files, snippets panel | Done | 2026-12-04 · see the commit · LordSodomiser (Claude) |
| 6: sign-in, lock and account screens; skin variants and wording | Done | 2026-12-04 · see the commit · LordSodomiser (Claude) |
| 7: phones and tablets; tests, screenshots and docs | Done | 2026-12-04 · see the commit · LordSodomiser (Claude) |

## Decisions (2026-12-04, with the coworker)

- **Same layout as the app**, not an app-inspired web layout.
- **The admin area becomes sections of the Settings dialog**, as in the app:
  General, Appearance, Account, Workspace, then the server's sections for admins
  (Users and invites, Features, Sessions, Backups, Recovery, Server and
  updates).
- **Version 0.4.1**, phase 2 moves to 0.4.2.

## Part 1: the window

The page fills the browser window like the app fills its window. There is no
centred page, no header row of buttons and no footer.

- **Sidebar** on the left, 260 px, in `bg.sidebar`, with a 1 px border: the
  "OpnTerm" title and a button that hides the sidebar (as in the app), the
  search field ("Search hosts", Ctrl+Shift+K), the host tree (part 2), and the
  footer: **+ New host** (accent), **Credentials** and the Settings gear.
- **Title bar** to the right of the sidebar title, 44 px, in `bg.titlebar`: the
  focused pane's tabs (34 px high, the skin's tab shape), a **+** that opens
  the host search, and **Snippets** on the right.
- **Status bar** at the bottom: for a terminal tab, how it connects (SSH,
  Telnet, through the server), the device type and whether it was detected, the
  size in columns and rows, and UTF-8; otherwise the tab's name. Sync state
  ("Syncing…", "Offline", unsynced changes) shows on its right, which replaces
  the Refresh button.
- **Fonts:** Inter for the interface and JetBrains Mono for terminals, served
  with the page from the app's own font files (`apps/opnterm-mac/assets/fonts`,
  SIL Open Font License; their licence files are served beside them). Sizes from
  the skin's tokens (13 px), and the skin's radius.
- **Header buttons go:** Dashboard is the first tab; Refresh happens by itself
  (status bar, and Settings > General > **Sync now**); Passkey, Account,
  Admin, Lock and Sign out move to the Settings dialog (part 4) and the gear's
  menu (**Lock**, **Sign out**); the skin picker moves to Settings >
  Appearance.
- **The note about encryption** moves from the footer to the sign-in screen and
  Settings > Account.

## Part 2: the host tree

As in the app's sidebar:

- One section per workspace, its name in small capitals with a **+** for a new
  folder. (The web page has no Local section.)
- Folders with a chevron, the sort mode on the right ("Custom", "A–Z"), and
  indentation of 18 px per level.
- Host rows, 30 px: name, protocol, and on hover or selection the **>_**
  (terminal) and folder (files) buttons; a status dot when the server monitors
  the host. A click selects, a double click opens a terminal.
- **Right-click menus** with the app's entries and wording: for a host, Open
  terminal, Open files, Open metrics, Edit…, Copy address, Copy username, Copy
  password, Copy private key, Rename…, Delete…; for a folder, New host, New
  folder, Folder settings…, Rename…, Delete…; for a workspace, New folder,
  Workspace settings… . On touch screens, a long press opens the same menu.
- The host details pane goes: what it showed is in the editor and the menus.
- Server sessions badges and the "Running on the server" and "Kept on the
  server" lists stay, at the bottom of their workspace's section.

## Part 3: dialogs

One dialog component with the app's look: title with a subtitle
(`core-sw-01 · SSH · Home › Network`), tabs under it, the body, and a footer
with the secondary action on the left and **Cancel** / **Save** on the right.
Esc closes, Enter saves where the app does.

- **Host editor:** General, Terminal, Forwarding, Advanced, with the app's
  segmented controls (Protocol; Credential: Inherit from folder, Saved
  credential, Just this host) and the inherited credential card with **Edit
  folder**.
- **Folder settings** and **Workspace settings** (defaults, and the conflicts
  list) in the same shape.
- **Credentials** opens a dialog listing them, with the editor beside the list,
  as in the app.
- **Snippets** are edited in a dialog opened from the snippets panel.
- **Confirmations** (delete, sign out with unsynced changes) use the app's
  confirm dialog, not the browser's.

## Part 4: the Settings dialog

The app's Settings dialog: a left menu, rows with the label and its
explanation on the left and the control on the right, **Done** in the footer.

- **General:** lock after inactivity, Sync now, passkey in this browser.
- **Appearance:** skin buttons (as in the app), interface and terminal size.
- **Account:** email, master password, two-factor, sign-in animation, the
  encryption note, **Sign out**.
- **Workspace:** the current workspace's defaults, its conflicts.
- **Server** (admins only), one menu entry each: Users and invites, Features,
  Sessions, Backups, Recovery, Server and updates. The admin area's tables and
  forms move here as they are; tables take the dialog's full width.

## Part 5: tabs and panes

- **Dashboard** is a tab, first and always open, like the app's; a host's
  **Metrics** opens in a tab of its own.
- **One tab strip** in the title bar shows the focused pane's tabs, as in the
  app; panes have no strips of their own. Split and close are in the tab's
  right-click menu and the app's shortcuts.
- Terminals get the app's padding (18 × 14 px) and line height (1.65).
- **Files** tabs take the app's toolbar, tree and list; row actions move to a
  right-click menu.
- The **snippets panel** takes the app's look.

## Part 6: screens and skins

- Sign-in, two-factor code, lock, create account, recovery key, forgot
  password: the app's unlock dialog look, centred on the skin's background,
  with the sign-in animation as today.
- The skin's variants (tab shape, status bar, button and section header
  styles) and its wording (Cursed and Steampunk change labels) apply on the web
  page as in the app. The skins' display fonts are served for the skins that use
  them.

## Part 7: phones, tests and docs

- **Phones and tablets:** the sidebar becomes a drawer (the title bar's
  sidebar button opens it); one pane at a time; the extra keys row stays.
- **Tests:** the browser tests (`tests/web/`) follow the new layout; element ids
  are kept where they exist, so the tests change as little as possible.
- **Docs:** `docs/SERVER.md` (Web client) describes the new places; new
  screenshots.

## Changes to the plan

- 2026-12-04, parts 1 and 2:
  - **One tab strip** (from part 5) came early: the title bar shows the
    focused pane's tabs; splitting and closing are in a tab's right-click menu,
    and a tab is dragged onto a pane's drop zone. Panes have no strips of their
    own.
  - **Rename…** is not in the host and folder menus yet: **Edit…** and
    **Folder settings…** rename. It comes with the dialogs (part 3).
  - **Settings** is a menu on the gear for now (account, passkey, workspace
    settings, server admin, skin, Sync now, Lock, Sign out); the Settings
    dialog replaces the menu's middle in part 4.
  - **Snippets** are edited from the Settings menu's **Snippets…** until the
    snippets panel opens their dialog (part 3).
  - **Conflicts** show in the status bar ("1 conflict"), which opens
    Workspace settings, as the Workspace tab's badge did.
  - **Long press:** a phone's browser turns a long press into a right-click
    on Android; on iPhones the menu needs the drawer's row buttons until a long
    press of our own is added (part 7).
- 2026-12-04, part 3:
  - **Credentials** is the app's table (Name, Username, Signs in with, Used
    by) with **New credential** at the top; a row opens the credential
    editor over the list, as the app does, not beside it.
  - **Dialogs stack** as in the app: the host editor's **Edit folder** and
    **Credentials…** open over it, and Esc closes only the top one.
  - **Folder and workspace settings** have tabs like the host editor
    (General, Terminal, Advanced; the workspace adds **Sync**, with Sync
    now, the server's sessions key and the conflicts). The status bar's
    conflicts open the Sync tab. **Workspace settings…** stays in the gear's
    menu until part 4.
  - **Host editor:** the web page edits Start in tmux on the Terminal tab
    and shows how many port forwards there are on the Forwarding tab; the
    rest of both tabs is edited in the apps and kept on save. **Test
    connection** is not on the web page, so **Delete…** is the footer's
    secondary action. The "Connection route" switch is left out (the web
    page always goes through its server).
  - **Snippets:** the title bar's **Snippets** button is always there and
    the panel sits beside the page too, listing the workspace's snippets;
    its **+** makes one and each card's menu (the card's button or a
    right-click) edits or deletes it. The gear menu's **Snippets…** is gone.
  - **Confirmations:** every `window.confirm` on the page uses the app's
    confirm dialog now: the editors and menus, sign-out with unsynced
    changes, Files, the snippets panel, server sessions and the admin area.
  - **Rename…** is in the host and folder menus.
  - Browser tests: `w12_dialogs.py` covers the dialogs; the tests' helpers
    answer the confirm dialog as they answered `window.confirm`.
- 2026-12-04, part 4:
  - **The gear's menu** is **Settings…**, **Lock** and **Sign out**. The
    workspace header's **Workspace settings…** and the status bar's conflicts
    open Settings on **Workspace**.
  - **Workspace** in Settings replaces the Workspace settings dialog: the
    defaults keep their tabs (General, Terminal, Advanced) with a **Save
    defaults** button of their own, since Settings has only **Done**; the
    server's sessions key and the conflicts follow. Sync now moved to
    **General**.
  - **General:** lock after inactivity offers the app's times without
    **Never** (a browser is more often shared); it is kept in this browser,
    and the page still locks 5 minutes after going to the background. The
    passkey's dialog became a row with **Set up…** (the form opens under
    it) or **Turn off**. The version line moved here from the menu.
  - **Appearance:** the skin buttons, and the interface and terminal sizes
    (Default, or 10 to 20 pt), kept in this browser. The interface size
    scales the page's text, not its spacing. The app's fonts, skin files and
    unlock animation are not on the web page (the sign-in animation is in
    **Account**, as it is the account's setting).
  - **Account:** the account dialog's parts as rows: email, master password
    (**Change…** opens the form under it), two-factor (**Set up…** opens the
    two-factor dialog over Settings; **Turn off…** opens a form), the
    sign-in animation with **Play it**, **Sign out**, and the encryption
    note.
  - **Server:** the admin area's tabs became six entries: **Users and
    invites** (users, invites and the sign-in rules), **Features**,
    **Sessions** (the logs and tunnels), **Backups**, **Recovery**, **Server
    and updates**. The admin page (`Pane::Admin`) is gone.
  - Browser tests: the helpers open Settings (`open_settings`, `admin`,
    `skin`, `sync_now`); `w12_dialogs.py` covers Settings.
- 2026-12-04, part 5:
  - **Dashboard** is the strip's first tab, always there; a host's
    **Metrics** opens in a tab of its own after it (one per host, with a
    close button). Metrics tabs sit with the Dashboard in the page, not in
    the panes: they cannot be split or dragged into a pane.
  - **Shortcuts** are the app's Linux and Windows ones on every platform,
    with Ctrl+Shift or Cmd+Shift: D and E split right and down, [ and ] go to
    the previous and next tab (the Dashboard and Metrics tabs too), 0 shows
    the Dashboard, comma opens Settings, B hides the sidebar, L locks, K
    searches; Ctrl+Alt+S shows the snippets. The terminal does not get
    them. **Close tab** has no shortcut: browsers keep Ctrl+Shift+W (and
    Ctrl+W), so the tab's x and its menu close it.
  - **Terminals:** the line height is 1.65 (the padding was the app's
    already, from part 1).
  - **Files:** the app's toolbar (Upload..., Download, New folder, Rename,
    Delete for the selected row; Show hidden files), the navigation row
    (Back, Forward, Up, Refresh, breadcrumbs that turn into a path field when
    the empty part is clicked, Search files..., Sort), the folder tree
    (which hides) and the list. A row is selected with a click, opened with
    a double click (a file downloads), and its right-click menu has Open,
    Download, Rename... and Delete.... The app's **Grid** view, **New file**
    and **Show this computer** are not on the web page.
  - **Snippets panel:** the app's 250 px panel: the section header with the
    terminal's device type and +, **Send to** with This tab, Selected (n)
    and All, cards with three lines of the commands and "Asks for", and
    **Show all** as a link. The card's menu button stays for touch screens,
    shown on hover elsewhere.
  - Browser tests: `w13_tabs.py` covers the tabs, the shortcuts and the
    snippets panel; `w5_files.py` uses the row menu and the toolbar.
- 2026-12-04, part 6:
  - **Screens:** sign-in, two-factor code, lock, create account, recovery
    key, forgot password and required two-factor set-up are the app's
    unlock dialog: a 440 px panel centred on the skin's background, the
    title, the fields with their notes, and a footer with the actions
    (Forgot master password? on the left of sign-in; Cancel or Back, then
    the main action, on the right). The titles stay ("Sign in", "Locked");
    the lock screen also says the skin's words for a locked vault. The
    sign-in animation is as before.
  - **Skin data:** `opnterm-web-core`'s build.rs also writes each skin's
    fonts, interface size, radius, variants and wording, and the apps'
    English wording; `look::tests` checks them against parsing the skins.
  - **Variants** are `data-*` attributes on the page's root (`data-tab`,
    `data-button`, `data-section`, `data-title`, `data-frame`, `data-dot`,
    `data-term-frame`, `data-card`, `data-status`) with CSS after the app's
    `chrome.rs`: tag, arched and connector tabs; pill, seal and connector
    main buttons (snippet cards send with them in decorated skins); plaque
    and blackletter section headers (workspaces in the sidebar, the
    snippets panel); the nameplate, blackletter and silkscreen title; the
    brass window frame, the drips and the circuit's gold lines; bulb,
    candle and pad status dots; the porthole, mirror and component terminal
    frames (on the terminal's wrapper, as xterm.js sizes the terminal from
    its own box); index-card and slab snippet cards. Left out: the circuit
    board's traces behind the panels, the porthole's rivets, and the
    status bar's traffic gauges (the web page's status bar shows no
    traffic, so `data-status` is set but draws nothing yet).
  - **Fonts and size:** the skins' fonts (Crimson Pro, Courier Prime,
    Cinzel, Cormorant Garamond, Grenze Gotisch) are subset like Inter
    (`fonts/make.sh`) and served; a browser loads them only for a skin that
    uses them. Terminals use the skin's mono font. The skin's interface
    size is the default in Settings > Appearance (Steampunk 14 pt, Cursed
    15 pt).
  - **Wording:** the skin's labels as in the app (New host, New folder,
    Search hosts, Settings, Lock, Unlock, the locked vault, Snippets,
    Send), with **Plain wording** in Settings > General (kept in this
    browser).
  - Browser tests: `w14_skins.py` covers the screens, the variants, the
    fonts and the wording.
- 2026-12-04, part 7:
  - **Phones and tablets:** the drawer, one pane at a time and the extra
    keys were in place from the earlier parts. Added: the tab strip scrolls
    the current tab into view, and the title bar's Snippets button shows
    only its `</>` glyph on a phone (its label is the skin's word, as its
    tooltip and accessible name). Tablets wider than 700 px get the desktop
    layout; on a touch screen a tap selects a host row and shows its
    buttons, and a long press opens its menu.
  - **Terminals:** xterm.js's fit read the terminal's padded box as room for
    rows (the page uses border-box), so on every skin the last columns and
    part of a row ran over the padding. `.term` is content-box now and the
    padding is kept. The sidebar's foot is 4 px tighter so Credentials fits
    beside New host and the gear.
  - **Docs:** `docs/SERVER.md` (Web client) describes the app's layout on
    the web page (the window, host rows and menus, dialogs, Settings and its
    sections, the shortcuts, the sign-in screens, skins, phones) and the
    Settings sections instead of the old Admin tabs and header menus, also
    under Upgrade, Server sessions and Good to know; `SECURITY-MODEL.md`
    likewise. New screenshots: `web.png`, `web-steampunk.png`,
    `web-phone.png`.
  - Browser tests: `w7_phone.py` checks the current tab in view and the
    Snippets glyph; `w13_tabs.py` checks the rows fit inside the padding,
    and types its check after the splits again when the keys went nowhere
    while the new pane took focus (it failed about one run in three, before
    this part too).
