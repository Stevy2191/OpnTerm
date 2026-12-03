# OpnTerm — Design

Status: approved by owner · 2026-11-29

## 1. What this is, and why

OpnTerm is an open-source, self-hostable remote-access workstation written in Rust:
a native desktop app (macOS first) that puts a local shell, SSH, Telnet, serial console, SFTP, RDP
and VNC in one tabbed window, plus an optional server you host yourself that syncs
your connections across devices and acts as a gateway so you can reach machines
behind your network from anywhere.

**Why it exists.** The owner uses Termix and MobaXterm daily and Microsoft Remote
Desktop Manager heavily. Termix breaks on updates and carries many features they never
use; MobaXterm is Windows-only. They want MobaXterm's "everything in one window" feel
in something they control: lean, stable across updates, extended only when *they*
decide. It is open source so anyone can host their own server.

**Who it's for.**
- The owner: a network/systems person who works with Cisco gear, Linux servers and
  Windows machines, at home and at work.
- Anyone who self-hosts it: individuals, households, and small company teams
  sharing one server.

**What success looks like.** The owner switches off Termix for daily work after
phase 1 (hosts + SSH + RDP + SFTP), and updates never break their setup.

## 2. Goals, non-goals, anti-goals

### Goals
- A native macOS app with a fast terminal, tabs and split panes.
- Protocols: local shell (zsh etc.), SSH, Telnet, serial console (with plug-in detection), SFTP, RDP, VNC.
- **Standalone mode:** fully usable with no server at all.
- **Optional self-hosted server:** accounts, 2FA, encrypted sync, a gateway, and
  team sharing.
- **Several workspaces at once** (e.g. Local, Home server, Work server), kept
  strictly separate.
- **Saved credentials and folder inheritance** of credentials and settings.
- **Bitwarden integration** through the SSH agent, and a Bitwarden-stored passkey for
  server sign-in.
- **Per-device highlighting profiles**, plus customizable fonts and colors.
- **Legacy SSH algorithm support** for old network gear.
- **Full-look skins** (default, Steampunk, Cursed) that people can make and share.
- **Snippets now, automation scripts later.**
- **Releases:** proper versioned GitHub releases, a `.dmg` for the Mac, and a
  one-line Docker install for the server.

### Non-goals (for now; can come later)
- Windows and Linux desktop builds. The design must not block them, but they are
  not built or tested until after phase 7.
- Mobile apps or a web client.
- X11 forwarding. Serial through the server gateway (serial is local-only). These are likely later
  additions; keep the SSH layer open to them. (Local, SOCKS and remote forwarding, tunnels, jump hosts
  and proxy commands were brought forward and are built.)
- Routing through the server and a jump host together (the jump host reached through the relay):
  built with the phase 4 gateway, since there is no relay before it.
- Microsoft RD Gateway, RDP audio, drive redirection, multi-monitor RDP. Later
  phases may add them; v1 RDP covers display, input and text clipboard.
- Silent auto-updates. The app notifies of new versions and installs one only
  when the user clicks "Update now" (owner decision, see 7.0).
- A code-plugin system. Skins and highlighting profiles are data only; scripts
  (phase 7) are sandboxed Rhai.

### Anti-goals (would make it a failure even if it "works")
- **Updates that break existing setups.** Data formats are versioned and migrated;
  a new version must open old data.
- **Feature bloat.** Every feature traces to an owner need. Nothing gets added
  "because Termix has it."
- **A server that can read your secrets.** The server must never see a plaintext
  password, key or vault item.
- **Home and work bleeding together.** Credentials, hosts and keys never cross
  workspaces.
- **A UI that needs redesigning later.** The approved mockups are the target, and
  the skin system is built in from the start.
- **Cloud-service dependence.** Everything works on a LAN with no Internet, and
  with no server at all.

## 3. Approved UI (mockups)

Mockup canvas (private, owner's account): https://claude.ai/artifact/9eaH6f88kLBCxpPr2icmSu

**The mockup source is in the repo** at `docs/mockups/*.dc.html`. Each file is plain
HTML with inline styles, and is the authoritative reference for exact colors, sizes,
spacing and fonts. The `{{accent}}`/`{{brass}}`/`{{blood}}`/`{{ember}}` holes take
the defaults declared in each file's `data-props`.

**Skin artwork is ours to make (my call):**
- Textures, frames, gauges, wax seals and drips are built as vector/procedural
  drawing (SVG or GPUI paths and gradients, as in the mockups), not licensed bitmaps.
- Fonts are SIL OFL (Inter, JetBrains Mono, IBM Plex, Cinzel, Crimson Pro, Courier
  Prime, Cormorant Garamond, Grenze Gotisch), so they can be bundled with each
  skin's license file.

| # | Screen | What it fixes |
|---|---|---|
| 1 | Main window | Left sidebar: workspaces → folders → hosts, drag reorder, per-folder Custom/A–Z sort, sync status. Tabs (mixed protocols). Terminal with highlighting. Status bar (detected device type, auth source, route, latency). Right Snippets panel with "send to this / selected / all tabs". |
| 2 | RDP tab | Collapsible sidebar (icon rail). RDP toolbar: fit-to-window, clipboard toggle, Ctrl+Alt+Del, full screen, disconnect, route and latency. |
| 3 | Host editor: General | Tabs General / Terminal / Advanced. Protocol (SSH, RDP, VNC, Telnet). Name, folder, address, port. Credential: **Inherit from folder / Saved credential / Just this host**. Device type. Route-through-server toggle. Test connection. |
| 4 | Add workspace / sign in | "Local only" vs "Connect to a server". Server URL check (version + registration state). Email + master password, or passkey. Step 2: passkey or 6-digit TOTP; recovery code. |
| 5 | Settings: Workspaces | Workspace list with role. Admin server settings: **allow registration** toggle, require 2FA, gateway on/off, users/invites. |
| 6 | Host editor: Advanced (SSH) | "Allow legacy algorithms" switch plus per-algorithm checkboxes (KEX, host key, cipher, MAC). Inheritable from a folder. |
| 7 | RDP host: Display | Quality presets Best / Balanced / Low bandwidth / Auto. Resolution, color depth, Retina scaling. Experience checkboxes (RDM-style); editing one makes the preset "Custom". |
| 8 | Saved credentials + folder settings | Per-workspace credential library showing "used by". Folder panel: default credential, device type and route, with an inheritance summary and an optional override for hosts that set their own. |
| 9 | Appearance & highlighting | Interface font, terminal font (any installed monospace font), size, theme. Highlighting profiles (Cisco IOS / Junos / Linux / custom). Rule table: pattern, color, B/I/U, scope. Color picker, live preview, import/export. |
| 10 | Copper | A colors-only theme on the default skin. |
| 11 | Steampunk skin | A full look: brass frame and nameplate, tag tabs, leather sidebar, brass porthole terminal, instrument-panel status bar (gauges, lever), index-card snippets. |
| 12 | Files (SFTP) | Dual pane Mac ↔ remote. New folder/file, upload/download, copy/paste, rename, duplicate, delete (confirmed), permissions, copy path, open terminal here, "Edit on my Mac" with save-back. Follow-the-terminal's-folder. Hidden files. Transfer queue. |
| 13 | Cursed skin | A full look: black stone, blood-red drips, blackletter, tombstone tabs, candle status, obsidian terminal, heartbeat latency, "Incantations" with wax-seal buttons, and reworded labels. |
| 14 | Serial console | A toast when a USB serial adapter is plugged in ("Open console (9600)", Settings, Ignore, "always open this adapter automatically"). A serial tab toolbar (speed/framing, Send Break, change speed, close port). A Serial host editor: device (any adapter / this exact adapter / port path), speed, data bits, parity, stop bits, flow control, what Enter sends, auto-open, local echo, session log. |

The default skin uses Inter (UI) and JetBrains Mono (terminal), dark, with a teal
accent. A light variant of the default skin is required; it was not mocked up, so
the builder derives it from the dark tokens.

## 4. Constraints

- **Language:** Rust throughout. On macOS, system APIs (Keychain, pasteboard,
  `ASWebAuthenticationSession`, menus) are reached through Rust bindings, with no
  hand-written C, Swift or Obj-C files.
- **UI toolkit:** GPUI (from Zed), chosen by the owner. Pin an exact version or git
  revision, and wrap GPUI behind our own component layer so upstream churn stays
  contained.
- **macOS:** Apple Silicon is the primary target. Minimum macOS version is the
  builder's call, based on GPUI's requirements.
- **Network:** the owner fronts their server with Cloudflare Tunnel and Nginx Proxy
  Manager. All client↔server traffic must therefore be plain HTTPS or WebSocket on
  one hostname, with no extra client software and no raw TCP ports.
- **Self-hosting:** the server runs as one Docker container with one volume, and
  installs with one command.
- **Development:** primary development happens in a Linux container. GPUI builds on
  Linux, so most code compiles and is tested there. macOS-specific behavior is
  verified in GitHub Actions macOS runners and on the owner's Mac.

## 5. Approaches considered

### 5.1 UI toolkit
| Option | Trade-off | Decision |
|---|---|---|
| **GPUI** | Most polished, proven fast terminal (Zed), Mac-native feel. Young API that churns, few docs. | **Chosen by owner** (after trying Zed). Mitigate churn by pinning and wrapping it. |
| iced | Stable, well documented, cross-platform. Takes more work to feel Mac-native, and its terminal widget is less proven. | Not chosen. |
| egui | Fastest to build, but looks like a dev tool and is hard to polish. | Rejected. |
| Tauri | Web UI, which breaks the all-Rust goal. | Rejected. |

### 5.2 What the server does
| Option | Trade-off | Decision |
|---|---|---|
| A. Sync only | Simple. You can only reach machines that are already reachable from where you are. | Not enough on its own. |
| **B. Sync + gateway** | Reach anything the server can reach, through one HTTPS hostname. More to build and secure, and adds a little lag. | **Chosen by owner.** Built in stages: sync (phase 3), then the gateway (phase 4) as a per-connection toggle. |
| Server renders sessions (Guacamole/Termix style) | Thin client, but heavy server CPU, laggier RDP, and the server sees all traffic. | Rejected. The server is a **TCP relay**; the client speaks every protocol. |

### 5.3 Where secrets live
| Option | Trade-off | Decision |
|---|---|---|
| Bitwarden only | No crypto of our own, but excludes people who don't use Bitwarden. | Rejected; owner: "some people may not use Bitwarden". |
| **Built-in zero-knowledge vault + optional external sources** | We own crypto code, so it must be done carefully. Works for everyone. | **Chosen.** SSH keys can come from any SSH agent (Bitwarden, 1Password, Secretive). Bitwarden password lookup for RDP/VNC is a later add-on. |
| Pull keys directly from Bitwarden's vault/SDK | Lots of work, handles vault crypto ourselves, SDK licensing unclear. | Rejected for now. |

### 5.4 How looks are customized
| Option | Trade-off | Decision |
|---|---|---|
| A. Steampunk as the only identity | Simple and distinctive, but alienates plain/work use. | Rejected. |
| **B. Swappable full-look skins** | More upfront UI-layer work, but allows new looks to ship later. | **Chosen by owner.** |
| C. Colors-only themes | Cheapest, but loses gauges, levers and shapes. | Kept only as a layer *inside* skins (e.g. Copper). |

## 6. Architecture

### 6.1 Repository layout (Cargo workspace)

```
crates/
  opnterm-core      domain model, settings, inheritance resolution, storage (SQLite), migrations
  opnterm-vault     key derivation, encryption, key wrapping, org keys
  opnterm-term      terminal emulation (alacritty_terminal), local PTY, highlighting engine
  opnterm-ssh       SSH client (russh), agent client, algorithm policy, known hosts, SFTP (russh-sftp)
  opnterm-telnet    Telnet client
  opnterm-serial    serial ports: enumeration, hot-plug watching, sessions (serialport crate)
  opnterm-rdp       RDP client (IronRDP)
  opnterm-vnc       VNC/RFB client (phase 5)
  opnterm-proto     client↔server API types + gateway framing (shared by app and server)
  opnterm-sync      client side of sync
  opnterm-skin      skin/theme format, loader, validation, built-in skins
  opnterm-script    Rhai automation (phase 7)
  opnterm-ui        our GPUI component layer (all widgets read from the active skin)
apps/
  opnterm-mac       the desktop app binary (GPUI)
  opnterm-server    the server binary (axum)
deploy/
  install.sh, docker/Dockerfile, docker/compose.yml
docs/
```

Protocol crates must not depend on GPUI. They expose async sessions with byte and
frame streams, so they are testable headless and reusable on other platforms. The
async runtime is the builder's call; it must coexist with GPUI's executor (Zed's
approach is the reference).

### 6.2 Data model (opnterm-core)

- **Workspace:** `Local`, or `Server{url, account}`. Each workspace owns everything
  below. Nothing references across workspaces.
- **Folder:** a tree. Fields: `sort_mode: Custom | Alphabetical`, `order_key`, and
  inheritable defaults (below).
- **Host:**
  - `protocol: Ssh | Telnet | Serial | Rdp | Vnc`
  - name, address, port
  - credential mode: `Inherit | Saved(id) | Own(inline credential)`
  - device profile: `Auto | Named`
  - route: `Inherit | Direct | ViaServer`
  - protocol settings (SSH algorithm policy, RDP display, …), each field
    `Inherit | Value`
  - `order_key`
- **Credential:** name, username, `kind`:
  - `Agent{socket?, key_hint}`: Bitwarden / 1Password / any agent
  - `VaultKey{private_key, passphrase?}`
  - `VaultPassword{password}`
  - `AskEveryTime`

  Secret fields live encrypted in the vault.
- **Snippet:** name, body with `{variable}` placeholders, optional device-profile
  filter, `kind: Text | Script`.
- **Known host keys:** per workspace, trust-on-first-use, with a mismatch warning.
- **Moving between workspaces (my call):** "nothing crosses workspaces" means
  nothing crosses *implicitly*. Two explicit actions are allowed:
  - **Copy/Move to workspace…** on any host, folder or credential. Secrets are
    decrypted with the source vault and re-encrypted with the target's.
  - On the first sign-in to a server, an offer to **upload the Local workspace**
    into it.

  So from phase 1a, item IDs are UUIDs and records are encrypted per item in the
  same format that sync uses. Local items then move to a server with no format
  change.
- **Ordering:** fractional index strings for `order_key`, so drag-reorders are
  single-row writes and merge cleanly in sync. Alphabetical folders ignore
  `order_key` for display, but keep it so switching back restores the custom order.

**Inheritance.** A host's effective value for each inheritable field comes from the
first explicit value in this chain: host → its folder → parent folders → workspace
defaults → app defaults.

- Inheritable fields: credential, device profile, route, SSH algorithm policy,
  terminal settings, and RDP display/quality settings.
- The UI always shows where an effective value comes from ("From folder 'Network'").
- The folder panel's "also apply to hosts with their own" action *clears* those
  hosts' overrides. It does not copy values.

### 6.3 Local storage
- An SQLite database in `~/Library/Application Support/OpnTerm/`, with schema
  migrations embedded and run on start.
- Secrets are stored only as vault ciphertext.
- Every format has a version number, and old versions must always load.

### 6.4 Vault and crypto (opnterm-vault)
- **Unlocking:**
  - The master password goes through Argon2id (parameters stored with the account,
    default ≥ 64 MiB, t=3) to give the *master key*.
  - The master key unwraps a random 256-bit *account key*.
  - The account key encrypts items with XChaCha20-Poly1305, with a random nonce
    per item and the item id + version as associated data.
- **Server sign-in is separate from vault unlock (built in 3.1).** A server
  workspace uses vault header **format 2** (Local vaults keep format 1):
  - One Argon2id run gives the master key, which never leaves `opnterm-vault`.
    `vault key = HKDF-SHA256(master, info "opnterm vault")` unwraps the account key
    (`by_password`); `auth key = HKDF-SHA256(master, info "opnterm auth")` is the
    only key material sent to the server.
  - The server stores `Argon2id(auth key, server salt)` (m 19456 KiB, t 2, p 1, PHC
    string), never the auth key. The header (salt, KDF params, `by_password`,
    `by_recovery`) is stored on the server as an opaque blob and cached on each
    device, so a workspace unlocks offline.
  - **Client KDF floor:** the app refuses a server's prelogin params, a fetched
    header or new-account params weaker than its default (m 65536, t 3, p 1),
    before deriving or sending anything, so a hostile server can't downgrade the
    password hashing.
  - Changing the master password re-derives both keys with a new salt, re-seals the
    account key and uploads the new header and auth key in one request
    authenticated with the old auth key. Items are not re-encrypted.
  - A passkey or TOTP proves identity to the server only; the vault is still
    unlocked with the master password. (Unlocking with a passkey via WebAuthn PRF is
    a possible later addition.) In 3.1 the recovery key is not offered for unlocking
    a server workspace (its password change needs the current auth key); account
    recovery comes in 3.4.
- **Touch ID unlock: deferred (owner decision).** Biometric-protected Keychain
  items need a signed app with an Apple Developer team, and unsigned builds would
  re-prompt for Keychain access after every update. So phase 1a ships with
  **master-password unlock only**, plus an auto-lock timeout and a manual lock. Touch
  ID is added in the first release after signing is turned on (see 7). Phase 1a
  should keep the unlock path behind an `Unlocker` trait, so Touch ID drops in
  without touching the vault.
- **The Local workspace** uses the same vault with its own master password.
- **Personal recovery key:** every vault (Local and server) gets a one-time
  printable recovery key at creation. It is a random 256-bit key, shown as words or
  a QR code, that also wraps the account key. Losing both the master password and
  the recovery key, with no admin recovery, means the vault is gone. The UI says
  this plainly.
- **Admin account recovery (owner decision, server workspaces only):**
  - It is a server setting, **off by default**, that admins can turn on. Turning it
    on generates a server *recovery key pair* (X25519). The private key is sealed
    to each admin's account key; the server stores only sealed copies.
  - When it's on, every user is told clearly, at sign-up or at their next unlock,
    that an admin will be able to restore their access and therefore read their
    vault. Their client then seals their account key to the recovery public key.
    Users who joined before it was turned on are enrolled at their next unlock,
    with the same notice.
  - **Recovery flow:**
    1. The user requests recovery from the sign-in screen.
    2. An admin approves it in Settings → Users, after verifying the person out of
       band.
    3. The admin's client unseals the user's account key and re-seals it to a
       one-time recovery code, which the admin hands to the user.
    4. The user's client opens it and the user sets a new master password.
  - The server never holds any key in plaintext. Every recovery is written to the
    audit log, and the user is notified.
  - In organizations (phase 6), the same mechanism works per org, with org admins.
  - The README's security section states that with recovery on, admins can access
    vaults.
- **Organizations (phase 6):**
  - Each user has an X25519 key pair; the private key is encrypted with their
    account key.
  - Each org collection has a symmetric collection key, sealed to each member's
    public key.
  - Removing a member rotates the collection key.
  - **Shared credentials are visible to anyone who can use them.** Because every
    client decrypts locally, "use without seeing" (as in Remote Desktop Manager)
    can't be enforced. The UI may hide a shared password behind a reveal button,
    but it must not claim the password is hidden from members. (The owner was asked
    and agreed to admin recovery. Confirm this point when phase 6 is planned.)
- **Tests:** use known-answer test vectors and property tests. Only well-reviewed
  crates (RustCrypto and the `argon2` crate) are used. No custom primitives.

### 6.5 Server (apps/opnterm-server)
- **Stack:** axum, SQLite in the data volume, one static binary. Postgres support
  is a possible later addition and is not needed now.
- **As built in 3.1** (the 3.1 plan, `docs/superpowers/plans/2026-11-30-phase-3.1.md`,
  wins over the bullets below where they differ; passkeys and the device list are
  3.4):
  - **Config (env):** `OPNTERM_PUBLIC_URL` (required), `OPNTERM_SECRET_KEY` (required,
    ≥ 32 bytes base64; never rotated), `OPNTERM_PORT` (8740), `OPNTERM_DATA`
    (`/data`), `OPNTERM_TRUSTED_PROXIES` (default: the private ranges, loopback,
    fc00::/7; an empty value trusts none). Subkeys are HKDF of the secret key:
    "opnterm totp seal", "opnterm prelogin", "opnterm access token".
  - **Prelogin** returns the account's salt and KDF params; an unknown email gets
    `HMAC(prelogin key, normalized email)[..16]` and the default params, same shape,
    so it reveals nothing. Login for an unknown email verifies a dummy hash and
    gets the same `invalid_credentials` as a wrong key.
  - **Tokens:** all random tokens are 256-bit, stored as SHA-256 and looked up by
    hash. Access token `v1.<b64 {sid, uid, exp}>.<b64 HMAC-SHA256>`, valid 15 min,
    checked against the session and the user's disabled flag on every request.
    Refresh tokens rotate on every use; reuse of an old one deletes that session.
  - **Rate limits** (checked before any Argon2 work, pending attempts reserved in
    the same call): 20 failures per address per 10 min (IPv6 by /64); 60 prelogins
    per address per minute; 5 failures per account (unknown emails too) lock it for
    1, 5, 15, then 60 min (starting over a day after a lock ends). Argon2 runs behind a
    semaphore (one per CPU) with a capped queue. The client address is
    `CF-Connecting-IP` or the right-most untrusted `X-Forwarded-For` hop, only from
    a trusted peer.
  - **TOTP:** RFC 6238 (SHA-1, 6 digits, 30 s, ±1 step), secret sealed with
    XChaCha20-Poly1305 (AAD = user id); a code's step must be newer than the last
    one used (no replay). Confirming shows 10 one-time recovery codes (Crockford
    base32, Argon2id-hashed). Sign-in with TOTP on returns a `totp` challenge
    (5 min, used up after 5 wrong codes); with require-2FA on and TOTP off it
    returns a `totp_setup` challenge (15 min) and no session until setup is
    confirmed. Setup with a bearer token also needs `current_auth_key`, so a stolen
    access token can't enroll a secret. Turning TOTP off needs the auth key and a
    code, and is refused while require-2FA is on.
  - **Password change** revokes the account's other sessions and open challenges.
    **Disabling a user** sets a flag checked on every request; enabling deletes
    their old sessions.
  - **First admin:** a one-time setup token, printed as `setup link: <url>/setup/<token>`
    while there are no users; `/setup/` and `/invite/` pages only explain what to
    paste into the app. Invites are single use, 7 days.
  - `opnterm-server --healthcheck` probes `/healthz` on localhost (the image has
    no shell or curl); successful health probes are not logged.
  - **Backups** (added 2026-12-01, `docs/superpowers/plans/2026-12-01-server-backup.md`):
    scheduled or on-demand encrypted backups of the database and the server secret,
    to the backup folder (`OPNTERM_BACKUP_DIR`, which may be a mounted SMB/NFS share)
    or an SFTP server with a pinned host key; restore with `opnterm-server restore`
    / `install.sh --restore`, never over the network.
- **Accounts:**
  - Email plus the master-password-derived auth hash.
  - **The first user to register becomes admin**, through a one-time setup link
    that the installer prints. After that, registration follows the admin toggle.
  - **Registration toggle:** when it's off, sign-up works only through an admin's
    invite link.
- **2FA:**
  - TOTP (`totp-rs`).
  - Passkeys via WebAuthn (`webauthn-rs`).
  - 10 one-time recovery codes.
  - An admin "require 2FA for everyone" toggle.
- **Passkey flow (Mac):**
  - The app opens the server's small built-in web login page in
    `ASWebAuthenticationSession`. The page runs WebAuthn, then redirects to
    `opnterm://auth?code=…`, and the app exchanges the code for tokens (PKCE).
  - A "Sign in with browser" fallback opens the default browser with the same flow.
    This works with any passkey provider, including Bitwarden, and with security
    keys.
  - The WebAuthn RP ID is the host of `OPNTERM_PUBLIC_URL`, which is required
    configuration for passkeys.
- **Sessions:**
  - Short-lived access token plus a rotating refresh token, per device.
  - A device list with revoke.
  - Sign-in is rate-limited, with lockout.
- **Running behind proxies:** honor `X-Forwarded-*` only from configured trusted
  proxies. The server listens on plain HTTP inside the container, and TLS is
  terminated by Cloudflare/NPM. Optional built-in TLS, for people without a proxy,
  is the builder's call.

### 6.6 Sync (opnterm-proto / opnterm-sync)
- **Zero-knowledge:** the server stores opaque items
  `{id, type, revision, ciphertext, updated_at, deleted}` per user (and per org
  collection). Host names and addresses are encrypted too; the server learns only
  counts and sizes.
- **Pulling:** the client asks for everything since its last known server revision.
- **Pushing:** sends item and base revision. If the server's revision is newer, the
  push is rejected and the client refetches.
- **Conflicts:** the client merges field-by-field where it can. Otherwise the last
  write wins, and the losing version is kept as a "conflicted copy" notice the user
  can restore.
- **Offline:** the app works fully offline, queues changes, and syncs when back.
- **The sign-in is device-local (3.1).** A server workspace's refresh token is kept
  in a `ServerSession` record sealed by the workspace's account key (so it is usable
  only while unlocked). It is never in snapshots, exports or sync uploads: 3.2 sync
  uploads records by explicit kinds and excludes it.
- **Server side as built in 3.2** (the 3.2 plan,
  `docs/superpowers/plans/2026-12-01-phase-3.2.md`, wins over the bullets above):
  `GET /v1/sync/items?since=&limit=` and `POST /v1/sync/items`, bearer-authenticated.
  The server stores `{user, id, version, revision, deleted, ciphertext, updated}`
  (schema version 3); `revision` comes from a per-user counter, `deleted` is the
  client's claim and only counts live items for the quota. A push is one transaction;
  each item is `accepted`, `conflict` (with the stored item) or `rejected`
  (`payload_too_large` over 256 KiB, `bad_request` when `version` is not above
  `base_version`, `not_found` for a change based on an item the server does not hold,
  `quota_exceeded`). Quotas per account: 50 000 live items and 200 MiB of ciphertext
  including deletion markers; a change that adds no live item and does not grow the
  bytes is always accepted, and so is deleting a stored item (marker up to 4 KiB),
  so an account over quota can always get back under. Pull pages stop at 500 items
  or 3 MiB of ciphertext (at least one item); a push holds at most 500 items and
  6 MiB of body. Nothing per item is logged.
- **Client side as built in 3.2:**
  - *Accounts.* An account (server user id) holds any number of workspaces; the app
    keeps an `accounts` row per account (url, email, cached vault header, the sign-in
    sealed with the account key under AAD = account id). The workspaces of an account
    share its vault (one unlock, one lock), its sign-in and its status. A 3.1 server
    workspace moves to an account row on first unlock (its `ServerSession` record is
    moved and deleted). Several accounts can be signed in side by side; the sidebar
    groups workspaces per account and has an account switcher (All, each account,
    Local; Cmd-Shift-A).
  - *Envelope.* Each record is sent as `{w: workspace, k: kind, f: format, x: deleted,
    t: updated ms, d: payload}`, sealed with `encrypt_item(id, version)`. The client
    refuses an item that does not open for its id and version, a newer format, a kind
    outside the allowlist (`folder`, `host`, `credential`, `known_host`,
    `workspace_defaults`, `snippet`, `workspace_info`), or an item naming a Local or
    another account's workspace.
  - *Local state.* Client store schema 2: `sync_state` (per record: version agreed
    with the server and that sealed envelope as merge base), `sync_meta` (per
    account: pulled up to which server revision). Dirtiness is derived from versions.
    Record timestamps are milliseconds. A save lays the model over the stored JSON,
    so fields a newer app wrote survive an older app's edit.
  - *Merge.* Three-way, field by field for plain objects; arrays, scalars, enum
    variants, `credential.kind` and the `credential`, `jump_host`, `forwards`,
    `remote_forwards` settings are taken whole. A missing key is "unchanged". On a
    same-field clash the later `t` wins (ties: the server's) and the losing version
    becomes a conflict notice on the device that found the clash (the other device
    never sees one); an edit beats a delete.
  - *Round.* A step machine: pull pages (each applied in one transaction; a record
    changed here is merged and stays dirty on the server's version as its new base),
    then push in batches of at most 500 items / 3 MiB (a conflict is merged and pushed
    once more; an accepted push never overwrites a newer local edit). Items written
    by a newer app stop the round ("update OpnTerm") rather than being skipped. The
    app runs each step on its UI thread and each request on its runtime, holding the
    session's busy guard (locking waits). Between pull and push it adds the account's
    workspaces it lacks and drops an empty never-synced one in their favour (the 3.1
    upgrade), and gives each workspace a `workspace_info` record (id = UUIDv5 of the
    workspace id) so names sync.
  - *Workspaces.* Created, renamed and deleted on any device. A server workspace's
    name is its `workspace_info` record; deleting the workspace deletes every record
    and then that name. It disappears at once and leaves the store once a round has
    pushed the deletion (a deleted name in the store marks it, so this survives a
    restart); a device that pulls the deleted name closes the workspace's tabs, says
    so and removes it. Local workspaces never sync. "Remove from this computer" drops
    an account and its workspaces on one device only.
  - *When.* On unlock or sign-in, about 2 s after a change made here, every 60 s; one
    round per account at a time; 5 s / 30 s / 120 s backoff after errors; offline is
    not an error. The HTTP response cap is 8 MiB (a full pull page).

### 6.7 Gateway (phase 4)
- **One WebSocket** (`wss://<server>/v1/gateway`), authenticated with the access
  token, carries many streams: `OPEN{stream, host, port}`, `OPEN_OK/ERR`,
  `DATA{stream, bytes}`, `WINDOW{stream, credit}` (flow control), `CLOSE{stream}`,
  and `PING/PONG` every 25 s. Cloudflare drops idle WebSockets at about 100 s.
- **Inner encryption, always on (my call):** a Noise (`snow`) channel inside the
  WebSocket, with the server's static key pinned on first sign-in. Cloudflare then
  can't read Telnet, VNC or anything else. SSH and RDP are encrypted again end-to-end
  by their own protocols.
- **Destination policy:** the gateway is an authenticated TCP proxy, so it is
  dangerous if it's open-ended.
  - The admin sets allowed destination CIDRs and ports.
  - The default allows RFC1918/ULA ranges and denies loopback, link-local, and the
    server's own address.
  - An org can restrict which members may use the gateway.
- **Audit log:** who connected, to what target, when, for how long, and how many
  bytes. It is visible to admins and never contains payload.
- **Clients:** protocol crates take a generic async byte stream. A "direct TCP" or a
  "gateway stream" is just a different transport underneath.
- **Owner requirements recorded 2026-12-01 (for the phase 4 plan):**
  - Each workspace, folder or host chooses its route: Direct, a Gateway (through a
    Cloudflare Tunnel), or WireGuard; different workspaces may use different gateways
    (e.g. Home through the home server, Work through a gateway at work).
  - **WireGuard networks (owner decision 2026-12-02, replaces "the server runs a
    WireGuard endpoint"):** the apps connect to the user's own WireGuard endpoint (the
    router, a `wg-easy` container); the server does not run WireGuard and stays a sync
    and web server behind Cloudflare Tunnel or a reverse proxy. Built in plan
    `docs/superpowers/plans/2026-12-02-wireguard-networks.md`:
    - `opnterm-wg` runs WireGuard inside the app process: one UDP socket per network,
      `gotatun` (Mullvad's maintained, audited fork of `boringtun`) for the protocol and
      `smoltcp` for TCP/IP. It hands out async byte streams, so SSH, Telnet, SFTP,
      forwards and the Dashboard work unchanged. No TUN device, system VPN or admin
      rights; only OpnTerm's connections use the tunnel, chosen per connection (two
      networks with the same addresses work side by side).
    - Settings > Networks per workspace. A network (endpoint, the router's public key,
      allowed IPs, addresses, DNS, MTU, "Use this network") is a synced record,
      end-to-end encrypted like every other. Each device's private key, preshared key
      and tunnel address are a device-local record in the vault: never synced,
      exported or backed up. A device without a key makes one and shows "Add this
      device to your router" (`[Peer]` block and QR code).
    - Host and folder setting "Network" (inherited workspace > folder > host). With a
      jump host it carries the first hop; a proxy command or server sessions mean it
      is not used.
    - "Use this network: Only when away" (default) tries the host directly first: SSH
      only, and only when the host key matches the saved one, checked before sign-in.
      With no saved key, and for Telnet, the network is used. The direct try gets a
      1.5 s head start, and the result is kept until the computer's network changes.
      "Always" uses the network every time.
    - Networks start on demand, stop after 5 idle minutes, handshake again after a
      network change or wake, and look names up through the network's DNS servers when
      it has them (otherwise the computer's own resolver).
    - Sync skips record kinds it does not know (in its own release, before network
      records), so older apps keep syncing when network records appear.

### 6.8 Terminal (opnterm-term)
- **Emulation:** `alacritty_terminal` for VT parsing and the grid. Rendering is a
  GPUI element; Zed's terminal element is the reference implementation.
- **Local shell:** `portable-pty` running the user's login shell (`$SHELL -l`), so
  PATH, Homebrew and profiles work like Terminal.app.
- **Features:**
  - tabs and splits
  - scrollback (default 10,000 lines, configurable) and search
  - copy, and paste with a multi-line paste warning
  - font zoom
  - clickable URLs
  - optional session logging to a file
  - OSC 7 working-directory tracking, which drives SFTP "follow the terminal's
    folder"
- **Highlighting engine:**
  - A profile has detection rules (regexes run against the banner and prompt in the
    first lines of the session) and style rules (regex, foreground, background,
    bold/italic/underline, scope `match | line`).
  - Styles are applied at render time to visible rows and cached per row. The
    underlying text, logs and copy/paste are unchanged.
  - Highlighting is disabled automatically on the alternate screen (vim, htop).
  - Profiles are TOML files, with import/export. Built-in profiles: Cisco IOS/IOS-XE,
    Juniper Junos, Linux.
  - The device type can be set per host or folder, or auto-detected.

### 6.9 SSH, Telnet and SFTP
- **SSH** (`russh`):
  - **Auth:** agent, vault key, vault password, keyboard-interactive (server-side
    OTP), and ask.
  - **Agent socket:** defaults to `SSH_AUTH_SOCK`, and can be set per credential.
    Bitwarden's macOS agent socket lives in its app container, so the app offers a
    "Detect Bitwarden agent" button.
  - **Known-hosts:** trust on first use, per workspace.
  - **Algorithm policy:** the modern default set, plus the legacy switch and
    per-algorithm checkboxes from mockup 6.
  - **Risk:** russh may not implement every legacy algorithm in the mockup
    (`3des-cbc`, `ssh-dss`, `diffie-hellman-group1-sha1` are the doubtful ones).
    Phase 1a starts with a spike that lists exactly what's supported. Anything
    unsupported is either added (upstream PR, or a pinned fork) or shown greyed out
    with "not supported yet". Never silently ignored.
- **Telnet:** a minimal option negotiation (NAWS, TTYPE, ECHO, SGA) over the same
  stream abstraction, so it works through the gateway too.
- **SFTP** (`russh-sftp`, phase 1b; first version built in 0.1.5):
  - Opens as its own tab. The Files tab signs in on its own SSH connection (same
    credential, agent, prompts and host key check as a terminal), so the folder
    button works without a terminal open; "Files here" opens a second connection
    to the same host.
  - **Built in the first version:** dual pane (this Mac / server), path fields,
    open folders, upload and download of files and folders (recursive, with
    progress and cancel, asking before replacing), new folder and rename on both
    sides, delete on the server only (confirmed; files on the Mac are deleted in
    Finder so they go to the Trash), hidden files, transfer list. The server
    columns are size, modified and permissions (SFTP v3 gives owners only as
    numbers). **Edit on my Mac** is built (after 0.1.7): double-click or
    right-click a server file; it downloads to a private folder under the
    system temporary directory, opens with the Mac's default app, is checked
    for saves every second, and each save uploads back after comparing the
    server file's size and modification time with the version opened (a
    change on the server asks before replacing it). Stop editing or closing
    the tab removes the copy. Files over 50 MB are not opened by
    double-click. **Later:** multi-select, drag and drop, permissions
    dialog, conflict apply-to-all, 3 parallel transfers.
  - **Opening it (owner request):**
    - Each SSH host row in the sidebar shows two buttons on hover: **>_**
      (terminal, the same as double-click) and a folder icon (**Files**). The
      host's context menu has "Open terminal" and "Open files", and the host
      editor footer has "Open files".
    - An open SSH tab has a **Files here** button in its tab bar (and ⇧⌘O, and
      the terminal's right-click menu). It opens the Files tab on the same
      connection, at the folder the shell is in now.
  - **"The folder the shell is in now"** (owner request, as in Termix), best
    source first:
    1. OSC 7 (`file://host/path`) when the remote shell sends it: exact.
    2. The window title the shell sets. Ubuntu's and Debian's default bash
       prompt sets it to `user@host: <dir>` (`\w`).
    3. The prompt on the cursor's line, when it looks like `user@host:<dir>$`
       or `[user@host dir]$`.
    `~` is resolved against the SFTP home folder (`realpath .`) and a folder
    that does not exist falls back to home with a note. Sources 2 and 3 can be
    shortened or ambiguous, so the path is checked over SFTP before use, and
    the Files tab offers a one-line snippet that turns on OSC 7 for exact
    tracking.
  - Operations are as in mockup 12. Delete always confirms and shows the count.
  - Name conflicts prompt for overwrite, skip, rename or apply-to-all.
  - The transfer queue runs 3 transfers at once by default, with pause and cancel.
  - **Edit on my Mac:** downloads to a private temp directory, watches the file
    (`notify`), uploads on save, and warns if the remote file changed since it was
    opened.
  - Drag and drop works between panes and from/to Finder.
  - **Follow-the-terminal's-folder** uses OSC 7 from the paired SSH tab. If the
    remote shell doesn't emit it, the app offers a one-line shell snippet to enable
    it. Network devices simply don't follow.

### 6.10 RDP (opnterm-rdp, phase 1c) and VNC (phase 5)
- **RDP** (IronRDP):
  - **Owner's environment:** Windows **domain accounts** with username + password.
    That is NLA/CredSSP with NTLM, which IronRDP supports.
  - Credentials therefore carry an optional **domain** field. `DOMAIN\user` and
    `user@domain` are also accepted in the username field.
  - If NLA isn't offered, fall back to TLS-only. The Windows sign-in screen then
    appears inside the session, and the user types their credentials there.
  - Kerberos-only, Entra ID, smart card and RD Gateway stay out of scope.
  - TLS and NLA/CredSSP.
  - Display settings and quality presets as in mockup 7.
  - Dynamic resize through the display-control channel.
  - Text clipboard.
  - Keyboard mapping from Mac to Windows, with an option to treat ⌘ as Ctrl.
  - Decoding runs off the UI thread, and frames upload to a GPU texture.
- **VNC:** RFB 3.8, encodings Raw/CopyRect/Tight/ZRLE, VNC auth, and Apple Remote
  Desktop auth so it can reach Macs. It goes through the gateway like everything
  else.

### 6.10a Serial console (owner decision, phase 1d)
- **Port access:** the `serialport` crate on macOS lists `/dev/cu.*` devices with
  their USB vendor/product ID, manufacturer and serial number. The app uses `cu.*`,
  not `tty.*`, so opening a port never blocks waiting for carrier.
- **Detection:**
  - A background watcher spots USB serial adapters appearing and disappearing. It
    can poll every ~1 s, or use IOKit notifications (builder's call).
  - On plug-in, the app shows the toast from mockup 14. Opening it starts a Serial
    tab with the matching saved host's settings, or the defaults.
  - A global setting chooses **Ask** (default), **Open automatically** or **Off**.
    A per-adapter "always open automatically" option overrides it.
  - On unplug, the tab shows "Disconnected", and reconnects automatically if the
    same adapter returns.
- **Saved serial hosts:**
  - Protocol `Serial`. The device can be matched as **any USB serial adapter**, or
    **this exact adapter** (USB VID:PID plus serial number, which survives the
    port name changing after a re-plug), or **a port path**.
  - Default settings: **9600 8N1, no flow control, Enter sends CR**, which suits
    Cisco and most network consoles.
  - Editable settings: speed (common rates plus custom), data bits, parity, stop
    bits, flow control (none, RTS/CTS, XON/XOFF), what Enter sends, local echo, and
    session log.
  - Folder inheritance applies, so for example a "Consoles" folder can set 9600 for
    every host in it.
- **In the session:**
  - **Send Break** (needed for Cisco ROMMON and password recovery).
  - Change speed live, close and reopen the port, and hang up (DTR drop).
  - The highlighting profile auto-detects the same way as for SSH. Snippets and
    logging work as in any terminal tab.
- **Local only:** a serial port belongs to the Mac it's plugged into. Serial hosts
  sync like any other host, so the settings follow you, but they only connect on
  the machine with the adapter. Serial over the gateway is a non-goal.
- **Drivers:** most adapters (FTDI, Apple-supported CDC/ACM, CH34x and CP210x on
  current macOS) work without extra software. The README lists adapters that need a
  vendor driver (e.g. some Prolific PL2303), and the app shows "No serial adapters
  found — see driver help" when none are detected.
- **Tests:** run in CI over a virtual serial pair (`socat` pty pair, Linux runner),
  and manually with the owner's console cable and a Cisco switch.

### 6.11 Snippets (phase 2) and scripts (phase 7)
- **Snippets:**
  - Stored per workspace and synced.
  - `{variable}` placeholders prompt for a value before sending.
  - Send targets: this tab, selected tabs, or all tabs. Sending to more than one tab
    asks for confirmation.
  - Snippets can be filtered by the active device profile.
- **Scripts:**
  - Written in Rhai, sandboxed.
  - API: `connect(host)`, `send`, `expect(regex, timeout)`, `capture`, `prompt`,
    `hosts_in(folder)`, `write_file` (only under a folder the user picks at run
    time).
  - No network or file access beyond that.
  - Runs show a live log, and can be cancelled.

### 6.12 Skin system (opnterm-skin + opnterm-ui)
- **The two layers:**
  - A **skin** is the full look: structure variants, textures, wording.
  - A **theme** is colors and fonts within a skin. Copper is a theme on the default
    skin.
- **Skin package:** a directory, or a `.opnskin` zip, containing:
  - `skin.toml`: name, author, version, minimum app version, license
  - design tokens: colors, fonts, sizes, radii, spacing, terminal ANSI palette,
    default highlight colors
  - per-component style blocks
  - assets: PNG/SVG images, 9-slice frames, and fonts with their license
  - `strings.toml`: wording overrides, for example "New host" → "Summon host"
- **Structural variants:** a fixed set of slots that skins pick from. For example:
  - tab shape: rect / arched / tag
  - status bar: plain / instrument panel (gauges + lever) / heartbeat
  - button style: flat / pill / round seal
  - sidebar section header: label / plaque / blackletter

  Skins can't move panels or change the layout. The layout and every interaction
  stay identical across skins, so a skin can never break usability.
- **Accessibility guardrails:** text contrast is validated at load time (4.5:1),
  with a warning if a skin fails.
- **Plain-wording toggle:** a global setting turns off a skin's wording overrides.
- **Skins are data only:** no code, size-limited, assets sanitized (no SVG scripts or
  external references).
- **Built in:** Default (dark and light), Steampunk, Cursed. The skin system's core
  and the Default skin come in phase 1a. Steampunk and Cursed ship in phase 2.
- **Fonts:** any installed monospace font can be the terminal font, and any
  installed font the UI font.

### 6.13 Import / export (owner decision, phase 1a)
- **Export:** export a whole workspace, or a selection of folders and hosts, to an
  `.opnterm` file. It includes the folder tree and order, every host setting,
  folder defaults and inheritance, saved-credential definitions, snippets,
  highlighting-profile assignments and known host keys.
- **Credentials are an opt-in checkbox:**
  - **Without credentials:** credential *references* (name, username, kind) are
    kept, and secret fields are left empty. The importer marks them "needs secret".
  - **With credentials:** the whole file is encrypted. It uses Argon2id with an
    export passphrase the user sets (shown with a strength meter), then
    XChaCha20-Poly1305. The file is unreadable without that passphrase.
- **Import:**
  - The user picks a target workspace and folder.
  - Conflicts with existing hosts (same name + address) can be skipped, replaced or
    kept both.
  - A preview shows counts first.
  - Agent-based credentials import as-is, since the key stays in Bitwarden or the
    other agent.
- **Format:** versioned JSON inside the container, documented in the repo so
  others can write converters. Newer app versions must import every older export
  version.
- **Importers for other tools** (Termix, MobaXterm, Remote Desktop Manager,
  `~/.ssh/config`) are **not** in scope. Each one is a later, on-request addition
  that writes into this same format.

### 6.13a Import hosts from a network scan (owner request; built in 0.1.2)
Like Remote Desktop Manager's network scan: find devices on a subnet and add the
chosen ones as hosts, instead of typing them in one by one. Code: `opnterm-scan`
(network), `opnterm-state::scan_import` (rows and hosts), `opnterm-ui::scan`
(dialog). Opened from a folder's or workspace's context menu, or Shell > Scan
Network for Hosts (into the selected folder).
- **Pick a subnet:**
  - The dialog lists this Mac's IPv4 interfaces (no loopback or 169.254) with
    each one's subnet, for example `en0 · 192.168.1.0/24`. Choosing one fills in
    the subnet; the first one is filled in to start with.
  - The user can also type any subnet (`10.0.9.0/24`), range
    (`10.0.9.10-10.0.9.50` or `10.0.9.10-50`) or single address. Subnets skip
    their network and broadcast addresses (except /31 and /32).
  - At most 1,024 addresses (a /22) per scan; larger ones are refused with a
    message.
- **Can this Mac reach it?** Before scanning, the dialog says whether the first
  address is on one of the interfaces, reached through a router or VPN (and from
  which interface), or not reachable (no route). Scan is disabled when it is not
  reachable.
- **Scan:**
  - Ping every address over an unprivileged ICMP socket (no admin rights on
    macOS). Where that is not allowed, the scan uses ports only and says so.
  - Try ports 22, 23, 80, 443 and 3389 on every address. A device counts as found
    if it answers ping, or a port accepts or refuses a connection.
  - If nearly every address (over 90%, at least 16 scanned) only refused, a
    firewall is probably answering for them: refusals are ignored and the
    results say so.
  - Look up names by reverse DNS (2 s limit each).
  - Progress shows; Stop cancels. 128 connections at most at once, ping requests
    2 ms apart.
- **Results and import:**
  - A list of the devices found, by address: name, what answered ("SSH, HTTPS,
    ping"), and an SSH/Telnet choice (SSH if 22 is open, else Telnet if 23 is,
    else SSH).
  - Check boxes (Select all / None). Devices whose address (or DNS name) matches
    a saved host are tagged "saved as <name>" and start unticked; ticking one
    adds another host. Replacing saved hosts is not offered, so their settings
    are never overwritten.
  - New hosts are named after the DNS name, else the address (rename them
    afterwards), go after the folder's existing hosts, and inherit the folder's
    defaults (credential, legacy SSH and so on).
- **macOS:** the app's Info.plist carries `NSLocalNetworkUsageDescription`, the
  text macOS shows in its "Local Network" permission prompt.
- **Privacy:** scans run only when the user starts one, on the addresses they
  chose. Nothing is sent anywhere else, and nothing is stored except the hosts
  they add.

### 6.13b Dashboard (owner request 2026-12-01; plan `plans/2026-12-01-dashboard.md`)
- **What it is:** a tab (one per window, View → Dashboard ⌘0) that the app
  opens at start (Settings → General → "On start, open": Dashboard, Local
  shell or Nothing). It shows the hosts of the sidebar's scope: summary cards
  (hosts online, needs attention, sync per account later, last update), Needs
  attention, Recent activity (the last 50 events on this device) and the host
  list with CPU, memory, worst disk, Docker health, uptime and a status badge.
- **How numbers are gathered:** `opnterm-metrics` (GUI-free, reusable by the
  server later). Up/down is a TCP connection to the host's port every 30 s;
  for SSH hosts with "Collect metrics" on (inheritable, on by default), one
  read-only POSIX command (`/proc`, `df`, `docker ps`; no `sudo`) every 60 s
  over a kept SSH connection signed in exactly as a terminal would, but never
  prompting and never trusting a new or changed host key ("Sign in needed",
  "Host key changed" instead). Intervals and parallel limits (16 up/down, 4
  metrics) are in Settings → Dashboard. Checking stops while locked.
- **Offline first:** the latest sample per host is stored on the device
  (device-local table, never synced, exported or sent), so the Dashboard shows
  last known values with their age offline and after a restart. Down shows
  after two failed checks. When no host of any unlocked workspace answers
  and at least three (most of them) began failing in the same round, the
  computer is taken to be offline: the Dashboard says so and shows last
  known values instead of Down alerts, and the activity log records no
  "went down" entries for it. Many changes at once are logged as one entry
  with a count.
- **Many hosts:** the view model (`opnterm-state::dashboard`) builds 500 hosts
  in well under 10 ms; the list is virtualised, grouped by folder with sticky
  headers, filterable (⌘F) and sortable, with fixed columns so CPU, memory and
  disk line up whatever a host's status.

### 6.13c Host metrics page (owner request 2026-12-02; plan `plans/2026-12-02-host-metrics-page.md`)
- **What it is:** a Metrics tab per SSH host (one per host per window; status
  bar "Metrics · host"), opened from the sidebar row's metrics button (SSH
  hosts with "Collect metrics" on), the host's right-click menu or the
  Dashboard's row menu. Panels: CPU, memory, disk (filesystems and physical
  disks), network interfaces, uptime, system information and recent SSH
  logins. Each graph panel has LIVE / 1H / 6H / 24H / 7D.
- **Polling:** while the tab is shown it holds a watch in the collector
  runner, which runs the read-only `DETAIL_COMMAND` every 5 s on the
  Dashboard's kept SSH connection (one sign-in per host at a time, shared
  with the probe; `NeverPrompt`), never while the previous run is
  outstanding, backing off after failures (a failure never blocks by
  itself: sign-in problems park the host until its token changes). Hidden,
  closed, window not visible or locked: it stops. A timed-out or refused
  command keeps the shared connection. Parked hosts, hosts with metrics off and hosts that give no metrics
  (a switch) are not polled; the page says why.
- **Data:** each result feeds an in-memory 10-minute ring (LIVE, per-core,
  per-disk and per-interface figures), a raw history point in the runner's
  batched write, and the latest full detail (stored at most every 30 s) for
  offline use. Recorded CPU is the share between consecutive runs (probe or
  detail, from the cumulative `/proc/stat` counters), falling back to the
  run's 1 s window. 1H–7D read `metrics_history` off the UI thread through a
  read-only connection (`HistoryReader`; a few thousand rows at most), cached
  per range and read again at most every 30 s (1H) to 15 min
  (7D), never while drawing. Gaps longer than the range's bridge are drawn
  as gaps. View-model logic (bucketing, gaps, filesystem default, per-core
  layout, login order, ages) and the scheduler are pure, in
  `opnterm-state::metrics_page`.
- **Look:** skin tokens only, the status bar's canvas line style, fixed
  panel heights with internal scrolling, three, two or one columns by width.

### 6.14 Bitwarden passkey
No Bitwarden-specific code is involved. Server sign-in uses standard WebAuthn
(6.5), so a passkey stored in Bitwarden works wherever macOS or the browser offers
Bitwarden as a passkey provider. Phase 3 includes testing this on the owner's Mac,
both in the sign-in sheet and with the browser fallback.

## 7. Distribution and releases

- **Versioning:** SemVer tags `vX.Y.Z`. The app and server share one version number.
  The client↔server API is versioned (`/v1`), and the app shows a clear message if
  the server is too old or too new.
- **CI on every PR:** rustfmt, clippy (warnings denied), and tests on Linux and
  macOS runners.
- **Release workflow on a tag:**
  1. Build the Mac app. The default is Apple Silicon; building universal arm64 +
     x86_64 is the builder's call, based on cost.
  2. Bundle it as `.app` and package a `.dmg` (`cargo-packager` or equivalent), with
     a drag-to-Applications background.
  3. Build multi-arch (amd64/arm64) Docker images, pushed to GHCR as `:X.Y.Z` and
     `:latest`. As built: after the GitHub Release is published, from the tag's
     commit, on native amd64 and arm64 runners pushing by digest, then merged into
     one multi-arch tag. `:latest` follows GitHub's latest release (never a
     pre-release or an older release re-run). The first push creates a private
     package, which the owner makes public once.
  4. Generate the changelog (git-cliff, from conventional commits).
  5. Create the GitHub Release with the dmg, checksums and notes.
- **Signing:** unsigned at first (users right-click → Open once). The pipeline has
  ready-but-disabled steps for signing and notarization, so adding an Apple
  Developer account later is just a config change. **Touch ID unlock ships in the
  first signed release.**

### 7.0 License (owner decision)
- **The desktop app and all shared crates: GPL-3.0-or-later.** That lets us adapt
  GPL code from Zed, such as its terminal element, with attribution kept in the
  source headers and NOTICE.
- **The server (`apps/opnterm-server`): AGPL-3.0-or-later**, so modified hosted
  versions must publish their source.
- **Dependencies** must be GPL-3.0-compatible (MIT, Apache-2.0, BSD, MPL-2.0 and
  similar). CI runs `cargo deny` with a license allowlist.
- **Bundled fonts** stay under SIL OFL, each with its license file.
- **Update check:** the app checks the latest GitHub Release at launch, at most
  daily, can be turned off, and shows a "new version" banner with the notes.
- **Update now (owner decision):** the banner offers "Update now" when the
  release has the dmg and `SHA256SUMS`. It asks first if sessions are open
  (restarting closes them), downloads the dmg, checks it against
  `SHA256SUMS`, copies the new app into a hidden folder next to the running
  one, checks its version and signature, swaps the two (moving the old app
  back if the swap fails) and restarts. Errors show in the banner with "View
  release" as the manual fallback. While releases are unsigned the checksum
  proves integrity, not origin; once a Developer ID is in use the updater
  must also check the new app's Team ID before swapping.

### 7.1 One-line server install
```
curl -fsSL https://raw.githubusercontent.com/stevy2191/opnterm/main/deploy/install.sh | bash
```
`install.sh` must:
1. Check for Docker and Compose (plugin or `docker-compose`), and explain how to
   install them if they're missing. It never installs them silently.
2. Ask for the install directory (default `/opt/opnterm`), the public URL (e.g.
   `https://term.example.net`), and the port (default 8740).
3. **Check the port is free** (`ss -ltn`, falling back to `lsof`/`netstat`, and
   checking ports already published by running Docker containers). If the port is
   taken, it says what is using it when it can tell, suggests the next free port,
   and asks again. It loops until it gets a free port.
4. Generate secrets, then write `compose.yml` and `.env`.
5. Start the container and wait for the health check.
6. Print the URL and the one-time admin setup link.
7. Offer a non-interactive mode (`--port`, `--url`, `--dir`, `--yes`), and be safe
   to re-run (it upgrades in place and keeps data).

As built in 3.1: also `--image REF` (saved in `.env` as `OPNTERM_IMAGE`) and
`--no-pull`; prompts read `/dev/tty` so `curl | bash` works. It writes `.env` (0600:
`OPNTERM_PUBLIC_URL`, `OPNTERM_SECRET_KEY`, `OPNTERM_PORT`, `OPNTERM_VERSION`, plus
any other lines already there, e.g. `OPNTERM_TRUSTED_PROXIES`), `compose.yml` and
`data/` (0700, owned by the image's uid 10001). A re-run never rotates the secret
key (it seals TOTP secrets). In `.env`, `OPNTERM_PORT` is the *host* port; the
compose file's `environment:` pins `OPNTERM_PORT=8740` and `OPNTERM_DATA=/data`
inside the container, and same-named shell variables are ignored so `.env` decides.

It also documents the Cloudflare Tunnel setup: point the tunnel at
`http://<host>:<port>`, with WebSockets enabled by default.

### 7.2 README (GitHub)
The README has:
- a short pitch with screenshots of each built-in skin
- a feature list per protocol
- **Install the Mac app:** dmg, plus the first-open note while unsigned
- **Host a server:** the one-liner, what it asks, a Cloudflare Tunnel / reverse
  proxy guide, upgrade and backup steps (it's one volume)
- the security model in plain words
- Bitwarden setup (SSH agent and passkey)
- how to make a skin and a highlighting profile
- building from source, contributing, license, and the roadmap (phases)

## 8. Build phases (approved order)

Each phase ends with a tagged release.

| Phase | Scope | Done when |
|---|---|---|
| **1a** | Workspace + crates skeleton; CI and release pipeline (dmg); GPUI window with tabs and splits; sidebar with folders, drag reorder and A–Z sort; local zsh; SSH (agent incl. Bitwarden, vault key/password, keyboard-interactive, known hosts, algorithm policy + legacy, after the russh spike); Telnet; Local vault (master password + personal recovery key; Touch ID later); saved credentials and folder inheritance; import/export (`.opnterm`, optional encrypted credentials); host editor (General, Terminal, Advanced); skin system core + Default dark/light; font settings. | The owner can save their hosts and use SSH/Telnet daily from the dmg. |
| **1b** | SFTP file tab as in mockup 12, opened from the host row or from an SSH tab at its current folder (6.9). Moved ahead of RDP (owner decision). | Owner can manage files on their servers. **Owner switches off Termix.** |
| **1c** | RDP with display/quality settings, resize, clipboard, ⌘-as-Ctrl. Deferred until after phases 2 and 3 (owner decision: the Windows app covers RDP for now). | The owner's RDP machines work from OpnTerm. |
| **1d** | Serial console: adapter detection, toast, saved serial hosts, Send Break (mockup 14). | Plugging the owner's console cable into a Cisco switch opens a working console. |
| **2** | Highlighting profiles and editor; snippets panel; Steampunk and Cursed skins; Copper theme; skin import/export. | Mockups 1, 9, 11 and 13 match the app. |
| **3** | Server: Docker image, install.sh, accounts, registration toggle, invites, TOTP, passkeys (incl. Bitwarden test), sessions/devices, admin account recovery, "upload Local to server", encrypted sync, multiple signed-in workspaces. | The owner's hosts sync between two Macs through their Cloudflare-tunnelled server. |
| **4** | Gateway: WebSocket mux, Noise layer, destination policy, audit log, per-host/folder route toggle; the route works together with jump hosts (a jump host reached through the relay). | The owner reaches a home-LAN machine from outside through the tunnel. |
| **5** | VNC. | |
| **6** | Organizations: members, roles, shared collections (hosts + credentials), org-level gateway policy. | Two users at one company share a folder with credentials. |
| **7** | Automation scripts (Rhai). | The owner's real "back up N switches" job runs from a script. |

## 9. Testing

- **Unit tests:**
  - inheritance resolution
  - ordering keys
  - vault crypto, with known-answer vectors and tamper tests
  - highlighting rules and detection
  - skin loading and validation
  - install.sh port detection (shellcheck + bats tests)
- **Integration tests in CI (containers):**
  - OpenSSH with modern settings, and a deliberately legacy-configured SSH server,
    for the algorithm policy
  - Telnet server
  - SFTP operations
  - xrdp, for basic RDP connect, resize and clipboard
  - a VNC server
  - the server API (auth, 2FA, sync conflicts, registration toggle, invites)
  - the gateway (mux, flow control, policy denials, keep-alive through an idle
    proxy)
- **Manual verification on the owner's Mac each phase:**
  - real Cisco gear (including an old switch, for legacy algorithms)
  - their Windows RDP hosts
  - Bitwarden agent and passkey
  - Cloudflare Tunnel
- **UI:** view models are unit-tested without GPUI. Each skin gets screenshot
  checks on the macOS CI runner.

## 10. Security summary

- **What the server can see:** item counts and sizes, account emails, 2FA metadata,
  and gateway audit metadata. It never sees plaintext secrets or host details.
  However, as the gateway it *can* see the traffic of connections routed through it
  (decrypted after Noise), for protocols that aren't encrypted end-to-end
  (Telnet, VNC). This is stated plainly in the README.
- **What Cloudflare can see:** TLS-terminated WebSocket frames, which are protected
  by the inner Noise layer.
- **Admin recovery:** when an admin turns it on for a server, that server's admins
  can restore, and therefore read, members' vaults. It is off by default, and users
  are told when it applies to them.
- **If a device is lost:** revoke it in the device list. Its locally cached vault
  is still protected by the master password or Touch ID, plus auto-lock.
- **Legacy algorithms** are off by default, per host or folder, and always visibly
  marked.

## 11. Calls I made (owner should check)

- Telnet included as a fourth protocol (owner later confirmed: keep).
- Server port default 8740; install dir `/opt/opnterm`.
- Auto-lock timeout. (Touch ID is deferred to signed builds by owner decision.)
- Admin recovery is off by default per server, with explicit notice to users when
  it's turned on.
- Export with credentials is always passphrase-encrypted.
- Always-on Noise inner encryption in the gateway.
- Default gateway destinations: private ranges only, editable by admin.
- First registered user becomes admin via a one-time setup link.
- Everything synced is encrypted, including host names and addresses.
- Conflict handling: field merge, else last-write-wins plus "conflicted copy".
- Skins change look, widgets and wording within fixed slots, not layout; there is a
  plain-wording toggle.
- Unsigned dmg until an Apple Developer account exists; signing steps ready but off.
- Update check notifies only, at most daily, and can be disabled.
- Light variant of the default skin derived from dark tokens (not mocked up).
- Explicit Copy/Move between workspaces, and "upload Local to server" on first
  sign-in.
- Skin art drawn as vectors/procedurally; only OFL fonts bundled; mockup source
  kept in `docs/mockups/`.

## 12. Left to the builder

- The async runtime and its integration with GPUI's executor.
- Exact crate versions and the GPUI pin.
- Minimum macOS version.
- Universal vs arm64-only builds.
- Optional built-in TLS on the server.
- SFTP transfer resume.
- The Telnet negotiation details.
- The exact ANSI palettes of each skin.
- The internal module structure within crates.
