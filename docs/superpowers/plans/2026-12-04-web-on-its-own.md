# The Web Page on Its Own, and Discovery on the Server (0.4.2)

**Goal:** a team can start and run OpnTerm from the browser alone, with no
desktop app ever installed (the way Termix is used), and the server discovers
and maps its own network. The server still never sees the vault: everything
secret is encrypted and decrypted in the browser tab, as today.

**Requests:**

- "Phase 2" of the 0.4.1 plan (`2026-12-04-web-like-the-app.md`): importing,
  restoring a backup, discovery.
- Issue #67's checklist "Web on its own", issue #66 (no "use the OpnTerm app"
  dead ends) and issue #68 (discovery scanned by the server).
- The owner, 2026-12-04: discovery on the server is **on by default**, and it
  should do what **Panopticon** does in the owner's Abyssal Arsenal
  (`AbyssalOath/abyssal-arsenal`, `crates/arsenals/panopticon` and
  `crates/web/src/panopticon_*.rs`): "network discovery, device inventory, and
  topology mapping, run from the control plane itself, not a host agent".

**Design reference:** the desktop app's Discovery tab
(`crates/opnterm-ui/src/discovery.rs`), Scan network dialog, SSH config
import, Export workspace and Restore from backup, and Panopticon's scan,
inventory and topology pages. The web page keeps the app's layout from 0.4.1.

**Not in this release:** sign-in passkeys from any passkey manager (#70), the
installer's admin account and sign-in by username (server-web plan 5b to 5d),
the app's "Connect to a server" and "Manage server…" (2a, 2b), and part 7's
browser-only lifecycle test and screenshots. Those were planned for 0.4.3
and are now 0.4.4.
Of Panopticon, only discovery, inventory and topology: no network access
control, RADIUS, enforcement, captive portal, rogue DHCP detection or switch
traffic graphs.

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
| Owner answers to the questions below | Done | 2026-12-04 · see the commit · LordSodomiser (Claude), the owner's answers |
| 1: getting hosts in: SSH config import, workspace export and import, Duplicate host | Done | 2026-12-04 · see the commit · LordSodomiser (Claude) |
| 2: back up and restore in the browser | Done | 2026-12-04 · see the commit · LordSodomiser (Claude) |
| 3: no "use the OpnTerm app" dead ends (#66) | Done | 2026-12-04 · see the commit · LordSodomiser (Claude) |
| 4: discovery on the server: the scan, its settings and limits | Done | 2026-12-04 · see the commit · LordSodomiser (Claude) |
| 5: discovery in the web page: the Discovery tab and the inventory | Done | 2026-12-04 · see the commit · LordSodomiser (Claude) |
| 6: topology: switches, LLDP and CDP neighbours, where each device is plugged in | Done | 2026-12-04 · see the commit · LordSodomiser (Claude) |
| 7: the browser-only lifecycle test, docs and screenshots | Docs done; the test and screenshots moved to 0.4.4 | 2026-12-04 · see the commit · LordSodomiser (Claude) |

## Decisions (2026-12-04, with the owner)

- **0.4.2 is "the web on its own"**, so it ships soon. Anything else waits for
  0.4.3.
- **Discovery on the server is on by default, for admins.** Invited users
  start without it: an admin turns it on for each person who needs it
  (**Allow discovery** in the user list, like **Allow server sessions**).
- **Inventory:** each person sees their own scans, and admins see everyone's.
  An admin can turn on **Shared inventory**, so everyone allowed to use
  discovery sees one inventory.
- **Docker networking** is asked by the installer, and the docs and the
  Discovery tab say what each choice can and cannot find.
- **ARP and DHCP capture** is opt-in, from the installer.
- **Scheduled scans** can be turned on and off by an admin.
- **Switch secrets** (SNMP) are kept encrypted on the server.
- **Discovery works like Panopticon:** it runs in the server itself, with no
  agent on any host. It scans, keeps an inventory of what it found and maps
  how the network is connected.
- **The web page is built as if there were no apps.** A feature is done when
  it works in the browser alone. Any text that sends someone to the app is a
  bug, unless a browser truly cannot do it, and then the text says why.

## Shared rules

- **The vault stays end to end.** Imports, exports, backups and restores are
  read and written in the browser tab. The server stores only what the vault
  already stores: encrypted items.
- **Discovery data is not secret, but it is the server's.** Addresses, names,
  MACs, open ports and device types are kept by the server in plain form,
  like the Dashboard's monitoring data. They are never put in the vault, never
  synced to devices, and never in workspace exports. **Add as host** copies
  what the person picks into their own vault, encrypted in the tab.
- **Reuse, don't fork.** The scan is `crates/opnterm-scan`; device types are
  `opnterm-state`'s `device_kind`; remembering, new, gone and changed are
  `opnterm-state`'s `inventory` (discovery part 5). The server runs the same
  code the app runs, so both find the same things.
- **Code from Panopticon** (Abyssal Arsenal's `LICENSE`: AGPL-3.0-or-later)
  may be reused in `apps/opnterm-server`, which is AGPL-3.0-or-later too,
  with a line naming where it came from. The shared crates (`opnterm-scan`,
  `opnterm-state`) are GPL-3.0-or-later, so Panopticon code is not copied
  into them: what they need is written for them, and Panopticon-derived code
  stays in the server (question 8).
- **The 0.4.1 rules stay:** the app is right where the two differ, the CSP
  forbids inline styles, the bundle stays inside its size budget, and every
  part keeps `tests/web` green and adds its own browser test.
- **Repo rules:** SPDX headers (AGPL for the server and `deploy/`), the checks
  in CLAUDE.md, conventional commits, no em dashes. Take the next free server
  migration number on main when you get there.

## Part 1: getting hosts in

- **Import SSH config…:** in a workspace's and a folder's menu, as in the app. The person picks `~/.ssh/config`
  (a file upload, read in the tab, never sent to the server as a file). The
  app's preview dialog: hosts found, what is new or the same, `Include` lines
  that a browser cannot follow listed by name, jump hosts and identity files
  noted. It reuses `opnterm-state`'s `ssh_config` and `ssh_config_import`
  (moved to a crate the web can use, or built for wasm, whichever is smaller).
- **Export workspace…:** in the workspace's menu, the app's file (`opnterm-core::export`), with the
  same choices (with or without secrets, passphrase), made in the tab and
  downloaded. The app can import it, and the other way round.
- **Import workspace:** the app's preview (`preview_import`) and apply
  (`apply_import_mapped`), into the current workspace or a new one, saved
  through sync as every other change.
- **Duplicate…:** in the host's menu: a copy named "<name> copy", opened in
  the editor. The app has no Duplicate for hosts yet (only for snippets and
  highlighting profiles), so it gets the same entry, keeping the two alike.
- **Tests:** a browser test imports a config file and an app-made export,
  exports and re-imports a workspace, and duplicates a host. Native tests of
  any code moved for wasm.

## Part 2: back up and restore in the browser

- **Restore from backup…:** in Settings > General, next to **Back up
  OpnTerm…**, as in the app (whose File menu on macOS has them too). The person picks an `.opnbackup` and types its password;
  the tab decrypts it (`opnterm-core::backup::read_backup`), shows what it
  holds, and makes **new workspaces** from it, as the app does (never merging).
  The workspaces become server workspaces of this account (question 7):
  - one screen: the backup's workspaces, each with a tick (all ticked), and
    **Restore**;
  - a workspace whose name is already taken gets " (restored)" added, so
    nothing is overwritten and nothing more is asked;
  - afterwards a short note says what was restored and what was skipped, and
    the restored workspaces open in the sidebar.
  Highlighting profiles and skins in the backup are listed and skipped, since
  the browser has only the built-in ones.
- **Back up:** **Back up OpnTerm…** writes the same `.opnbackup`, in the tab,
  for the workspaces this browser has unlocked, so a browser-only team can
  keep a copy off the server.
- **Tests:** restore an app-made backup in the browser and connect to a host
  from it; a backup made in the browser restores in the app's code
  (`read_backup` in a native test).

## Part 3: no "use the OpnTerm app" dead ends (#66)

Every message that sends someone to the app, as of 0.4.1, and what it becomes:

| Where | Today | In 0.4.2 |
|---|---|---|
| `connect.rs`: saved credential deleted | "Choose another … or use the OpnTerm app" | A **Choose a credential** button opens the host editor's Credential section. |
| `connect.rs`: changed host key | "remove the old one in the OpnTerm app" | **Forget the old key** (after the warning, as the app asks), then connect. |
| `connect.rs`: algorithms | "Allow more algorithms … in the OpnTerm app" | The host editor's Advanced tab edits the algorithm sets, as the app does. |
| `connect.rs`: SSH agent, proxy command | "Use the OpnTerm app" | Stays a browser limit; says why (a page cannot reach an agent or run a command) and offers a jump host or a key instead. |
| `transfer.rs`: downloads over 256 MiB outside Chrome or Edge | "Use Chrome or Edge, or the OpnTerm app" | Stays a browser limit; the text says why. |
| `files.rs`: folders | "… or use the OpnTerm app" | Stays a browser limit (folders are not uploaded); says why. |
| Host editor: port forwards, terminal settings | "edited in the apps" | Terminal settings are edited in the browser. Port forwards show the server's tunnels for the host and **New tunnel**, since a page cannot listen on a port. |
| `editing.rs`: "A custom set (made in the apps)" | read only | Editable with the algorithms above. |

- **Tests:** each case in `tests/web`, with its fixture (a deleted
  credential, a changed host key, a host needing a legacy algorithm).

## Part 4: discovery on the server

- **Where it runs:** in `apps/opnterm-server`, a `discovery` module that
  drives `opnterm-scan` on the server's own network stack, as Panopticon
  drives nmap from its control plane. No nmap: OpnTerm's scanner already does
  ping, ports, names (Bonjour, NetBIOS, UPnP, SNMP, reverse DNS), banners,
  MACs and the manufacturer, without admin rights.
- **What it sees from Docker** (question 2): the installer asks "Let
  discovery see this network fully?" and writes the answer.
  - **Bridge** (the default, as today): the server reaches the LAN through
    Docker's NAT. Ping, open ports, reverse DNS, NetBIOS and SNMP names
    work; **MAC addresses, manufacturers, Bonjour and UPnP names do not**,
    and device types are guessed from less (Panopticon has the same limit).
  - **Host networking** (`network_mode: host`): the server sees the
    machine's networks directly, so it finds everything the app finds. The
    server's port is then the machine's own port, not a published one, and
    the installer checks that it is free.
  - The server knows which one it is in (`OPNTERM_DISCOVERY_NETWORK=bridge`
    or `host`, written by the installer), and the Discovery tab shows a note
    on bridge networking: "This server is on Docker's bridge network, so
    scans find addresses, ports and some names, but no MAC addresses,
    manufacturers or Bonjour names." `docs/SERVER.md` has the same table.
- **Who may scan** (question 1): admins always. Members only when an admin
  has turned on **Allow discovery** for them in Users and invites (off for
  every new and existing member). Disabled accounts never.
- **Who sees what** (question 5): each scan belongs to the person who ran
  it. Members see their own; admins see everyone's, with who ran each. With
  **Shared inventory** on (Settings > Features, off by default), everyone
  allowed to use discovery sees one inventory of the server's networks.
- **What may be scanned:** the server's own networks (its interfaces), and
  ranges the person types, both limited by the relay's rules
  (`OPNTERM_RELAY_ALLOW`, `OPNTERM_RELAY_DENY` and the built-in rules), so
  discovery never reaches what the relay may not. New settings in `.env`:
  `OPNTERM_DISCOVERY` (`true`; `false` turns it off on the server entirely),
  `OPNTERM_DISCOVERY_MAX_ADDRESSES` (a /22, 1024, per scan), and one scan at
  a time per account, three on the server.
- **Passive listening:** a Bonjour (mDNS) listener, as Panopticon's: an
  ordinary multicast socket, no privileges, so devices that only announce
  themselves are found between scans. It needs host networking to hear the
  LAN.
- **ARP and DHCP capture (opt-in, question 3):** off unless the installer's
  question "Listen for devices passively (needs extra network rights)?" is
  answered yes, which adds `cap_add: [NET_RAW]` (only that one) and
  `OPNTERM_DISCOVERY_CAPTURE=true`. The capture reads ARP (address and MAC)
  and DHCP requests (the client's hostname, vendor class and parameter list,
  for the device type), like Panopticon's `panopticon_arp.rs`, never in
  promiscuous mode. It needs host networking to see the LAN. Without the
  right, the server never opens a raw socket, and Settings says the capture
  is off and how to turn it on.
- **Scheduled scans (question 6):** **Scheduled scans** in Settings > Features
  (off by default). When on, an admin can set a network to be scanned every
  15 minutes to every day, so the inventory stays fresh (Panopticon's refresh
  loop), and anyone allowed to use discovery can schedule their own scans.
  Turning it off stops every schedule. Watching and alerting (#30) stays for
  later.
- **API:** start a scan, watch its progress (streamed, like the app's scan),
  stop it, read the inventory, change a device (name, type, notes), forget a
  device or a network. All behind sign-in, with the same checks as the admin
  API, and logged like the relay: who scanned which range, when, and how many
  devices were found (no names or banners in the log).
- **Storage:** server tables for networks, devices, their addresses, ports
  and history, holding what `opnterm-state::inventory` holds on the app.
  In server backups (they are not secret); `--restore` brings them back.
- **Tests:** permission checks (admin, member with and without Allow
  discovery, disabled account, `OPNTERM_DISCOVERY=false`), who sees which
  scans with Shared inventory off and on, range limits and the relay's rules,
  a scan of the test fixtures' network, the inventory's new, gone and
  changed, schedules on and off, capture off without `NET_RAW`, the log.

## Part 5: discovery in the web page

- **The Discovery tab**, as the app's: opened with **Scan network…** in a
  workspace's or folder's menu (Add as host puts hosts there), a tab like
  Dashboard and Metrics.
  - The scan bar: the network (the server's interfaces, or a range), **Scan**,
    progress, **Stop**.
  - The table: status (new, gone, changed), name, address, MAC, manufacturer,
    type, OS, open services, first and last seen; sort and filter; grouped by
    subnet (Panopticon's grouping).
  - The details pane: everything known, notes, the type override, the
    history.
  - Actions: **Add as host** (into the person's vault, in the tab),
    **Connect** (SSH or Telnet through the relay), **Open in browser** for web
    ports, **Copy**, **Wake** (Wake-on-LAN from the server), **Export** (CSV or
    JSON, made in the tab).
- **Known hosts:** a device that is already a host in one of the person's
  workspaces shows its host name and a link to it (matched in the tab, since
  the server cannot read the vault).
- **Settings, for admins:** in Features, **Network discovery** (on),
  **Shared inventory** (off), **Scheduled scans** (off), and whether the
  passive capture is on (set by the installer); in Users and invites, **Allow
  discovery** per member (off).
- **Bridge note:** on bridge networking the tab shows what scans cannot find,
  as in part 4.
- **Tests:** a browser test runs a scan of the fixtures, adds a device as a
  host and connects to it, edits a device, exports, and checks that a member
  without permission sees no Discovery tab.

## Part 6: topology

Panopticon's Topology page, for networks with managed switches.

- **Switches:** an admin adds a switch (address and SNMP v2c community, or
  v3 user and keys).
- **The switch secrets (question 4):** the server has to use them itself, on
  a schedule, so they cannot be end to end encrypted like the vault (only the
  browser holds the vault's keys). They are kept **encrypted on the server**,
  as credentials kept on the server are (level 2): sealed with a key from
  `OPNTERM_SECRET_KEY`, opened only in memory to poll, never sent back to a
  browser after saving (the form shows "saved; type a new one to change
  it"), never logged, and in backups only in sealed form. Only admins add,
  change or remove switches. `docs/SECURITY-MODEL.md` says so.
- **Neighbours:** the server polls each switch over SNMP for LLDP (every
  vendor) and CDP (Cisco) neighbours, as Panopticon's
  `panopticon_neighbors.rs` and `panopticon_topology.rs` do, and the
  forwarding table, so each inventory device shows the switch and port it is
  plugged into.
- **The map:** a Topology view in the Discovery tab: switches, access points,
  phones and servers as boxes, links labelled with their ports, inventory
  devices under the port they are on. Drawn in the page (SVG, no new
  library), in the skin's colours.
- **Tests:** the LLDP and CDP parsers and the forwarding table on recorded
  SNMP walks (no switch needed), the secrets sealed at rest and never in an
  API answer, and the map in a browser test on seeded data.

## Part 7: the browser-only lifecycle test, docs and screenshots

**Moved to 0.4.4, except the docs** (the owner, 2026-12-04; first to 0.4.3): see "Changes to
the plan".

- **`tests/web`: a test that never uses an app or seeding.** From a fresh
  server: the setup link, the admin account and recovery key, two-factor, an
  invite and a member, importing an SSH config, a scan and Add as host, a
  terminal and Files, an export and a backup, a restore, a lock and unlock,
  sign out. Every part above adds its step to it.
- **Docs:** `docs/SERVER.md` (Web client and a new Discovery section with the
  Docker networking choice and the settings), `docs/SECURITY-MODEL.md` (what
  the server learns from discovery, and the switches' SNMP secrets),
  `docs/FEATURES.md`, and new screenshots of the Discovery tab and the map.
- **Plans:** the discovery plan's part 7 points here.

## Questions for the owner (answered 2026-12-04)

1. **Members and discovery:** invited users start without it; only an admin
   turns it on, per user. (Part 4, Who may scan.)
2. **Docker networking:** the installer asks; the docs and the Discovery tab
   say how the choice changes what scans find. (Part 4.)
3. **ARP and DHCP capture:** opt-in. (Part 4.)
4. **SNMP secrets:** yes, kept encrypted. End to end is not possible for a
   secret the server must use by itself, so they are encrypted at rest with
   the server's key. (Part 6.)
5. **Inventory:** own scans for members, all for admins, and a **Shared
   inventory** switch for admins. (Part 4.)
6. **Scheduled scans:** in, behind a switch. (Part 4.)
7. **Restore in the browser:** left to us, for ease of use: new workspaces in
   the account, all ticked, " (restored)" on a taken name, no further
   questions. (Part 2.)
8. **Panopticon's code:** Abyssal Arsenal's `LICENSE` says AGPL-3.0-or-later
   (GPL 3 plus the clause for software used over a network), the same as the
   server. For now Panopticon-derived code goes only in the server; the
   shared GPL crates get their own code. Nothing to decide unless you later
   want Panopticon code in the desktop app too. (Shared rules.)

## Changes to the plan
- 2026-12-04, the owner's answers: discovery is admin-only until an admin
  allows a member, the inventory is per person unless an admin shares it,
  scheduled scans and the passive capture are switched, the installer asks
  about Docker networking, switch secrets are encrypted at rest, and
  Panopticon code stays in the server. See the questions above.
- 2026-12-04, part 1 done. The SSH config reader and the import rows and
  plan moved from `opnterm-state` to `opnterm-core` (`ssh_config`,
  `ssh_config_import`), with the export dialogs' texts (`export_flow`, the
  old `opnterm-state::transfer`). The app keeps the same paths through
  re-exports. `export` builds for the browser too: `plan_import` works out
  what an import writes without the app's store, and `apply_import_mapped`
  saves that plan. In the browser, `Include` lines are listed and not
  followed, and key files cannot be read, so imported hosts ask for the
  password (the dialog says which keys to add under Credentials). The page
  also asks for the user name for hosts with no `User` line, which `ssh`
  would take from the computer. Import… is in the workspace's and a
  folder's menu, as in the app; from the workspace's menu it can also go
  into a new workspace. The app's host menu has Duplicate… too
  (`HostForm::duplicate_of`). The web size budget went from 1728 to
  1792 KiB (the bundle is 1731 KiB): the export file is now read and
  written through `serde_json::Value`, as the page reads records, which
  saved 30 KiB of the growth.
- 2026-12-04, part 2 done. The restore rules the app and the page share
  (new names with " (restored)", the plan's notes, the passphrase check,
  the error texts) moved from `opnterm-state::app_backup` to
  `opnterm-core::backup_flow`, and workspace names to
  `opnterm-core::workspace_names`; the app keeps the same paths. `backup`
  builds for the browser. Back up OpnTerm… and Restore from backup… are a
  "Backup" row in Settings > General. The page's backup holds every
  workspace of the account (they are all server workspaces, unlike the
  app's, which holds only Local ones), so the app restores it as Local
  workspaces. The restore screen also lets you untick a workspace. The
  backup's settings are left out with the profiles and skins. Exports and
  backups are written through `serde_json::Value`, which is wiped
  (`opnterm_core::json::wipe`) once written, so no copy of a secret stays
  in memory.
- 2026-12-04, part 3 done. A changed host key was already handled in the
  browser (Replace saved key…, then Replace and connect), so that row
  needed only its test. When a host can't be opened, the error banner
  offers the fix: **Choose a credential** (a deleted credential, or the
  SSH agent) opens the host editor on General, and **Choose a jump host**
  (a proxy command) opens it on Advanced (`connect::PlanFix`). The
  failing host may be a jump host, so the button names that host. Serial,
  RDP and VNC say why they can't open. SSH algorithms has a fourth choice,
  **Choose each one**: the app's Allow legacy algorithms and the four
  kinds' checkboxes, with at least one of each kind. The Terminal tab
  edits scrollback, font size, session logging and filling the sudo
  password for the apps. The page's own terminal still keeps 5000 lines
  and the skin's font size, and does not log or fill sudo passwords; the
  tab says so. The number parsers moved from `opnterm-state::host_draft`
  to `opnterm-core::forms`. The Forwarding tab shows the server's tunnels
  for an SSH host, with **New tunnel** and Remove, which change at once.
  A host whose credential the server does not keep is told how to set
  that up. The browser test is `w17_dead_ends`, with an app-made backup
  (`tests/web/fixtures/dead-ends.opnbackup`). Its tunnel step needs server
  sessions, so the test seed turns them on when
  `OPNTERM_SEED_SERVER_SESSIONS` is set, and `run.sh` sets that and a
  sessions key for this test only. The web size budget went from 1792 to
  1856 KiB (the bundle is 1796 KiB).
- 2026-12-04, part 4 done. The app's discovery logic (device types and
  their rules, the found device, targets and ports, the inventory, scan
  import) moved from `opnterm-state` to a new crate, `opnterm-discovery`,
  so the server and the page share it; `opnterm-state` re-exports it and
  keeps saving to the app's store, and `NetworkRow` moved to
  `opnterm-core::discovery_types`. The scanner's device becomes the
  table's with `discovery::from_scan` (feature `scan`, the old
  `opnterm-ui` code), and `wire` (feature `proto`) converts it to and from
  the API's `opnterm_proto::discovery::Device`. The server's
  `discovery` module follows a scan through an event cursor
  (`GET /v1/discovery/scans/{id}?after=N`, polled) rather than a stream,
  keeps running and recent scans in memory for an hour, and remembers a
  finished scan per network: the server's own subnet that holds the
  address, else the subnet typed, else its /24, matched by subnet and
  gateway MAC as the app does. A network belongs to the account whose scan
  found it; without Shared inventory, a scan is matched only against its
  own account's networks (an admin's too). Addresses and ports the relay
  refuses are left out of a scan, and the answer says how many; a scan
  with none left is refused. Passive sightings mark devices already
  remembered (by address, or by MAC for a DHCP request with no address);
  they never add one. The DHCP parameter list is not kept, since the
  device-type rules have nothing to match it with yet. The ARP and DHCP
  capture is a separate program, `opnterm-capture`, with the one file
  capability; the server reads its lines, so the server process never
  holds `NET_RAW`. In capture mode the installer also lifts
  `no-new-privileges` for the server's container, without which the file
  capability is not granted. With host networking the server listens on
  `OPNTERM_PORT` of the machine (new `OPNTERM_BIND`, 127.0.0.1 behind the
  bundled Caddy, which runs with host networking too), tunnels listen on
  127.0.0.1 only, published tunnels are refused, and the relay refuses
  only the machine's own addresses, not its networks. The admin's settings
  carry `discovery` (Network discovery, Shared inventory, Scheduled
  scans), users carry `discovery` (Allow discovery), and the log is
  `/v1/admin/discovery/log`. Database migration 11. The tests are
  `apps/opnterm-server/tests/discovery.rs` and new `install.bats` cases.
- 2026-12-04, part 5 done. The page talks to the server through new
  calls in `opnterm-sync::discovery` and `opnterm-web-core::server::discovery`;
  the tab's own logic (grouping by subnet, the saved hosts a device is,
  progress, export names, the details) is `opnterm-web-core::discovery`, and
  the tab is `apps/opnterm-web/src/discovery.rs`. The page shows the
  server's type guess as sent (`wire::from_wire_as_sent`), so the
  device-type rules are not built into the page. **Wake** needed a server
  call, `POST /v1/discovery/networks/{id}/devices/{key}/wake`, which sends
  the packet on the server's network the address is on (refused when the
  MAC is not known or the relay refuses the address). The history in the
  details needed three new fields on the API's `Device` (`addresses`,
  `other_names`, `kinds_seen`, newest first), filled when the server reads
  one device. Allow discovery is in Users only: invites carry no per-person
  settings, so an invited person starts without it and an admin allows them
  afterwards. Scheduled scans are made and paused in the tab (they show
  when an admin turned them on), and the scans log is in Settings, Sessions.
  Connect uses the first saved host with that protocol at the address (the
  details list them by workspace, then name), and adds one first when there
  is none. The web size budget went from 1856 to 1984 KiB (the bundle is
  1935 KiB; the tab is about 145 KiB of it). The test is
  `tests/web/w18_discovery.py`; `w11_window` lists Scan network… in an
  admin's workspace menu.
- 2026-12-04, part 6 done. The SNMP walker is in `opnterm-scan` (`snmp`):
  the BER moved there from `names::snmp`, which uses it; v2c, and v3 with
  the user-based security model, SHA-1 or SHA-256 authentication and AES-128
  privacy (MD5 and DES are not offered). Tables are read with GetBulk.
  `topology` reads LLDP-MIB, CISCO-CDP-MIB, IF-MIB and the forwarding table
  (Q-BRIDGE-MIB, else BRIDGE-MIB). It was written new from the MIBs, not
  ported from Panopticon. A port is an uplink when its neighbour is a switch
  or router, or one of the polled switches; each address goes on a port
  that is not an uplink, the one with the fewest addresses when there are
  several. The server keeps switches in `discovery_switches` (database
  migration 12). Their secrets are sealed with a new subkey of
  `OPNTERM_SECRET_KEY` (`switch_seal`, bound to the switch's id). A switch is
  an IP address (no host names), checked against the relay's rules when
  saved and at each poll. It is polled when saved, on Poll now, and every 15
  minutes while Network discovery is on. The calls are
  `/v1/discovery/switches` (admins add, change and remove),
  `/v1/discovery/switches/{id}/poll` and `/v1/discovery/topology`. In the
  topology, admins see every address on a port; members see the devices of
  the inventory they see, and a count of the others. The map is a
  **Devices | Map** choice in the Discovery tab, and admins manage the
  switches there (not in Settings); the details pane says where a device is
  plugged in. The recorded walks (`crates/opnterm-scan/tests/walks`) are
  written in `snmpwalk -On` form from the MIBs, not captured from real
  switches. The tests are `crates/opnterm-scan/tests/topology.rs` (the
  parsers, and the client against a pretend switch over v2c and v3, from
  the `agent` feature), `switches_and_the_topology` in
  `apps/opnterm-server/tests/discovery.rs`, and `tests/web/w19_topology.py`,
  which runs two pretend switches (`fake_snmp_agent`, built by `run.sh`).
  `docs/SECURITY-MODEL.md` has a Network discovery section. The web size
  budget went from 1984 to 2048 KiB (the bundle is 1985 KiB; the map is
  about 50 KiB of it).
- 2026-12-04, the owner: 0.4.2 ships without part 7's lifecycle test and
  screenshots, which move to 0.4.3. The docs were brought up to date for the
  release: `docs/SERVER.md`'s Web client (importing, Export workspace,
  Duplicate, backups and restore, the host editor's Advanced, Terminal and
  Forwarding tabs, the fix buttons on errors, and what a browser can't do)
  and Network discovery (the Discovery tab, the map and its switches),
  `docs/ROADMAP.md` and the README. `docs/SECURITY-MODEL.md` was done in part
  6. `docs/FEATURES.md` lists the apps' features and is unchanged. Also for
  the release: `capture_is_off_without_net_raw` now expects the helper's
  "Linux only" outside Linux, where it failed on macOS CI.
- 2026-12-04, the owner: 0.4.3 is a small release of fixes (the w8_setup
  test after the resume cookie, a terminal resize while connecting reaching
  the host (#81), Kept on the server folded to one line (#82)). Part 7's
  lifecycle test and screenshots move to 0.4.4, with the rest that was
  planned for 0.4.3 (#70, the installer's admin account and sign-in by
  username, the app's Connect to a server).
- 2026-12-05: 0.4.4's scope, with #84, the web check link and #78 added, and
  0.4.5 (everyday ease) are in
  [0.4.4 and 0.4.5](2026-12-05-0.4.4-and-0.4.5.md).
