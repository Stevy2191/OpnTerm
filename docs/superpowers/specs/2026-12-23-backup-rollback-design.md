# Backup and rollback (0.7.1)

Sean, 23 December 2026: "Basically I want it like Unifi rollback feature. If the update
breaks something you can rollback before the update was done."

Going back is a true undo: the version **and** the data are as they were before the update.
What was changed since is set aside, not merged back.

## Server

- `opnterm-server upgrade` backs up first (done, on `main`).
- The updater (`apply-update`) also makes a missing sessions key, after the backup.
- When a new version does not answer within 2 minutes, `apply-update` goes back by itself:
  the web page cannot offer a button on a server that is down. The status says so.
- The helper writes `data/update/rollback` (`{"version","at"}`: the newest pre-update
  backup) after every backup and rollback. The server reports it in `UpdateStatus`; the web
  page shows **Go back to X** only when it is there.
- The button writes `data/update/request` with `{"rollback":"X"}`. The host takes only the
  version of its own newest pre-update backup; nothing else in the request is trusted.
- Every rollback leaves `data/rolled-back` (a random id and the time) in the data it put
  back. Servers from 0.7.1 on tell it to the apps.

## Devices

- A server that went back is noticed by its rollback id, or, for an older server, by a
  revision lower than the device's.
- The app asks once: use the server's data from before the update? Asking matters: a server
  that hands out older data must not be followed silently.
- Yes: a copy of this device's data is saved first, then the account's server workspaces are
  taken from the server anew. Not now: sync waits. Local workspaces are never touched.

## Desktop app

- On the first start of another version, before the database is opened, its data (database,
  settings, highlighting profiles, skins) is copied to `before-update/`; the newest 3 stay.
  This covers every way of updating. If the copy fails, the app starts and Settings says so.
- Settings > General > Updates: **Go back to X** installs the signed release X the way an
  update is installed, and that version puts the copy back at its next start. The data from
  before going back is kept.
- Going back turns off installing updates by themselves; else it would update again.
- The first copy that knows its version is the one the update after 0.7.1 makes.

Android has no rollback: the system refuses an older version over a newer one.
