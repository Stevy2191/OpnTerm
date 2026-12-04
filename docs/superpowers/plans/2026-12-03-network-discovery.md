# Network Discovery Plan

**Goal:** grow "Scan network" into a full network discovery tool. It finds every
device on a network, with:

- its name, MAC address and manufacturer;
- its type and OS;
- its open services, and quick actions on it.

Networks are remembered so you see what's new wherever you are, and you can
watch a network for changes. Everything runs on the computer, offline, with no
admin rights and nothing sent anywhere.

The spec is GitHub issue Stevy2191/OpnTerm#31 (the overview) and its pieces
#25–#30. The owner asked for this on 2026-12-03. The issues are the requirements
and this plan is the order and the rules.

It builds on what exists:

- `crates/opnterm-scan`: interfaces, reachability, a ping sweep with
  unprivileged ICMP, port probes and reverse DNS.
- The Scan network dialog in `crates/opnterm-ui/src/scan.rs`.

## Progress (keep this up to date)

**Rule for everyone working on this plan, people and agents:**

- Read this section first.
- Before you start a part, mark it "in progress (name, date)".
- When it's done, tick it in the same push that lands it, with the date, the
  commit and who did it.
- Write any change of decision or scope under "Changes to the plan", with the
  date and why.
- Close the part's GitHub issue from the commit (`Closes #NN`).

| Part | Issue | Status | Done (date · commit · who) |
|---|---|---|---|
| 1. MAC address and manufacturer | #25 | Done | 2026-12-03 · ea9bedf · Stevy2191 (Claude) |
| 2. Device names: Bonjour, NetBIOS, UPnP, SNMP | #26 | Done | 2026-12-03 · 71beda3 · Stevy2191 (Claude) |
| 3. Full discovery view: table, details, actions, export, Wake-on-LAN | #28 | Done | 2026-12-03 · 0f2f264 · Stevy2191 (Claude) |
| 4. Device type and OS | #27 | Done | 2026-12-03 · 28b0201 · Stevy2191 (Claude) |
| 5. Remember networks and devices: new, gone, changed | #29 | Done | 2026-12-03 · 22e358f · LordSodomiser (Claude), from Stevy2191's start |
| 6. Watch a network and alert | #30 | Not started | |
| 7. Discovery on the server | #68 | Moved to `2026-12-04-web-on-its-own.md` (0.4.2), parts 4 to 6 | |

### Changes to the plan

- 2026-12-03 (owner): added part 7, discovery on the server. The owner wants the server, as the main controller, to discover and watch its own network as well. Parts 1–6 are unchanged and stay local to the computer.
- 2026-12-03 (part 4): three of the planned type signals are left out or limited, to keep the scanner safe and its dependencies small.
  - **SMB OS string: not read.** Modern Windows turns SMB1 off, and SMB2 gives the OS version only after a hand-built NTLMSSP exchange. The rule table keeps its `smb` matcher, but nothing feeds it yet.
  - **Ping TTL: macOS only.** macOS hands the IP header to unprivileged ICMP sockets; Linux does not, and reading the TTL there needs `IP_RECVTTL` and control-message parsing in unsafe code.
  - **HTTPS page titles: not fetched.** That would need TLS that accepts any certificate. Only plain HTTP (ports 80 and 8080) is asked for its `Server` header, title and login realm; a redirect to HTTPS still gives its `Server` header.
- 2026-12-04 (owner): part 7 is built in the 0.4.2 plan
  (`2026-12-04-web-on-its-own.md`), parts 4 to 6, after Panopticon in the
  owner's Abyssal Arsenal: discovery, inventory and topology run from the
  server itself. It is **on by default**, not opt-in, and admins can let
  members use it or not. The app's own scans (parts 1 to 6 here) are
  unchanged.
- 2026-12-03 (part 5): the network identity and when a scan is remembered.
  - **No Wi-Fi name on macOS.** macOS gives the Wi-Fi name (SSID) only to apps with Location Services permission, and redacts it in the command-line tools (`networksetup`, `ipconfig`, `wdutil` without sudo). Asking for location access to name a network is not worth it, so macOS networks are known by subnet and gateway MAC only. Linux reads the name with `iwgetid`, else NetworkManager (`nmcli`).
  - **Only finished scans of one network this computer is on are remembered.** A stopped scan would show devices as gone, and a routed or VPN range has no gateway MAC to know it by. Scans that cover more than one network are not remembered either. The network bar says why.
  - **Gone only where the scan looked.** A remembered device counts as gone only when the scan covered its last address, so scanning part of a network does not lose the rest. A port counts as closed only when the scan tried it.
  - **When two networks cannot be told apart, nothing is saved.** If the gateway MAC was not learned this time and the Wi-Fi name does not settle it, the scan is not remembered rather than mixing two networks' devices.
  - **A device missing its MAC this time is matched by address.** When the neighbour table did not have its MAC, a device is taken to be the one remembered at that address, so it does not show as New.

## Shared rules (from #31)

- **Only where the user chose.** Scans only touch the networks and addresses the
  user picked or, when watching, the network they marked.
- **No admin rights.** Use unprivileged ICMP, the system neighbour table,
  multicast queries and ordinary sockets. No raw sockets and no sudo.
- **Discovery data stays on this computer.** It goes in device-local tables, as
  Dashboard metrics do. It is never synced, never in backups, workspace exports
  or snapshots, and leaves only when the user exports it to CSV or JSON.
- **Limits.** Parallel probes are capped and adjustable, like the Dashboard's
  checks, and every probe has a short timeout.
- **Nothing slow on the UI thread.** Results stream in as they are found.
- **Logging.** Nothing from devices (banners, names) is logged.
- **macOS:** declare the Bonjour service types used (`NSBonjourServices`). The
  local-network permission is already declared.
- **Repo rules:** SPDX headers, the three checks before every push, and the
  smallest edits to shared files (app.rs, sidebar, settings, store migrations;
  take the next free `user_version` on main when you get there).

## Parts

The order follows the issues' own build order. Each part gets a review, fixes,
the checks and a push to main, then the plan is updated.

1. **MAC and manufacturer (#25).**
   - **Neighbour table, read without admin rights:**
     - macOS: the routing sysctl, with `arp -an` / `ndp -an` as fallback.
     - Linux: `/proc/net/arp` and `ip -6 neigh`.
   - Only directly attached subnets have a MAC; routed ones show "—".
   - **Manufacturer** comes from an embedded, compressed copy of the IEEE OUI
     registry (MA-L, MA-M, MA-S). It is refreshed before each release by
     `packaging/oui/update.sh`, with no lookup at scan time.
   - **Randomised MACs** (the locally administered bit) show as "Private address".
   - **Tests:** parsing fixtures for both systems, OUI lookups at all three prefix
     lengths, private-MAC detection.
2. **Names (#26).**
   - **Bonjour/mDNS:** reverse lookups and service browsing, using a
     well-reviewed crate. The service types are kept for part 4.
   - **NetBIOS:** node status.
   - **SSDP/UPnP:** M-SEARCH, then the device's description XML. The size is
     capped, as is the time, and it is fetched only from the device that
     answered.
   - **SNMP:** optional, off by default, with the community string per scan.
   - **Reverse DNS** stays.
   - **Display:** the best name is shown, and every source appears in the
     details.
   - **Untrusted input:** all replies are treated as untrusted, with parsers
     fuzz-tested and lengths capped.
3. **Discovery view (#28).**
   - **Where:** it becomes its own tab (`TabKind::Discovery`), opened from where
     Scan network is today. The existing "add hosts from a scan" flow becomes
     its Add as host action.
   - **Table:**
     - columns can be chosen and reordered;
     - numeric IP sort and a filter box;
     - results stream in, with a progress bar.
   - **What to scan:** a details pane and a scan setup with interfaces, ranges,
     CIDR lists and port presets.
   - **Actions:** Connect, Add as host, Open in browser, Copy IP/MAC,
     Wake-on-LAN, Rescan, Ping continuously.
   - **Export** to CSV and JSON.
   - **Target:** a /24 fills in well under a minute.
4. **Type and OS (#27).**
   - **Rule table:** a TOML file, like highlighting profiles, scoring these
     signals:
     - manufacturer;
     - open ports;
     - mDNS and UPnP types;
     - banners: SSH version, HTTP `Server` header and `<title>`, SMB OS string;
     - ping TTL.
   - **Display:** an icon, a label and a confidence; a low score shows "Unknown
     device".
   - **Overrides:** the user can override a device's type and name, saved with
     the inventory in part 5.
   - **Tests:** unit tests with recorded signal sets.
5. **Remember networks (#29).**
   - **Network identity:** gateway MAC, subnet and, when available, the Wi-Fi
     name. The user can rename it.
   - **Per-network device inventory:**
     - first and last seen, IP history, names and types seen;
     - the user's own name, type and notes;
     - devices matched by MAC.
   - **After a scan:** New, Gone and Changed badges, and a summary.
   - **Storage:** device-local tables, with a store migration. History can be
     cleared per network or all.
6. **Watch and alert (#30).**
   - **Settings:** "Watch this network" on or off, and the interval (light sweep
     every 10 minutes, full port scan less often).
   - **When it runs:** only while the app is open and on that network, recognised
     by its gateway.
   - **Alerts:** system notifications and Dashboard "Needs attention" entries.
   - **Device controls:** "mark as known", and a "trusted devices only" mode.
   - **History:** a timeline per network.
7. **Discovery on the server (owner decision, 2026-12-03).**
   - **What it does:** the same scanner code (`opnterm-scan`, names, type rules)
     runs on the server, so it can discover and watch the network it sits on
     around the clock, with nobody's laptop present.
   - **Who and how:**
     - opt-in and admin-only;
     - set up on the server's web page: which subnets, the interval, and alerts
       on or off;
     - results and alerts appear in the web page's Discovery view and, for
       people the admin allows, in the app.
   - **Network access:** the Docker bridge network hides the neighbour table and
     multicast (Bonjour, NetBIOS, UPnP), so full discovery needs host networking,
     or a small helper container that has it.
     - The installer offers it as an opt-in question ("Let the server discover
       devices on this network?"), and `opnterm-server` can turn it on later.
     - Without it the server still does ping and port checks, with no MACs and
       fewer names.
   - **Where the data lives:**
     - in the server's database;
     - included in server backups;
     - never mixed with the apps' local discovery data;
     - visible to admins and the people they allow.
   - **Rules:** the same as parts 1–6. Only the subnets the admin chose, capped
     probes, untrusted parsing, nothing from devices logged.
   - **Order:** after part 6 and after Phase 1 of
     `2026-12-03-server-web-and-unlock-animations.md` (the admin area), with
     which it is coordinated. The server and web code are mostly the coworker's.
