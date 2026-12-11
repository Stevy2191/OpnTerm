# Handoff: release 0.5.0 (issues #101–#117)

Status on 2026-12-11, for whoever picks this up. Delete this file once 0.5.0 is out.

## The plan

Work through issues #101–#117, then release 0.5.0. The goal is for the phone, the
desktop app and the web page to offer the same features.

- Read each issue in full (`gh api repos/stevy2191/opnterm/issues/<n>`); its body is
  the spec.
- Do one issue (or one slice of it) at a time, with `(#n)` in the commit title and
  `Closes #n` in the body when it finishes the issue (a bare `(#n)` closes nothing), per
  [CLAUDE.md](../CLAUDE.md): commit straight to `main`, use conventional commits and SPDX
  headers, and run fmt, clippy and the tests before pushing.
- Comment on each issue with what was done and what is left. Close it only when all of
  it is done.
- **Ask the owner before deciding anything an issue leaves open.**
- No iOS.

## Where it stands

| Issue | State |
|---|---|
| #116, #117, #103, #115, #112, #106, #107, #18 | Done and closed. |
| #30, #17, #100, #96, #119, #95, #13, #14 | Done and closed (outside the #101 to #117 range, but on main). |
| #54 | Mostly done (`1cbff05`). Left: MAC from mDNS `_device-info`/HomeKit `id=`, and UPnP `<serialNumber>`. |
| #55 | **Done** (`7dcec1d`, then the OS version): `osxvers=` (`_device-info`, a Darwin major, so 24 is macOS 15) and AirPlay's `osvers=` (the exact version, preferred) are kept and shown with an Apple OS ("macOS 15") and in the details pane. `srcvers=` is AirPlay's own version, not the OS's, so it is not used. Code: `opnterm-scan` `names/mdns.rs` (`macos_version`), `Finding::OsVersion`, `DiscoveredDevice::os_version`, `Guess::os_version`, proto `Device::os_version`. |
| #19 | Done and closed: desktop, web and phone (Runs). |
| #21 (automation tier 4, #24) | Done and closed: the destinations, saving (folder, SFTP, SMB), and their screens on the desktop, web page and phone; Save output and Runs pick one. Jobs (#20) will use them. |
| #108 run history | **Done.** Server and proto, client core, recording in every app, and the three Run history screens with filters, Load more, Run again, Delete, Clear and the admin `history_days` setting (web page). Decisions below. |
| #111 ntfy push | **Done.** Server notice log and push through ntfy, the web page (bell, Notifications, settings, admin), the desktop (system notifications, push choices) and the phone (Settings > Notifications, UnifiedPush, links); docs in FEATURES.md and SECURITY-MODEL.md. Decisions below. |
| #110 approvals | **Done.** Server, proto, sealing, rule matching and the sync client; the desktop, the web page and the phone; docs in FEATURES.md and SECURITY-MODEL.md. Decisions below. |
| #101 one workspace at a time (desktop) | **Done and closed** (`faf59cb`). |
| #99 workspace switcher (phone, web drawer) | **Done and closed** (`82d4b59`). |
| #105 command history (desktop, web) | **Done and closed** (`d0c0a9f`). The phone's part is in #104 (its History tab), which reuses the same core. |
| #109 phone Tools | **Done** (closed by the Folders commit). Slice 1: the On a host and Saved sections, and the shared **Pick a host** sheet (`ui/HostPicker.kt`: hosts with the tool on, in the account and workspace shown, open sessions marked) for Files (connects first), Docker and Services. Slice 2: From your server > **Alerts** (`ui/AlertsScreen.kt`, from the server status cards; a tap opens the host until Metrics exists). Slice 3: Snippets top bar **Sort** (saved order or name; neither the desktop nor the web page sorts snippets) and **New**, and the "No snippets yet" / **Create snippet** empty state (create, edit and delete were already on the phone). Slice 4: a **Metrics** feature switch (`opnterm-core` `about.rs` `Feature::Metrics`, on for SSH until turned off, owner's decision 2026-12-11) in every host editor; no pill on phone rows. Slice 5: **Host Metrics** (`opnterm-mobile` `metrics.rs`: `host_metrics` runs the desktop's `DETAIL_COMMAND` over a command connection, `host_metrics_history` reads the last day from the host's server; Kotlin `ui/MetricsScreen.kt`; Alerts open it; docker test `host_metrics_reads_the_host`). The switch only decides the phone's list (owner 2026-12-11); the desktop and web editors say so. Slice 6: **Tunnels** (`opnterm-mobile` `tunnels.rs` over `opnterm_connect::tunnel`, the desktop's runner: start, stop, restart, the running list, approval of remote and open-to-others forwards per start, a Run history entry; Kotlin `ui/TunnelsScreen.kt`; the foreground service counts tunnels; docker test `a_tunnel_runs_the_hosts_forwards_and_stops`). Slice 7: snippet **Folders** (owner 2026-12-11: build them for 0.5.0, on all three apps): a synced `folder` field on `Snippet` (empty: none, always written), helpers `clean_folder`, `folder_names`, `in_folder`, `by_folder` in `opnterm-core` `snippets.rs`; a Folder field in the desktop, web and phone editors; desktop and web panels grouped under folder headings that close; the phone's Snippets top bar **Folders** filter. Web test in `w4_editing`. All of #109 is done. |
| #104, #102, #114 | Not started. All three are phone screens; the order agreed with the contributor is #102, #104, #114. |
| #113 server API keys | Not started; the owner's, not the contributor's. |

Also on main, not tied to an issue: Compress and Extract in Files on all three apps
(`81cb875`), and a fix for Files on a server session on the web page (`3a6a638`).

#112's summary was posted on the issue when it was closed.

### CI on 2026-12-11

- The last runs that failed did not fail in our code: Integration on `82d4b59` died
  installing system packages on the runner ("Unable to locate package
  libxkbcommon-dev"), and Android on `8a6cfa6` timed out waiting for the Snippets sheet
  in the emulator (the same Kotlin passed on `82d4b59`). Rerunning a failed job usually
  gets a green run; the Release workflow needs one.
- If the Android test fails again at the Snippets sheet, make that wait sturdier (as
  `8a6cfa6` did for the QR scanner).

### #101, #99, #105 and the Files additions: where the code is

- #101 (desktop): `opnterm-state` `settings.rs` (the setting) and `sidebar.rs` (which
  workspace shows), `opnterm-ui` `sidebar.rs` (the picker, Shift-Cmd-A) and
  `settings.rs`. Tests: `opnterm-state/tests/sidebar.rs`, `tests/settings.rs`.
- #99 (phone and web drawer): `opnterm-mobile` `workspace_pick.rs` (groups by account,
  the shown workspace), Kotlin `ui/WorkspaceSwitch.kt` and the `workspace_pick`
  preference in `AppState.kt` (empty = all workspaces); web `frame.rs` and
  `opnterm-web-core` `view.rs`. Home's account switch stays until #102 replaces it.
  Browser test `tests/web/w37_phone_workspaces.py`.
- #105 (desktop, web):
  - Core: `opnterm-core` `cmd_history.rs`. A `Recorder` is fed the keys and the
    host's output, and keeps a line only once the host echoed it (so echo-off input,
    such as a password, is never kept). It skips secret-looking prompts, lines that
    start with a space, the alternate screen and lines over 4096 characters.
    `CommandHistory` is per host, newest first, de-duplicated, 1000 at most.
  - Storage: `opnterm-state` `cmd_history.rs`, sealed in the vault, on the device
    only, never synced. Settings > Terminal turns it off and clears it.
  - Desktop: `opnterm-ui` `cmd_history.rs`, `history_panel.rs` (Run, Type, Add to
    snippets, Copy, Delete). Web: `apps/opnterm-web/src/history.rs`,
    `opnterm-web-core` `cmd_history.rs`. Browser test `tests/web/w38_history.py`.
  - The web page's History is not held by approvals (the desktop's goes through the
    snippet path, which is), and the web terminal has no right-click History item.
  - Web bundle budget now 3200 KiB gzipped.
- Archives: `opnterm-core` `archive.rs` builds the commands (the host's own `tar`,
  `zip`, `gzip`, `7z`, `unrar` over SSH exec; never overwrites). Over a server
  session the command runs in the background on the host and is polled. UIs:
  `opnterm-ui` `files.rs`, web `files.rs` (`SftpConn::archive` in
  `opnterm-ssh` `sftp.rs`), phone `opnterm-mobile` `files.rs` and `FilesScreen.kt`.
  Tests: core unit tests on real archives, `tests/web/w5_files.py`, server
  `commands_run_on_a_files_session`.
- Web Files on a server session: `opnterm-web-core` `server.rs` `open_ws` now waits
  for the socket to open before SFTP uses it. Browser test
  `tests/web/w36_files_server.py`.

### #19: where the code is

- `crates/opnterm-core/src/run_history.rs`: the run entry (#108's format) and the
  device's history (last 100 runs, 3 MiB of logs).
- `crates/opnterm-run`: no I/O. `host.rs` plans a host script (file, command, sudo,
  Cancel), `device.rs` runs Rhai by replay (the script re-runs with every answer so far
  when `send` needs a new one; this works in the browser, where nothing can block).
- I/O: `opnterm-connect/src/script.rs` (desktop and phone, tokio),
  `opnterm-web-core/src/script.rs` (browser). `SshClient::exec_streamed` streams output
  and stops on Cancel.
- UIs: `opnterm-ui` `runs.rs`, `run_dialog.rs`, `runs_view.rs`; web `runs.rs`
  (`Pane::Runs`); phone `opnterm-mobile/src/runs.rs` and `RunsScreen.kt`.
- Tests: `opnterm-connect/tests/script.rs` and the phone's `session.rs` (docker),
  browser `tests/web/w31_runs.py`.

### #21: where the code is

- `crates/opnterm-core/src/destinations.rs`: the destination (Folder, SFTP, SMB), its
  checks, retention and "only when changed", and `save`, written once over the
  `DestFs` trait. `output_name` has `{job}` and `{file}` for it.
- `opnterm-ssh` `sftp.rs` `SftpDest`: SFTP (apps and web). `opnterm-connect` `dest.rs`:
  `open` and `DestConn::save` for the apps (folder, SFTP, SMB with the `smb2` crate).
- UIs: `opnterm-ui` `destinations.rs` (Settings pane and dialog; folders in
  `Settings.folder_destinations`), Save output (`snippet_dialogs.rs`, `app.rs`
  `capture_done`) and Runs (`runs.rs`, `run_dialog.rs`). Web: `destinations.rs`
  (Settings section, `Dialog::Destination`), `snippets.rs`, `runs.rs`, saving through
  `opnterm-web-core` `dest.rs`. Phone: `opnterm-mobile/src/destinations.rs` (folders in
  `folder-destinations.json`), `runs.rs`, `DestinationsScreen.kt`, `RunsScreen.kt`.
- Tests: `opnterm-connect/tests/dest.rs` against the `samba` fixture (port 4445; the
  share `full` is a 256 KiB disk) and sshd 2222; the phone's `session.rs`
  `runs_save_to_backup_destinations`; sync `destinations_reach_a_second_device`;
  browser `tests/web/w32_destinations.py`.
- The desktop's GPUI screens were not looked at here (no GPU in the cloud sandbox).
- Local docker builds here need `--network host`, the proxy and its CA (see
  `/root/.ccr/README.md`); CI builds the fixtures as they are.
- SMB connects straight over TCP (a NAS on the LAN or the OS's VPN); not yet through
  OpnTerm's WireGuard networks or jump hosts (`smb2` takes a custom transport).

### #19, #21 and #108: the owner's decisions (2026-12-09)

- #19 Run a script:
  - Add the Rhai engine now, so device scripts run.
  - The run history uses #108's entry format, kept on the device until #108 syncs it.
  - Desktop, web and phone together.
- #21 Backup destinations:
  - SMB through a pure-Rust SMB client (`smb2`) in the app, so it works without mounting
    a share and from the phone.
  - The web lists and edits every destination and saves to SFTP ones; Folder and SMB are
    for the desktop and the phone.
  - An SFTP destination is a saved host plus a path.
  - Folder destinations are kept on the device; SFTP and SMB ones in the vault (synced).
  - Save output (#17) and a run's files (#19) can go to a destination; jobs (#20) later.
- #108 Run history:
  - Storage, option A: a new end-to-end log. Devices encrypt each entry with the
    account's key, and the server stores opaque blobs with a timestamp, dropping them
    after N days (a server setting, 90 by default). Scheduled-snippet runs (kept by the
    server in `apps/opnterm-server/src/sessions/schedules.rs`) are merged in from the
    server's run list.
  - Each account sees only its own runs, from any of its devices.
  - Record Docker and Services actions, tunnels, snippet runs and script runs.
  - Answers to the follow-up questions (2026-12-09, the owner took every
    recommendation):
    1. API: a new log, not sync items. `PUT /v1/history/{id}` (store or replace;
       `at` = start in Unix ms), `GET /v1/history?before=&before_id=&limit=`
       (newest first), `DELETE /v1/history/{id}`, `DELETE /v1/history` (clear).
       The server sees only id, `at`, size and the account.
    2. Filters and search run on the device over what it has downloaded and
       decrypted; "Load more" pages older entries in, and the screen says how many
       runs it is searching.
    3. One entry at most 256 KiB of ciphertext (logs cut from the start per host to
       fit). Per account at most 50 MB and 20 000 entries on the server, oldest
       dropped first (fixed, not a setting). Device cache: the last 500 entries or
       20 MB on the desktop and phone; the web page keeps only what it loaded.
    4. No person filter (an account sees only its own runs). Filters: host, device,
       kind, failed only, and search.
    5. Sent when a run starts (Running) and again when it ends; queued while
       offline. Runs still going when the app quits are stored as cancelled. On the
       first sign-in after the update a device uploads its local history once.
       Without a server nothing changes.
    6. Scheduled runs are shown live from the server (its 7-day / 20-per-schedule
       rules) through `GET /v1/server-sessions/runs`; they are not copied into the
       log.
    7. Tunnels recorded: SSH port forwards opened from a host tab and server
       tunnels, not WireGuard. One entry per tunnel, Running until it stops.
    8. Run again: scripts and snippets open the Run dialog filled in (secrets are
       never kept in an entry); Docker and Services actions run again after a
       confirm; tunnels start the same forwards; scheduled runs use Run now;
       greyed out with why when the snippet, script or host is gone.
    9. `history_days` in the admin settings, 1 to 365, default 90; lowering it drops
       older entries at once, the rest go in an hourly sweep.
    10. Delete one entry, and "Clear run history" (asks first) on every client.
  - Which account a run goes to (2026-12-09): the account of the workspace its host
    is in. Runs on hosts in a Local workspace stay on that device only (Local
    workspaces never leave the computer).

### #108: where the code is

- Proto: `opnterm-proto` `history.rs` (limits, `PutEntry`, `Entry`, `Page`,
  `PageQuery`), `level2.rs` `ScheduledRun(List)`, `AdminSettings::history_days` and
  `InfoResponse::history_days` (`None` from an older server: keep history on the
  device only).
- Server: `api/history.rs` (handlers, caps, hourly sweep), migration 19
  (`run_history` table), `sessions/schedules.rs` `all_runs`. Tests:
  `tests/history.rs`; the docker test
  `a_scheduled_snippet_runs_and_keeps_its_output_sealed` also checks the run list.
- Client core (phase 2):
  - `opnterm-vault` `UnlockedVault::encrypt_history`/`decrypt_history`: an HKDF
    subkey of the account key ("opnterm run history"), AAD bound to the entry id.
  - `opnterm-core` `run_book.rs`: `AccountHistory` (the device's copy, newest first;
    outbox, deletes, clear, `backfill` from `LocalHistory` once, `from_json`/`to_json`
    with the 500 entry / 20 MiB cache caps and this device's unfinished runs read as
    cancelled), `fit` (cuts logs to fit 256 KiB), `RunFilter`, `choices`, `merged`.
  - `opnterm-sync` `history.rs`: `seal`/`open`, `put`/`delete`/`clear`/`page`/`read`,
    `send` (an `Outgoing` in, a `Sent` out), `scheduled_runs` and `scheduled_entry`.
  - Tests: `opnterm-core/tests/run_book.rs`, vault `lifecycle.rs`
    `history_entries_have_their_own_key`, and `opnterm-server/tests/history_client.rs`
    (two devices of one account against the real server, nothing in clear on the wire
    or in the database).
- Recording and sending (phase 3):
  - `opnterm-core` `run_history.rs`: `Again` (what Run again needs, kept in the
    entry), `RunEntry::action` (one host, running from now), `action_result`,
    `action_ended`.
  - `opnterm-sync` `history.rs`: `round` (send what is queued, read the newest page)
    and `load_older`; neither holds the book's lock across a request.
  - Desktop: `opnterm-ui` `run_books.rs` (a book per account, saved as
    `run-history-<account>.json`, rounds from the sync timer: when something is queued,
    every minute, 30 s after a failure). Hooks: `runs.rs` (scripts), `docker_view.rs`,
    `services_view.rs`, `level2_dialogs.rs` (server tunnels), and in `opnterm-mac`
    snippets (typed, or with Save output), tab port forwards and host tunnels (one
    Running entry until they stop).
  - Web: `apps/opnterm-web/src/run_book.rs` (the book lives in the page only; sent
    after each record and every minute; the runs from before #108 go once, marked
    `runs-sent:<user>` in IndexedDB). Hooks: `runs.rs`, `docker.rs`, `services.rs`,
    `snippets.rs`, `kept.rs`. `WebAccount::vault_handle` gives the round the key.
  - Phone: `opnterm-mobile` `run_book.rs` (books saved like the desktop's; a round
    after each account's sync round). Hooks: `runs.rs`, `docker.rs`, `services.rs`,
    `server_page.rs` `set_kept_tunnels`, and the new export `snippet_sent`, which
    Kotlin `AppState.sendSnippet` calls after typing a snippet.
  - A server that answers 404 (older than 0.5.0) is not asked again until the app or
    page restarts; its runs stay on the device.
- Screens and Run again (phase 4):
  - `opnterm-core` `run_book.rs`: `again_plan` (what Run again does, or why it is
    greyed out) over an `AgainLookup` the app gives, `deletable`, `searching_text`.
    `Again::Schedule` is set only on entries made from the server's scheduled runs
    (`opnterm-sync` `scheduled_entry`), never sent.
  - Desktop: `opnterm-ui` `runs_view.rs` (one list: this computer's runs, every
    account's book, scheduled runs read on open and Refresh), `run_books.rs`
    (`all_runs`, `load_more`, `delete`, `clear_all`), `opnterm-mac`
    `app/run_again.rs`. Docker and Services Run again open the host's tab and do the
    action there once it has listed. Server tunnels go through the shared
    `level2_dialogs::set_server_tunnels`.
  - Web: `runs.rs` (the page), `again.rs` (Run again), `snippets.rs` `typed_again`;
    `admin.rs` "Keep run history for" (`#history-days`). The desktop has no control
    for it: newer servers' settings are managed on their web page (Manage server…).
  - Phone: `opnterm-mobile` `runs.rs`/`run_book.rs` exports `run_history`,
    `refresh_run_history`, `load_more_runs`, `clear_run_history`, `run_again`,
    `run_again_on_host`, `run_again_on_server`; Docker and Services actions shared
    with their screens. `RunsScreen.kt` (CI-only).
  - Snippets: values asked first (or a confirm), then typed into a connected
    terminal on each host, opening one where none is (the phone waits up to 2
    minutes, the web page 60 s). On the web a snippet with values only opens the
    terminals; it is then sent from the snippets panel.
  - Port forwards (`Again::Tunnel`) run again only on a computer; the web page and
    the phone grey it out. A Docker project's Run again on the web has no Compose
    files (not kept in the entry): Down, Stop and Restart work, Up may fail.
  - Tests: core `tests/run_book.rs` `run_again_needs_what_the_run_used`, browser
    `tests/web/w33_history.py`. The desktop screens were not looked at, Run again of
    Docker, Services, snippets, server tunnels and scheduled runs has no automated
    test, and the Kotlin builds only in CI.

### #110: decisions and where the code is

Plan: `~/Documents/OpnTerm-plans/110-approvals-plan.md` (contributor's notes).

- Decisions (asked 2026-12-10):
  - The apps hold what a device runs (a guard against mistakes, not against someone
    with another SSH client); the server blocks what it runs itself: scheduled
    snippets, server tunnels, server session starts on kept hosts.
  - End to end: a request's details (host, snippet text) are sealed under a random key,
    sealed with the account key for the asker's devices and to each approver's X25519
    identity. The server sees who, from which sign-in, the rule, the kind, the times,
    the votes (reasons in plain text) and the outcome.
  - Admins set server rules; anyone sets personal ones. Rules are plain text on the
    server and checked by the apps (tags, folders and workspaces live in the vaults).
  - Phone: an Approvals screen in Tools and a banner on Home until #109 and #102.
- Taken while building (say if not):
  - "Another device" is another sign-in than the one that asked.
  - Personal rules approve only by their owner (from another device) or the admins:
    no list of the server's accounts for non-admins. Folder and workspace scopes are
    personal only (ids are per vault).
  - An account's identity is the admin identity table (admins keep theirs).
  - Tag-scoped server rules reach the server through `PUT /v1/approvals/held/{host}`
    from the apps; a recorded server rule stays until an admin changes or deletes it.
    Until the first report a tag rule does not hold the server's own actions.
- Code (phase 1):
  - proto `approvals.rs` (rules, requests, votes, `check_rule`), `ErrorCode::ApprovalNeeded`,
    `approval` on `TunnelRequest` and `StartRequest`.
  - vault `approvals.rs` (identity, `seal_request`, open), core `approvals.rs`
    (`Details`, `matches`, `holding`, `held_by`, `risky`, `request_entry`), sync
    `approvals.rs` (calls, `ask`, `open`, `ApprovalsInbox`).
  - Approver keys (follow-up): sync `KeyPins` pins each approver's key on first use
    (trust on first use); `ask` refuses with `ApproverKeyChanged` when the server shows
    another one. Each app keeps the pins with its copy of the approvals and has
    Approvals > Keys (own fingerprint; approvers' fingerprints, Mark as compared, Trust
    the new key).
  - server `approvals.rs` and migration 21. Votes count only from approvers fixed when
    asked; a No denies; an approval must be used within the rule's wait; server-held
    scheduled runs are bound to a hash of host, schedule and commands, and editing the
    schedule cancels its requests. Rule changes: `GET /v1/admin/approvals/log`.
  - Tests: `tests/approvals.rs`, `tests/approvals_client.rs`.
- Desktop (phase 2):
  - `opnterm-ui` `approvals.rs`: a runner per signed-in account (every minute, every
    5 s while this computer waits; identity opened once per unlock, memory only;
    `approvals-<account>.json` keeps the inbox and the last rules read), system
    notifications, `held_by` uploads for kept hosts, and the gate `guard`: one request
    per held host, the action runs when all are approved, one denial, expiry or cancel
    stops it. When a read fails the last rules read still hold; only an account whose
    rules were never read (or an older server) runs unheld.
  - Wired into script runs (`run_dialog`), snippets (`send_to_tabs`), Docker, Services,
    device tunnels (also at unlock), opening a terminal and Files, and server tunnels
    (the approval id in `TunnelRequest`). A terminal tab to a held kept host carries its
    approval in `StartRequest`. Not held: attaching to a running server session, quick
    hosts. After `ApprovalNeeded` from the server the message shows; no automatic ask.
  - `approvals_view.rs`: Server page > each account > Approvals (count; Waiting for
    you, Mine, Recent), Rules and the editor, the admin's rule-change log; the count on
    the Server tab. Run history shows requests.
  - Not checked here: the GPUI screens and real notifications (clicking one does not
    open the view: the notification code has no click handler).
- Web page (phase 3):
  - `opnterm-web-core` `approvals.rs` (the logic, unit-tested), `opnterm-web`
    `approvals.rs` (runner and gate, as on the desktop) and `approvals_view.rs` (Server
    page: Approvals, Rules; Admin > Activity > Approval rules). The inbox and the last
    rules read are kept in the browser under `approvals:{user}`, sealed with the account
    key, so a held action stays held after a reload.
  - Wired: snippets (Send, Send and save output), scripts, Run again, Docker, Services,
    terminals (server sessions get the approval in `StartRequest`), Files (`open_sftp`),
    server tunnels. Not held: image paste over SFTP (the server refuses it when Files
    is held on a kept host), reconnects, quick hosts, attaching to a running session.
  - `opnterm://approvals` opens Approvals; requests show in Run history. Browser test
    `tests/web/w35_approvals.py`. Bundle budget 3008 -> 3136 KiB (3100 KiB gzipped).
- Phone (phase 4):
  - `opnterm-mobile` `approvals.rs`: read in each account's sync round, the last rules
    saved per account (fail closed, as elsewhere), the gate, votes, cancel, done, and
    `take_new_approvals` for notifications. Lock forgets the identity.
  - Kotlin: `ui/ApprovalsScreen.kt` (Waiting for you, Mine, Recent; rules read-only,
    own personal rules can be switched off or deleted), an Approvals row with a count
    in Tools, a "Waiting for approval" card on Home, `opnterm://approvals`, and a
    banner with Cancel while an action waits (one at a time: a new one replaces it).
  - Gated: terminals (also Reconnect and tmux), container shells, Files, snippets,
    Docker, Services, kept tunnels, script runs, Run again. Not held: connecting from
    the phone at the session limit, attaching to a running session, quick hosts.
    Done is reported only after the action ran; one that never ran is cancelled.
  - Notifications: Approve and Deny buttons carry a random one-time nonce kept in
    memory (MainActivity is exported, so a vote without the matching nonce, or from
    before a restart, only opens Approvals). A vote while locked waits for the unlock.
  - Not checked here: the Kotlin builds only in CI; nothing tried on a phone.

### #111: decisions and where the code is

- Decisions (2026-12-09): the ntfy token or password is sealed with the server's own
  key (`ServerKeys::push_seal`, from `OPNTERM_SECRET_KEY`), so push works on every
  server; Android UnifiedPush is in the first version; the desktop and the web page
  read a notice log kept on the server (30 days, 200 per user) with sync; host alerts
  only for hosts the server monitors itself (level 2); scheduled snippet failures are
  included. Approval kinds exist; their hooks come with #110.
- Proto: `opnterm-proto` `notify.rs` (kinds, `Notice` with `host_id` so the apps show
  their own host name, `UserSettings`, `PushSettings`, limits, deep links).
- Server: `src/notify.rs` (log, settings, ntfy client, pusher, sweep), migration 20
  (`notices`, `notify_settings`), routes `GET /v1/notices`, `GET/PUT
  /v1/notify/settings`, `POST /v1/notify/test`, `GET/PUT /v1/admin/push`.
  - Events only write a row; the pusher sends unsent rows (woken at once, else every
    15 s), each at most once, never retried. A user is pushed to only after their
    settings exist (the apps create them by reading them).
  - Pushes: header `Title: OpnTerm`, the title as the body, priority 4 for host alerts
    and approval requests, tags, `Click` deep link. Privacy mode sends only "Something
    needs your attention in OpnTerm". The server knows hosts only by address, so pushes
    name the address.
  - A UnifiedPush endpoint must be on the admin's ntfy server (no posting elsewhere).
  - Hooks: monitoring (`sessions/monitor.rs`: alert starts and ends, once each, going by
    the last notice, so a restart does not repeat it), scheduled runs
    (`sessions/schedules.rs`), sign-ins (password, two-factor, passkey), two-factor on,
    off and admin reset, passkeys and vault unlocks added or removed, master password
    changed. A device unlock removed at sign-out is not a notice.
- Times are Unix milliseconds, and `GET /v1/notices?after=` includes notices at
  `after` (the apps skip ids they have), so none made in the same millisecond is missed.
- Tests: `tests/notify.rs` (a pretend ntfy server), `tests/notify_client.rs` (the
  apps' calls, two devices) and the unit tests in `notify.rs`.
- Apps (phase 2):
  - `opnterm-sync` `notify.rs`: the calls, `Inbox` (a device's copy: the first fill
    shows nothing, later ones show each new notice once; unread count) and `title`
    (the app's own host name in place of the address).
  - Web: `notices.rs` (the bell with the unread count, the Notifications page, Settings
    > Notifications), `admin.rs` "Push notifications" (on, server, token or user and
    password, Send test). Test `tests/web/w34_notifications.py` with a pretend ntfy
    server. Bundle budget raised to 3008 KiB.
  - Desktop: `opnterm-ui` `server_notices.rs` (reads each account's log about every
    minute, shows new notices as system notifications, Settings > General "Show
    notifications from the server", on by default; `notices-<account>.json`) and
    `workspace_settings/push.rs` (the user's topic, kinds, privacy and Send test). No
    list of notices on the desktop; admin push settings are on the web page.
- Phone (phase 3):
  - `opnterm-mobile` `notices.rs`: an inbox per account (`notices-<account>.json`, read
    in each account's sync round), push choices per server, Send test, a new topic,
    `set_unified_push`, `pushed_notice` (reads what the server posts to the UnifiedPush
    endpoint; only `opnterm://` links are kept).
  - Kotlin: `ui/NotificationsScreen.kt` (Settings > Notifications: a card per server,
    Subscribe in the ntfy app with `ntfy://<server>/<topic>`, kinds, privacy, Send test,
    Receive in OpnTerm; the notices list), `notify/OpnTermPushService.kt` and
    `notify/UnifiedPushSetup.kt` (UnifiedPush connector 3.1.2, the ntfy app as
    distributor; the endpoint goes to each server with push on), `notify/Notifier.kt`
    (a "Server notifications" channel). Links `opnterm://host/<id>`, `runs`,
    `account` and `notices` open the host, Run history, Servers and the list; one
    opened while locked waits for the unlock.
  - While the app runs, new notices from a sync show as notifications, except for
    servers that push through UnifiedPush (nothing shows twice).
  - Not checked here: the Kotlin builds only in CI. The server posts UnifiedPush
    messages unencrypted (not RFC 8291); the code takes the connector to hand those to
    `onMessage` with `decrypted = false`, which its docs imply but do not say. Needs a
    try on a phone with the ntfy app.

## Release 0.5.0 (only when every issue is closed)

1. Bump `version` in the root `Cargo.toml` and run `cargo update -w`.
2. Commit `chore(release): 0.5.0` and push.
3. Wait for green CI.
4. Run the **Release** workflow (`release.yml`) with `version` = `0.5.0`.
5. Check that the GitHub Release has the dmg and `SHA256SUMS.minisig`.
6. Check that `ghcr.io/stevy2191/opnterm-server:0.5.0` and `:latest` exist.

## Working notes

- **Disk:** the debug build folder grows past 60 GB over time (stale builds), and the
  disk filled up twice. Watch `df -h`.
  - Building with `CARGO_INCREMENTAL=0` saves about 10 GB.
  - Deleting `target/debug` is safe; it gets rebuilt.
- **Known local-only failures:** relay `tickets_need_the_web_client_a_session_and_an_allowed_target`
  and wg `throughput_bounded_memory`. Run tests with `--no-fail-fast`; CI decides.
- **Kotlin:** without an Android SDK locally, CI's `android` job is the only check.
- **Web:**
  - lint: `cargo clippy -p opnterm-web-core -p opnterm-web --target wasm32-unknown-unknown -- -D warnings`
  - build and size check: `apps/opnterm-web/build.sh <out>`
  - one browser test: `OPNTERM_OUT=<out> tests/web/run.sh <name>`, with `CHROME` set to a
    Chromium binary
- **Python edit scripts:** use raw strings (`r"""..."""`), because Rust's `\u{2019}`
  breaks ordinary Python strings.
