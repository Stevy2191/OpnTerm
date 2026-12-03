<!-- SPDX-License-Identifier: GPL-3.0-or-later -->
# WireGuard configuration fixtures

Client configurations laid out the way each router or tool hands them out
(key order, spacing, list style, line endings and the extra keys each one
adds). They were written for these tests, not exported from real devices,
and every key in them is a throwaway made with `wg genkey` / `wg genpsk`
for these tests only. If you have a real export from one of these, with its
keys replaced, it is welcome here.

| File | Shape |
|---|---|
| `opnsense.conf` | OPNsense peer generator: lists without spaces, DNS, keepalive |
| `pfsense.conf` | pfSense: `ListenPort` on the client, a preshared key, no DNS or keepalive |
| `unifi.conf` | UniFi Network: everything through the tunnel, no keepalive |
| `mikrotik.conf` | RouterOS 7: CRLF line endings, `ListenPort` first |
| `wg-easy.conf` | wg-easy: IPv4 and IPv6 addresses, preshared key, `PersistentKeepalive = 0`, MTU |
| `glinet.conf` | GL.iNet: keys in another order, a DDNS endpoint, MTU 1412 |
| `wg-genkey.conf` | Hand-written for `wg-quick`: lowercase keys, comments, repeated `Address`, a DNS search domain, `Table`, `FwMark`, `PreUp`/`PostUp`/`PostDown`, an IPv6 endpoint |
| `no-private-key.conf` | No `PrivateKey`: the device makes its own |
