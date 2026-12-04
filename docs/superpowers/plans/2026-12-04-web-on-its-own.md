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
the app's "Connect to a server" and "Manage server…" (2a, 2b). Those are 0.4.3.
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
| Owner answers to the questions below | Not started | |
| 1: getting hosts in: SSH config import, workspace export and import, Duplicate host | Not started | |
| 2: back up and restore in the browser | Not started | |
| 3: no "use the OpnTerm app" dead ends (#66) | Not started | |
| 4: discovery on the server: the scan, its settings and limits | Not started | |
| 5: discovery in the web page: the Discovery tab and the inventory | Not started | |
| 6: topology: switches, LLDP and CDP neighbours, where each device is plugged in | Not started | |
| 7: the browser-only lifecycle test, docs and screenshots | Not started | |

## Decisions (2026-12-04, with the owner)

- **0.4.2 is "the web on its own"**, so it ships soon. Anything else waits for
  0.4.3.
- **Discovery on the server is on by default.** Admins can always use it.
  **Settings > Features** has a switch, **Members may use discovery**, so an
  admin can take it away from invited users (on by default; see question 1).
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
- **Code from Panopticon** is AGPL-3.0-or-later, like the server, so it may be
  reused in `apps/opnterm-server` with a line naming where it came from. Code
  in the shared crates (`opnterm-scan`, `opnterm-state`) is GPL-3.0-or-later:
  Panopticon code goes there only if its copyright holder relicenses that
  code (question 8).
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
  The workspaces become server workspaces of this account (question 7).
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
- **What it sees from Docker:** behind Docker's bridge network the server
  reaches the LAN through NAT: ping, ports and names work, but MACs and
  Bonjour and UPnP answers do not (Panopticon has the same limit). Host
  networking sees everything. The installer asks which one (question 2).
- **Who may scan:** admins always; members while **Members may use discovery**
  is on. Disabled accounts never.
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
  LAN. ARP and DHCP capture need `CAP_NET_RAW` and are question 3.
- **Scheduled scans:** an admin can set a network to be scanned every 15
  minutes to every day, so the inventory stays fresh (Panopticon's refresh
  loop). Watching and alerting (#30) stays for later.
- **API:** start a scan, watch its progress (streamed, like the app's scan),
  stop it, read the inventory, change a device (name, type, notes), forget a
  device or a network. All behind sign-in, with the same checks as the admin
  API, and logged like the relay: who scanned which range, when, and how many
  devices were found (no names or banners in the log).
- **Storage:** server tables for networks, devices, their addresses, ports
  and history, holding what `opnterm-state::inventory` holds on the app.
  In server backups (they are not secret); `--restore` brings them back.
- **Tests:** permission checks (admin, member with and without the switch,
  disabled account, `OPNTERM_DISCOVERY=false`), range limits and the relay's
  rules, a scan of the test fixtures' network, the inventory's new, gone and
  changed, the log.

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
- **Settings > Features:** **Network discovery** (on) and **Members may use
  discovery** (on); scheduled scans per network for admins.
- **Tests:** a browser test runs a scan of the fixtures, adds a device as a
  host and connects to it, edits a device, exports, and checks that a member
  without permission sees no Discovery tab.

## Part 6: topology

Panopticon's Topology page, for networks with managed switches.

- **Switches:** an admin adds a switch (address and SNMP v2c community, or
  v3 user and keys; question 4 is where these are kept).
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
  SNMP walks (no switch needed), and the map in a browser test on seeded data.

## Part 7: the browser-only lifecycle test, docs and screenshots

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

## Questions for the owner

1. **Members and discovery.** Read as: discovery is on, admins always have
   it, and **Members may use discovery** is on by default and can be turned
   off. Is that right, or should members start without it?
2. **Docker networking.** To see MACs and Bonjour, the server needs host
   networking (`network_mode: host`), which also changes how its port is
   published. Should the installer ask ("Let discovery see this network
   fully"), with bridge networking as the default as today?
3. **ARP and DHCP capture.** Panopticon listens to ARP and DHCP to find quiet
   devices and to classify them by their DHCP fingerprint. That needs
   `CAP_NET_RAW` in a container that drops every capability today. Include it
   (opt in from the installer), or leave it out of 0.4.2?
4. **SNMP secrets for topology.** The server must keep switch communities and
   SNMPv3 keys to poll them: a server-held secret, like credentials kept on
   the server (level 2), encrypted with the server's key, admin-only. Is that
   acceptable, or should topology wait?
5. **Who sees the inventory.** One inventory for the whole server, seen by
   everyone allowed to use discovery? Or each person sees their own scans,
   and admins see all?
6. **Scheduled scans in 0.4.2,** or only scans someone starts?
7. **Restoring a backup in the browser** makes new workspaces on the server
   for this account. Is that what you want, or should the browser restore
   only into Local workspaces of the app (which a browser does not have)?
8. **Panopticon's code.** It is AGPL like the server, so the server may reuse
   it. For parsers that belong in the shared, GPL crates (LLDP and CDP, DHCP
   fingerprints), do you, as its copyright holder, relicense those pieces to
   GPL-3.0-or-later, or should they stay in the server?

## Changes to the plan
