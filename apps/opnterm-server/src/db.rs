// SPDX-License-Identifier: AGPL-3.0-or-later
//! SQLite schema, migrations and access.

use crate::error::AppError;
use rusqlite::{Connection, OptionalExtension};
use std::path::Path;
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// Migrations, indexed by `PRAGMA user_version` (entry `n` upgrades n -> n+1).
const MIGRATIONS: &[&str] = &[
    "
CREATE TABLE users (
    id TEXT PRIMARY KEY,
    email TEXT UNIQUE NOT NULL,
    auth_hash TEXT NOT NULL,
    kdf_salt BLOB NOT NULL,
    kdf_m INTEGER NOT NULL,
    kdf_t INTEGER NOT NULL,
    kdf_p INTEGER NOT NULL,
    vault_header BLOB NOT NULL,
    totp_secret BLOB,
    totp_enabled INTEGER NOT NULL DEFAULT 0,
    is_admin INTEGER NOT NULL DEFAULT 0,
    created INTEGER NOT NULL,
    disabled INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE recovery_codes (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    code_hash BLOB NOT NULL,
    used INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX recovery_codes_user ON recovery_codes(user_id);
CREATE TABLE sessions (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    device_name TEXT NOT NULL,
    created INTEGER NOT NULL,
    last_used INTEGER NOT NULL
);
CREATE INDEX sessions_user ON sessions(user_id);
CREATE TABLE refresh_tokens (
    token_hash BLOB PRIMARY KEY,
    session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
    used INTEGER NOT NULL DEFAULT 0,
    created INTEGER NOT NULL
);
CREATE INDEX refresh_tokens_session ON refresh_tokens(session_id);
CREATE TABLE invites (
    token_hash BLOB PRIMARY KEY,
    created_by TEXT,
    created INTEGER NOT NULL,
    expires INTEGER NOT NULL,
    used INTEGER NOT NULL DEFAULT 0
);
CREATE TABLE settings (
    key TEXT PRIMARY KEY,
    value TEXT NOT NULL
);
INSERT INTO settings (key, value) VALUES ('registration_open', 'false'), ('require_2fa', 'false');
CREATE TABLE setup (
    token_hash BLOB NOT NULL
);
CREATE TABLE login_attempts (
    key TEXT NOT NULL,
    at INTEGER NOT NULL
);
CREATE INDEX login_attempts_key ON login_attempts(key, at);
CREATE TABLE challenges (
    token_hash BLOB PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    kind TEXT NOT NULL,
    device_name TEXT NOT NULL,
    expires INTEGER NOT NULL,
    used INTEGER NOT NULL DEFAULT 0
);
",
    "
ALTER TABLE users ADD COLUMN totp_pending BLOB;
ALTER TABLE users ADD COLUMN totp_last_step INTEGER;
ALTER TABLE challenges ADD COLUMN failures INTEGER NOT NULL DEFAULT 0;
CREATE TABLE lockouts (
    key TEXT PRIMARY KEY,
    blocks INTEGER NOT NULL,
    until INTEGER NOT NULL
);
CREATE INDEX login_attempts_at ON login_attempts(at);
",
    // 3: encrypted item sync. `deleted` is the client's claim, used only to
    // count live items against the quota.
    "
ALTER TABLE users ADD COLUMN sync_revision INTEGER NOT NULL DEFAULT 0;
CREATE TABLE items (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    version INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    deleted INTEGER NOT NULL DEFAULT 0,
    ciphertext BLOB NOT NULL,
    updated INTEGER NOT NULL,
    PRIMARY KEY (user_id, id)
);
CREATE INDEX items_user_revision ON items(user_id, revision);
",
    // 4: server backups. One row: settings and last run (JSON), the backup
    // key and the SFTP key sealed with a subkey of the server secret.
    "
CREATE TABLE backup (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    settings TEXT,
    key_sealed BLOB,
    key_id TEXT,
    key_created INTEGER,
    ssh_key_sealed BLOB,
    last_run TEXT,
    last_slot INTEGER,
    files TEXT
);
INSERT INTO backup (id) VALUES (1);
",
    // 5: the web client's connection relay: who connected where, when, and
    // how many bytes (never the contents).
    "
CREATE TABLE relay_log (
    id INTEGER PRIMARY KEY,
    user_id TEXT NOT NULL,
    email TEXT NOT NULL,
    client_ip TEXT NOT NULL,
    host TEXT NOT NULL,
    address TEXT NOT NULL DEFAULT '',
    port INTEGER NOT NULL,
    protocol TEXT NOT NULL,
    started INTEGER NOT NULL,
    ended INTEGER,
    bytes_up INTEGER NOT NULL DEFAULT 0,
    bytes_down INTEGER NOT NULL DEFAULT 0,
    outcome TEXT NOT NULL DEFAULT 'open'
);
CREATE INDEX relay_log_started ON relay_log(started);
",
    // 6: server sessions (option 2): who may use them, and a log of what
    // apps handed the server (metadata only, never a credential).
    "
ALTER TABLE users ADD COLUMN server_sessions INTEGER NOT NULL DEFAULT 0;
CREATE TABLE server_sessions_log (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    user_id TEXT NOT NULL,
    email TEXT NOT NULL,
    host TEXT NOT NULL,
    level TEXT NOT NULL,
    event TEXT NOT NULL,
    address TEXT,
    port INTEGER,
    detail TEXT
);
CREATE INDEX server_sessions_log_at ON server_sessions_log(at);
",
    // 7: level 2 of server sessions. A kept credential is the sealed bundle
    // the app sent (only the sessions key opens it); snippet bodies and
    // run output are encrypted with a key derived from the sessions key.
    // Everything hangs off the kept credential, so deleting it (or the
    // account) deletes the rest.
    "
CREATE TABLE stored_credentials (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    host TEXT NOT NULL,
    bundle TEXT NOT NULL,
    key_fp TEXT NOT NULL,
    protocol TEXT NOT NULL,
    address TEXT NOT NULL,
    port INTEGER NOT NULL,
    metrics INTEGER NOT NULL DEFAULT 0,
    created INTEGER NOT NULL,
    updated INTEGER NOT NULL,
    PRIMARY KEY (user_id, host)
);
CREATE TABLE server_tunnels (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    host TEXT NOT NULL,
    to_host TEXT NOT NULL,
    to_port INTEGER NOT NULL,
    port INTEGER NOT NULL UNIQUE,
    published INTEGER NOT NULL DEFAULT 0,
    FOREIGN KEY (user_id, host) REFERENCES stored_credentials(user_id, host)
        ON DELETE CASCADE
);
CREATE INDEX server_tunnels_host ON server_tunnels(user_id, host);
CREATE TABLE scheduled_snippets (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL,
    host TEXT NOT NULL,
    name TEXT NOT NULL,
    body BLOB NOT NULL,
    key_fp TEXT NOT NULL,
    schedule TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    next_run INTEGER,
    created INTEGER NOT NULL,
    FOREIGN KEY (user_id, host) REFERENCES stored_credentials(user_id, host)
        ON DELETE CASCADE
);
CREATE INDEX scheduled_snippets_due ON scheduled_snippets(enabled, next_run);
CREATE TABLE snippet_runs (
    id TEXT PRIMARY KEY,
    schedule_id TEXT NOT NULL REFERENCES scheduled_snippets(id) ON DELETE CASCADE,
    at INTEGER NOT NULL,
    duration_ms INTEGER NOT NULL,
    exit INTEGER,
    error TEXT,
    output BLOB NOT NULL,
    key_fp TEXT NOT NULL,
    truncated INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX snippet_runs_schedule ON snippet_runs(schedule_id, at);
CREATE TABLE metrics_samples (
    user_id TEXT NOT NULL,
    host TEXT NOT NULL,
    at_ms INTEGER NOT NULL,
    sample TEXT NOT NULL,
    FOREIGN KEY (user_id, host) REFERENCES stored_credentials(user_id, host)
        ON DELETE CASCADE
);
CREATE INDEX metrics_samples_host ON metrics_samples(user_id, host, at_ms);
",
    // 8: the server's web page: each person's own sign-in animation (an id,
    // NULL for the admin's default, which is in `settings`).
    "
ALTER TABLE users ADD COLUMN signin_animation TEXT;
",
    // 9: resetting a forgotten password with the personal recovery key: a
    // hash of the account's recovery proof, and the account key sealed by
    // the recovery key (both NULL until the account's client enrolls).
    "
ALTER TABLE users ADD COLUMN recovery_hash BLOB;
ALTER TABLE users ADD COLUMN recovery_sealed BLOB;
",
    // 10: admin account recovery (off until an admin turns it on): the
    // recovery public key, each admin's identity and copy of the private key
    // (sealed to it), each account's escrow, and the requests (an approved
    // one holds the account key sealed by a one-time code until it is used
    // or expires).
    "
ALTER TABLE users ADD COLUMN admin_escrow BLOB;
CREATE TABLE admin_recovery (
    id INTEGER PRIMARY KEY CHECK (id = 1),
    public_key BLOB NOT NULL,
    created_at INTEGER NOT NULL,
    created_by TEXT NOT NULL
);
CREATE TABLE admin_identities (
    user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    public_key BLOB NOT NULL,
    sealed BLOB NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE admin_recovery_grants (
    user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    grant_box BLOB NOT NULL,
    granted_by TEXT NOT NULL,
    created_at INTEGER NOT NULL
);
CREATE TABLE recovery_requests (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    created_at INTEGER NOT NULL,
    state TEXT NOT NULL,
    decided_by TEXT,
    decided_at INTEGER,
    handoff BLOB,
    expires_at INTEGER
);
CREATE INDEX recovery_requests_user ON recovery_requests(user_id);
",
    // 11: network discovery: who may scan, the networks scans found (each
    // owned by the account whose scan found it) and their devices (the
    // inventory's record and the last details seen, as JSON), scheduled
    // scans, and the admin's log of who scanned what.
    "
ALTER TABLE users ADD COLUMN discovery INTEGER NOT NULL DEFAULT 0;
CREATE TABLE discovery_networks (
    id INTEGER PRIMARY KEY,
    owner TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    subnet TEXT NOT NULL,
    gateway_mac TEXT,
    wifi TEXT,
    name TEXT,
    first_seen INTEGER NOT NULL,
    last_seen INTEGER NOT NULL
);
CREATE INDEX discovery_networks_owner ON discovery_networks(owner);
CREATE TABLE discovery_devices (
    network INTEGER NOT NULL REFERENCES discovery_networks(id) ON DELETE CASCADE,
    key TEXT NOT NULL,
    record TEXT NOT NULL,
    detail TEXT NOT NULL,
    PRIMARY KEY (network, key)
);
CREATE TABLE discovery_schedules (
    id TEXT PRIMARY KEY,
    owner TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    targets TEXT NOT NULL,
    ports TEXT,
    every_minutes INTEGER NOT NULL,
    enabled INTEGER NOT NULL,
    next_run INTEGER,
    last_run INTEGER,
    created INTEGER NOT NULL
);
CREATE TABLE discovery_log (
    id INTEGER PRIMARY KEY,
    scan TEXT NOT NULL,
    user_id TEXT NOT NULL,
    email TEXT NOT NULL,
    targets TEXT NOT NULL,
    started INTEGER NOT NULL,
    ended INTEGER,
    found INTEGER NOT NULL DEFAULT 0,
    outcome TEXT NOT NULL,
    scheduled INTEGER NOT NULL
);
",
    // 12: the topology's managed switches (admins add them). `secret` is
    // the community or the SNMPv3 passwords, sealed with the server's
    // switch key; `result` is what the last poll learned, as JSON.
    "
CREATE TABLE discovery_switches (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    address TEXT NOT NULL,
    port INTEGER NOT NULL,
    version TEXT NOT NULL,
    v3_user TEXT,
    auth TEXT,
    privacy TEXT,
    secret BLOB NOT NULL,
    created INTEGER NOT NULL,
    created_by TEXT NOT NULL,
    last_poll INTEGER,
    error TEXT,
    result TEXT
);
",
    // 13: "Remember me" (#78): when a browser session was remembered
    // (NULL: its cookie ends when the browser closes). The period is the
    // admin's setting at the time of each resume, so lowering it shortens
    // browsers already remembered too.
    "
ALTER TABLE sessions ADD COLUMN remember_from INTEGER;
",
    // 14: user names (sign in with the user name or the email; accounts
    // from before get one from their email when the server opens the
    // database, `fill_usernames`), and accounts the installer made that
    // wait for their first sign-in (`pending_until`: when the temporary
    // password stops working; NULL for every other account).
    "
ALTER TABLE users ADD COLUMN username TEXT;
ALTER TABLE users ADD COLUMN pending_until INTEGER;
CREATE UNIQUE INDEX users_username ON users(username);
",
    // 15: sign-in passkeys (#70). `public_key` is the passkey's COSE key;
    // `sign_count` its last signature counter. A challenge is kept by the
    // hash of its random bytes, single use: `user_id` is NULL for a
    // sign-in (no account is named) and the account for a new passkey.
    "
CREATE TABLE passkeys (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    credential_id BLOB UNIQUE NOT NULL,
    public_key BLOB NOT NULL,
    sign_count INTEGER NOT NULL,
    name TEXT NOT NULL,
    created INTEGER NOT NULL,
    last_used INTEGER
);
CREATE INDEX passkeys_user ON passkeys(user_id);
CREATE TABLE webauthn_challenges (
    challenge_hash BLOB PRIMARY KEY,
    kind TEXT NOT NULL,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    expires INTEGER NOT NULL
);
",
    // 16: passkey unlock on a device (#91). `secret` is the server's part
    // of a key whose other part only that device keeps; a sign-in with
    // `passkey_id` (or that passkey's answer to a challenge, when locked)
    // releases it. Removing the passkey removes it.
    "
CREATE TABLE device_unlocks (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    passkey_id TEXT NOT NULL REFERENCES passkeys(id) ON DELETE CASCADE,
    secret BLOB NOT NULL,
    created INTEGER NOT NULL,
    last_used INTEGER
);
CREATE INDEX device_unlocks_user ON device_unlocks(user_id);
CREATE INDEX device_unlocks_passkey ON device_unlocks(passkey_id);
",
    // 17: unlock with the account (opt-in). `sealed` is the vault keys the
    // client sealed under `part`; `part` is kept sealed under the sessions
    // key (`key_fp`), so the database alone opens nothing. Any passkey
    // sign-in to the account (or a passkey's answer when locked) releases
    // both.
    "
CREATE TABLE account_unlocks (
    id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    part BLOB NOT NULL,
    sealed BLOB NOT NULL,
    key_fp TEXT NOT NULL,
    created INTEGER NOT NULL,
    last_used INTEGER
);
",
    // Failed sign-ins for the status card, kept a day. `user_id` is NULL
    // for a name with no account. Separate from `login_attempts`, which a
    // lockout or a good sign-in empties.
    "
CREATE TABLE sign_in_failures (
    at INTEGER NOT NULL,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE
);
CREATE INDEX sign_in_failures_at ON sign_in_failures(at);
",
    // Run history (#108): entries each account's devices sealed with the
    // account key. `at` is when the run started (Unix ms), `stored` when
    // the server last took it (Unix s).
    "
CREATE TABLE run_history (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    id TEXT NOT NULL,
    at INTEGER NOT NULL,
    size INTEGER NOT NULL,
    ciphertext BLOB NOT NULL,
    stored INTEGER NOT NULL,
    PRIMARY KEY (user_id, id)
);
CREATE INDEX run_history_user_at ON run_history(user_id, at, id);
CREATE INDEX run_history_at ON run_history(at);
",
    // Notifications (#111): each user's log of notices (30 days, 200 at
    // most), `pushed` once the pusher dealt with it, and their own push
    // choices. The admin's ntfy settings are in `settings` (the secret
    // sealed with the server's key).
    "
CREATE TABLE notices (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    at INTEGER NOT NULL,
    kind TEXT NOT NULL,
    title TEXT NOT NULL,
    host TEXT,
    host_id TEXT,
    link TEXT,
    pushed INTEGER NOT NULL DEFAULT 0
);
CREATE INDEX notices_user_at ON notices(user_id, at);
CREATE INDEX notices_unpushed ON notices(pushed) WHERE pushed = 0;
CREATE TABLE notify_settings (
    user_id TEXT PRIMARY KEY REFERENCES users(id) ON DELETE CASCADE,
    topic TEXT NOT NULL,
    kinds TEXT NOT NULL,
    private INTEGER NOT NULL DEFAULT 0,
    unified_push TEXT
);
",
    // Approvals (#110). Every account may now have an identity in
    // `admin_identities` (the name stays). Rules are kept in plain text (the
    // body is the proto `Rule` as JSON); a request's details are sealed on
    // the asking device (`sealed`, its key in `own` and `approval_boxes`), so
    // the server sees who asked, the rule, the kind, the times, the votes and
    // the outcome. A box row lets its person read the request; `voter` says
    // whether they may vote on it (decided from the rule when it was asked).
    // `use_by` is when an approved request no longer lets the action run;
    // `bound` is a hash of what a held scheduled run would do. `approval_held`
    // is the rules the apps matched for a host. Times in Unix ms.
    "
CREATE TABLE approval_rules (
    id TEXT PRIMARY KEY,
    owner TEXT REFERENCES users(id) ON DELETE CASCADE,
    ord INTEGER NOT NULL,
    body TEXT NOT NULL,
    updated INTEGER NOT NULL
);
CREATE INDEX approval_rules_owner ON approval_rules(owner, ord);
CREATE TABLE approval_requests (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    session_id TEXT,
    device_name TEXT NOT NULL,
    rule_id TEXT NOT NULL,
    rule_name TEXT NOT NULL,
    kind TEXT NOT NULL,
    risky INTEGER NOT NULL DEFAULT 0,
    host TEXT,
    sealed BLOB NOT NULL,
    own BLOB,
    asked_at INTEGER NOT NULL,
    expires_at INTEGER NOT NULL,
    count INTEGER NOT NULL,
    self_ok INTEGER NOT NULL DEFAULT 0,
    other_device INTEGER NOT NULL DEFAULT 0,
    state TEXT NOT NULL,
    updated INTEGER NOT NULL,
    by_server INTEGER NOT NULL DEFAULT 0,
    schedule_id TEXT,
    approved_at INTEGER,
    use_by INTEGER,
    bound TEXT
);
CREATE INDEX approval_requests_user ON approval_requests(user_id, updated);
CREATE INDEX approval_requests_updated ON approval_requests(updated);
CREATE INDEX approval_requests_state ON approval_requests(state, expires_at);
CREATE TABLE approval_boxes (
    request_id TEXT NOT NULL REFERENCES approval_requests(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    key BLOB,
    voter INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (request_id, user_id)
);
CREATE INDEX approval_boxes_user ON approval_boxes(user_id);
CREATE TABLE approval_votes (
    request_id TEXT NOT NULL REFERENCES approval_requests(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    session_id TEXT,
    device_name TEXT NOT NULL,
    yes INTEGER NOT NULL,
    reason TEXT,
    at INTEGER NOT NULL,
    PRIMARY KEY (request_id, user_id)
);
CREATE TABLE approvals_log (
    id INTEGER PRIMARY KEY,
    at INTEGER NOT NULL,
    user_id TEXT NOT NULL,
    email TEXT NOT NULL,
    event TEXT NOT NULL,
    detail TEXT
);
CREATE INDEX approvals_log_at ON approvals_log(at);
CREATE TABLE approval_held (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    host TEXT NOT NULL,
    rules TEXT NOT NULL,
    PRIMARY KEY (user_id, host)
);
",
    // Mounts and filesystem types the host's disk alerts skip (#127): a
    // JSON list of strings; NULL is none (kept before the setting, or from
    // an app that does not send it).
    "
ALTER TABLE stored_credentials ADD COLUMN ignore_mounts TEXT;
",
    // The rest of a host's Monitoring settings (page 3 of the layout
    // redesign). All NULL until an app sends them: container alerts on, no
    // main mount, no watched paths, a status check every 60 s.
    // `watch_paths` is a JSON list; `status_secs` 0 is off.
    "
ALTER TABLE stored_credentials ADD COLUMN containers INTEGER;
ALTER TABLE stored_credentials ADD COLUMN main_mount TEXT;
ALTER TABLE stored_credentials ADD COLUMN watch_paths TEXT;
ALTER TABLE stored_credentials ADD COLUMN status_secs INTEGER;
",
    // Scheduled job alerts (page 6): the server also checks the host for
    // failed cron jobs and timers. NULL until an app sends it: off.
    "
ALTER TABLE stored_credentials ADD COLUMN job_alerts INTEGER;
",
    // Server workspaces with keys of their own (#131). `sealed` is the
    // workspace's key sealed to the sessions key `sealed_to` names. An
    // item's `seal`: 0 before the move (no workspace known), 1 the account
    // key, 2 its workspace's key. `hub_moved`: when every workspace of the
    // account had moved.
    "
CREATE TABLE workspaces (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    state TEXT NOT NULL,
    key_fp TEXT NOT NULL,
    sealed TEXT NOT NULL,
    sealed_to TEXT NOT NULL,
    created INTEGER NOT NULL,
    moved_at INTEGER,
    PRIMARY KEY (user_id, id)
);
ALTER TABLE items ADD COLUMN workspace BLOB;
ALTER TABLE items ADD COLUMN seal INTEGER NOT NULL DEFAULT 0;
CREATE INDEX items_user_workspace ON items(user_id, workspace, seal);
ALTER TABLE users ADD COLUMN hub_moved INTEGER;
",
    // 26: tunnels, schedules and metrics no longer hang off a kept
    // credential, only off the account. A schedule runs a snippet of the
    // workspace (`crate::hub::link` finds the old ones'); `off_reason` says
    // why the server turned it off. SQLite can't drop a foreign key, so the
    // tables are made again; the runs are put aside first, or they would go
    // with the schedules.
    "
CREATE TABLE snippet_runs_keep AS SELECT * FROM snippet_runs;
DROP TABLE snippet_runs;
CREATE TABLE scheduled_snippets_new (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    host TEXT NOT NULL,
    snippet BLOB,
    name TEXT NOT NULL,
    body BLOB NOT NULL,
    key_fp TEXT NOT NULL,
    schedule TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    next_run INTEGER,
    created INTEGER NOT NULL,
    off_reason TEXT
);
INSERT INTO scheduled_snippets_new
    (id, user_id, host, name, body, key_fp, schedule, enabled, next_run, created)
    SELECT id, user_id, host, name, body, key_fp, schedule, enabled, next_run, created
    FROM scheduled_snippets;
DROP TABLE scheduled_snippets;
ALTER TABLE scheduled_snippets_new RENAME TO scheduled_snippets;
CREATE INDEX scheduled_snippets_due ON scheduled_snippets(enabled, next_run);
CREATE TABLE snippet_runs (
    id TEXT PRIMARY KEY,
    schedule_id TEXT NOT NULL REFERENCES scheduled_snippets(id) ON DELETE CASCADE,
    at INTEGER NOT NULL,
    duration_ms INTEGER NOT NULL,
    exit INTEGER,
    error TEXT,
    output BLOB NOT NULL,
    key_fp TEXT NOT NULL,
    truncated INTEGER NOT NULL DEFAULT 0
);
INSERT INTO snippet_runs
    (id, schedule_id, at, duration_ms, exit, error, output, key_fp, truncated)
    SELECT id, schedule_id, at, duration_ms, exit, error, output, key_fp, truncated
    FROM snippet_runs_keep;
DROP TABLE snippet_runs_keep;
CREATE INDEX snippet_runs_schedule ON snippet_runs(schedule_id, at);
CREATE TABLE server_tunnels_new (
    id TEXT PRIMARY KEY,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    host TEXT NOT NULL,
    to_host TEXT NOT NULL,
    to_port INTEGER NOT NULL,
    port INTEGER NOT NULL UNIQUE,
    published INTEGER NOT NULL DEFAULT 0
);
INSERT INTO server_tunnels_new (id, user_id, host, to_host, to_port, port, published)
    SELECT id, user_id, host, to_host, to_port, port, published FROM server_tunnels;
DROP TABLE server_tunnels;
ALTER TABLE server_tunnels_new RENAME TO server_tunnels;
CREATE INDEX server_tunnels_host ON server_tunnels(user_id, host);
CREATE TABLE metrics_samples_new (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    host TEXT NOT NULL,
    at_ms INTEGER NOT NULL,
    sample TEXT NOT NULL
);
INSERT INTO metrics_samples_new (user_id, host, at_ms, sample)
    SELECT user_id, host, at_ms, sample FROM metrics_samples;
DROP TABLE metrics_samples;
ALTER TABLE metrics_samples_new RENAME TO metrics_samples;
CREATE INDEX metrics_samples_host ON metrics_samples(user_id, host, at_ms);
",
    // 27: the server keeps no credentials apart from the workspaces any
    // more, and has one switch for server sessions. A server with only the
    // level that kept them on goes on running its tunnels and checks.
    "
DROP TABLE stored_credentials;
INSERT OR REPLACE INTO settings (key, value)
    SELECT 'server_sessions_per_session', 'true' FROM settings
    WHERE key = 'server_sessions_stored' AND value = 'true';
DELETE FROM settings WHERE key = 'server_sessions_stored';
",
    // 28: shared workspaces (#131, piece 2). A shared workspace belongs to
    // no account: its items, revisions and sealed key are its own. An
    // invitation to a name nobody has is kept too (`user_id` NULL), so its
    // sender can't tell. `workspace_gone` tells a former member's devices
    // to drop their copy.
    "
CREATE TABLE shared_workspaces (
    id BLOB PRIMARY KEY,
    revision INTEGER NOT NULL,
    key_fp TEXT NOT NULL,
    sealed TEXT NOT NULL,
    sealed_to TEXT NOT NULL,
    created INTEGER NOT NULL
);
CREATE TABLE shared_items (
    workspace BLOB NOT NULL REFERENCES shared_workspaces(id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    version INTEGER NOT NULL,
    revision INTEGER NOT NULL,
    deleted INTEGER NOT NULL DEFAULT 0,
    ciphertext BLOB NOT NULL,
    updated INTEGER NOT NULL,
    updated_by TEXT NOT NULL,
    PRIMARY KEY (workspace, id)
);
CREATE INDEX shared_items_revision ON shared_items(workspace, revision);
CREATE TABLE workspace_members (
    workspace BLOB NOT NULL REFERENCES shared_workspaces(id) ON DELETE CASCADE,
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    joined INTEGER NOT NULL,
    PRIMARY KEY (workspace, user_id)
);
CREATE INDEX workspace_members_user ON workspace_members(user_id);
CREATE TABLE workspace_invites (
    id TEXT PRIMARY KEY,
    workspace BLOB NOT NULL REFERENCES shared_workspaces(id) ON DELETE CASCADE,
    name TEXT NOT NULL,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    role TEXT NOT NULL,
    invited_by TEXT NOT NULL,
    at INTEGER NOT NULL,
    UNIQUE (workspace, name)
);
CREATE INDEX workspace_invites_user ON workspace_invites(user_id);
CREATE TABLE workspace_gone (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    workspace BLOB NOT NULL,
    why TEXT NOT NULL,
    at INTEGER NOT NULL,
    PRIMARY KEY (user_id, workspace)
);
CREATE TABLE workspace_log (
    id INTEGER PRIMARY KEY,
    workspace BLOB NOT NULL REFERENCES shared_workspaces(id) ON DELETE CASCADE,
    at INTEGER NOT NULL,
    by_name TEXT NOT NULL,
    event TEXT NOT NULL,
    detail TEXT
);
CREATE INDEX workspace_log_workspace ON workspace_log(workspace, id);
",
    // 29: tunnels, schedules and metrics belong to an account or to a shared
    // workspace; `whose` names either (`sessions::whose`). A schedule keeps
    // who made it, to ask for approvals. `muted`: this member gets no
    // notices of the workspace's work. The tables are made again for the
    // nullable `user_id`, with the runs put aside as in 26.
    "
ALTER TABLE workspace_members ADD COLUMN muted INTEGER NOT NULL DEFAULT 0;
CREATE TABLE snippet_runs_keep AS SELECT * FROM snippet_runs;
DROP TABLE snippet_runs;
CREATE TABLE scheduled_snippets_new (
    id TEXT PRIMARY KEY,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    workspace BLOB REFERENCES shared_workspaces(id) ON DELETE CASCADE,
    whose TEXT NOT NULL GENERATED ALWAYS AS
        (COALESCE(user_id, 'ws:' || lower(hex(workspace)))) VIRTUAL,
    made_by TEXT REFERENCES users(id) ON DELETE SET NULL,
    host TEXT NOT NULL,
    snippet BLOB,
    name TEXT NOT NULL,
    body BLOB NOT NULL,
    key_fp TEXT NOT NULL,
    schedule TEXT NOT NULL,
    enabled INTEGER NOT NULL,
    next_run INTEGER,
    created INTEGER NOT NULL,
    off_reason TEXT,
    CHECK ((user_id IS NULL) != (workspace IS NULL))
);
INSERT INTO scheduled_snippets_new
    (id, user_id, made_by, host, snippet, name, body, key_fp, schedule, enabled, next_run,
     created, off_reason)
    SELECT id, user_id, user_id, host, snippet, name, body, key_fp, schedule, enabled, next_run,
           created, off_reason
    FROM scheduled_snippets;
DROP TABLE scheduled_snippets;
ALTER TABLE scheduled_snippets_new RENAME TO scheduled_snippets;
CREATE INDEX scheduled_snippets_due ON scheduled_snippets(enabled, next_run);
CREATE INDEX scheduled_snippets_whose ON scheduled_snippets(whose);
CREATE TABLE snippet_runs (
    id TEXT PRIMARY KEY,
    schedule_id TEXT NOT NULL REFERENCES scheduled_snippets(id) ON DELETE CASCADE,
    at INTEGER NOT NULL,
    duration_ms INTEGER NOT NULL,
    exit INTEGER,
    error TEXT,
    output BLOB NOT NULL,
    key_fp TEXT NOT NULL,
    truncated INTEGER NOT NULL DEFAULT 0
);
INSERT INTO snippet_runs
    (id, schedule_id, at, duration_ms, exit, error, output, key_fp, truncated)
    SELECT id, schedule_id, at, duration_ms, exit, error, output, key_fp, truncated
    FROM snippet_runs_keep;
DROP TABLE snippet_runs_keep;
CREATE INDEX snippet_runs_schedule ON snippet_runs(schedule_id, at);
CREATE TABLE server_tunnels_new (
    id TEXT PRIMARY KEY,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    workspace BLOB REFERENCES shared_workspaces(id) ON DELETE CASCADE,
    whose TEXT NOT NULL GENERATED ALWAYS AS
        (COALESCE(user_id, 'ws:' || lower(hex(workspace)))) VIRTUAL,
    host TEXT NOT NULL,
    to_host TEXT NOT NULL,
    to_port INTEGER NOT NULL,
    port INTEGER NOT NULL UNIQUE,
    published INTEGER NOT NULL DEFAULT 0,
    CHECK ((user_id IS NULL) != (workspace IS NULL))
);
INSERT INTO server_tunnels_new (id, user_id, host, to_host, to_port, port, published)
    SELECT id, user_id, host, to_host, to_port, port, published FROM server_tunnels;
DROP TABLE server_tunnels;
ALTER TABLE server_tunnels_new RENAME TO server_tunnels;
CREATE INDEX server_tunnels_host ON server_tunnels(whose, host);
CREATE TABLE metrics_samples_new (
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    workspace BLOB REFERENCES shared_workspaces(id) ON DELETE CASCADE,
    whose TEXT NOT NULL GENERATED ALWAYS AS
        (COALESCE(user_id, 'ws:' || lower(hex(workspace)))) VIRTUAL,
    host TEXT NOT NULL,
    at_ms INTEGER NOT NULL,
    sample TEXT NOT NULL,
    CHECK ((user_id IS NULL) != (workspace IS NULL))
);
INSERT INTO metrics_samples_new (user_id, host, at_ms, sample)
    SELECT user_id, host, at_ms, sample FROM metrics_samples;
DROP TABLE metrics_samples;
ALTER TABLE metrics_samples_new RENAME TO metrics_samples;
CREATE INDEX metrics_samples_host ON metrics_samples(whose, host, at_ms);
",
    // 30: one host shared with someone (`shared::guests`). The host is of an
    // account's own workspace or of a shared one, as in 29. `id` is what the
    // host is called in the other person's guest workspace, a shared
    // workspace only the server changes (`guest`: whose). To a name nobody
    // has it is kept too (`to_user` NULL).
    "
ALTER TABLE shared_workspaces ADD COLUMN guest TEXT REFERENCES users(id) ON DELETE CASCADE;
CREATE UNIQUE INDEX shared_workspaces_guest ON shared_workspaces(guest) WHERE guest IS NOT NULL;
CREATE TABLE host_shares (
    id BLOB PRIMARY KEY,
    user_id TEXT REFERENCES users(id) ON DELETE CASCADE,
    workspace BLOB REFERENCES shared_workspaces(id) ON DELETE CASCADE,
    host BLOB NOT NULL,
    name TEXT NOT NULL,
    to_user TEXT REFERENCES users(id) ON DELETE CASCADE,
    by_user TEXT NOT NULL,
    at INTEGER NOT NULL,
    accepted INTEGER NOT NULL DEFAULT 0,
    CHECK ((user_id IS NULL) != (workspace IS NULL))
);
CREATE INDEX host_shares_host ON host_shares(host);
CREATE INDEX host_shares_to ON host_shares(to_user);
",
];

/// The newest schema version this server knows.
pub fn supported_version() -> u32 {
    MIGRATIONS.len() as u32
}

#[derive(Debug)]
pub enum DbError {
    NewerFormat { found: u32, supported: u32 },
    Io(std::io::Error),
    Sqlite(rusqlite::Error),
}

impl std::fmt::Display for DbError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NewerFormat { found, supported } => write!(
                f,
                "the database was written by a newer opnterm-server (schema version {found}, \
                 this server supports up to {supported}); refusing to start. Upgrade the server."
            ),
            Self::Io(e) => write!(f, "{e}"),
            Self::Sqlite(e) => write!(f, "{e}"),
        }
    }
}

impl From<rusqlite::Error> for DbError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sqlite(e)
    }
}

impl From<std::io::Error> for DbError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

fn check_version(version: u32) -> Result<(), DbError> {
    let supported = MIGRATIONS.len() as u32;
    if version > supported {
        return Err(DbError::NewerFormat {
            found: version,
            supported,
        });
    }
    Ok(())
}

/// `PRAGMA user_version` read straight from the database file header (bytes
/// 60..64, big-endian), so checking a newer database writes nothing: opening a
/// WAL database through SQLite, even read-only, creates -wal/-shm files. A
/// file shorter than the header (e.g. empty) counts as version 0. `migrate`
/// checks the version again through SQLite before changing anything.
pub(crate) fn file_user_version(path: &Path) -> std::io::Result<u32> {
    use std::io::Read;
    let mut header = [0u8; 100];
    let mut f = std::fs::File::open(path)?;
    match f.read_exact(&mut header) {
        Ok(()) => {}
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => return Ok(0),
        Err(e) => return Err(e),
    }
    let version = u32::from_be_bytes(header[60..64].try_into().expect("4 bytes"));
    Ok(version)
}

/// Create the data dir (0700) and open or create the database (0600). A
/// database from a newer server is refused before anything is written.
pub fn open(data_dir: &Path, path: &Path) -> Result<Connection, DbError> {
    std::fs::create_dir_all(data_dir)?;
    restrict(data_dir, 0o700)?;
    if path.exists() {
        check_version(file_user_version(path)?)?;
    } else {
        create_private_file(path)?;
    }
    restrict(path, 0o600)?;
    let mut conn = Connection::open(path)?;
    conn.busy_timeout(Duration::from_secs(5))?;
    conn.pragma_update(None, "journal_mode", "WAL")?;
    conn.pragma_update(None, "foreign_keys", "ON")?;
    migrate(&mut conn)?;
    fill_usernames(&conn)?;
    Ok(conn)
}

/// Gives every account without a user name one, from its email
/// ([`opnterm_proto::username_from_email`]), made unique with a number.
fn fill_usernames(conn: &Connection) -> Result<(), DbError> {
    let mut st =
        conn.prepare("SELECT id, email FROM users WHERE username IS NULL ORDER BY created")?;
    let missing: Vec<(String, String)> = st
        .query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<Result<_, _>>()?;
    for (id, email) in missing {
        let name = free_username(conn, &opnterm_proto::username_from_email(&email))?;
        conn.execute(
            "UPDATE users SET username = ?2 WHERE id = ?1",
            rusqlite::params![id, name],
        )?;
    }
    Ok(())
}

/// `base` if no account has it, else `base2`, `base3`, ... (cut so it
/// stays within [`opnterm_proto::USERNAME_MAX`]).
pub fn free_username(conn: &Connection, base: &str) -> Result<String, rusqlite::Error> {
    let taken = |name: &str| -> Result<bool, rusqlite::Error> {
        Ok(conn
            .query_row(
                "SELECT 1 FROM users WHERE username = ?1",
                [name],
                |_| Ok(()),
            )
            .optional()?
            .is_some())
    };
    if !taken(base)? {
        return Ok(base.to_string());
    }
    for n in 2u32.. {
        let suffix = n.to_string();
        let keep = opnterm_proto::USERNAME_MAX - suffix.len();
        let head: String = base.chars().take(keep).collect();
        let name = format!("{head}{suffix}");
        if !taken(&name)? {
            return Ok(name);
        }
    }
    unreachable!("u32 user names run out")
}

fn migrate(conn: &mut Connection) -> Result<(), DbError> {
    let version: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
    check_version(version)?;
    for (i, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
        let tx = conn.transaction()?;
        tx.execute_batch(sql)?;
        tx.pragma_update(None, "user_version", i as u32 + 1)?;
        tx.commit()?;
    }
    Ok(())
}

#[cfg(unix)]
fn create_private_file(path: &Path) -> std::io::Result<()> {
    use std::os::unix::fs::OpenOptionsExt;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .map(drop)
}

#[cfg(not(unix))]
fn create_private_file(path: &Path) -> std::io::Result<()> {
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)
        .map(drop)
}

#[cfg(unix)]
fn restrict(path: &Path, mode: u32) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

#[cfg(not(unix))]
fn restrict(_path: &Path, _mode: u32) -> std::io::Result<()> {
    Ok(())
}

/// Shared connection; every call runs on the blocking pool.
#[derive(Clone)]
pub struct Db(Arc<Mutex<Connection>>);

impl Db {
    pub fn new(conn: Connection) -> Db {
        Db(Arc::new(Mutex::new(conn)))
    }

    pub async fn call<R, F>(&self, f: F) -> Result<R, AppError>
    where
        R: Send + 'static,
        F: FnOnce(&mut Connection) -> Result<R, AppError> + Send + 'static,
    {
        let db = self.0.clone();
        tokio::task::spawn_blocking(move || {
            let mut conn = db.lock().unwrap_or_else(|p| p.into_inner());
            f(&mut conn)
        })
        .await
        .map_err(AppError::internal)?
    }

    /// Fold the WAL into the main file (on shutdown).
    pub fn checkpoint(&self) {
        let conn = self.0.lock().unwrap_or_else(|p| p.into_inner());
        if let Err(e) = conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(())) {
            tracing::warn!("WAL checkpoint failed: {e}");
        }
    }
}

/// A yes/no setting that is on until an admin turns it off.
pub fn get_setting_or(conn: &Connection, key: &str, default: bool) -> Result<bool, AppError> {
    let v: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()?;
    Ok(v.map_or(default, |v| v == "true"))
}

pub fn get_setting(conn: &Connection, key: &str) -> Result<bool, AppError> {
    let v: Option<String> = conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .map(Some)
        .or_else(|e| match e {
            rusqlite::Error::QueryReturnedNoRows => Ok(None),
            e => Err(e),
        })?;
    Ok(v.as_deref() == Some("true"))
}

/// A setting kept as text (`None` when it was never set).
pub fn get_text_setting(conn: &Connection, key: &str) -> Result<Option<String>, AppError> {
    Ok(conn
        .query_row("SELECT value FROM settings WHERE key = ?1", [key], |r| {
            r.get(0)
        })
        .optional()?)
}

pub fn user_count(conn: &Connection) -> Result<i64, AppError> {
    Ok(conn.query_row("SELECT COUNT(*) FROM users", [], |r| r.get(0))?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fresh_db_has_schema_and_defaults() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.db");
        let c = open(dir.path(), &path).unwrap();
        let v: u32 = c
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v as usize, MIGRATIONS.len());
        for col in [
            "totp_pending",
            "totp_last_step",
            "sync_revision",
            "server_sessions",
        ] {
            c.prepare(&format!("SELECT {col} FROM users")).unwrap();
        }
        c.prepare("SELECT failures FROM challenges").unwrap();
        c.prepare("SELECT key, blocks, until FROM lockouts")
            .unwrap();
        c.prepare("SELECT id, user_id, host, address, port, outcome, bytes_up FROM relay_log")
            .unwrap();
        c.prepare("SELECT user_id, id, version, revision, deleted, ciphertext, updated FROM items")
            .unwrap();
        c.prepare("SELECT at, user_id, email, host, level, event, address, port, detail FROM server_sessions_log")
            .unwrap();
        let n: i64 = c
            .query_row(
                "SELECT COUNT(*) FROM backup WHERE settings IS NULL",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 1);
        assert!(!get_setting(&c, "registration_open").unwrap());
        assert!(!get_setting(&c, "require_2fa").unwrap());
        assert!(!get_setting(&c, "missing").unwrap());
        assert_eq!(user_count(&c).unwrap(), 0);
        drop(c);
        // Reopen is a no-op migration.
        open(dir.path(), &path).unwrap();
    }

    #[test]
    fn newer_version_refused_without_writing() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.db");
        {
            let c = Connection::open(&path).unwrap();
            c.pragma_update(None, "user_version", 99).unwrap();
            assert!(
                MIGRATIONS.len() < 99,
                "raise this to a version past the newest"
            );
        }
        let before = std::fs::read(&path).unwrap();
        let e = open(dir.path(), &path).err().unwrap();
        assert!(
            matches!(e, DbError::NewerFormat { found: 99, supported } if supported as usize == MIGRATIONS.len()),
            "{e}"
        );
        assert!(e.to_string().contains("newer"));
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert!(!dir.path().join("x.db-wal").exists());
    }

    #[test]
    fn newer_wal_db_refused_without_any_file_change() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.db");
        {
            let c = Connection::open(&path).unwrap();
            c.pragma_update(None, "journal_mode", "WAL").unwrap();
            c.execute_batch("CREATE TABLE t (x); INSERT INTO t VALUES (1);")
                .unwrap();
            c.pragma_update(None, "user_version", 99).unwrap();
        } // last connection closed: WAL checkpointed, -wal/-shm removed
        let wal = dir.path().join("x.db-wal");
        let shm = dir.path().join("x.db-shm");
        assert!(!wal.exists() && !shm.exists());
        let before = std::fs::read(&path).unwrap();
        assert_eq!(before[18], 2, "file is in WAL mode");
        let mtime = std::fs::metadata(&path).unwrap().modified().unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        let e = open(dir.path(), &path).err().unwrap();
        assert!(matches!(e, DbError::NewerFormat { found: 99, .. }), "{e}");
        assert!(!wal.exists(), "-wal created");
        assert!(!shm.exists(), "-shm created");
        assert_eq!(std::fs::read(&path).unwrap(), before);
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), mtime);
    }

    #[test]
    fn v1_database_migrates_to_v2_keeping_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.db");
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(MIGRATIONS[0]).unwrap();
            c.pragma_update(None, "user_version", 1).unwrap();
            c.execute(
                "INSERT INTO users (id, email, auth_hash, kdf_salt, kdf_m, kdf_t, kdf_p,
                                    vault_header, created)
                 VALUES ('u', 'a@b.c', 'h', x'00', 8, 1, 1, x'01', 1)",
                [],
            )
            .unwrap();
        }
        let c = open(dir.path(), &path).unwrap();
        let v: u32 = c
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v as usize, MIGRATIONS.len());
        let (email, pending, step): (String, Option<Vec<u8>>, Option<i64>) = c
            .query_row(
                "SELECT email, totp_pending, totp_last_step FROM users",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((email.as_str(), pending, step), ("a@b.c", None, None));
    }

    #[test]
    fn v2_database_migrates_to_current_keeping_data() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.db");
        {
            let c = Connection::open(&path).unwrap();
            c.execute_batch(MIGRATIONS[0]).unwrap();
            c.execute_batch(MIGRATIONS[1]).unwrap();
            c.pragma_update(None, "user_version", 2).unwrap();
            c.execute(
                "INSERT INTO users (id, email, auth_hash, kdf_salt, kdf_m, kdf_t, kdf_p,
                                    vault_header, created, totp_last_step)
                 VALUES ('u', 'a@b.c', 'h', x'00', 8, 1, 1, x'01', 1, 77)",
                [],
            )
            .unwrap();
        }
        let c = open(dir.path(), &path).unwrap();
        let v: u32 = c
            .pragma_query_value(None, "user_version", |r| r.get(0))
            .unwrap();
        assert_eq!(v as usize, MIGRATIONS.len());
        let (email, step, rev): (String, i64, i64) = c
            .query_row(
                "SELECT email, totp_last_step, sync_revision FROM users",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .unwrap();
        assert_eq!((email.as_str(), step, rev), ("a@b.c", 77, 0));
        let n: i64 = c
            .query_row("SELECT COUNT(*) FROM items", [], |r| r.get(0))
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn header_version_of_empty_or_short_file_is_zero() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("x.db");
        std::fs::write(&path, b"").unwrap();
        assert_eq!(file_user_version(&path).unwrap(), 0);
        // A zero-length file (e.g. left by a crash right after creation) opens.
        open(dir.path(), &path).unwrap();
    }
}
