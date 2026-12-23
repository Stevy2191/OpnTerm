<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# The server just works: no permissions, and settings that make sense

Draft, 2026-12-23. Waiting for Sean.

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
| Host and folder > Connect from | See the question below |
| Badge on a host that runs on the server | Gone |

Turning an account off (Disable) stays: that is how someone is kept out.

At the update, every account gets the server's features, also one an admin had not allowed.
The release notes say so.

## 2. What stays, for admins

- Users & invites, sign-in rules, account recovery
- Monitoring, Network discovery, and scheduled scans: one switch each for the whole server
- Limits: how many terminals at once, and when a closed one ends
- Push notifications, activity, backups, updates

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

## Tests

The server serves an account that an older version had not allowed. No text in any app asks
for an admin's permission. The browser suite runs with a server where nothing was switched on.
