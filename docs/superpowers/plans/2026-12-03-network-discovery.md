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
| 1. MAC address and manufacturer | #25 | In progress (Stevy2191 / Claude, 2026-12-03) | |
| 2. Device names: Bonjour, NetBIOS, UPnP, SNMP | #26 | Not started | |
| 3. Full discovery view: table, details, actions, export, Wake-on-LAN | #28 | Not started | |
| 4. Device type and OS | #27 | Not started | |
| 5. Remember networks and devices: new, gone, changed | #29 | Not started | |
| 6. Watch a network and alert | #30 | Not started | |

### Changes to the plan

None yet.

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
