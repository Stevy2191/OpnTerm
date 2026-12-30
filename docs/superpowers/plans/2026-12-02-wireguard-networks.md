# WireGuard Networks Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Away from home or work, the apps reach the hosts on those networks through
WireGuard tunnels that the user sets up in Settings → Networks. They work the same as on
the LAN, with no system VPN, no admin rights and no app installed besides OpnTerm. Any
WireGuard endpoint the user already runs works (OPNsense, pfSense, UniFi, MikroTik,
Firewalla, GL.iNet, a `wg-easy` container, a Linux box with `wg-quick`).

**Architecture:** A new GUI-free crate `opnterm-wg` runs WireGuard entirely inside the
app process: one UDP socket per network, the WireGuard protocol from a well-reviewed Rust
implementation, and a user-space TCP/IP stack. It hands out ordinary async byte streams
(`dial(addr, port)`). `opnterm-connect` picks, per connection, whether the first TCP
connection (to the host, or to the first jump host) is a plain socket or a stream from a
network. Everything above that (SSH, Telnet, SFTP, port forwards, the Dashboard
collector) is unchanged, because `SshClient::connect` and `opnterm_telnet::start` already
take any `AsyncRead + AsyncWrite` stream.

**Tech Stack:** Rust workspace; `gotatun` (MPL-2.0), Mullvad's maintained and audited
fork of `boringtun` (chosen in Task 1), built without default features and with `ring`;
`smoltcp` (0BSD); `hickory-proto` (MIT/Apache-2.0) for DNS
queries over the tunnel; `x25519-dalek` (BSD-3-Clause, comes with the WireGuard crate)
for key generation. All are GPL-3.0-compatible. No new protocol, no new C code (`ring` is
already in the workspace), no TUN device.

**Spec:** the owner's request of 2026-12-02: "a WireGuard setup section in the settings
for users to connect back to whatever VPN connections they set up, configure and save in
OpnTerm", Rust, GPL-3.0-or-later compatible. This **replaces** the "server runs a
WireGuard endpoint" part of design doc §6.7 and ROADMAP Phase 4 item 2 (owner decision
below). Reference design: `onetun` (MIT), which combines boringtun and smoltcp the same
way.

## How it works (for the owner)

- **Two separate questions:**
  1. *Reaching the OpnTerm server* (sync, sign-in, the web client): a Cloudflare Tunnel
     with Caddy or nginx in front, as `docs/SERVER.md` describes. No WireGuard.
  2. *Reaching the hosts:* the apps connect to hosts themselves, end to end. Away from
     the LAN they need a way into that network. This plan solves that.
- **The server is not on the WireGuard path at all.** The app's WireGuard packets go
  straight to the user's own endpoint (usually the router at home). The server only
  syncs the network's settings between the user's devices, end-to-end encrypted like
  every other record (it never sees them). The server code does not change.
- **Web client:** the web client's sessions are made by the server, and the server sits
  on its own LAN, so it reaches those hosts directly. Hosts on another network than the
  server's stay out of reach from the browser, as today (see "Not in this plan").
- **Only OpnTerm's traffic uses the tunnel.** The Mac's other apps, browser and DNS are
  untouched. Because the route is chosen per connection, two networks with the same
  addresses (Home and Work both on 192.168.1.0/24) work at the same time. A system VPN
  cannot do this.
- **Only when away:** by default a host with a network set is tried directly first, and
  the network is used only when that fails. At home nothing goes through WireGuard;
  away, it happens without the user doing anything (decision 5).
- **On demand:** a network starts when the first connection needs it and stops after 5
  idle minutes with nothing open through it. Sleep, wake and Wi-Fi changes trigger a new
  handshake. There is no "connect VPN" step for the user.

## Owner decisions

All five approved by the owner on 2026-12-02.

1. **No WireGuard on the server.** The OpnTerm server stays a sync and web server
   reached through Cloudflare Tunnel or a reverse proxy. Design doc §6.7 and ROADMAP
   Phase 4 item 2 are updated (Task 9). The relay/connector idea (Phase 4 items 1, 3, 4)
   stays on the roadmap for networks where nothing can be opened on the router.
2. **Settings → Networks** is a new Settings section. Networks belong to a workspace,
   like hosts, so Home and Work workspaces have their own.
3. **One private key per device, never synced.** A WireGuard key used on two devices at
   once makes the endpoint switch between them and breaks both. So the network
   (endpoint, peer public key, allowed IPs, addresses, DNS) syncs, and each device makes
   its own key the first time it uses the network. The app then shows "Add this device
   to your router" with the peer config and a QR code. Importing a `.conf` that has a
   private key uses that key **on this device only**.
4. **The route setting:** the host and folder editors get "Network: None / <network
   name>", inheritable like other settings (workspace → folder → host). It sits next to
   the existing "Route" (Direct / Through server) and "Connect through" (jump host).
   - With a jump host, the network carries the connection to the first jump host.
   - With a proxy command, the proxy command wins and the editor says the network is not
     used.
   - With "Through server", the server makes the connection and the network is not used.
5. **Only when away:** each network has "Use this network: Only when away (default) /
   Always". With "Only when away" the app tries the host directly first and uses the
   network only when that fails, so on the home LAN nothing goes through WireGuard
   (Task 6). The rules that keep this safe on someone else's network:
   - **SSH only, and only with a saved host key.** The direct try counts only if the
     host's key matches the one already saved, so a different machine at the same
     address (a café's 192.168.1.10) is never used. The key check comes before sign-in,
     so no password or key is offered to the wrong machine. A key mismatch on the direct
     try is not shown as "Host key changed": the app quietly uses the network.
   - **No saved host key yet** (a host never connected to): the network is used, so the
     first trust is made on the trusted path.
   - **Telnet** has no host key to check, so it always uses the network.
   - **Fast:** the direct try gets a 1.5 s head start. If it has not connected by then, the
     network is started alongside it and whichever passes the key check first wins. The
     result is remembered per host until the computer's network changes (Wi-Fi, wired,
     VPN, wake), so later connections skip the race.
   - With a jump host, the rule applies to the first jump host.

## Global Constraints

- No TUN device, no system VPN profile, no admin rights, no Network Extension. Only a UDP
  socket the app opens itself.
- Private keys and preshared keys are `Secret`s in the vault, zeroized on drop, never
  logged, never in exports, never synced, never sent to the server.
- No new cryptography: the WireGuard crate does all of it. `opnterm-wg` only moves
  packets between it, the UDP socket and smoltcp.
- The GPUI thread never blocks: networks run on the tokio Runtime.
- New host setting `network: Inheritable<Option<NetworkId>>` is **additive** (serde
  default `Inherit`); `RECORD_FORMAT` is not bumped.
- **Sync compatibility:** today `envelope::open` refuses an item of an unknown kind with
  a protocol error. If an older app pulls a `network` record it would stop syncing. Task 2
  therefore ships first, in its own release: older kinds keep working and unknown kinds
  are skipped. Network records are only written by the release after that.
- `deny.toml` gains `"0BSD"` (smoltcp); `cargo deny check` stays green.
- Every file starts with `// SPDX-License-Identifier: GPL-3.0-or-later`. CLAUDE.md is
  binding (owner identity, no Claude trailers, the three checks before every push, push
  each green step, releases only through the Release workflow).

## Review Focus

1. **A wrong or missing key, an endpoint that does not answer, or an endpoint that
   answers but routes nowhere** → a clear message ("No handshake with home.example.com:51820
   after 10 s: check the endpoint and that this device's public key is on the router"),
   never a hang. (Task 4 `no_handshake_times_out`, `wrong_key_reports`.)
2. **Laptop sleeps, changes Wi-Fi, or goes offline mid-session** → the network
   re-handshakes. SSH sessions survive if the gap is shorter than their keepalive. No
   burst of retries on wake. (Task 4 `roams_after_network_change`.)
3. **A synced network on a second device** → it makes its own key, never reuses the
   first device's, and says what to add on the router. (Task 3 `key_is_device_local`.)
4. **Older app versions in the same account** → keep syncing, ignoring network
   records. (Task 2 `unknown_kind_skipped`.)
5. **Bulk transfers (SFTP of a 1 GB file)** → stay within about 70 % of a direct
   connection's speed on the LAN, with flat memory use (bounded smoltcp buffers,
   backpressure into the SSH channel). (Task 4 `throughput_bounded_memory`.)
7. **"Only when away" on an untrusted network** → a machine at the host's address with
   a different host key is never signed in to, no credential is offered to it, and no
   "Host key changed" warning appears; the network is used. A host with no saved key and
   every Telnet host go through the network. (Task 6 `away_wrong_key_uses_network`,
   `away_no_saved_key_uses_network`, `away_telnet_uses_network`.)
6. **Host names** → `nas.lan` is looked up through the network's DNS servers, never
   leaked to the local network's resolver. An address in no allowed IP range is refused
   before any packet is sent. (Task 4 `dns_over_tunnel`, `outside_allowed_ips_refused`.)

---

## File Structure

| Path | Responsibility |
|---|---|
| `crates/opnterm-wg/` (create) | `config.rs` network model + `wg-quick` `.conf` parse/write, `keys.rs` key generation and base64, `device.rs` UDP socket + WireGuard state + timers, `stack.rs` smoltcp interface and TCP sockets, `stream.rs` `WgStream: AsyncRead + AsyncWrite`, `dns.rs` lookups over the tunnel, `manager.rs` start on demand / idle stop / status |
| `crates/opnterm-wg/tests/` | An in-process WireGuard peer (the same crate on the other side) with a TCP echo server and an `sshd` fixture behind it |
| `crates/opnterm-core/src/network.rs` (create) | `NetworkId`, `Network` (synced), `NetworkKey` (device-local) records |
| `crates/opnterm-core/src/model.rs` (modify) | `HostSettings.network` |
| `crates/opnterm-core/src/store.rs` (modify) | `RecordKind::Network` (synced), `RecordKind::NetworkKey` (device-local) |
| `crates/opnterm-sync/src/envelope.rs` (modify) | Skip unknown kinds instead of failing |
| `crates/opnterm-connect/src/lib.rs` (modify) | `Dialer` (Direct / Network) used for the first TCP connection |
| `crates/opnterm-ui/src/networks.rs` (create) | Settings → Networks list, editor, import, "Add this device" sheet, status |
| `crates/opnterm-ui/src/settings.rs`, `host_editor.rs`, `workspace_settings.rs` (modify) | The section and the "Network" setting |
| `crates/opnterm-mobile/src/` (modify) | Expose networks to the Android app (Task 8) |
| `deny.toml` (modify) | Allow `0BSD` |
| `docs/ROADMAP.md`, `docs/superpowers/specs/2026-11-29-opnterm-design.md`, `docs/FEATURES.md`, `docs/SECURITY-MODEL.md` (modify) | Task 9 |

---

## Task 1: Choose the WireGuard crate (spike, half a day)

- [x] Compare `boringtun` (crates.io, Cloudflare) with Mullvad's maintained fork of it:
  last release, open advisories (`cargo deny check advisories`), license, whether it
  builds without its TUN/device features (library-only, "noise" API), and how it hands
  out timers and packets.
- [x] Pick one and record why at the top of `crates/opnterm-wg/src/lib.rs`. Prefer the
  one that is maintained and audited. Only its packet-level API (`Tunn` or equivalent) is
  used; its device/TUN code is not.
- [x] Add `"0BSD"` to `deny.toml` for smoltcp and confirm `cargo deny check` passes.

**Done 2026-12-03:** `gotatun` 0.10.3 (Mullvad's fork, renamed). It is maintained, was
audited in February 2026, lists Android as a tested library target, and its MPL-2.0 was
already allowed. Its `Tunn` has the same shape as `boringtun`'s (`handle_outgoing_packet`,
`handle_incoming_packet`, `update_timers`). It needs `ring` or `aws-lc-rs`; `ring` is
used. Both crates pull `x25519-dalek` 2 and so `curve25519-dalek` 4.1.3, flagged by
RUSTSEC-2026-0620 (AVX-512 backend only, x25519 not affected). `deny.toml` ignores it
with that reason until `gotatun` moves to `x25519-dalek` 3 (mullvad/gotatun#239).
(2026-12-30: 4.1.4 fixes it, so the ignore is gone.)

## Task 2: Sync skips unknown kinds (ships alone, before any network record exists)

- [x] `envelope::open` / `to_local`: an item whose kind this version does not know is
  skipped (left on the server, not applied, logged once without content) instead of
  failing the whole pull. A kind that is known but device-local is still refused.
- [x] Test `unknown_kind_skipped`: a pull containing `{"kind":"future_kind"}` applies the
  other items and keeps syncing.
- [x] Release this as its own version (CLAUDE.md "Releases") before Task 3 lands on
  `main`. Merged in PR #46 (on a branch from `main`, with a re-pull of skipped items once
  the app knows their kind); released in 0.3.1.

## Task 3: Network records

- [x] `opnterm-core/src/network.rs`:
  - `Network { id, workspace, name, addresses: Vec<IpNet>, dns: Vec<IpAddr>, mtu: u16
    (default 1420), peer: Peer }`
  - `Peer { public_key, endpoint (host:port), allowed_ips: Vec<IpNet>,
    persistent_keepalive: Option<u16> (default 25) }`
  - A device-local `NetworkKey { network, private_key: Secret, preshared_key:
    Option<Secret> }`. This version supports one peer (the usual "road warrior" setup);
    the type allows more later.
- [x] `RecordKind::Network` (synced, in exports without keys) and
  `RecordKind::NetworkKey` (device-local like `ServerSession`: never in the snapshot,
  exports or sync).
- [x] `HostSettings.network: Inheritable<Option<NetworkId>>`, serde default `Inherit`,
  resolved by `inherit.rs` like `jump_host`. Deleting a network turns hosts that pointed
  at it into "None" with a notice, like a deleted jump host.
- [x] `opnterm-wg/src/config.rs`: parse and write `wg-quick` `.conf` files (`[Interface]`
  PrivateKey, Address, DNS, MTU; one `[Peer]` with PublicKey, PresharedKey, Endpoint,
  AllowedIPs, PersistentKeepalive). Unknown keys (`PostUp`, `Table`, `FwMark`, ...) are
  reported as "ignored" and never run. Fixtures from OPNsense, pfSense, UniFi, MikroTik,
  wg-easy, GL.iNet and `wg genkey`-made configs.
- [x] Tests: `conf_round_trip`, `post_up_ignored_never_run`, `key_is_device_local` (a
  synced network on a second store has no key until one is made),
  `old_record_inherits_network`.

**Done 2026-12-03:** as planned, with these additions:
- `Network` also has `use_when` (Only when away / Always, decision 5), so Task 6 needs no
  record change.
- A network's `peer` merges as a whole in sync, so two devices' edits never mix one
  peer's key with another's endpoint.
- A deleted network is not written into the hosts. They read it as
  `NetworkRoute::Deleted`, treated as None with a notice, on every device. This is
  the same way a deleted jump host shows up when connecting.
- Exports and backups carry networks (never keys). On import, a network already in the
  workspace (same peer key, endpoint and addresses) is reused.
- `opnterm-wg/src/keys.rs` makes keys like `wg genkey` (checked against `wg pubkey`).
- The `.conf` fixtures are written in each tool's layout with throwaway keys, not
  exported from real devices (see `tests/fixtures/README.md`).

## Task 4: `opnterm-wg` data path

- [x] `device.rs`: one tokio UDP socket per running network. The WireGuard state
  machine drives handshakes, keepalives and rekeys from a timer task (every 250 ms, as
  the crate expects). Endpoint names are resolved with the system resolver; IPv4 and
  IPv6 endpoints both work.
- [x] `stack.rs`: a smoltcp `Interface` with the network's addresses. Packets from
  WireGuard go into smoltcp; smoltcp's outgoing packets go into WireGuard. TCP buffers
  are bounded (256 KiB each way per connection). Only TCP and the UDP needed for DNS are
  used.
- [x] `stream.rs`: `WgStream` implements `AsyncRead + AsyncWrite` with wakers, so SSH and
  SFTP get backpressure. Dropping it closes the TCP connection cleanly.
- [x] `dns.rs`: an A/AAAA lookup through the tunnel to the network's DNS servers via
  `hickory-proto` messages over a smoltcp UDP socket. With no DNS set, names fall back to
  the system resolver and the UI says so.
- [x] `manager.rs`: `NetworkManager::dial(network, host, port)` starts the network if
  needed, waits up to 10 s for a handshake, and refuses addresses outside `allowed_ips`.
  It stops the network after 5 idle minutes, re-handshakes after wake (reuse the wake
  check from `opnterm-connect/src/tunnel.rs`) and publishes a `NetworkStatus` (stopped /
  handshaking / up with last handshake, bytes in and out / failed with reason) on a
  `watch` channel.
- [x] Tests against an in-process peer (the same crate as the "server" side, with a smoltcp
  TCP echo server behind it): `echo_round_trip`, `no_handshake_times_out`,
  `wrong_key_reports`, `outside_allowed_ips_refused`, `dns_over_tunnel`,
  `roams_after_network_change` (the client's UDP socket is replaced mid-stream),
  `idle_stop_and_restart`, `throughput_bounded_memory`.
- [x] Fuzz target for the `.conf` parser (`cargo fuzz`, not in CI).

**Step 1 done 2026-12-03** (`device.rs`, `stack.rs`, `stream.rs`; tests `echo_round_trip`,
`no_handshake_times_out`, `wrong_key_reports`, `roams_after_network_change`, plus
`closing_ends_the_other_side`, `nothing_listening_is_refused`,
`a_stopped_network_fails_its_streams`). One task per network owns the UDP socket and
`gotatun`'s `Tunn`; smoltcp's interface and sockets sit behind a lock held only briefly, so
streams read and write their TCP buffers directly. Incoming packets are only accepted from
the peer's allowed IPs. Two things found while testing: the UDP socket asks for 4 MiB
buffers and takes a whole burst per wakeup (a full 256 KiB window overflowed the default
buffer and TCP then waited seconds to resend), and smoltcp's delayed ACK is off (it held
back window updates). A rare 1 s pause remains when both directions are saturated and a
receive buffer is completely full; `throughput_bounded_memory` (step 3) will show whether
it matters. Steps 2 (DNS, allowed-IPs check on connect) and 3 (manager) follow.

**Step 2 done 2026-12-03** (`dns.rs`, `udp.rs`; tests `dns_over_tunnel`,
`outside_allowed_ips_refused`, plus `a_silent_name_server_is_reported` and
`without_name_servers_the_computers_resolver_is_used`). `Tunnel::lookup` sends A and AAAA
queries (random ids, replies checked for id, type and name) to each of the network's name
servers in turn, 2 s each, and returns IPv4 addresses first with where the answer came
from (`Via::Network`, `Via::System` with no name servers set, `Via::Address` for a
literal address). "No such host" from a server is final; silence moves on to the next
server. `Tunnel::connect` and `WgUdp::send_to` refuse an address outside AllowedIPs
before anything is sent or any handshake is waited for, and a name server outside
AllowedIPs is never asked. The refusal check lives on `Tunnel`, so the manager (step 3)
gets it for free.

**Step 3 done 2026-12-03** (`manager.rs`; tests `idle_stop_and_restart`,
`throughput_bounded_memory`, plus `no_handshake_is_a_failed_status`,
`a_changed_network_keeps_open_connections`, `a_change_of_network_carries_on` and
`both_ways_at_once_completes`; fuzz target `crates/opnterm-wg/fuzz`, `conf_parse`).
`NetworkManager::dial(&Network, &NetworkKey, host, port)` takes the records from the
caller, so the crate stays free of the store. A literal address outside AllowedIPs is
refused before the network starts. No handshake in time stops the tunnel and publishes
`NetworkStatus::Failed`, so the next dial starts afresh. A network changed meanwhile (for
example by sync) gets a new tunnel; connections already open keep the old one until they
close. `network_changed()` moves every running network to a new UDP socket. The wake check
moved from `opnterm-connect/src/tunnel.rs` to `opnterm_core::wake`, shared by both.
Measured in a debug build: about 20 MiB/s one way, and a writer whose reader stops is held
at exactly two buffers (512 KiB). With both directions full on one connection and an
application that stops reading while it writes, smoltcp 0.14 stalls for about 1 s at a
time: it rounds its scaled window down past bytes the sender already sent, then drops the
sender's ACKs (their sequence number is past the zero window) until a retransmit timeout.
smoltcp 0.14.0 is the newest release, so a fix means patching smoltcp (still to decide:
a fork, or a fix sent upstream). One-way transfers are not affected.

## Task 5: Connecting through a network

- [x] `opnterm-connect`: a `Dialer` enum (`Direct`, `Network(Arc<NetworkManager>,
  NetworkId)`) chosen from the resolved `network` setting. It replaces the bare
  `TcpStream::connect` for the first hop in `connect_ssh`, `connect_telnet`,
  `test_connection` and the Dashboard status check. Jump-host channels and proxy
  commands are unchanged (decision 4).
- [x] Error messages name the network: "Home (WireGuard): no handshake ...".
- [x] The metrics collector and tunnels (`tunnel.rs`) use the same path, so a host behind
  a network shows on the Dashboard while away.
- [x] Test `ssh_through_network` (an `sshd` fixture behind the in-process peer: shell,
  SFTP, a local port forward), `jump_host_through_network`, `proxy_command_wins`.

**Done 2026-12-03.** `ConnectPlan.network` (`NetworkPlan`: Direct / Deleted / Through) is
resolved from the snapshot; `ConnectPlan::network()` is the network actually used (none
when a proxy command makes the first connection), and `via()` starts with "Home
(WireGuard)". This device's key is read from the vault when a target is built
(`AppData::network_key`, `opnterm_ui::networks::dialer`), never kept in the plan or the
snapshot. `Target::Remote.dialer` makes the first connection in `sign_in` (the host, or
the first jump host) and for Telnet; one `NetworkManager` per process
(`opnterm_connect::shared_manager`). Failures read "Home (WireGuard): no handshake with
...". No key on this device fails at once with a pointer to Settings, Networks, and is
not retried. A host whose network was deleted connects directly and its tab shows
`NetworkRoute::DELETED_NOTICE`. The Dashboard's up/down check dials through the network
(`tcp_check_via`), shows "unchecked" while this device has no key, and the collector's
connection token changes with the network's settings (not its name). While the
Dashboard watches a host behind a network, its checks keep that network running (no
idle stop): that is what makes the host show while away. Tests `ssh_through_network`
(shell, SFTP, a local forward), `jump_host_through_network`, `proxy_command_wins`, plus
`telnet_through_network`, `errors_name_the_network`, and plan tests in
`opnterm-state/tests/jump.rs`. `network_changed()` is not called yet: the app has no
network-change event, which Task 6 adds for its path cache.

## Task 6: "Only when away"

- [x] `Network.use_when: UseWhen` (`Away` default, `Always`), synced with the network,
  serde default `Away`.
- [x] `opnterm-connect`: for SSH with `Away` and a saved host key, the first hop is
  attempted directly; after 1.5 s without a TCP connection the network path starts as
  well. Each path runs the SSH handshake up to the host key check. The first one whose
  key matches the saved key continues to sign-in; the other is dropped. A mismatch on the
  direct path is never reported as a changed key (it is logged without the key or
  address). If both fail, the error names both ("directly: timed out; Home (WireGuard):
  no handshake ...").
- [x] No saved host key, or Telnet: the network path only.
- [x] A per-host "last path" cache (direct / network), cleared when the computer's
  network changes (local interface addresses or default route change, or wake). With a
  cached path the race is skipped; a failure on the cached path falls back to the race
  once.
- [x] The Dashboard status check (TCP only, no host key) reports a host up if either
  path reaches it, and the metrics collector uses the same rule as terminals.
- [x] The tab and the status bar show which path a session uses ("direct" or "Home
  (WG)").
- [x] Tests: `away_direct_on_lan` (the direct path wins and the network is never
  started), `away_falls_back_to_network`, `away_wrong_key_uses_network` (no credential
  sent to the wrong machine, no warning), `away_no_saved_key_uses_network`,
  `away_telnet_uses_network`, `cache_cleared_on_network_change`, `always_skips_direct`.

**Done 2026-12-03:** as planned, with these notes:
- `use_when` was added with the record in Task 3 (`UseNetwork::OnlyWhenAway` /
  `Always`), so this task only uses it.
- `opnterm-ssh` splits the connection at the host key check: `SshClient::handshake`
  returns a `Handshake` that signs in later. `KeyCheck::SavedOnly` (the direct try)
  refuses any key but the saved one without asking or reporting a change;
  `KeyCheck::Ask` (the network) works as before.
- The race and the cache are in `opnterm-connect/src/away.rs`. The direct try gets the
  1.5 s head start; with a TCP connection it gets up to 5 s to show its key before the
  network starts too, and 10 s at most. A cached way that fails falls back to the race
  once; a changed key on a cached network way is reported, not raced.
- The computer's network is read every 3 s (interface addresses, and the source
  addresses of the IPv4 and IPv6 default routes, found without sending anything); a
  change or a wake clears the cache and makes running networks re-handshake.
- Nothing is logged: the desktop crates have no logging. A key mismatch on the direct
  try shows only when both ways fail, as "directly: another machine answered (not the
  saved host key)", without the key or the address.
- `Opened.network` names the network the first connection went through. Before
  connecting, the status bar reads "SSH via Home (WireGuard) when away"; once connected,
  "SSH via Home (WireGuard)" or "SSH direct".
- The Dashboard check tries directly for the head start, then through the network.
- Tests in `opnterm-connect/tests/away.rs` use this computer's own address on both
  ways: the in-process peer takes it as its address in the network, so the two ways can
  lead to different servers (2222 and 2223 have different host keys). Also
  `status_check_takes_either_way` and `both_ways_failing_names_both`.

## Task 7: Settings → Networks (Mac and Linux app)

Done in three steps, one commit each: (1) the section with the list, status, "Use this
network" and delete; (2) adding networks and the "Add this device to your router" sheet;
(3) Test, the Network pickers and the status bar item.

- [x] New `Section::Networks` between Dashboard and Security. It lists the workspace's
  networks with a status dot (green up, grey stopped, red failed + reason) and last
  handshake.
- [x] **Add network:**
  - *Import .conf*, from a file picker or pasted text. The key in the file becomes this
    device's key; ignored lines are listed.
  - *Create new:* the user enters the endpoint, the router's public key, addresses,
    allowed IPs and DNS. The app makes this device's key.
- [x] **Add this device to your router** sheet: this device's public key, its address,
  and a ready `[Peer]` block plus a QR code for routers whose app scans one. It shows
  automatically when a synced network has no key on this device yet.
- [x] **Use this network:** Only when away (default) / Always, with one line explaining
  each.
- [x] **Test**: starts the network, waits for a handshake and, if the user picks a host,
  opens a TCP connection to it. Shows each step's result.
- [x] Host editor, folder panel and workspace settings: the "Network" picker
  (decision 4), with the proxy-command / "Through server" notes.
- [x] Status bar: while a network is up, a small "Home (WG)" item with bytes in and out.
  Clicking it opens the section.

**Step 2 (2026-12-03):** a device's address in the tunnel is per device too, not only its
key: the router tells its peers apart by address, so a second device cannot use the
synced `Network.addresses`. `NetworkKey` (device-local) gained `addresses` (serde default,
empty: the network's). The device that imports or creates a network uses the network's;
a device that gets the network by sync enters the address its router gives it in the
"Add this device" sheet, which only then saves its new key. The tunnel and the exported
`.conf` use `NetworkKey::addresses(network)`. The sheet opens by itself the first time
Settings > Networks lists a network with no key on this device; "This device..." opens
it any time. The `[Peer]` block (and its QR code) holds the public key, the preshared
key if the device has one, and the device's addresses as single hosts.

**Done 2026-12-03 (step 3):**
- Test: `opnterm_connect::test_network` reports the key, the handshake
  (`NetworkManager::up`, new: start and wait, nothing connected) and, when a host is
  picked, a TCP connection through the network (never directly, whatever "Use this
  network" says). The host menu lists the workspace's hosts whose effective network is
  this one.
- There was no editor for a workspace's default settings, so the workspace's Network is
  set in Settings > Networks ("Hosts in this workspace use"). The host editor (advanced
  settings, under "Connect through") and the folder panel have the picker; the host
  editor says what the setting does, the proxy command and server sessions included.
- Status bar: `StatusLine.networks`, "Home (WG) ↓ 2.5 MB ↑ 900 bytes", refreshed on the
  app's 1 s tick (status only, no vault read) and redrawn only when it changes. It shows
  with no tab open too. Clicking it (`ShowNetworks`) opens Settings at Networks.

## Task 8: Android

- [x] `opnterm-mobile` exposes the network list, import, key creation, status and the
  "Add this device" data. The Kotlin side adds a Networks screen and the host setting,
  matching the Mac layout. No `VpnService`: the same user-space path runs in the app
  process.
- [x] Import a `.conf` from a QR code (camera) as well as from a file.

**Done 2026-12-03:** `crates/opnterm-mobile/src/networks.rs` exports the list with
status, `preview_network_conf`, `import_network`, `create_network`, "Use this network",
delete and stop, `device_sheet` / `save_device` (a key made for a network synced from
another device is kept in `Core` until saved, so its public key does not change while
the address is typed), `test_network`, the workspace default, and the host editor's
choices and outcome. `HostInfo` and `HostInput` carry a `NetworkChoice` (Inherit, Direct,
Through); an unchanged setting is kept even when its network was deleted. Status words
are a copy of the desktop's `status_text` (that one lives in `opnterm-ui`). The Kotlin
side adds `NetworksScreen.kt` (from the host list's menu), the Network picker in the
host editor (shown once the workspace has a network), and a status line on the host list
while a network is up. The camera scan uses `zxing-android-embedded` 4.3.0 (Apache-2.0,
no Play services) and the `CAMERA` permission with the camera feature optional; files
come through the system file picker; pasting the text works too. Network changes are
picked up by the existing interface watcher in `opnterm-connect`, which also runs on
Android. Not built here (no Android SDK on this machine): the CI `android` job builds,
lints and runs the emulator test.

## Task 9: Docs

- [x] `docs/ROADMAP.md` Phase 4: item 2 becomes "WireGuard networks in the apps, to any
  WireGuard endpoint the user runs (done in X.Y.Z)". Add a line that the server does not
  run WireGuard and is reached through Cloudflare Tunnel or a reverse proxy. Items 1, 3
  and 4 (connector, relay, hole-punching) stay.
- [x] Design doc §6.7: replace "Built-in WireGuard: the server runs a userspace WireGuard
  endpoint ..." with this plan's design and the owner decision of 2026-12-02.
- [x] `docs/FEATURES.md`: Networks section. `docs/SECURITY-MODEL.md`: where keys live,
  that they never sync, what the server sees (nothing), and that only OpnTerm's traffic
  uses the tunnel.
- [x] A short guide in `docs/` for setting up the endpoint on OPNsense, pfSense and with
  `wg-easy`, using only the public key the app shows.

**Done 2026-12-03:** ROADMAP Phase 4 (item 2 marked done "in the next release": set the
version when it ships), the Android row and the status column; design doc §6.7; a
Networks section in FEATURES; a WireGuard section in SECURITY-MODEL (keys are not in
exports or backups either, since they are never in the snapshot); `docs/WIREGUARD.md`
for OPNsense, pfSense, `wg-easy` and any `wg-quick` server, linked from the README.
`wg-easy` makes its clients' keys itself, so its steps import the client's `.conf`
instead of adding the device's public key, and the guide says that `wg-easy` keeps that
key.

## Not in this plan

- WireGuard on the server, or the server reaching other networks for the web client.
  If wanted later, the server can use `opnterm-wg` the same way the apps do.
- Several peers per network.
- Tailscale / Headscale sign-in (different control plane). OpnTerm works over a system
  Tailscale today like any other network.
- The Phase 4 connector, relay and NAT hole-punching.
