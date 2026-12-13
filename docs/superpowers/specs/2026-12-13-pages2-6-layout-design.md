<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Pages 2 to 6 layout redesign: Dashboard, host editor, credentials, settings, tools

Signed off by Sean, 2026-12-13. Mockups are on the redesign canvas
(https://claude.ai/artifact/2QzUPUFykZRBMMLjmvvCWo), one titled row per page. This
continues `2026-12-13-page1-layout-design.md`. Its intent, anti-goals, locked icon
set and phone terminal still apply.

## Intent

The redesign is about space and calm. It does not change themes: the Nord skin and every
other skin stay as they are. Every feature OpnTerm has today keeps working. NetAmp was
only an inspiration. Termix (web and mobile) was the checklist for missing features.
The desktop app, the server's web page and Android should look and behave as alike as
their screens allow.

## Sync rule (applies to every page)

Sean's requirement: "the issues with Termix and the stuff being broken in the app and
phone dont happen here". Whatever is set on the server/web, the desktop or the phone
reaches every device, and a host added anywhere appears everywhere.

- **App preferences stay on each device.** That means skin, fonts, sizes, Dashboard
  view, keyboard and key rows, and what opens at start. Nothing else is per device.
- **Everything else is a synced record:** hosts, folders, credentials, snippets, scripts,
  known host keys, networks, workspace settings, and every new host setting below
  (keepalive, environment, quick actions, ignored mounts, alerts, and so on). No new
  setting may live only in one app's local store.
- **Inheritance is resolved once, in shared Rust.** That is host, then folder, then Host
  defaults, then the built-in default. `opnterm-state` holds the logic, and Android
  (`opnterm-mobile`) and the web (`opnterm-web-core`) call it. No app keeps its own copy
  of the "from folder X" logic, so the folder sudo-fill bug class can't recur.
- **Parity tests.** The same workspace fixture is resolved by the desktop, mobile and
  web-core paths, and the tests assert identical effective settings, including the
  folder sudo-fill case.
- Unknown fields are already kept by the merge (`opnterm-sync/src/merge.rs`), so an older
  app never drops a newer setting. Keep that true.

## Page 2: Dashboard

- **Blocks is the default view.** Each host is a card with CPU, MEM and DISK rings,
  status, the feature icons from page 1, and "Docker N" (nowrap). List view stays.
- **View menu:**
  - Group by: None, Folder, Workspace.
  - Sort by: Sidebar order, Name, Status, CPU, Memory, Disk, Fullest disk.
  - Compact rows, Start groups collapsed, Collapse all, Expand all, and Columns….
- **Locked workspace:** a single centred unlock with password, Unlock, "Use Touch ID"
  (#126) and Switch workspace.
- **Attention first** (variation C) is a view option: hosts needing attention lead, and
  "Not answering" is shown for down hosts.
- Phone: the same cards in one column.
- Fix #127 with page 3's "Ignore mounts": a host with metrics off, or a mount on its
  ignore list, never raises disk alerts.

## Page 3: Host editor

A modal on desktop and web, about 900×640. A left section nav, and each row has its
label and help on the left with the control on the right. Every content pane scrolls.
An inherited value is a compact dropdown with "from X". Search settings sits at the top.
The footer has Test connection with an inline result, then Cancel and Save.

Sections:

- **Connection:**
  - Protocol, name and folder, address and port.
  - Sign in as: a credential card. The choices are folder, saved credential, just this
    host, or SSH agent.
  - Sudo password and device type.
  - SSH options (new):
    - keepalive interval and max misses
    - agent forwarding
    - environment variables
- **Look & features:** tags, colour, icon, and Listed under. Feature toggles are shown
  as the page 1 icon chips: lit means shown, dashed means hidden. Then Files open in,
  terminal theme, and notes.
- **Terminal:**
  - Scrollback and font size, Start in tmux, session logging.
  - New:
    - command history
    - when the connection drops: Show Reconnect or Reconnect on its own, keeping the
      scrollback
    - when the shell exits: Close the tab, or Keep the tab and let Enter reconnect
    - startup snippet
    - fill su next to fill sudo
    - quick actions: one-click command buttons per host, shown in its terminal and on
      its card
- **Monitoring (new section):**
  - Collect metrics.
  - Status checks: on/off plus an interval, for Fail2Ban hosts.
  - Main disk.
  - Ignore mounts: paths or filesystem types, never counted or alerted on.
  - Also watch paths.
  - Container alerts.
  - Scheduled job alerts.
- **Forwarding:** a row per forward (Local, Remote, SOCKS), each with its own on/off,
  plus agent forwarding.
- **Routing:**
  - Open SSH from: Automatic, This device, or Through a server.
  - Jump hosts in order, WireGuard network, proxy command, server sessions.
- **Security:**
  - Host key fingerprint with Forget key.
  - Legacy algorithms, tagged Insecure.
  - Algorithm lists: Use defaults or Override. Legacy entries are shown dashed.

Phone: a full-screen list of the same seven sections. Each line summarises what's set,
with search at the top, Save in the top bar and Test connection at the bottom. A section
opens as its own screen with stacked rows and full-size switches.

## Page 4: Credentials and unlock

- **Credentials opens as a tab** (the rail's key icon), no longer as a pop-up table.
  - **Left:** search, the filter All / Passwords / Keys / Agent, and rows showing the
    type and "N hosts · default for Folder".
  - **Right:** username, how it signs in (key fingerprint, passphrase saved), and the
    folders it's the default for. Used by lists hosts, and clicking one opens it. Then
    notes, and Edit, Duplicate and Delete.
- **New:** the public key row has Copy and **Install on a host…**, which appends the
  key to `authorized_keys`, signing in once with the host's current credential.
- **New credential:**
  - Password, Key, SSH agent or Ask each time, as today.
  - Key adds **Generate new key** (Ed25519 or RSA 4096), generated on the device, next
    to Paste from clipboard.
- **Phone:** the same list, and an unlock screen with fingerprint first, then the
  master password, Use recovery key and Switch workspace.
- Credential sharing between people (Termix) is out of scope; accounts are personal.

## Page 5: Settings

Settings opens as a tab with search, and its nav is split into three groups. Each page
carries a tag at the top.

- **This device:** General, Appearance (with highlighting), Terminal and Dashboard.
  Tagged "This device only".
- **Synced:** Workspaces, Host defaults, Networks, Backups and Security. Tagged "Synced
  to all devices".
- **Server · admin** (admins only): Users & invites, Features, Server sessions, and
  Server & updates. Tagged "Applies to everyone on this server".
- **About** sits at the bottom of the nav.

**Host defaults** is the workspace level of inheritance. It uses the host editor's
rows, grouped Connection / Terminal / Monitoring / Routing / Security. Hosts and folders
show "from Host defaults".

Every existing setting keeps working and moves into one of these pages.

**About:**

- The real logo, `packaging/logo/opnterm-icon.svg`, with version and licence.
- **Star on GitHub** links to Stevy2191/OpnTerm.
- **Report a problem** opens a new GitHub issue prefilled with the version, platform
  and app type only: no host names, addresses or logs.
- **Suggest a feature**.
- Version with Copy, the server, and links to the source code, release notes,
  documentation and licences.
- Add the issue templates `.github/ISSUE_TEMPLATE/bug.yml` and `feature.yml`.

Phone: the same groups as a list. This phone holds General, Appearance, Terminal &
keyboard and Unlock. Synced holds Workspaces, Host defaults, Networks and Servers. About
has the same links.

## Page 6: Tools

- **A host's tab has a tool strip:** Terminal, Files, Services, Docker, tmux, Tunnels and
  Metrics. Switching tools happens in place, not by opening a new tab per tool.
- **Services gains Scheduled jobs (new),** beside Services and Journal.
  - **What it reads:** user and root crontabs, `/etc/cron.d` and systemd timers.
  - **Each job shows:**
    - the schedule in plain words
    - where it's defined
    - its last run and result, from the journal or syslog, with failures highlighted
    - its next run
  - **Job actions:** Run now, pause, resume, edit and delete. Deleting asks first.
  - **New and edit panel:**
    - name and command
    - Hourly, Daily, Weekly, Monthly or Custom, with day chips and a time
    - the generated cron line
    - Run as the user or root (through the host's sudo password)
    - Alert me if it fails
  - Failures feed the "Scheduled job alerts" setting.
- **Docker:**
  - Containers are grouped by compose stack, with Restart stack, Pull & redeploy, and
    Down (asks first).
  - The selected container's logs dock below: follow, search, timestamps, download.
  - Images, Volumes and Networks sit beside Containers and Stacks, plus Prune.
- **Files:** the local side and the server side by side, with a Server-only option. The
  toolbar has Upload, Download, New folder and Edit, and transfers run along the bottom.
- **Discovery:**
  - The scan bar holds the network, port preset, SNMP and progress.
  - Results stream into a table with checkboxes, and "Add N hosts" adds them to a
    chosen folder.
- **Scripts, Snippets and Run history** share one library tab.
  - The script editor shows the values the script asks for and which hosts it shows for.
  - **Run on** takes hosts you tick or a folder, and shows the last result per host.
- **Phone:** the tools keep the Termix-style layout from page 1.

## Skins

The layout has to work in every skin. The canvas has a "Skins" row with the Blocks
Dashboard drawn in each skin's real colours and fonts. Signed off 2026-12-13:

- **The 15 skins that remain:**
  - OpenTerm's own: Default Dark (the default), Default Light, Classic.
  - Decorated: Cursed, Copper Circuit.
  - Colour themes: Nord, Dracula, One Dark, Tokyo Night, Catppuccin Mocha and Latte,
    Gruvbox Dark and Light, Solarized Dark and Light.
- **New UI uses tokens and variants only.** That covers the tool strip, the settings
  groups, the Credentials tab, the host editor sections and the Scheduled jobs panel.
  - Colours come from the skin's tokens and its existing `variants` (tab, button,
    section_header, card, frame, status_dot).
  - No hard-coded colours.
  - Cards and panels draw their edge with `border`, never with `bg.panel`.
- **New optional token `meter`** for usage rings and bars. It falls back to `accent`, so
  every existing skin looks the same.
- **Cursed contrast fix.** The cards vanished into the background, and its red rings
  read as alerts.
  - `bg.panel` changes to `#1d0e11` and `border` to `#5a2026`.
  - It sets `meter = "#d9c7b0"` (bone), so red only means trouble.
  - `text.muted` becomes a little brighter.
  - Ring tracks have to stay visible on the card.
  - Cursed stays (a coworker uses it), with its wording and decorations.
- **Remove Steampunk** to keep the codebase small.
  - Delete its skin, strings and its fonts (Crimson Pro, Courier Prime, Cinzel) from
    the Mac app and the web.
  - Delete the variants only it uses: tab `tag`, status_bar `instruments`, button
    `pill`, section_header `plaque`, frame `brass`, title `nameplate`, status_dot
    `bulb`, terminal_frame `porthole` and card `index_card`. That covers the desktop
    chrome, the gauges, the web CSS, web-core and Android.
  - A device set to Steampunk moves to Default Dark.
  - A custom skin that names a removed variant falls back to the plain one, with no
    error.
- **Remove every unlock and sign-in animation except Cursed's Real Blood.** That means
  Molten Pour (today's default), Torn Open, Pressure Release and Live Wire, on the
  desktop, the web and the server's sign-in animation choice.
  - The setting becomes "Match skin" or "Off". Only Cursed has one, so everyone else
    unlocks straight to the Dashboard.
  - Copper Circuit keeps its look but has no animation.
  - A saved choice of a removed animation reads as "Match skin".
  - Older apps already ignore unknown values, so nothing breaks across versions.

## Left to the builder

- Exact spacing and type scale, within the page 1 rule: more room, nothing cramped.
- How the "from X" dropdown resets to inherited (a "Use inherited" item is fine).
- The cron parsing library, and how to read last-run status on hosts without a journal
  (syslog grep, or show "unknown").
- The order in which pages ship; each page should land on desktop, web and Android
  together.

## Related issues

- #126: desktop Touch ID unlock.
- #127: metrics off doesn't stop disk alerts. Fixed by Ignore mounts and by honouring
  metrics off.
- The folder sudo-fill bug on Android: the parity tests above must cover it.
