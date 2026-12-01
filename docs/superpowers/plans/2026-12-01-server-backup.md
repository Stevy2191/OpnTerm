# Server Backup and Restore

**Status:** built on branch `AO_server-backup` (on top of 3.2 tasks 1 and 2), waiting
for the owner's review. Asked for by a contributor on 2026-12-01; not in the phase table.

**Goal:** the self-hosted server backs itself up, on a schedule and on demand, to its
own backup folder (which can be a mounted SMB or NFS share) or to an SFTP server, in a
form that whoever holds the backups can't read; and it can be restored from one file.

**Scope:** the server only (`apps/opnterm-server`, the installer, the admin screen in
the app). Backing up each Mac's local store is a later release (see Future).

## Decisions

1. **What a backup is.** One file, `opnterm-backup-<UTC time>.obak`: a consistent copy
   of the SQLite database (`VACUUM INTO` from a second, read-only connection, so the
   server keeps serving) plus `OPNTERM_SECRET_KEY` (without it, nobody with two-factor
   can sign in after a restore).
2. **Encryption.** A random 256-bit **backup key**, shown to the admin once (13 groups
   of 4 Crockford base32 characters) with a key id. The file is sealed in 1 MiB chunks
   with XChaCha20-Poly1305 (the server's existing AEAD; no new crypto crates). Each
   chunk's nonce is a random per-file prefix, the chunk counter and a last-chunk flag;
   the associated data is the file header, so chunks can't be reordered, dropped, cut
   off or moved between files and the header can't be changed. The server keeps the
   backup key sealed with an HKDF subkey of the server secret ("opnterm backup
   seal"), so scheduled backups run unattended. Whoever has the live server's data
   and `.env` has everything anyway; whoever has only the backups has nothing.
3. **Targets.**
   - *Local:* `/backups` in the container, a bind mount of `OPNTERM_BACKUP_DIR` on the
     host (default `./backups`). SMB/NFS: mount the share on the host and point
     `OPNTERM_BACKUP_DIR` at it (`install.sh --backup-dir`). The container can't mount
     anything itself (read-only, `cap_drop: ALL`) and Rust has no mature, reviewed SMB
     client, so there is no built-in SMB.
   - *SFTP:* `russh` + `russh-sftp` (already used by the app; `ring` backend in the
     server so the static musl build needs no extra toolchain). The server signs in
     with its own Ed25519 key (generated once, sealed like the backup key); the admin
     puts its public key in `authorized_keys`. The host key is pinned by SHA-256
     fingerprint: "Check host key" shows it, saving pins it, a different key stops
     backups with a clear message. No passwords are stored. SCP is not offered.
   - Files are written as `.<name>.partial` and renamed when complete. Pruning keeps
     the newest N and only ever deletes names this server made.
4. **Schedule.** Off, daily or weekly at an hour (UTC; the app also shows the local
   time). The scheduler checks every 30 s; the slot already handled is stored, so a
   server that was down at backup time backs up once when it comes back, and saving
   settings never starts a backup by itself. "Back up now" starts one in the
   background; the app polls the status every 2 s while it runs.
5. **Who can do what.** Admins only. Changing backup settings and creating a backup
   key need the admin's current auth key (the master password, checked in the app
   first), so a stolen access token can't send backups elsewhere or learn a key. Wrong
   keys count toward the account lockout. Status, "Back up now" and "Check host key"
   need only an admin token.
6. **Restore is never over the network.** `opnterm-server restore [--check] [--force]
   <file>`, run with the server stopped (`install.sh --restore <file>` does it all:
   stop, run the restore in the container, put the backup's secret key in `.env`,
   start). The backup is decrypted and verified completely (every chunk, SQLite
   `integrity_check`, schema version) before anything changes; the replaced database
   is kept as `opnterm-server.db.before-restore-<time>`. A secret key that differs from
   `.env` is written to `data/restored-secret-key` (0600) for the installer to move.
7. **Storage.** Server migration 4: one `backup` row (settings and last run as JSON,
   sealed backup key, key id, sealed SFTP key, last scheduled slot, backups listed at
   the last run). The database itself is in the backup, so a restored server keeps its
   backup settings.

## API (admins, `OpnTerm-Api: 1`)

| Endpoint | |
|---|---|
| `GET /v1/admin/backup` | `BackupStatus`: settings, key id, the server's SFTP public key, whether the local folder is writable, running, last run, next run, backups kept |
| `PUT /v1/admin/backup` | `SetBackupRequest {settings, current_auth_key}` |
| `POST /v1/admin/backup/key` | `{current_auth_key}` -> `{key, key_id}` (shown once) |
| `POST /v1/admin/backup/run` | start a backup now |
| `POST /v1/admin/backup/probe` | `{host, port}` -> `{host_key, key_type}` |

## Tests

- `backup::format`: round trips (empty, one chunk, multi-chunk); wrong key, flipped
  byte, cut after a chunk, cut mid-chunk, extra byte, changed header, swapped chunks,
  newer format are all refused; no plaintext in the file.
- `backup::schedule`: daily/weekly slots, file names and their parsing (only our names).
- `backup::restore`: check-only changes nothing; restore, `--force`, old database
  kept, secret file 0600; a damaged backup changes nothing.
- `tests/backup.rs` (real binary): status before setup; admins only; wrong auth key
  refused and nothing saved; validation; back up now, keep N, nothing readable in the
  file, nothing left in the data dir, restore with the CLI into a fresh data dir and
  sign in there with the same data; missing folder reported; a new key opens new
  backups only; probe errors. SFTP against the Docker fixture (`--ignored`): a wrong
  pinned key refuses, then backups and pruning on the SFTP server.
- `tests/account.rs`: the app's own calls (wrong password caught on the device, no
  secrets in any request).
- `deploy/tests/install.bats`: `--backup-dir`, the backup folder, `--restore` (secret
  moved into `.env`, cleanup, failure path), install required first.

## Future (not built)

- **Mac app local-store backups** (owner asked to note this): an encrypted export of
  each workspace's local store on a schedule, to a folder the user picks; restoring
  brings a Local workspace back. Server workspaces already have a full copy on the
  server and on every device.
- Backups to S3-compatible storage; notifying admins by email when a backup fails.
- Restoring from the app is deliberately not planned.

## Questions for the owner

1. OK to add `russh`/`russh-sftp` (ring backend) to the server, or would you rather
   ship local-folder backups only?
2. UTC schedule hours are simple and unambiguous; do you want local-time scheduling?
