<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# The server just works: no permissions, and settings that make sense

2026-12-23. Sections 1 and 2 decided by Sean: "I dont wanna stop people from using the features
of the app. The only thing I wanna do is have accounts separated from each other." Section 4 is
a proposal.

## Why

The hub (0.7.0) promised "no new setting a person has to turn on to get the server's
features". The settings still work the old way: an admin switches "Server sessions" on, allows
each account, chooses what new accounts may do, and switches "Browser terminals" on. Hosts
still say where they run. Many texts explain how it works inside instead of what it does.

**It works when** someone installs the server, makes an account, and terminals, tunnels, the
Dashboard and scheduled snippets work with nothing switched on or allowed.

## 1. What goes

| Now | After |
|---|---|
| Features > Server sessions (on/off) | Gone, always on |
| Features > New accounts may use server sessions | Gone |
| Features > Browser terminals (on/off) | Gone, always on |
| Users > Server sessions tick per account | Gone, every account has it |
| Users > Discovery tick per account | Gone, every account may scan |
| "Ask the server's admin to allow it" messages | Gone |
| Features > Monitoring, Network discovery, Scheduled scans (on/off) | Gone, always on |
| Discovery > Shared inventory | Gone, each account has its own |
| Host and folder > Connect from | Gone: a server workspace's hosts run on the server; the device connects itself only when the server can't |
| Badge on a host that runs on the server | Gone |

Turning an account off (Disable) stays: that is how someone is kept out.

At the update, every account gets the server's features, also one an admin had not allowed.
The release notes say so.

## 2. Accounts are separate

- Scans, networks, switches, schedules and activity are the account's own. An admin sees no one
  else's: not in Discovery, and not in the activity logs.
- People share hosts with each other when they want to.
- Admin pages keep: users and invites, sign-in rules, account recovery, limits, push, backups,
  updates. `OPNTERM_DISCOVERY=false` on the host still turns scanning off.
- Nmap is not on the server or its web page.

## 3. Settings, read as a user

Every setting on the web page, desktop and phone is read again, with these rules:

- The name says what you get. No "sessions key", "relay", "vault keys", "sealed" or
  "detached" in a name or its first sentence.
- One short sentence. What an admin must know about security goes in the docs, with a link.
- One word for one thing on all three apps.
- The page "Server sessions" becomes "Activity & limits".

Examples:

| Now | After |
|---|---|
| When I close a server tab: "For a host that runs on the server: closing its tab, or this page, ends the session there, keeps it running to attach to again (it counts toward ..." | When I close a terminal: "End it, keep it running so I can come back to it, or ask me." |
| A detached terminal ends after: "Hours with nobody attached or typing" | End a closed terminal after: "Hours. Only for terminals kept running." |
| Server sessions per account | Terminals at once, per person |

## 4. The host and folder editors (proposal)

A host has 44 settings in 7 sections. A folder has many of the same ones as a single list, in
another order, some under other names. A folder's sudo password does nothing until a separate
switch, "Fill sudo", is on, and the hosts inside do not show that the folder has one.

- **One editor.** A folder has the same sections, names and order as a host.
- **Basics first:** name, address, sign in, sudo password, jump host. Everything else is under
  "More settings".
- **The value in force is shown**, with where it comes from: "From folder Lab". Typing another
  one makes it the host's own; one button goes back to the folder's.
- **A saved sudo password is used.** Saving one, on a host or a folder, offers it when sudo asks.
  No second switch.
- **Several hosts at once:** pick them with Ctrl/Cmd-click, Shift-click or tick boxes, choose
  Edit, and the same editor opens empty. Only what is changed there is saved, to all of them.

## Tests

The server serves an account that an older version had not allowed. No text in any app asks
for an admin's permission. The browser suite runs with a server where nothing was switched on.
