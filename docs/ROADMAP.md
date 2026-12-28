# Roadmap

Back to the [README](../README.md).

| Phase | Scope | Status |
|---|---|---|
| **1a** | Mac and Linux app: tabs and splits, sidebar and folders, local shell, SSH (agent, vault, legacy), Telnet, vault, credentials and inheritance, import/export, network scan, in-app updates (Mac and Linux); Debian/Ubuntu, Fedora and Arch packages | Done |
| **1b** | SFTP Files tab: folder tree, grid and list views, multi-select, transfers, drag and drop from Finder, Open files here, Edit on my Mac | Done |
| **1e** | tmux: start sessions in tmux, session browser, mouse support | Done |
| **2** | Highlighting profiles, snippets, more skins, skin import/export | Done |
| **D** | Dashboard: host status, CPU, memory, disk and Docker at a glance, device-local | Done |
| **3** | Self-hosted server: accounts, passkeys, encrypted sync between devices | Mostly done: server, accounts, invites and two-factor sign-in; encrypted sync; browser client with passkeys; sessions, tunnels, monitoring and scheduled snippets on the server; account recovery with the recovery key, and optional admin recovery (0.4.0); server updates from the web page, with a backup first (0.4.0); the browser on its own: importing hosts, backups and restores, network discovery from the server with a map of the managed switches (0.4.2). Sign-in passkeys from any passkey manager, the admin account in the installer and sign-in by user name, a clearer host Metrics page and "Remember me" (0.4.4). Still to come: a browser-only test from a fresh server; everyday ease in the browser and the apps: quick connect, a command palette, reconnects in the terminal, a Server panel and a tidier Dashboard (0.4.5); then the browser's remaining settings |
| **4** | Gateway: reach home and private networks with no port forwarding (see below) | In progress: WireGuard networks in the apps done |
| **1c** | RDP | Later (Microsoft's Windows App, the Remote Desktop client, covers it for now) |
| **1d** | Serial console (USB console cables) in the desktop app | Done (0.8.0) |
| **1f** | PowerShell on Windows hosts over WinRM (#163), on the desktop, the web page and Android | Done, for the next release; Kerberos sign-in later |
| **5** | VNC | Planned |
| **6** | Working together: shared workspaces with members and roles, and sharing one host without its login | Shared workspaces done (0.8.0); terminal sharing next |
| **7** | Automation scripts | Planned |
| **W** | Windows app: the desktop app on Windows 10 and 11, with an installer and in-app updates | x86-64 done (0.6.3); Arm later |
| **A** | Android app: vault with fingerprint unlock, hosts, SSH/Telnet terminal with an extra-keys row, background sessions, WireGuard networks, signed APK updates (Obtainium works too); link a server and sync its hosts (0.4.6); QR pairing and passkey sign-in next | In progress |
| **S** | Account switcher, to do: switch between "This device" (no server) and each linked server from the top of the window (Mac and Linux) or screen (Android), with open tabs kept running across a switch, so every server's hosts don't crowd one sidebar. On Android it comes with a Home screen and a bottom bar; see the [plan](superpowers/plans/2026-12-06-android-home-and-accounts.md). Linking a server on Android came first (0.4.6); iOS later | In progress |

## Phase 4: the gateway

The goal is to reach servers at home or behind NAT, from anywhere, with no port
forwarding, Cloudflare tunnel or VPN setup:

1. **A small connector** runs on any machine on that network (a Raspberry Pi, a NAS, a
   VM) and dials *out* to a relay: the OpnTerm server or a cheap VPS. Outbound
   connections get through home NAT and CGNAT, so nothing is opened on the router.
2. **WireGuard networks in the apps**, to any WireGuard endpoint the user runs (the
   router at home or at work, a `wg-easy` container), in user space: no admin rights,
   no system VPN, and only OpnTerm's own connections use the tunnel (done in 0.3.2;
   see [Networks](FEATURES.md#networks) and the
   [setup guide](WIREGUARD.md)). The OpnTerm server does not run WireGuard: it stays a
   sync and web server reached through Cloudflare Tunnel or a reverse proxy, and only
   syncs each network's settings, never a key.
3. **Direct when possible, relayed when not**: both sides try NAT hole-punching for a
   peer-to-peer path, and fall back to the relay, which only ever sees encrypted
   WireGuard packets.
4. **SSH stays end to end** inside the tunnel, so even a compromised relay sees
   nothing.

Hosts get a "Route: via connector" choice next to today's "Route through a server"
toggle, set per host or per folder. Routing through the server and a jump host together
(the jump host reached through the relay) comes with the gateway. Items 1, 3 and 4 are for
networks where nothing can be opened on the router; where it can, a WireGuard network
(item 2) covers it. OpnTerm also works over an existing Tailscale, Headscale or system
WireGuard connection like any other network.
