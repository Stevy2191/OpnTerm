<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Network Discovery Redesign Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Press Scan with nothing to fill in, and recognise most devices, on the desktop app and the server's web page.

**Architecture:** The shared scanner (`opnterm-scan`) becomes two steps, find then identify, and learns Windows details and routers. Everything the two pages must agree on (port words, columns, chips, map squares, texts) goes into `opnterm-discovery`. Then each page is redrawn on top.

**Tech Stack:** Rust, tokio, GPUI (desktop), Leptos/wasm (web), axum (server), Chromium specs in `tests/web`.

**Spec:** `docs/superpowers/specs/2026-12-20-discovery-design.md`

## Global Constraints

- Follow `CLAUDE.md`: commit on `main` as Stevy2191, conventional messages, no Claude trailers, SPDX headers (AGPL in `apps/opnterm-server`, GPL elsewhere).
- Before each push: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`. Web changes also: `cargo clippy -p opnterm-web-core -p opnterm-web --target wasm32-unknown-unknown -- -D warnings`.
- Never commit the mock-up (`discovery_preview.rs`), and leave untracked files that are not yours alone.
- **No real network scans.** Tests use loopback, fixtures and simulated probes. A real scan needs Sean's OK. No real addresses, names or MACs in tests, commits or issues.
- No new dependencies, on the web above all (3584 KiB gzipped budget).
- Everything a device sends is untrusted: cap size and time, clean text with `clean_text`, never log it.
- No logins and no passwords tried. The Windows questions stop after the server's challenge.
- 1,024 addresses a scan; more than 1,024 ports means at most 16 addresses (`all_ports_limit`).
- Colours come from theme tokens only. User-facing words are the ones quoted here.
- No release. Sean decides that.

## Review Focus

1. **A Mac or Samba server with file sharing on** must not become "Windows PC". (Tasks 4, 5)
2. **A Linux server running Docker** forwards traffic, and must not become "Router". (Task 3)
3. **A firewall that refuses every address** must not fill the list or start identifying 254 fake devices. (Task 2)
4. **A device that accepts a connection and then says nothing,** or sends endless data, must not hold up the scan. (Task 4)
5. **Someone who already rearranged their columns, or uses Custom ports,** must find them unchanged after updating. (Tasks 1, 7)

## Files

| File | Responsibility |
|---|---|
| `crates/opnterm-scan/src/sweep.rs` (new) | Step 1: which addresses answer, in steady order |
| `crates/opnterm-scan/src/smb.rs` (new) | The Windows questions: messages, parsers, one `ask` |
| `crates/opnterm-scan/src/lib.rs` | `scan`, `ask_snmp`, options, events, `Device` |
| `crates/opnterm-discovery/src/ports.rs` (new) | The port list, plain words, "What it offers" |
| `crates/opnterm-discovery/src/windows.rs` (new) | Windows build numbers to names |
| `crates/opnterm-discovery/src/page.rs` (new) | Chips, map blocks, System/Group/uptime/clock texts |
| `crates/opnterm-ui/src/discovery/{setup,map}.rs` (new) | Desktop drawing; child modules of `discovery.rs` so they reach its private fields |
| `apps/opnterm-server/src/discovery/scan.rs` | Map progress and "ask the router" for the web |
| `apps/opnterm-web/src/discovery.rs` | Web page |

---

## Part 1: the scan

### Task 1: One port list with plain words

**Files:** Create `crates/opnterm-discovery/src/ports.rs`. Modify `crates/opnterm-discovery/src/{lib,discovery}.rs`, `crates/opnterm-scan/src/{lib,banner}.rs`, `apps/opnterm-server/src/discovery/scan.rs` (`plan`), and the preset users in `crates/opnterm-ui/src/discovery.rs` and `apps/opnterm-web/src/discovery.rs`. Test: `crates/opnterm-state/tests/discovery.rs`.

**Interfaces, produces:**
- `opnterm_scan::USEFUL_PORTS: &[u16]` and `opnterm_scan::FIND_PORTS: &[u16]`
- `opnterm_discovery::ports::{USEFUL: &[(u16, &str)], port_words(u16) -> Option<&'static str>, offers_text(&[u16]) -> String}`
- `PortPreset { Useful, Custom }`, keys `useful` and `custom`, labels `Everything useful` and `My own ports`. `ports()` gives `USEFUL_PORTS` for `Useful`.

`FIND_PORTS` = 22, 23, 80, 135, 443, 445, 3389, 8080, 9100. `USEFUL`:

| Words | Ports |
|---|---|
| File transfer | 21 |
| SSH / Telnet | 22 / 23 |
| Mail / DNS | 25 / 53 |
| Web page | 80, 8000, 8080, 9000, 9090 |
| Web page (secure) | 443, 5001, 8443 |
| Domain sign-in / Directory | 88 / 389 |
| Windows services / Windows management | 135 / 5985 |
| File sharing | 139, 445, 548, 2049 |
| Printing | 515, 631, 9100 |
| Video stream | 554 |
| Database | 1433, 1521, 3306, 5432, 6379 |
| Smart-home messages | 1883, 8883 |
| Remote Desktop / Screen sharing | 3389 / 5900 |
| AirPlay or web page / AirPlay | 5000 / 7000 |
| Phone calls | 5060 |
| Management page | 8006, 10000 |
| Casting | 8008, 8009 |
| Home Assistant / Plex | 8123 / 32400 |
| iPhone or iPad | 62078 |

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn useful_ports_match_the_scanner_and_have_words() {
    let ours: Vec<u16> = ports::USEFUL.iter().map(|(p, _)| *p).collect();
    assert_eq!(ours, opnterm_scan::USEFUL_PORTS);          // both ascending
    assert!(opnterm_scan::FIND_PORTS.iter().all(|p| ours.contains(p)));
}
#[test]
fn offers_are_plain_and_not_repeated() {
    assert_eq!(ports::offers_text(&[22, 80, 443]), "SSH, Web page");
    assert_eq!(ports::offers_text(&[139, 445, 3389]), "File sharing, Remote Desktop");
    assert_eq!(ports::offers_text(&[80, 8081]), "Web page, port 8081");
    assert_eq!(ports::offers_text(&[]), "");
}
#[test]
fn old_port_choices_load() {
    for old in ["opnterm", "ssh", "common100", "all"] {
        assert_eq!(PortPreset::from_key(old), PortPreset::Useful);
    }
    let p = DiscoveryPrefs::from_json(Some(&json!({"ports":"custom","custom_ports":"22, 8081"})));
    assert_eq!((p.ports, p.custom_ports.as_str()), (PortPreset::Custom, "22, 8081"));
}
```

- [ ] **Step 2:** Run `cargo test -p opnterm-state --test discovery`. Expected: does not compile, `ports` not found.
- [ ] **Step 3: Implement.** `offers_text` drops a trailing ` (secure)` before removing repeats. Remove `OpnTerm`, `SshOnly`, `Common`, `All`, both `COMMON_PORTS` and both `DEFAULT_PORTS`; update the tests that named them. `PortPreset::of_text("")` is `Useful`, anything else `Custom`. Add every new port above 1024 to `banner::waits_for_client`, so no 600 ms banner wait is added.
- [ ] **Step 4:** Run `cargo test -p opnterm-state -p opnterm-scan -p opnterm-discovery -p opnterm-web-core -p opnterm-server`. Expected: pass.
- [ ] **Step 5:** Commit `feat(discovery): one list of useful ports, in plain words`.

### Task 2: Find first, then identify

**Files:** Create `crates/opnterm-scan/src/sweep.rs`. Modify `crates/opnterm-scan/src/lib.rs`, the `ScanEvent` matches in `crates/opnterm-ui/src/discovery.rs` and `apps/opnterm-server/src/discovery/scan.rs` (ignore `Checked` for now), and where both build `ScanOptions`. Test: unit tests in `sweep.rs`, plus `crates/opnterm-scan/tests/scan.rs`.

**Interfaces, produces:**
- `ScanOptions` gains `find_ports: Vec<u16>` (default `FIND_PORTS`) and `find_timeout: Duration` (default 500 ms). `ports` defaults to `USEFUL_PORTS`.
- `ScanOptions::with_ports(self, ports: Vec<u16>) -> Self` sets both lists to `ports`, for "My own ports".
- `ScanEvent::Checked(Vec<Ipv4Addr>)`: addresses whose find step is over. Sent at least every 250 ms while there are any.
- `ScanEvent::Ports { done: usize, total: usize }`: ports tried, sent at most every 250 ms, only when the scan has a single address. "Check all ports" shows it.
- `pub(crate) async fn sweep::find<P, F>(targets: Vec<Ipv4Addr>, ports: &[u16], concurrency: usize, probe: P, out: mpsc::Sender<sweep::Hit>)` where `P: Fn(SocketAddr) -> F + Clone`, `F: Future<Output = (PortState, Option<String>)>`. `Hit` is `Open { addr, port, banner }` or `Done { addr, refused: bool }`.

**Decisions:**
- The stall came from queueing every port of every address at once, so all addresses finished together at the end. Start at most `max(1, concurrency / ports.len())` addresses at a time.
- Identifying a device starts when it answers ping or has an open port. A device known only by refusals or the neighbour table starts after the find step, once `refusals_unreliable` has been checked.
- Identify tries `ports` minus `find_ports`, with `connect_timeout`, sharing the same limit on connections. Then it reads web pages for that device.
- Names (`names::lookup`, with no web ports) run once for all devices after the find step, next to the port checks still running.
- Order stays: `Progress {0, total}`, then `Answered`/`Checked`/`Progress`, one `Found`, `Updated`, `Finished`.

- [ ] **Step 1: Write the failing tests** with simulated probes and `#[tokio::test(start_paused = true)]`

```rust
// 254 silent addresses; each probe sleeps 500 ms, then Silent.
async fn a_quiet_network_is_steady_and_quick() {
    // run find() with FIND_PORTS and concurrency 128; record Instant of each Done
    assert_eq!(done.len(), 254);
    assert!(total <= Duration::from_secs(10), "{total:?}");
    assert!(longest_gap <= Duration::from_secs(1), "{longest_gap:?}");
}
```

In `tests/scan.rs`, on 127.0.0.1 with real listeners:

```rust
async fn other_ports_are_tried_only_after_it_is_found()   // find_ports=[a], ports=[a,b]: both end in open_ports
async fn my_own_ports_are_the_only_ones_tried()           // with_ports([b]): listener a gets no connection
async fn each_address_is_checked_once()                   // Checked lists, joined, equal the targets
async fn one_address_reports_its_ports()                  // Ports counts rise and end at total
```

- [ ] **Step 2:** Run `cargo test -p opnterm-scan`. Expected: does not compile, `find` not found.
- [ ] **Step 3:** Implement. Also add `fn refused_everywhere_starts_nothing()`: every probe returns `Refused`, and the number of identify tasks started is 0.
- [ ] **Step 4:** Run `cargo test -p opnterm-scan -p opnterm-server -p opnterm-state`. Expected: pass, including the older streaming tests.
- [ ] **Step 5:** Commit `feat(discovery): find devices first, then check only those`.

### Task 3: Recognise the router

**Files:** Modify `crates/opnterm-scan/src/{lib,names/mod,names/snmp}.rs`, `crates/opnterm-discovery/src/{discovery,device_kind}.rs`, `crates/opnterm-discovery/data/device-rules.toml`. Test: `crates/opnterm-state/tests/device_kind.rs` and `crates/opnterm-scan/tests/macs.rs`.

**Interfaces, produces:** `Device` and `DiscoveredDevice` gain `gateway: bool` (it is one of `netinfo::gateways()`) and `forwards: bool` (SNMP `ipForwarding` is 1, through a new `Finding::Forwards`). `Signals` gains both. New rule matchers `gateway = true` and `forwards = true`.

- [ ] **Step 1: Write the failing tests**

```rust
fn this_networks_gateway_is_a_router() {
    // vendor Ubiquiti (its rules lean to access point), gateway: true
    assert_eq!(g.kind, DeviceKind::Router);
    assert!(g.confidence >= 90);
    assert!(g.why.contains("This network's router"));
}
fn a_docker_host_is_not_a_router() {
    // ssh "SSH-2.0-OpenSSH_9.6p1 Ubuntu-3", ports 22 and 80, forwards: true
    assert_eq!(g.kind, DeviceKind::LinuxServer);
}
fn a_cisco_that_forwards_is_a_router()   // vendor Cisco Systems, forwards: true
```

- [ ] **Step 2:** Run them. Expected: does not compile, no field `gateway`.
- [ ] **Step 3:** Implement. Rules: `gateway` gives router weight 100; `forwards` gives router weight 30. Adjust only these two weights to make the tests pass.
- [ ] **Step 4:** Run `cargo test -p opnterm-scan -p opnterm-state -p opnterm-discovery`. Expected: pass, and no existing rule test changes.
- [ ] **Step 5:** Commit `feat(discovery): recognise this network's router`. Push Tasks 1 to 3 and wait for green CI.

---

## Part 2: Windows details

### Task 4: Ask Windows who it is

**Files:** Create `crates/opnterm-scan/src/smb.rs` and `crates/opnterm-scan/tests/smb.rs`. Modify `crates/opnterm-scan/src/{lib,names/mod}.rs`.

**Interfaces, produces:**

```rust
pub struct SmbInfo {
    pub computer: Option<String>,      // AV pair 1
    pub domain: Option<String>,        // AV pair 2, None when equal to `computer` (any case)
    pub version: Option<(u8, u8, u16)>,// major, minor, build
    pub clock_skew_ms: Option<i64>,    // AV pair 7, minus our clock when it arrived
    pub smb1: Option<bool>,            // None: could not tell
}
pub fn parse_challenge(packet: &[u8], now_ms: i64) -> Option<SmbInfo>;
pub fn parse_smb1_reply(packet: &[u8]) -> Option<bool>;
pub async fn ask(addr: SocketAddr) -> Option<SmbInfo>;
```

`Device.smb: Option<SmbInfo>`, `Finding::Smb(SmbInfo)`, and `NameSource::Windows` (label "Windows", ranked just before NetBIOS).

**Decisions:**
- Connection 1: SMB2 NEGOTIATE with dialects 0x0202, 0x0210, 0x0300, 0x0302, then SESSION_SETUP with a bare NTLMSSP type 1 message. Read the reply (`0xC0000016`), find `NTLMSSP\0` in its security buffer, read the type 2 message, close. Never send a type 3 message.
- Connection 2: SMB1 NEGOTIATE offering only `NT LM 0.12`. A reply starting `FF 53 4D 42` with a dialect index other than `0xFFFF` is `Some(true)`. Closed or reset is `Some(false)`. Silence is `None`.
- At most 64 KiB a reply and 2 seconds a connection, 8 devices at once. Only when port 445 is in the scan's ports and open.
- Formats: Microsoft's MS-SMB2 and MS-NLMP specifications.

- [ ] **Step 1: Write the failing tests** with hand-built packets

```rust
fn reads_a_windows_challenge()          // SHIPPING-01, OFFICE, (10, 0, 26100), skew 240_000
fn a_pc_without_a_domain_has_none()     // domain AV == computer AV
fn samba_has_build_zero()               // version (6, 1, 0) is kept as is
fn smb1_answers()                       // accepted, 0xFFFF, SMB2 magic => Some(true), Some(false), Some(false)
fn broken_packets_give_none()           // every truncation of the good packet, AV lengths past the end,
                                        // offsets past the end, 64 KiB of 0xFF: None or partial, never a panic
async fn a_silent_server_is_given_up()  // listener that accepts and says nothing: returns within 5 s
async fn endless_data_is_cut_off()      // listener that writes forever: returns within 5 s
async fn no_login_is_sent()             // fake server records bytes: no NTLMSSP message of type 3
```

- [ ] **Step 2:** Run `cargo test -p opnterm-scan --test smb`. Expected: does not compile.
- [ ] **Step 3:** Implement, and call `ask` from the identify step of Task 2.
- [ ] **Step 4:** Run `cargo test -p opnterm-scan`. Expected: pass.
- [ ] **Step 5:** Commit `feat(discovery): read a Windows computer's name, domain and version`.

### Task 5: Say what it means

**Files:** Create `crates/opnterm-discovery/src/windows.rs`. Modify `crates/opnterm-discovery/src/{discovery,wire}.rs`, `crates/opnterm-proto/src/discovery.rs`, `crates/opnterm-scan/src/names/snmp.rs`. Test: `crates/opnterm-state/tests/discovery.rs`, `wire.rs` tests.

**Interfaces, produces:**
- `windows::windows_name(build: u16, server: bool) -> Option<String>`
- `DiscoveredDevice` and the wire `Device` gain `smb_os`, `domain: Option<String>`, `smb1: Option<bool>`, `clock_skew_ms: Option<i64>`, `uptime_s: Option<u64>`, `gateway: bool`, `forwards: bool`. On the wire each is optional with a default, so older data still loads.
- `uptime_s` comes from SNMP `hrSystemUptime.0`, else `sysUpTime.0`.

Names by build, each shown with the number, as in `Windows 11 (22631)`. With `server` true, a shared build shows only its server name.

| Build | Name |
|---|---|
| 2600 / 3790 | Windows XP / Windows Server 2003 |
| 6000 to 6003 | Windows Vista or Server 2008 |
| 7600, 7601 | Windows 7 or Server 2008 R2 |
| 9200 / 9600 | Windows 8 or Server 2012 / Windows 8.1 or Server 2012 R2 |
| 14393 / 17763 | Windows 10 or Server 2016 / Windows 10 or Server 2019 |
| other 10240 to 19999 | Windows 10 |
| 20348 / 25398 | Windows Server 2022 / Windows Server 23H2 |
| 26100 | Windows 11 or Server 2025 |
| other 22000 and up | Windows 11 |
| anything else | none |

- [ ] **Step 1: Write the failing tests**

```rust
fn windows_names() {
    assert_eq!(windows_name(22631, false).as_deref(), Some("Windows 11 (22631)"));
    assert_eq!(windows_name(17763, false).as_deref(), Some("Windows 10 or Server 2019 (17763)"));
    assert_eq!(windows_name(17763, true).as_deref(), Some("Windows Server 2019 (17763)"));
    assert_eq!(windows_name(0, false), None);
}
fn a_windows_pc_is_recognised()              // build 22631, port 445: WindowsPc, smb_os as above
fn a_mac_sharing_files_stays_a_mac()         // device_model MacBookPro18,3 and an SMB answer: Mac, OS not Windows
fn samba_is_not_windows()                    // version (6,1,0): smb_os "Samba", kind not WindowsPc
fn new_details_cross_the_wire()              // to_wire then from_wire keeps all seven
fn older_wire_devices_still_load()           // JSON without the new keys
fn merge_keeps_windows_details()             // a newer report without them does not clear them
```

- [ ] **Step 2:** Run `cargo test -p opnterm-state -p opnterm-discovery`. Expected: does not compile.
- [ ] **Step 3:** Implement. `server` is true when ports 88 and 389 are both open. Fill `Signals::smb_os`; the `smb` rules are already there.
- [ ] **Step 4:** Run the same command. Expected: pass.
- [ ] **Step 5:** Commit `feat(discovery): Windows versions, domains and the old file sharing warning`.

### Task 6: Ask only the router

**Files:** Modify `crates/opnterm-scan/src/lib.rs`, `crates/opnterm-scan/src/names/snmp.rs`, `crates/opnterm-ui/src/scan.rs`, and `AppScanner` in `apps/opnterm-mac/src/app.rs`. Test: `crates/opnterm-scan/tests/macs.rs`, using the fake agent already there.

**Interfaces, produces:**
- `pub async fn opnterm_scan::ask_snmp(devices: Vec<Device>, community: Community, events: mpsc::Sender<ScanEvent>)`. It takes the last `Finished` list, because a report replaces ports and ping when merged.
- `ScanEvent::Asked { router_answered: bool }`, sent just before `Finished`.
- `NetworkScanner::ask_snmp(&self, Vec<Device>, Community, &mut App, ScanEvents) -> ScanHandle`

- [ ] **Step 1: Write the failing tests:** `async fn the_router_fills_in_missing_macs()` (two devices without a MAC get `MacSource::RouterArp`; ports and ping unchanged) and `async fn a_silent_router_is_reported()` (`router_answered` is false, devices unchanged, ends within 6 s). Give `snmp::lookup` a port argument if the fake agent needs one.
- [ ] **Step 2:** Run `cargo test -p opnterm-scan --test macs`. Expected: does not compile.
- [ ] **Step 3:** Implement. It asks the devices and this computer's gateways over SNMP only: no ping, no port checks.
- [ ] **Step 4:** Run `cargo test -p opnterm-scan`. Expected: pass.
- [ ] **Step 5:** Commit `feat(discovery): ask the router for missing MAC addresses`. Push Tasks 4 to 6 and wait for green CI.

---

## Part 3: the desktop page

### Task 7: What both pages share

**Files:** Create `crates/opnterm-discovery/src/page.rs`. Modify `crates/opnterm-discovery/src/{lib,discovery}.rs` and the `Column` matches in both pages. Test: `crates/opnterm-state/tests/discovery.rs`.

**Interfaces, produces:**

```rust
pub struct Chip { pub kind: DeviceKind, pub count: usize }
pub fn chips(devices: &[DiscoveredDevice], scanning: bool) -> (Vec<Chip>, usize); // usize: still identifying
pub fn type_text(d: &DiscoveredDevice, scanning: bool) -> &'static str;
pub struct Block { pub label: String, pub cells: Vec<(Ipv4Addr, bool)> }          // bool: in this scan
pub fn blocks(targets: &[Ipv4Addr]) -> Vec<Block>;
pub enum Square { Left, Waiting, Nothing, Answered, Quiet }
pub fn square(in_scan: bool, checked: bool, d: Option<&DiscoveredDevice>) -> Square;
pub fn system_text(d: &DiscoveredDevice) -> Option<String>;
pub fn group_text(d: &DiscoveredDevice) -> Option<String>;
pub fn uptime_text(s: u64) -> String;
pub fn clock_text(skew_ms: i64, this: &str) -> String;                            // this: "this Mac", "the server"
pub fn away_text(this: &str, missing: usize) -> String;
pub fn ranges_text(addrs: &[Ipv4Addr]) -> String;                                 // parse_targets reads it back
```

`Column` gains `System` ("System"), `Group` ("Group") and `Uptime` ("Running for"). `Vendor` is now labelled "Maker" and `Ports` "What it offers", filled by `offers_text`; CSV keeps port numbers.

**Decisions:**
- Default columns: Type, Name, System, Maker, IP address, Group, Running for, What it offers. Hidden: Status, MAC address, Response, First seen, Last seen.
- `PREFS_VERSION` becomes 3. Stored columns that equal the old default move to the new one. Any other choice stays exactly as it was, with the three new columns added hidden.
- "Running for" is left out of the table while no listed device has an uptime.
- A device is "Identifying..." while the scan runs and its type is still unknown.

- [ ] **Step 1: Write the failing tests**

```rust
fn texts() {
    assert_eq!(uptime_text(41 * 86400 + 6 * 3600), "41 d 6 h");
    assert_eq!(uptime_text(5 * 3600 + 120), "5 h 2 min");
    assert_eq!(clock_text(240_000, "this Mac"), "4 min ahead of this Mac");
    assert_eq!(clock_text(-900, "this Mac"), "Same as this Mac");   // under 2 s
    assert_eq!(away_text("This Mac", 0), "This Mac is not on this network. It is reached through your router.");
    assert_eq!(away_text("This Mac", 6),
        "This Mac is not on this network, so 6 devices have no MAC address. Your router may know them.");
}
fn groups()            // domain "OFFICE" => "OFFICE (domain)"; only a workgroup => "WORKGROUP"
fn blocks_by_256()     // a /22 => 4 blocks labelled "10.0.0.x" to "10.0.3.x"; a range 10.0.0.1-40 => one
                       // block of 254 cells, 40 of them in the scan; a targeted .0 or .255 is added
fn squares()           // arp_only => Quiet; answering => Answered; checked => Nothing; else Waiting; not in scan => Left
fn ranges_round_trip() // parse_targets(&ranges_text(&a)) == a, for a list with gaps
fn old_default_columns_become_the_new_default()
fn chosen_columns_are_kept()   // a moved column and a hidden one, before and after
```

- [ ] **Step 2:** Run `cargo test -p opnterm-state --test discovery`. Expected: does not compile.
- [ ] **Step 3:** Implement. Sorting puts empty cells last in both directions.
- [ ] **Step 4:** Run `cargo test -p opnterm-state -p opnterm-discovery -p opnterm-web-core`. Expected: pass.
- [ ] **Step 5:** Commit `feat(discovery): columns, chips and address squares for both pages`.

### Task 8: Remember networks this computer is not on

**Files:** Modify `crates/opnterm-scan/src/netinfo.rs`, `crates/opnterm-ui/src/discovery.rs` (`scan_network`, `remember`). Test: the unit tests at the end of `discovery.rs`, `crates/opnterm-scan/tests/netinfo.rs`.

**Interfaces, produces:**
- `fn scan_network(scanned: &HashSet<Ipv4Addr>, interfaces: &[Interface], typed: &[Network]) -> Result<(Network, bool), String>`; the bool is "not attached".
- `pub fn netinfo::routed(subnet: Network, to: Ipv4Addr) -> Option<NetworkIdentity>`: `subnet`, with the gateway MAC and Wi-Fi name of the local network the route leaves from. `match_network` then needs no change.

- [ ] **Step 1: Write the failing tests:** `a_typed_network_elsewhere_is_remembered` (typed `10.1.20.0/24` gives that and true); `a_range_elsewhere_is_its_24` (`10.1.20.1-40` gives `10.1.20.0/24`); `two_networks_at_once_are_not_remembered` (the existing message); `the_same_subnet_from_two_places_stays_two` (`match_network` with two gateway MACs gives `New` for the second).
- [ ] **Step 2:** Run `cargo test -p opnterm-ui discovery` and `cargo test -p opnterm-scan --test netinfo`. Expected: fail.
- [ ] **Step 3:** Implement, replacing the "Only scans of a network this computer is on are remembered." case. If no gateway MAC can be read, the scan is shown but not remembered, with the existing "not remembered" line.
- [ ] **Step 4:** Run both again. Expected: pass.
- [ ] **Step 5:** Commit `feat(discovery): remember networks reached through a router`.

### Task 9: The top of the page

**Files:** Create `crates/opnterm-ui/src/discovery/setup.rs`. Modify `crates/opnterm-ui/src/{discovery,text_field}.rs`. Delete `render_setup`, `render_progress`, `render_network_bar` and `render_toolbar` from `discovery.rs` once replaced.

**Interfaces:** Consumes `ask_snmp` (Task 6), `away_text` (Task 7), `ScanOptions::with_ports` (Task 2). Produces `DiscoveryView::{render_bar, render_options, render_away}` and `TextField::select_all(&mut self, &mut Context<Self>)`.

**Decisions:**
- Network box: a text field with a list under it. Catch the mouse press on the wrapper with `capture_any_mouse_down`, because the field keeps clicks to itself, then open the list and select the text. Return scans. Escape closes the list.
- The list: this computer's networks ("Wi-Fi, this Mac is on it"), remembered networks ("scanned 3 days ago") with a "..." menu for Rename and Forget, then saved lists. Last line: "Or type any network, range or address, then press Return."
- Only the box is scanned. It starts on the first interface with a prefix of 16 or more, as `chosen` does now. `chosen` goes away.
- Status line, in order of use: `Looking for devices: 120 of 254 addresses`, `Identifying 12 of 17 devices`, `17 devices, 3 new, 1 gone, scanned just now`, `Stopped. 9 devices so far`. Why a scan was not remembered goes in its tooltip.
- Options holds: "Everything useful" / "My own ports" with the port field, "Ask routers, switches and printers (SNMP)" with the "SNMP community" field, "Checks at once", "Keep earlier results", "Save this list...", "Forget all networks...".
- Under the community field: "Sent unencrypted on the network. Kept until OpnTerm locks or quits."
- "Ask the router (SNMP)" appears when the network is not attached and a MAC is missing. With no community yet it asks for one in a small dialog. If the router does not answer: "The router did not answer. Check that SNMP is on there and the community string is right."
- `on_lock` clears the community string and closes any open list.
- Export: a dropdown with "Spreadsheet (CSV)" and "Full details (JSON)", both calling the existing `export`.

- [ ] **Step 1: Write the failing tests** for the pure parts: `fn status_line(state: &ScanState, found: usize, identified: usize, summary: Option<&ScanSummary>) -> String` with the four texts above, and `fn box_items(interfaces, remembered, saved, now) -> Vec<BoxItem>` (order as above; a remembered network this computer is on is listed once).
- [ ] **Step 2:** Run `cargo test -p opnterm-ui discovery`. Expected: does not compile.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the tests, then `cargo clippy -p opnterm-ui --all-targets -- -D warnings`. Expected: pass.
- [ ] **Step 5:** Commit `feat(discovery): scan with one row and no port choice`.

### Task 10: Map, chips, table and details

**Files:** Create `crates/opnterm-ui/src/discovery/map.rs`. Modify `crates/opnterm-ui/src/discovery.rs` (`on_event`, `render_header`, `render_row`, `render_details`, `fit_columns`, `Render`).

**Interfaces:** Consumes everything from Task 7, `ScanEvent::Checked`. Produces `DiscoveryView::{render_map, render_chips}`.

**Decisions:**
- Map: 11 px squares, 3 px apart, 43 to a row, shrinking with the window but never under 8 px. Above one block, each block has its label and the area scrolls at 180 px high. Key under it: "Answered", "Found, but ignores ping", "Nothing there". Tooltip: the address, the name, and the same words.
- Colours: Answered `success`, Quiet `warning`, Nothing `border`, Waiting `border` at 45 %, Left at 20 %. The selected square has a `text` border.
- Clicking a square selects the device, scrolls the table to it, and clears the type filter if it would hide it. Clicking a chip filters; clicking it again clears. Other squares dim to 25 %.
- `self.kind_filter: Option<DeviceKind>` applies on top of the text filter, and Export follows both.
- With details open, Group, Running for and What it offers are the first columns dropped.
- Keep: tick boxes, "Add N hosts", "Saved" / "Add host", New/Changed/Gone, double-click to connect, the right-click menu, column choice and order.
- SMBv1: pill "Old file sharing" beside the name; in the details "Old file sharing (SMBv1) is on" and "Attacks such as WannaCry spread through it. Turn it off unless something old still needs it."
- Details add: System, Group, Running for, Its clock, MAC from, Found by ("Ping", "An open port", "The network's address table; it ignores ping"), and ports as words with "port 445".
- "Check all ports" runs the existing `rescan` with ports 1 to 65535 for that device, after the existing confirmation text, with `ScanEvent::Ports` as "12,000 of 65,535 ports" and a Stop button.
- Unknown devices with a private MAC say: "It hides its maker. Probably a phone or tablet."

- [ ] **Step 1: Write the failing tests:** `fn columns_with_details_open()` and update `columns_that_do_not_fit_are_left_out_from_the_end` for the new widths; `fn kind_and_text_filters_combine()` against `view_rows` with a new last argument `kind: Option<DeviceKind>` (the web page passes it too, from Task 12; until then `None`).
- [ ] **Step 2:** Run `cargo test -p opnterm-ui discovery`. Expected: fail.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test --workspace` and `cargo clippy --workspace --all-targets -- -D warnings`. Expected: pass.
- [ ] **Step 5: Look at it** in a test copy with its own data folder (`OPNTERM_DATA_DIR`), never Sean's app. Scan `127.0.0.1` only. Check the Nord skin and one light skin, a narrow window, a lock during a scan, Stop, and a bad address. Scroll with a real wheel or trackpad, as simulated scrolling does not work in OpnTerm.
- [ ] **Step 6:** Commit `feat(discovery): address map, type chips and clearer details`. Push Tasks 7 to 10 and wait for green CI.

---

## Part 4: the web page

### Task 11: The server side

**Files:** Modify `apps/opnterm-server/src/discovery/scan.rs`, its routes, `crates/opnterm-proto/src/discovery.rs`, `crates/opnterm-web-core/src/server/discovery.rs`. Test: `apps/opnterm-server/tests/discovery.rs`.

**Interfaces, produces:**
- `ScanEvents` gains `checked: String`: every address checked so far, as `ranges_text` writes it (empty by default).
- `ScanInfo` gains `attached: bool`: the server is on that network.
- `POST /v1/discovery/scans/{id}/snmp` with `{ "snmp_community": "..." }`, which answers `Empty`. The scan goes back to Running, and `ScanResult` gains `router_answered: Option<bool>`.

**Decisions:** Only the scan's owner, only while it is finished and still kept, under the same running limits and the 64-character community limit. Never store or log the string. Keep the last `Finished` list in memory with the scan. The relay's port rules apply to `find_ports` too; if they leave none, the find step uses ping only. The Windows questions follow from port 445 being allowed.

- [ ] **Step 1: Write the failing tests:** `no_ports_means_the_useful_list`; `port_rules_apply_to_finding` (allow only 22: both lists are `[22]`); `without_445_windows_is_not_asked`; `checked_addresses_reach_the_page`; `asking_the_router_is_for_the_scans_owner` (another account gets not found, a running scan is refused); `the_community_is_not_in_the_answer_or_the_log`.
- [ ] **Step 2:** Run `cargo test -p opnterm-server --test discovery`. Expected: fail.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run it again. Expected: pass.
- [ ] **Step 5:** Commit `feat(server): scan progress by address, and ask the router`.

### Task 12: The web page itself

**Files:** Modify `apps/opnterm-web/src/discovery.rs` (`ScanBar`, `Inventory`, `header`, `cell`, `DeviceTable`, `Details`), `apps/opnterm-web/static/style.css`, `crates/opnterm-web-core/src/discovery.rs` (`COLUMNS`, `progress_text`, `detail_lines`), `tests/web/w18_discovery.py`.

**Interfaces:** Consumes Task 7's `page` module and Task 11's messages.

**Decisions:** Words and behaviour as in Tasks 9 and 10, with these differences:
- "The server" instead of "this Mac".
- The network box lists `Status`'s networks and the remembered ones. There are no saved lists on the web today; do not add them.
- The grid's heading is "Addresses". Devices | Map keeps showing the switches.
- "Check all ports" starts a scan of that one address with ports `1-65535`, after the same question. It shows "Checking all ports..." and Stop, without a port count.
- Grouping by network, scheduled scans and the Docker note stay.
- Keep the ids `#disc-targets`, `#disc-scan` and `#disc-progress-text`. New: `#disc-options`, `#disc-squares`, `#disc-chips`, `#disc-ask-router`, `#disc-export`.
- The community string lives in the tab only and is cleared when the vault locks.
- On a phone-width page the squares and chips stack above the table.

- [ ] **Step 1: Update the spec first** in `w18_discovery.py`: the page opens with no port field showing; Options reveals "My own ports"; a scan of this machine ends with a green square, a chip and words in "What it offers"; clicking a chip filters; the 16-address limit and the "Scan all ports?" question still work with `1-65535`; Export offers both files.
- [ ] **Step 2:** Run `tests/web/run.sh` with that test if Chromium is available; otherwise CI runs it. Expected: fails on the missing `#disc-options`.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the wasm clippy from Global Constraints, `cargo test -p opnterm-web-core`, and `apps/opnterm-web/build.sh` for the size budget. Expected: pass and under 3584 KiB.
- [ ] **Step 5:** Commit `feat(web): the new Discovery page`.

### Task 14: Ping on Windows (runs before Task 13)

Added 2026-12-20 at Sean's request. Windows has no unprivileged ICMP datagram socket, so `icmp::socket()` fails there and every scan says "Ping is not available here". Windows' own `ping.exe` uses `IcmpSendEcho2` from `iphlpapi.dll`, which needs no administrator rights.

**Files:** Modify `crates/opnterm-scan/src/icmp.rs` (or a new `crates/opnterm-scan/src/icmp_windows.rs` behind `#[cfg(windows)]`) and `crates/opnterm-scan/Cargo.toml`. Test: `crates/opnterm-scan/tests/ping.rs` (new) or the existing ICMP tests.

**Interfaces:** None change. `ping`, `sweep` and `Reply { rtt, ttl }` keep their signatures on every platform; only the Windows body differs. `ScanResult.ping_available` becomes true on Windows.

**Decisions:**
- Dependency: `windows-sys` 0.61 (already in `Cargo.lock` through other crates, so nothing new is downloaded), as a `[target.'cfg(windows)'.dependencies]` entry of `opnterm-scan` only, with the features `Win32_Foundation`, `Win32_NetworkManagement_IpHelper` and `Win32_Networking_WinSock`. Sean approved this one dependency.
- One `IcmpCreateFile` handle per sweep, closed with `IcmpCloseHandle` when the sweep ends or is dropped. Each echo is `IcmpSendEcho2` with no event (synchronous) on `spawn_blocking`, at most 64 at once, with the same timeout as today. Reply buffer: `size_of::<ICMP_ECHO_REPLY>() + 8 + 8` bytes. A reply counts only when `Status == IP_SUCCESS` and `Address` equals the address asked.
- `ttl` comes from the reply's `Options.Ttl`. `rtt` from `RoundTripTime` (milliseconds).
- If `IcmpCreateFile` fails, report ping unavailable as today. Stopping a scan must not wait for more than one timeout.
- `unsafe` only in the few FFI calls, each with a `// SAFETY:` comment.
- macOS and Linux code is unchanged.

- [ ] **Step 1: Write the failing test:** `#[cfg(windows)] async fn windows_pings_this_computer()` pings `127.0.0.1` and expects `Some(reply)` within 2 s, and `ping_available` true for a scan of `127.0.0.1`. On other systems the test is not compiled.
- [ ] **Step 2:** It cannot run on the Mac. Check that it compiles for Windows with `cargo check -p opnterm-scan --tests --target x86_64-pc-windows-msvc` if that target is installed; otherwise CI's `test-windows` job is the red and green.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p opnterm-scan` on the Mac (unchanged behaviour) and the usual checks. Push; `test-windows` must pass.
- [ ] **Step 5:** Commit `feat(discovery): ping on Windows without administrator rights`.

### Task 13: Documents and a last look

**Files:** Modify `docs/SERVER.md`, `docs/SECURITY-MODEL.md`, `README.md`, and the header comments of both `discovery.rs` files. Retake the Discovery screenshot only if `docs/screenshots` has one, with made-up devices.

- [ ] **Step 1:** SERVER.md: the new page, the two steps, the port list, the new request. SECURITY-MODEL.md: the Windows questions send no login; SNMP strings are in memory only and travel unencrypted; what "Old file sharing" does and does not mean.
- [ ] **Step 2:** Run all checks from Global Constraints. Expected: pass.
- [ ] **Step 3:** Commit `docs: the new Network Discovery`, push, and wait for green CI.
- [ ] **Step 4:** Ask Sean for one real scan of his own network and one of a network this computer is not on. Report against the spec's targets: first device within 2 seconds, about 15 seconds in all, and how many devices stayed Unknown. Keep the results out of git and issues.
