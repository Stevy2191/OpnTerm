# Android: Home screen, bottom navigation and server accounts

Status: **in progress** (roadmap row S). Decided 2026-12-06: link a server first (before
the Home screen and bottom bar); iOS later; the status card is for everyone. The first
step, linking a server, shipped in 0.4.6 (see "Done: link a server" below). The account switcher is wanted on the
Mac/Linux app as well as Android; see "Desktop account switcher" below. Inspired by the layout of another self-hosted
SSH manager's Android app (screenshots reviewed 2026-12-06); we take the ideas, not its
name, branding or look. OpnTerm keeps its own skin and wording.

## What the reference screenshots show

1. **Account switcher in the top bar.** Title is the active account ("This device" or a
   server's name) with a chevron. Icon tells the kind (phone vs server). Subtitle gives
   sign-in and storage state ("Signed in | Copy on this phone", "Works without a
   server").
2. **Accounts bottom sheet.** "This device" (no server) first, then each linked server
   as `user | host | Signed in | Synced copy`, with an unlink button; "Link a server" at
   the bottom. Two promises in the copy: *open tabs keep running when you switch*, and
   *each server keeps its own hosts, credentials and settings on this phone*.
3. **Top-bar actions:** bell (alerts, server accounts only), search, pencil (edit Home).
4. **Server status card** (server account only): version, uptime, database health,
   host count, online / offline, logins.
5. **Open sessions card:** count + "All >", one row per session; the focused one has an
   accent bar. Sessions are the same list on every account: they are per phone, not per
   account.
6. **Quick access:** "Quick connect - user@host:port, without saving", plus tiles
   (Alerts) that appear only when they apply.
7. **Pinned hosts with live cards:** status dot, user@address, CPU / memory / disk, and
   where the numbers came from ("this phone").
8. **Bottom navigation:** Home, Hosts, Sessions (badge with the open count), Tools,
   Settings.
9. **Empty state** for an account with no hosts: "Add host" and "Link a server", and a
   line explaining what Home will show.
10. **Style:** monospace throughout, flat bordered cards, uppercase letter-spaced section
    headers with an icon, one accent colour. Close to OpnTerm's Design.kt already.

Things to do better than the reference:
- It shows 14 hosts with 0 online and 0 offline: counts that don't add up read as
  broken. Show "14 hosts, 9 up, 2 down, 3 not monitored".
- One session row says "10.1.80.15", the other "Connected": always show the state
  (Connected / Reconnecting / Closed) and the address in a second line.
- "Copy on this phone" vs "Synced copy" for the same account is confusing. Use one
  phrase per state: "Synced", "Offline copy", "Signed out".
- "Logins 0" is ambiguous. Say what it is (signed-in devices, or failed sign-ins today).

## What OpnTerm already has

- Android (`apps/opnterm-android`): `Screen` is a flat sealed interface (Setup,
  Recovery, Unlock, Hosts, Snippets, Networks, Terminal); no bottom bar, no Home.
  `SessionManager` + `SessionService` already keep sessions alive in the background.
- `crates/opnterm-mobile` (uniffi): core, hosts, sessions, snippets, networks, update.
  It does **not** depend on `opnterm-sync` or `opnterm-metrics` yet.
- `opnterm-sync`: full client (prelogin/login, TOTP, passkeys, refresh, pull/push,
  recovery). Roadmap row A already promises "host sync and QR pairing once the server
  is ready".
- `opnterm-metrics`: the Dashboard probe; the server runs it too
  (`apps/opnterm-server/src/sessions/monitor.rs`) and serves samples and "needs
  attention" alerts, which the apps show.
- `InfoResponse` has `server_version` but no uptime, DB health or counts.
- No "pinned host" or "quick connect" concept anywhere yet.

## Plan

Each stage ships on its own and keeps `cargo fmt/clippy/test` and the Android build green.

### Stage 1: navigation shell
- Add a bottom bar: **Home, Hosts, Sessions, Tools, Settings**. Sessions badge = open
  session count from `SessionManager`.
- Tools = Snippets, Networks (WireGuard), later Scan network / Import. Settings = vault
  (biometric, change password, recovery key), skin, updates, about.
- Split `Screen` into top-level tabs plus pushed screens (Terminal, host editor) so back
  behaves: back from a tab goes to Home, back from Home leaves the app.
- New Sessions tab: full list (state, host, duration), swipe to close, tap to open.

### Stage 2: Home for "This device"
- Cards: Open sessions (first 3 + "All >"), Quick access, Pinned.
- **Quick connect:** parse `user@host:port` (`ssh://` and `telnet://` too), ask for a
  password/key at connect, nothing saved; offer "Save as host" after it connects.
- **Pinned hosts:** add `pinned: bool` to hosts in `opnterm-state` (migration, export
  format, sync merge treats it as a normal field). Pin/unpin from the host menu.
- Empty state as in item 9, with OpnTerm wording.
- Pencil: edit mode to hide and reorder Home cards; order kept per account.

### Stage 3: live cards from the phone
- `opnterm-mobile` gains `opnterm-metrics`: probe pinned hosts only, only while Home is
  on screen (no background polling, battery), reusing an open session's connection
  when there is one.
- Card shows status dot, CPU / memory / disk, and the source ("this phone" or
  "server, 2 min ago"), picking whichever sample is newer, as the desktop does.

### Stage 4: server accounts on the phone
- **Profiles:** "This device" plus one profile per linked server, each with its own vault
  file and state database under `files/accounts/<id>/`. Switching swaps the `Core`
  the UI talks to; `SessionManager` stays global, so sessions survive a switch (each
  session row notes which account it came from).
- `opnterm-mobile` gains `opnterm-sync`: link (server URL, then user name + password,
  TOTP, passkey via Android Credential Manager), pull/push, refresh, sign out.
- QR pairing from the server's web page (roadmap stage 3.4) as the easy path to link.
- Accounts sheet: list, switch, unlink (confirm; deletes the offline copy on this
  phone, never data on the server), "Link a server".
- Header subtitle states: Synced / Syncing / Offline copy / Signed out.
- Unlock: one fingerprint unlocks the active profile; switching to another profile
  asks again only if its vault key isn't cached.

### Stage 5: server status card and alerts
- New authed endpoint `GET /api/status` (AGPL server): uptime, DB check result, host
  count, up / down / not monitored (from the monitor), signed-in devices. Admin-only
  fields (DB, devices) hidden for non-admins.
- Status card on Home for server profiles; tap opens server details.
- Bell + Alerts tile: the existing "needs attention" alerts from the server's monitor,
  newest first, with a badge. Phone notifications for them come later (needs a push
  path; out of scope here).

### Stage 6: search
- Top-bar search across hosts, open sessions and snippets of the active profile;
  results open the host, focus the session or run the snippet.

## Desktop account switcher (Mac and Linux)

The same account model as stage 4, so the sidebar stays uncluttered:
- An account menu at the top of the sidebar: icon, account name, sync state, and a
  menu with "This device", each linked server, "Link a server" and unlink.
- The sidebar, Dashboard and Snippets show the active account's data only. Open tabs
  keep running across a switch and carry a small tag naming their account (the
  "Server" tab tag from 0.4.5 is the starting point).
- Each account keeps its own vault and state database, as on the phone; share the
  profile code in `opnterm-core`/`opnterm-state` so both apps use one implementation.
- A shortcut to switch accounts (Cmd/Ctrl+Shift+1..9) and an entry in the command
  palette.

## Done: link a server (0.4.6)

The phone links a server the way the desktop adds one, using the same state code
(`AppData` server accounts, the sync round, the sessions-key pin):
- `opnterm-mobile` has `opnterm-sync` (`src/server.rs`): check the address (plain
  http:// on the local network after a warning, never to the internet), sign in with
  email or user name and password, two-factor code, then the account's workspace is
  added and synced. Linking an account that is already here signs it in again.
- Sync: one round per signed-in account on unlock, after every host change, every
  minute while the app runs, and from "Sync now". The refresh token is stored sealed
  in the account's vault and rotated after each call; locking forgets the sessions and
  the next unlock resumes them.
- Unlock: the vault's unlock (password or fingerprint) also opens every server account
  with the same password; one with another password shows "Unlock" on the Servers
  screen.
- Hosts list: a section per workspace once a server is linked; a new host chooses its
  workspace. Servers screen (menu > Servers): status, last sync, errors, sign out,
  sign in again, remove from phone.
- Tested end to end against the real server binary
  (`apps/opnterm-server/tests/mobile_client.rs`: two phones, both directions, lock,
  sign out, link again, remove).

Still to do from stage 4: profiles and the switcher (today one merged list with
sections), QR pairing, passkey sign-in through Credential Manager (needs Digital Asset
Links on the server), two-factor setup on the phone (today: set it up on the web page
first), and fingerprint unlock for an account whose password differs from the vault's.

## Decisions (2026-12-06)
- Order: link a server first, then the navigation shell and Home. iOS comes later.
- The server status card (stage 5) is shown to everyone; admin-only fields (database,
  devices) stay hidden for non-admins.

## Open questions
1. Profiles per server (as above), or one merged host list with a server filter? The
   per-server model is simpler for keys and matches the desktop's one-account model.
   (0.4.6 uses one list with a section per workspace.)
2. Should "This device" hosts be movable into a server account (copy up on link)?
3. Which "logins" number matters to you: signed-in devices, or failed sign-ins?
4. Bottom-bar order and whether Tools earns a tab, or folds into Settings.
