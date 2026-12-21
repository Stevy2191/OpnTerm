<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# The server becomes the hub (#131, piece 1)

Approved by Sean, 2026-12-20. This is piece 1 of #131. Pieces 2 to 5 (shared workspaces,
terminal sharing, scheduled jobs, API keys and MCP) each get their own design and build on
this one. Points marked *(my call)* were not discussed and are easy to change.

## Why

Today the server is zero-knowledge. It stores each account's vault but cannot read it, so
every feature where the server acts on its own needed its own side door: a credential handed
over for one session (level 1), a credential kept on the server for tunnels, monitoring and
scheduled snippets (level 2), each with its own settings. Jobs (#24) and MCP (#113) would
each need another. The extra settings make OpnTerm harder to use, and the parts break on
update.

New direction, as in Termix: when you have a server, the server is the hub. It can read its
own workspaces and does the work while your computers are off. Security comes from
hardening the server and encrypting its data at rest, not from the server being blind.

**It works when** Sean unlocks his app once after the update, and from then on his tunnels,
Dashboard checks, scheduled snippets and server sessions run from his workspace's own hosts
and credentials, with no "keep on server" setting anywhere.

## Who uses it

Today: Sean and one friend share one server. Sean is the only phone user. The design must
still hold for a team (piece 2), but no step needs to cater for many accounts that never
unlock again.

## Goals

- The server can read every server workspace: hosts, credentials, snippets and the rest.
- Server data is encrypted at rest with a key the server holds outside its database and
  backups. A stolen database or backup is useless on its own.
- Tunnels, monitoring, scheduled snippets and server sessions use the workspace's own hosts
  and credentials.
- Level 1 handoffs, level 2 kept credentials, their bundles and every per-host or per-folder
  "server sessions" setting are removed.
- Nothing changes for local workspaces, offline use or connecting directly.

## Not included

- Sharing between accounts, roles and members (piece 2). Piece 1 only leaves room for it.
- Terminal sharing (piece 3), scheduled jobs (piece 4), API keys and MCP (piece 5).
- The web page getting readable data from the server. It keeps unlocking in the browser.
- An outside security review. The existing "not yet reviewed" notes stay.

## Anti-goals

- The server must never get a local workspace, or anything about it.
- A database or backup on its own must never be enough to read a credential.
- No new setting a person has to turn on to get the server's features.

## How it works today (what the design rests on)

- One random **account key** per account, unwrapped on the device from the password
  (Argon2id, then HKDF "opnterm vault"), seals every item of every server workspace of that
  account (`crates/opnterm-vault`). The server never sees the password or this key: sign-in
  sends a separate HKDF branch ("opnterm auth").
- The server stores items per user (`items` table: user, id, version, revision, ciphertext).
  The workspace id is inside the sealed envelope, so the server can't tell workspaces apart.
- Level 1 and 2 seal credentials to the server's **sessions key** (X25519, kept in `.env`
  or a key file, never in the database or backups, rotation through
  `OPNTERM_SESSIONS_KEY_PREVIOUS`). The device pins that key's fingerprint.
  `deploy/install.sh` already makes one.
- Every device keeps a full encrypted local copy and works with the server down.

## Approaches

1. **One key per server workspace, shared with the server (chosen).** Each server workspace
   gets its own random workspace key. Items of that workspace are sealed with it instead of
   the account key. The devices keep the workspace key sealed with the account key; the
   server keeps it sealed to its sessions key. Sync, the local copy and offline use keep
   working as now. Piece 2's sharing becomes "give a member the workspace key".
2. **Hand the server the account key.** Smallest change, but one key opens all of an
   account's workspaces, so a workspace can never be shared on its own. Piece 2 would need
   this redone.
3. **The server stores plain data and the apps talk to an API.** What a typical server app
   does. It means rewriting sync, the local copy, offline use and the web page at once: far
   more work and risk for the same result.

## Design

### Keys

- **Workspace key:** 32 random bytes per server workspace, made by the app.
- **On the devices:** sealed with the account key, in a new sync item of its own kind
  (`workspace-key`), so every device of the account gets it through sync. *(my call: an item
  rather than a field of the vault header, so piece 2 can add one per member)*
- **On the server:** sealed to the sessions key, with the same X25519 + HKDF-SHA256 +
  XChaCha20-Poly1305 seal level 2 uses, bound to the account and the workspace id. Stored in
  a new `workspaces` table: id, owner, sealed key, key fingerprint, moved-at.
- **The server's key file is the existing sessions key.** No new key or setting. It stops
  being optional: a server without one refuses to start, saying how to make one (the
  install script already does). Rotation re-seals workspace keys at start, as it does
  level 2 bundles now.
- **Losing the key file** loses nothing for good: the apps still hold everything. The
  server shows "Unlock once in the app to switch over" again, and the next unlock hands
  over the keys anew.
- **Pinning stays.** The app hands a workspace key only to a server whose sessions key
  matches the pinned fingerprint, and says so otherwise, as level 1 and 2 do today.

### Items

- An item of a server workspace is sealed with that workspace's key. The envelope format is
  unchanged otherwise.
- The push carries the workspace id in the clear as well, so the server can file and check
  it. New column `items.workspace`. A push whose workspace id is not one of the account's
  workspaces is refused.
- The server opens items in memory only, when a feature needs one. It never writes them
  out readable and never logs them.

### The move (once per account)

- The first app to unlock an account after the update moves it, for each of its server
  workspaces:
  1. makes a workspace key and seals it both ways;
  2. re-seals every item of that workspace with it and pushes them as new versions,
     together with the workspace key, in one request the server applies all at once;
  3. once every workspace is moved, the server marks the account moved.
- Two devices moving at once: the server keeps the first. The second sees the account is
  moved, drops its own keys and pulls.
- Any app that can unlock can move it: desktop, phone and web. *(my call)*
- **Until an account is moved**, sync works as today, but the server-only features
  (tunnels, monitoring, scheduled snippets, server sessions) stop for it, and the app, the
  web page and the admin page show "Unlock once in the app to switch over." Sean's choice:
  only two people use the server, so there is no grace period running the old way.
- **Old apps** must not push items sealed the old way into a moved workspace. The protocol
  version goes up, and the server refuses old-format pushes to a moved account with
  "Update OpnTerm to keep syncing."

### What the server does with it

- **Server sessions:** opening a tab on the server needs no handoff. The app asks the server
  to connect to a host by id; the server reads the host, its credential, jump hosts and
  trusted host keys from the workspace. Host keys stay the user's decision as now: an
  untrusted or changed key is refused.
- **Tunnels, monitoring and scheduled snippets** point at a workspace host by id instead of
  a kept credential. At the move, each existing tunnel, schedule and metrics history is
  linked to its host and keeps working. The `stored_credentials` table and the bundles go.
- **Still connects directly** for what the server can't do today (a login asked for when
  connecting, an SSH agent, a proxy command), and for every host while the server is
  unreachable.
- **What goes:** level 1 handoffs, level 2 bundles, the per-host and per-folder "server
  sessions" choice, the **Server** badge's opt-in, and their settings and dialogs. The
  admin's server-wide switch for server sessions stays. *(my call: an admin control, not a
  per-host setting)*

### Unchanged

- Local workspaces, offline use, the local encrypted copy, sign-in (password, 2FA,
  passkeys), account recovery, admin escrow and "Unlock with the account".
- The web page still unlocks in the browser; it reads workspace keys through the account
  key like the other apps.

## Settled after the builder check

A fresh reader checked this design against the code. Their questions, settled here (all
*(my call)* unless marked):

- **The move is in steps, not one request.** A push is capped at 500 items and about
  3 MiB, so a big workspace needs several. Order:
  1. register the workspace and its sealed key (state "moving");
  2. push re-sealed items in normal-sized chunks; while "moving", the server accepts both
     the old and the new seal for that workspace;
  3. the app says "done", and the server flips the workspace to "moved" only once none of
     its items is still sealed the old way.
  Each item records which key sealed it (new column), so the server can tell. A conflict
  from another device mid-move is handled as any sync conflict: pull, merge, retry.
  Deleted items and kinds this app doesn't know are re-sealed too, byte for byte, so
  nothing is left behind.
- **Items name their workspace inside the seal too.** For workspace-sealed items the AAD
  is the item id, its version and the workspace id. The clear `items.workspace` column is
  the app's claim; the server checks it against the AAD whenever it opens an item, and
  refuses a mismatch.
- **The server resolves hosts itself.** It uses the same `opnterm-core` code the apps use
  for folder and workspace defaults, credential references, jump chains and Monitoring
  settings. The app no longer sends resolved settings.
- **A schedule points at a snippet item**, so editing the snippet changes what runs. A
  deleted host or snippet turns its schedule off with a message; nothing is deleted
  silently. Run output stays in the server's own table, encrypted with the key derived from
  the sessions key, and the apps read it as now. Nothing is written into the account's run
  history, which only the apps can seal.
- **A new or changed host key.** For a session you opened, the server hands the key back to
  your app; you decide there, and the app saves the trust as it does now. Unattended runs
  (tunnels, monitoring, schedules) never trust a new key: they stop and notify.
- **Workspace life cycle.** A new server workspace is registered with its key before its
  first item is pushed. Deleting a workspace removes its row, key and items on the server.
  Every workspace of kind Server counts, Personal included. "The account is moved" means
  every one of its server workspaces is moved.
- **Old apps are locked out for everyone.** Apps don't tell the server their version, so the
  API version goes up and old apps stop syncing on every account until updated, with
  "Update OpnTerm to keep syncing." With two people on the server this is fine: Sean and
  his friend update both apps. Old apps never see a workspace they can't open.
- **The first hand-over shows the key.** The move asks once: "Hand your server workspaces to
  this server? Its key: <fingerprint>". After that the fingerprint is pinned as now, and a
  different key is refused with both fingerprints shown.
- **Losing or rotating the key file.** Rotation re-seals the workspace keys at start, in a
  pass of its own over the `workspaces` table. If the file is lost, the items on the server
  are untouched; only the workspace keys' server copies are unreadable. The next app to
  unlock (web included) seals the same workspace keys to the new server key; nothing is
  re-sealed, so a device that is behind does no harm.
- **The sessions key becomes required.** Today it is optional. A server without one stops at
  start, saying how to make one. The release notes say so, and `install.sh` already makes
  one on new installs. "Unlock with the account" keeps using the same key, unchanged.
- **Left alone:** run history, approvals, passkey unlock, "Unlock with the account", account
  recovery and admin escrow keep their account-level keys.

## Security model changes

`docs/SECURITY-MODEL.md` says plainly:
- The server can read its workspaces. Someone who takes over the running server, or gets
  its database and its sessions key together, can read every host and credential in them.
- The database or a backup alone holds them only encrypted.
- Local workspaces never reach the server.

## Testing rules

- Loopback and made-up addresses only; no real host, gateway or network is contacted.
- Test sessions keys are generated in the test; never a real key file.
- The move is tested for: one device, two devices at once, a lost key file, a changed
  (unpinned) key, an old app pushing after the move, and an account never moved (features
  off, message shown).

## Left to the builder

- Table and column names beyond those named here, and the migration's step order.
- How the server caches opened items in memory, as long as nothing readable reaches disk
  or a log.
- How each app shows the move's progress.
