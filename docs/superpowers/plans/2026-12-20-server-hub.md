<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# The Server Becomes the Hub (#131, piece 1) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Each server workspace gets its own key that the server holds too. After one unlock, the server runs tunnels, Dashboard checks, scheduled snippets and server sessions from the workspace's own hosts and credentials. Level 1 and level 2 go away.

**Architecture:** `opnterm-vault` gets a per-workspace key and an item AAD that names the workspace. The apps keep that key as an account-sealed sync item (`workspace_key`). They seal it to the server's sessions key and register it in a new `workspaces` table. The server opens a workspace's items in memory only. It resolves hosts with the same `opnterm-core` code the apps use. Then it builds the `server_sessions::Target` that `sessions::connect` already takes, so the code that connects stays as it is.

**Tech Stack:** Rust, rusqlite (server), axum, XChaCha20-Poly1305 + X25519 + HKDF-SHA256 (existing crates), GPUI (desktop), Leptos/wasm (web), uniffi + Compose (Android).

**Spec:** `docs/superpowers/specs/2026-12-20-server-hub-design.md`. Its section "Settled after the builder check" is binding. Where it and an earlier section differ, it wins.

## Global Constraints

- Follow `CLAUDE.md`. Commit on `main` as Stevy2191, with conventional messages and no Claude trailers. Leave untracked files that are not yours alone, because another builder works in the same tree.
- SPDX header on every new source file. Use `// SPDX-License-Identifier: AGPL-3.0-or-later` in `apps/opnterm-server` and `# SPDX-License-Identifier: AGPL-3.0-or-later` in `deploy/`. Use GPL-3.0-or-later everywhere else.
- **No new dependencies.** Everything here uses crates the workspace already has (`chacha20poly1305`, `hkdf`, `sha2`, `curve25519-dalek` through `opnterm-proto`'s `seal` feature, `uuid` v5). If a task seems to need one, stop and ask Sean.
- Before each push run `cargo fmt --check`, `cargo clippy --workspace --all-targets --features gpui_platform/runtime_shaders -- -D warnings` and `cargo test --workspace --features gpui_platform/runtime_shaders`. Web changes also need `cargo clippy -p opnterm-web-core -p opnterm-web --target wasm32-unknown-unknown -- -D warnings`.
- **Tests use only loopback or made-up addresses** (127.0.0.1, `192.0.2.0/24`, `example.test`). Sessions keys and workspace keys are generated in the test. Never read a real key file, `.env`, host or gateway.
- **Never log secrets or opened item contents.** Do not log workspace keys, sealed or opened item bodies, `Target` secrets, or snapshots. Every new type that holds a key gets a redacting `Debug`, like `ServerKeys`.
- The server opens items in memory only. It never writes them out readable.
- Colours come from theme tokens only. The web bundle stays under 3584 KiB gzipped.
- User-facing words are plain English in short sentences. These strings are fixed:
  - `Unlock once in the app to switch over.`
  - `Update OpnTerm to keep syncing.`
  - `Hand your server workspaces to this server? Its key: <fingerprint>`, where `<fingerprint>` is `pin::fingerprint` of the sessions key (`SHA256:...`).
- Local workspaces never reach the server. No new code path may read, push or register a `WorkspaceKind::Local` workspace.
- No release. Sean decides when to release. API version 2 breaks old apps on purpose, so the parts below go out together in one release.

## Review Focus

1. **A device that is far behind, or new, pulls a workspace's items.** The workspace's key item must open before any item sealed with that key, also when a page boundary falls between them. Nothing is dropped. (Tasks 5, 7)
2. **Another device edits a host while a move is running,** including an older device that has no workspace key yet. The edit is kept, and the workspace still becomes "moved". (Tasks 6, 8)
3. **The server's key file is lost or replaced.** The items stay as they are. Server features stop and show "Unlock once in the app to switch over.". The next unlock hands over the same workspace keys without sealing items again, and a changed, unpinned key is refused with both fingerprints shown. (Tasks 6, 8)
4. **Old leftovers on the server:** deleted items, kinds this app does not know, and items of deleted workspaces. The move must still finish. (Task 8)
5. **A host the server cannot run unattended:** its key is new or changed, its login is asked for when connecting, or its schedule's host or snippet was deleted. Tunnels and checks stop and send a notice. A schedule turns off with a message. Nothing is deleted silently. (Tasks 12, 13)

## Files

| File | Responsibility |
|---|---|
| `crates/opnterm-vault/src/workspace_key.rs` (new) | `WorkspaceKey`, its fingerprint, the workspace item AAD, sealing an item |
| `crates/opnterm-proto/src/hub.rs` (new) | Wire types of `/v1/workspaces`, `Seal`, and sealing a workspace key to the sessions key (`seal` feature) |
| `crates/opnterm-core/src/workspace_key.rs` (new) | The `workspace_key` record: its id and payload |
| `crates/opnterm-core/src/hub_target.rs` (new) | Host → `Target` and Monitoring scope from a snapshot. Moved here from `opnterm-state::server_route`/`host_draft` so the server can use it |
| `crates/opnterm-sync/src/envelope.rs` | Seal and open with either key |
| `crates/opnterm-sync/src/hub_move.rs` (new) | The move, as a step machine like `engine::Round` |
| `apps/opnterm-server/src/hub/{mod,keys,api,open,link}.rs` (new) | The workspaces table and its endpoints, keys in memory, opening a workspace, linking old rows |
| `apps/opnterm-server/src/api/sync.rs` | Push checks and the per-item seal marker |
| `apps/opnterm-server/src/sessions/{work,live,tunnels,monitor,schedules}.rs` | Run from workspace hosts instead of `stored::open` |

---

## Part 1: keys and the item format

When this part ends, the libraries can seal and open with workspace keys. Nothing uses them yet, so the apps behave as before.

### Task 1: The workspace key

**Files:** Create `crates/opnterm-vault/src/workspace_key.rs`. Modify `crates/opnterm-vault/src/lib.rs` (`mod` and `pub use`). Test: `crates/opnterm-vault/tests/primitives.rs`.

**Interfaces, produces:**

```rust
pub struct WorkspaceKey(Key32);                 // Debug: "WorkspaceKey(<redacted>)"
impl WorkspaceKey {
    pub fn generate() -> WorkspaceKey;
    pub fn from_bytes(b: [u8; 32]) -> WorkspaceKey;
    pub fn as_bytes(&self) -> &[u8; 32];
    pub fn fingerprint(&self) -> String;        // "wk:" + unpadded base64 of HKDF-SHA256(key, info "opnterm workspace key id"), 16 bytes
    pub fn encrypt_item(&self, id: Uuid, version: u64, ws: Uuid, plain: &[u8]) -> Vec<u8>;
    pub fn decrypt_item(&self, id: Uuid, version: u64, ws: Uuid, sealed: &[u8]) -> Result<Vec<u8>, VaultError>;
}
pub fn workspace_item_aad(id: Uuid, version: u64, ws: Uuid) -> [u8; 40]; // id ‖ version BE ‖ ws
```

The fingerprint identifies a key, so the server can tell "the same key handed over again" from "another key". It is derived with HKDF, so it reveals nothing about the key.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn workspace_items_open_only_in_their_workspace() {
    let k = WorkspaceKey::generate();
    let (id, ws) = (Uuid::new_v4(), Uuid::new_v4());
    let ct = k.encrypt_item(id, 3, ws, b"router");
    assert_eq!(k.decrypt_item(id, 3, ws, &ct).unwrap(), b"router");
    assert_eq!(k.decrypt_item(id, 3, Uuid::new_v4(), &ct), Err(VaultError::Tampered));
    assert_eq!(k.decrypt_item(id, 4, ws, &ct), Err(VaultError::Tampered));
    assert!(WorkspaceKey::generate().decrypt_item(id, 3, ws, &ct).is_err());
}
#[test]
fn account_and_workspace_seals_do_not_mix() {
    // an item sealed with item_aad does not open with workspace_item_aad, and the reverse
}
#[test]
fn fingerprint_is_stable_and_hides_the_key() {
    let k = WorkspaceKey::from_bytes([7; 32]);
    assert_eq!(k.fingerprint(), WorkspaceKey::from_bytes([7; 32]).fingerprint());
    assert_ne!(k.fingerprint(), WorkspaceKey::from_bytes([8; 32]).fingerprint());
    assert!(k.fingerprint().starts_with("wk:"));
    assert!(!format!("{k:?}").contains('7'));
}
```

- [ ] **Step 2:** Run `cargo test -p opnterm-vault --test primitives`. Expected: does not compile, `WorkspaceKey` not found.
- [ ] **Step 3:** Implement with `aead::seal`/`aead::open`.
- [ ] **Step 4:** Run `cargo test -p opnterm-vault`. Expected: pass.
- [ ] **Step 5:** Commit `feat(vault): a key of its own for each server workspace`.

### Task 2: Sealing a workspace key to the server, and the wire types

**Files:** Create `crates/opnterm-proto/src/hub.rs`. Modify `crates/opnterm-proto/src/lib.rs` (`pub mod hub`, `paths`, `SyncItem`, `PushItem`, `ErrorCode`) and `crates/opnterm-proto/src/server_sessions.rs` (make `seal::key` `pub(crate)`). Test: `crates/opnterm-proto/tests/seal.rs`, `crates/opnterm-proto/tests/proto.rs`.

**Interfaces, produces:**

```rust
// lib.rs
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Seal { #[default] Account, Workspace }
// SyncItem and PushItem each gain:
#[serde(default, skip_serializing_if = "Option::is_none")] pub workspace: Option<Uuid>,
#[serde(default)] pub seal: Seal,
// ErrorCode gains WorkspaceMoved (409), WorkspaceTaken (409), NotMoved (403)
pub mod paths { pub const WORKSPACES: &str = "/v1/workspaces"; }   // also "/v1/workspaces/{id}" and "/v1/workspaces/{id}/done"

// hub.rs
pub const KEY_FORMAT: u32 = 1;
pub struct SealedWorkspaceKey { pub format: u32, pub key: String /* sessions key fp */, pub user: Uuid,
    pub workspace: Uuid, pub ephemeral: B64, pub sealed: B64 }
pub enum WorkspaceState { Moving, Moved }                      // snake_case
pub struct WorkspaceRow { pub id: Uuid, pub state: WorkspaceState, pub key_fp: String,
    pub server_can_open: bool }                                // false: its copy is sealed to a key the server lost
pub struct WorkspaceList { pub moved: bool, pub workspaces: Vec<WorkspaceRow>, pub sessions_key: B64 }
pub struct RegisterRequest { pub key_fp: String, pub sealed: SealedWorkspaceKey }
pub struct DoneResponse { pub workspace_moved: bool, pub account_moved: bool, pub left: u32 }
#[cfg(feature = "seal")]
pub fn seal_workspace_key(server: &[u8; 32], user: Uuid, ws: Uuid, key: &[u8; 32]) -> Result<SealedWorkspaceKey, SealError>;
#[cfg(feature = "seal")]
pub fn open_workspace_key(secret: &[u8; 32], s: &SealedWorkspaceKey) -> Result<Zeroizing<[u8; 32]>, SealError>;
```

**Decisions:**
- The seal is the level 2 seal: ephemeral X25519, HKDF-SHA256 with salt `ephemeral ‖ server`, and XChaCha20-Poly1305. Its info string is `opnterm workspace key v1`. The AAD is info ‖ format ‖ fingerprint length and fingerprint ‖ user ‖ workspace ‖ ephemeral.
- `seal` on the wire says which key sealed the item. `workspace` is the app's claim of which workspace the item belongs to. Pulled items that were stored before the move have `workspace: None`.
- `ErrorCode::UnsupportedApiVersion`'s server message becomes `Update OpnTerm to keep syncing.` (Task 5).

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_workspace_key_opens_only_for_its_account_and_workspace() {
    let secret = generate_secret(); let public = public_key(&secret);
    let (user, ws, key) = (Uuid::new_v4(), Uuid::new_v4(), [9u8; 32]);
    let s = seal_workspace_key(&public, user, ws, &key).unwrap();
    assert_eq!(*open_workspace_key(&secret, &s).unwrap(), key);
    for bad in [SealedWorkspaceKey { user: Uuid::new_v4(), ..s.clone() },
                SealedWorkspaceKey { workspace: Uuid::new_v4(), ..s.clone() }] {
        assert!(open_workspace_key(&secret, &bad).is_err());
    }
    assert!(open_workspace_key(&generate_secret(), &s).is_err());
}
#[test]
fn a_bundle_is_not_a_workspace_key()      // a level 2 bundle's bytes in a SealedWorkspaceKey do not open
#[test]
fn older_sync_items_still_parse()          // JSON without workspace/seal: workspace None, seal Account
#[test]
fn seal_round_trips()                      // SyncItem/PushItem with Some(ws), Seal::Workspace through serde_json
```

- [ ] **Step 2:** Run `cargo test -p opnterm-proto --features seal`. Expected: does not compile.
- [ ] **Step 3:** Implement. Leave `API_VERSION` at 1 here.
- [ ] **Step 4:** Run `cargo test -p opnterm-proto --features seal` and `cargo test --workspace` (new fields have defaults everywhere they are built). Expected: pass.
- [ ] **Step 5:** Commit `feat(proto): workspace keys for the server, and which key sealed an item`.

### Task 3: The `workspace_key` record and envelopes sealed with it

**Files:** Create `crates/opnterm-core/src/workspace_key.rs`. Modify `crates/opnterm-core/src/{lib,store}.rs` (`RecordKind::WorkspaceKey`, `"workspace_key"`, synced, `ALL` grows to 16) and `crates/opnterm-sync/src/envelope.rs`. Test: unit tests in `envelope.rs`, `crates/opnterm-core/tests/` for the kind.

**Interfaces, produces:**

```rust
// opnterm-core
pub fn workspace_key_id(ws: WorkspaceId) -> Uuid;            // Uuid::new_v5(&ws.0, b"opnterm workspace key")
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceKeyRecord { pub key: String /* base64, 32 bytes */, pub fingerprint: String }
impl WorkspaceKeyRecord { pub fn new(k: &WorkspaceKey) -> Self; pub fn key(&self) -> Option<WorkspaceKey>; }
// Debug redacts `key`.

// opnterm-sync envelope
pub enum ItemKey<'a> { Account(&'a UnlockedVault), Workspace(Uuid, &'a WorkspaceKey) }
pub fn seal_with(key: ItemKey<'_>, id: Uuid, version: u64, env: &Envelope) -> Vec<u8>;
pub fn open_with(key: ItemKey<'_>, id: Uuid, version: u64, ct: &[u8]) -> Result<Envelope, SyncError>;
// seal/open stay as wrappers of ItemKey::Account
```

**Decisions:**
- One `workspace_key` record per workspace, with id `workspace_key_id(ws)`, filed under that workspace. It is always sealed with the **account** key, so every device of the account can open it.
- `open_with(ItemKey::Workspace(ws, k), ..)` refuses an envelope whose `workspace` is not `ws`, with `SyncError::Protocol("an item names another workspace")`.
- The record is never shown in a workspace, never exported, and never part of `WorkspaceSnapshot`. Add it wherever `RecordKind` is matched: `opnterm-web-core/src/view.rs` skips it, `export.rs` leaves it out, and the classification tests list it.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_workspace_sealed_item_names_its_workspace() {
    let (ws, other) = (Uuid::new_v4(), Uuid::new_v4());
    let k = WorkspaceKey::generate(); let id = Uuid::new_v4();
    let ct = seal_with(ItemKey::Workspace(ws, &k), id, 1, &env(ws));
    assert_eq!(open_with(ItemKey::Workspace(ws, &k), id, 1, &ct).unwrap().workspace, ws);
    assert!(open_with(ItemKey::Workspace(other, &k), id, 1, &ct).is_err());     // AAD
    let lying = seal_with(ItemKey::Workspace(ws, &k), id, 1, &env(other));
    assert!(matches!(open_with(ItemKey::Workspace(ws, &k), id, 1, &lying), Err(SyncError::Protocol(_))));
    assert!(open(&vault(), id, 1, &ct).is_err());                                // account key can't open it
}
#[test]
fn workspace_key_record_round_trips_and_hides_the_key()  // new → serde → key() equal; Debug has no key text
#[test]
fn workspace_key_kind_is_synced_and_not_exported()
```

- [ ] **Step 2:** Run `cargo test -p opnterm-sync --lib envelope` and `cargo test -p opnterm-core`. Expected: does not compile.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test --workspace --features gpui_platform/runtime_shaders`. Expected: pass.
- [ ] **Step 5:** Commit `feat(sync): seal a workspace's items with its own key`. Push Tasks 1 to 3 and wait for green CI.

---

## Part 2: the server keeps workspaces

When this part ends, the server has the table, the checks and the move endpoints. Nothing calls them yet. Level 1 and 2 still run. API version 2 ships here, together with the apps built from the same commit.

### Task 4: The sessions key is required

**Files:** Modify `apps/opnterm-server/src/config.rs` (`sessions_key: Zeroizing<[u8; 32]>`), `apps/opnterm-server/src/lib.rs` (`AppState.sessions_key: sessions::SessionsKey`), every `state.sessions_key.as_ref()` user (`sessions/{mod,stored,live}.rs`, `api/info.rs`, `api/admin.rs`), and `apps/opnterm-server/tests/common/mod.rs` (`Server::start_with` always sets a generated `OPNTERM_SESSIONS_KEY`). Test: `config.rs` unit tests, `apps/opnterm-server/tests/api.rs`.

**Decisions:**
- The config error without a key reads: `OPNTERM_SESSIONS_KEY is required. Make one with: openssl rand -base64 32, and put it in .env (deploy/install.sh does this for new installs).`
- `deploy/install.sh` already runs `ensure_sessions_key`. Check that `upgrade` runs it too. If it does not, call it there and keep the AGPL header.
- `/v1/info` always publishes the key.

- [ ] **Step 1: Write the failing tests:** `fn sessions_key_is_required()` (`cfg(&[])` is `Err` and the text contains `OPNTERM_SESSIONS_KEY is required`), and change `fn sessions_key()` so the empty case expects the error. In `tests/api.rs`, add `fn a_server_without_a_sessions_key_stops()`, using `run_expect_exit_with` with no key: it exits non-zero, and stderr contains `openssl rand -base64 32`.
- [ ] **Step 2:** Run `cargo test -p opnterm-server --lib config`. Expected: FAIL.
- [ ] **Step 3:** Implement. Remove the `Option` branches that answered `ServerSessionsOff` for "no key".
- [ ] **Step 4:** Run `cargo test -p opnterm-server`. Expected: pass.
- [ ] **Step 5:** Commit `feat(server)!: the sessions key is required`.

### Task 5: The workspaces table, the seal marker and the push checks

**Files:** Modify `apps/opnterm-server/src/db.rs` (one new migration), `apps/opnterm-server/src/api/sync.rs`, `apps/opnterm-server/src/error.rs`, `crates/opnterm-proto/src/lib.rs` (`API_VERSION = 2`), `crates/opnterm-sync/src/error.rs` (`version_text`), `crates/opnterm-proto/tests/proto.rs`. Test: `apps/opnterm-server/tests/sync.rs`.

**Migration:**

```sql
CREATE TABLE workspaces (
    user_id TEXT NOT NULL REFERENCES users(id) ON DELETE CASCADE,
    id BLOB NOT NULL,
    state TEXT NOT NULL,            -- 'moving' | 'moved'
    key_fp TEXT NOT NULL,           -- WorkspaceKey::fingerprint
    sealed TEXT NOT NULL,           -- SealedWorkspaceKey JSON
    sealed_to TEXT NOT NULL,        -- sessions key fingerprint it is sealed to
    created INTEGER NOT NULL,
    moved_at INTEGER,
    PRIMARY KEY (user_id, id)
);
ALTER TABLE items ADD COLUMN workspace BLOB;
ALTER TABLE items ADD COLUMN seal INTEGER NOT NULL DEFAULT 0;   -- 0 before the move, 1 account, 2 workspace
CREATE INDEX items_user_workspace ON items(user_id, workspace, seal);
ALTER TABLE users ADD COLUMN hub_moved INTEGER;                 -- when the account was moved; NULL: not yet
```

**Push rules** (`push_one`, per item, before the version check). `look` is `opnterm_core::look::account_look_workspace(AccountId(uid))` and `key_item` is `workspace_key_id(W)`:

| Item | Accepted when | Otherwise |
|---|---|---|
| `workspace: None` | never (new apps always say it) | `Rejected BadRequest` |
| `Seal::Workspace`, W | W is a row of this account, and its `key_item` is already stored | `Rejected BadRequest` |
| `Seal::Account`, W = `look` | always | |
| `Seal::Account`, id = `key_item` of W | the first version only (base 0), or W has no row | `Rejected BadRequest` |
| `Seal::Account`, other W | the account is not moved and W has no row, or W is `moving` | `Rejected WorkspaceMoved` |

Pulls return `workspace` and `seal` (0 and 1 → `Account`). Store `seal` as 1 or 2 from the push.

- [ ] **Step 1: Write the failing tests** in `tests/sync.rs`, with raw JSON pushes and made-up ids:

```rust
fn pushes_name_their_workspace()              // workspace missing → rejected bad_request
fn a_moved_workspace_takes_only_its_key()     // row W 'moved' (insert via db): Account push → workspace_moved;
                                              // Workspace push → accepted; pull shows seal "workspace", workspace W
fn workspace_seal_needs_a_registered_key()    // Workspace push for unknown W → bad_request
fn the_look_stays_account_sealed()            // Account push to account_look_workspace(uid) after the move → accepted
fn the_key_item_is_written_once()             // second version of workspace_key_id(W) → bad_request
fn old_rows_pull_as_account_sealed()          // a row inserted with seal 0, workspace NULL pulls with workspace None
fn an_old_app_is_told_to_update()             // header OpnTerm-Api: 1 → 400 unsupported_api_version,
                                              // message "Update OpnTerm to keep syncing."
```

- [ ] **Step 2:** Run `cargo test -p opnterm-server --test sync`. Expected: FAIL.
- [ ] **Step 3:** Implement. In `crates/opnterm-sync/src/error.rs`, `version_text(Some(v)) if v > API_VERSION` and `version_text(None)` both return `Update OpnTerm to keep syncing.` Old apps keep their own built-in text, which this cannot change. Update `proto.rs`: `assert_eq!(API_VERSION, 2)`.
- [ ] **Step 4:** Run `cargo test -p opnterm-server -p opnterm-sync -p opnterm-proto`. Expected: pass.
- [ ] **Step 5:** Commit `feat(server)!: file items by workspace and refuse old seals in moved workspaces`.

### Task 6: The move endpoints and the server's copy of the keys

**Files:** Create `apps/opnterm-server/src/hub/{mod,keys,api}.rs`. Modify `apps/opnterm-server/src/api/mod.rs` (routes), `apps/opnterm-server/src/lib.rs` (`AppState.hub_keys`, and the rotation pass at start, next to `stored::rotate`), and `apps/opnterm-server/src/api/admin.rs` (each user row gains `moved: bool`). Test: create `apps/opnterm-server/tests/hub.rs`.

**Interfaces, produces:**
- `GET /v1/workspaces` → `WorkspaceList`.
- `PUT /v1/workspaces/{id}` with `RegisterRequest` → `WorkspaceRow`.
  - With no row, it registers W as `moving`. That holds both before and after the account is moved: a new workspace starts `moving`, and the app calls done right away.
  - If the row has the same `key_fp`, it replaces `sealed` and `sealed_to`. This covers a retry and a lost key file.
  - If the row has another `key_fp`, the answer is `409 WorkspaceTaken` with the stored `key_fp`.
  - `sealed.user` must equal the caller, `sealed.workspace` must equal `{id}`, and `sealed.key` must equal the current sessions key's fingerprint. Otherwise the answer is `403 Forbidden`, or `409 SessionsKeyChanged` for the key.
  - The server opens the sealed key right away. If it does not open, the answer is `400`.
- `POST /v1/workspaces/{id}/done` → `DoneResponse`. `left` counts rows with `workspace = W AND seal = 1 AND id != key_item`. When `left` is 0, W becomes `moved`. The account becomes moved (`users.hub_moved = now`) when every row is `moved` and no item of the account has `seal = 0`.
- `DELETE /v1/workspaces/{id}` needs the stored `workspace_info` item of W (`opnterm_core::repo::workspace_info_id`) to be a deletion marker. Otherwise the answer is `409`. It deletes the row and every item of W except that marker and the key item, so devices that are behind still learn that W is gone.
- `hub::keys::HubKeys`, holding a `Mutex<HashMap<(String, Uuid), Arc<WorkspaceKey>>>`, with `fn get(&self, state: &State, uid: &str, ws: Uuid) -> Result<Arc<WorkspaceKey>, AppError>`. It is filled when the server opens a sealed copy and emptied for a workspace when its row changes. A copy whose `sealed_to` is not the current key gives `NotMoved` (`Unlock once in the app to switch over.`).
- `hub::keys::rotate(state) -> Result<usize, AppError>`. At start, rows sealed to `sessions_key_previous` are opened with it and sealed again to the current key. Rows that open with neither key stay as they are, and `server_can_open` is false for them.

- [ ] **Step 1: Write the failing tests** in `tests/hub.rs`. Each test makes a sessions key and workspace keys in the test.

```rust
fn register_then_done_moves_the_account()         // register W, push key item then 2 Workspace items, done →
                                                  // {workspace_moved: true, account_moved: true, left: 0}
fn done_waits_for_items_still_sealed_the_old_way()// Account push to moving W after register → done.left == 1, not moved
fn old_rows_keep_the_account_unmoved()            // a seal-0 row left → workspace_moved true, account_moved false
fn the_first_device_wins()                        // two registers, other key_fp → 409 workspace_taken with the first key_fp
fn a_lost_key_file_needs_one_hand_over()          // restart with a new OPNTERM_SESSIONS_KEY: list shows
                                                  // server_can_open false; items unchanged byte for byte;
                                                  // PUT same key_fp sealed to the new key → server_can_open true
fn rotation_reseals_workspace_keys()              // restart with OPNTERM_SESSIONS_KEY_PREVIOUS: server_can_open stays true
fn a_key_sealed_to_another_server_is_refused()    // sealed.key fp of another sessions key → 409 sessions_key_changed
fn someone_elses_workspace_key_is_refused()       // sealed.user of another account → 403
fn deleting_a_workspace_keeps_its_markers()       // DELETE leaves the info marker and key item; other items gone; row gone
fn the_admin_list_shows_who_is_moved()
```

- [ ] **Step 2:** Run `cargo test -p opnterm-server --test hub`. Expected: does not compile.
- [ ] **Step 3:** Implement. Log only ids, states and fingerprints.
- [ ] **Step 4:** Run `cargo test -p opnterm-server`. Expected: pass.
- [ ] **Step 5:** Commit `feat(server): register workspace keys and move accounts step by step`. Push Tasks 4 to 6 and wait for green CI.

---

## Part 3: the apps do the move

When this part ends, unlocking an account on any app moves it after one question. From then on, sync uses workspace keys. The server only stores the keys so far: level 1 and 2 still serve the features.

### Task 7: Sync with workspace keys

**Files:** Modify `crates/opnterm-sync/src/engine.rs` (`SyncStore`, `Round`), `crates/opnterm-core/src/store.rs` or `sync_store.rs` (loading the key records), `crates/opnterm-web-core/src/{view,cache,account,edit}.rs`, and the push/pull mapping in `crates/opnterm-sync/src/account.rs`. Test: `crates/opnterm-sync/tests/sync.rs`, `crates/opnterm-web-core` unit tests.

**Interfaces:**
- Consumes `ItemKey`, `seal_with` and `open_with` (Task 3), and `workspace_key_id` and `WorkspaceKeyRecord` (Task 3).
- Produces `SyncStore::workspace_keys(&self) -> Result<Vec<(WorkspaceId, WorkspaceKey)>, StoreError>`, implemented by `AccountStore` from the `workspace_key` records of `self.workspaces`.
- Produces `pub fn item_key<'a>(vault: &'a UnlockedVault, keys: &'a HashMap<WorkspaceId, WorkspaceKey>, item: &SyncItem) -> Result<ItemKey<'a>, SyncError>`. It returns `SyncError::Protocol("a workspace key is missing")` when `seal` is `Workspace` and the key is not known.

**Decisions:**
- **Push:** a `workspace_key` record and a record of the look workspace are sealed with the account key. A record of a workspace whose key this device holds is sealed with the workspace key. Any other record is sealed with the account key. Every `PushItem` carries `workspace: Some(r.workspace)`.
- **Pull:** `apply_page` first opens every `workspace_key` item in the page and adds its key to the round's keys. Then it handles the rest in order. A conflict's `current` opens the same way.
- `Rejected WorkspaceMoved` gets the same treatment as a conflict: pull again, then retry once in pass 2.
- The web page's `VaultView::decrypt` does the same two passes over the `ItemCache`.

- [ ] **Step 1: Write the failing tests** with the `SyncServer` fake from `crates/opnterm-sync/tests/sync.rs`. Move it to `tests/common/mod.rs` and make it keep `workspace` and `seal` and apply Task 5's push rules:

```rust
async fn a_new_device_reads_a_moved_workspace()        // key item rev 1, items rev 2..: device B, since 0, page size 1 → all applied
async fn a_key_in_the_same_page_opens_items_after_it()// key item and items in one page, key item listed first by revision
async fn edits_in_a_moved_workspace_use_its_key()     // dirty host → PushItem seal Workspace, workspace Some(W)
async fn the_look_stays_on_the_account_key()
async fn a_missing_key_stops_the_round_unapplied()    // Workspace item with no key item ever → Err, store unchanged
fn the_web_page_reads_workspace_sealed_items()        // VaultView::decrypt with a key item and two hosts → 1 workspace, 2 hosts
```

- [ ] **Step 2:** Run `cargo test -p opnterm-sync --test sync`. Expected: does not compile.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p opnterm-sync -p opnterm-web-core -p opnterm-state` and the wasm clippy. Expected: pass.
- [ ] **Step 5:** Commit `feat(sync): seal and open items with their workspace's key`.

### Task 8: The move, shared by every app

**Files:** Create `crates/opnterm-sync/src/hub_move.rs`. Modify `crates/opnterm-sync/src/{lib,client}.rs` (`list_workspaces`, `register_workspace`, `workspace_done`, `delete_workspace`). Test: create `crates/opnterm-sync/tests/hub_move.rs`, plus one end-to-end test in `apps/opnterm-server/tests/hub.rs`.

**Interfaces, produces:**

```rust
pub struct MoveInput {
    pub user: Uuid,
    pub pinned: Option<[u8; 32]>,
    pub server_workspaces: Vec<WorkspaceId>,          // live WorkspaceKind::Server workspaces of the account
    pub keys: HashMap<WorkspaceId, WorkspaceKey>,     // workspace_key records already held
}
pub enum MoveRequest { List, Register(Uuid, RegisterRequest), Pull { since: u64 }, Push(PushRequest), Done(Uuid) }
pub enum MoveResponse { List(WorkspaceList), Register(Result<WorkspaceRow, ApiError>), Pull(PullResponse),
                        Push(PushResponse), Done(DoneResponse) }
pub enum MoveNext { Send(MoveRequest), Ask { fingerprint: String }, Finished(MoveReport) }
pub struct MoveReport { pub moved: bool, pub pin: Option<[u8; 32]>,
                        pub new_keys: Vec<(WorkspaceId, WorkspaceKey)>, pub dropped: Vec<WorkspaceId> }
pub struct Move;
impl Move {
    pub fn new(input: MoveInput) -> Move;
    pub fn next(&mut self, vault: &UnlockedVault) -> Result<MoveNext, SyncError>;
    pub fn handle(&mut self, vault: &UnlockedVault, resp: MoveResponse) -> Result<(), SyncError>;
    pub fn answer(&mut self, hand_over: bool);
}
pub trait MoveNet {                                   // as engine::SyncNet
    fn send(&self, r: MoveRequest) -> impl Future<Output = Result<MoveResponse, SyncError>>;
}
pub async fn run_move<N: MoveNet>(net: &N, vault: &UnlockedVault, input: MoveInput,
    ask: impl FnMut(&str) -> bool) -> Result<MoveReport, SyncError>;
pub const QUESTION: &str = "Hand your server workspaces to this server? Its key: ";
pub const NOT_MOVED: &str = "Unlock once in the app to switch over.";
```

**Steps of the machine:**
1. `List`. If `moved` is true and every row has `server_can_open`, finish with no changes.
2. Check the served key against `pinned` with `pin::check`.
   - `Changed`: fail with `SyncError::SessionsKey(KeyProblem::Changed {..})`, which shows both fingerprints.
   - `New`: ask.
   - `Matches`: ask only when the account is not moved yet. A hand-over after a lost key file asks nothing when the key is pinned.
   - The answer "no" finishes with `moved: false`. The app shows `NOT_MOVED` and asks again at the next unlock.
3. For each workspace in `server_workspaces` with no row, generate a key and `Register` it. A row with `server_can_open: false` whose key this device holds is registered again with the same key and fingerprint. `WorkspaceTaken` drops this device's new key for that workspace (`dropped`), and the device takes the winner's key from the next pull.
4. `Pull { since: 0 }` through every page. Every item with `seal == Account` gets sealed again when it has `workspace` None or a workspace being moved here, and is not a key item:
   - Open it with the account key and read `env.workspace`.
   - If that workspace is one this device registered, seal the **same plaintext bytes** with the workspace key at `version + 1`, base `version`.
   - Otherwise (the look workspace, or an orphan of a deleted workspace), seal it again with the account key, tagged with `env.workspace`.
   - Unknown kinds and deletion markers go the same way.
   - The new key items are pushed first, in their own request.
   - Push in chunks of at most `PAGE_MAX_ITEMS` and `PAGE_MAX_BYTES`. A `Conflict` is skipped: another device changed that item, and the next loop picks it up.
5. `Done` for each workspace. While any `left > 0`, go back to step 4 from the page of the lowest revision seen, at most 5 times. After that, finish with `moved: false` and the text `The switch-over is not finished. It goes on at the next sync.`
6. The caller saves `new_keys` as `workspace_key` records, saves `pin`, and starts a sync round.

- [ ] **Step 1: Write the failing tests** with a `MoveNet` over the shared `SyncServer` fake, which gains the four `/v1/workspaces` calls. Use made-up ids:

```rust
async fn one_device_moves_everything()             // 2 workspaces, 3 items each, 1 deleted, 1 kind "future_kind",
                                                   // 1 look item → moved; every item seal Workspace except look/key items
async fn two_devices_at_once_keep_the_first_key()  // A registers W; B gets workspace_taken → B.dropped == [W],
                                                   // B's later sync opens W's items with A's key
async fn an_edit_during_the_move_is_kept()         // between B's pushes, C (no key) pushes host v2 Account-sealed:
                                                   // done.left 1, loop re-seals v2, final content is C's, moved
async fn a_lost_key_file_hands_over_without_resealing() // rows server_can_open false: only Register calls, no Push
async fn a_changed_key_is_refused_with_both_fingerprints()
async fn saying_no_moves_nothing()                 // answer(false) → moved false, no Register sent
async fn orphans_do_not_block_the_move()           // items of a workspace with a deleted info record → tagged, account moved
async fn local_workspaces_are_never_registered()   // a Local workspace in the store is not in any request
```

Also add `fn an_unlocked_app_moves_an_account_end_to_end()` in `apps/opnterm-server/tests/hub.rs`. It runs `run_move` against a real test server and then checks `GET /v1/workspaces` reports `moved: true`.

- [ ] **Step 2:** Run `cargo test -p opnterm-sync --test hub_move`. Expected: does not compile.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p opnterm-sync -p opnterm-server`. Expected: pass.
- [ ] **Step 5:** Commit `feat(sync): move an account's server workspaces to their own keys`.

### Task 9: The move on the desktop

**Files:** Modify `crates/opnterm-state/src/{account,appdata}.rs` (`fn move_input(&self, a: AccountId) -> Result<MoveInput, DataError>` and `fn finish_move(&mut self, a: AccountId, r: MoveReport) -> Result<(), DataError>`, which saves keys and pin, deletes dropped keys, and makes new server workspaces register before their first push), `crates/opnterm-ui/src/sync_runner.rs` (run the move after unlock and before the first round), and `crates/opnterm-ui/src/server_dialogs.rs` (the question). Test: `crates/opnterm-state/tests/account.rs`.

**Decisions:**
- The question is a dialog with the exact text `Hand your server workspaces to this server? Its key: SHA256:...` and two buttons, `Hand over` and `Not now`. The fingerprint is shown in mono.
- While the move runs, the account's sync dot reads `Switching over...`. If it does not finish, the workspace header and Settings › Server show `Unlock once in the app to switch over.`
- A new server workspace created after the move is registered (`Register` then `Done`) before its records are pushed. `finish_move` is also called for that case.
- `server_workspaces` is every live `WorkspaceKind::Server` workspace of the account, Personal included.
- Deleting a server workspace pushes its info marker as now, and then calls `delete_workspace`.

- [ ] **Step 1: Write the failing tests:** `fn finishing_a_move_saves_keys_and_pin()`, `fn a_dropped_key_is_deleted_locally()`, and `fn a_new_server_workspace_is_registered_first()`. The last one checks that the store gives `move_input` with that workspace before any dirty record of it is pushed.
- [ ] **Step 2:** Run `cargo test -p opnterm-state --test account`. Expected: FAIL.
- [ ] **Step 3:** Implement. Check it by hand in the running app against a local test server with a generated key (`127.0.0.1`).
- [ ] **Step 4:** Run `cargo test -p opnterm-state -p opnterm-ui --features gpui_platform/runtime_shaders`. Expected: pass.
- [ ] **Step 5:** Commit `feat(desktop): hand server workspaces to the server after unlock`.

### Task 10: The move on the web page and on Android

**Files:** Modify `crates/opnterm-web-core/src/account.rs` (run `Move` after `unlock` and `unlock_with_keys`, and `trust_sessions_key` with the report's `pin`), `apps/opnterm-web/src/` (the question as a modal, and the banner), `crates/opnterm-mobile/src/server.rs` (`#[uniffi::export] fn pending_hand_over(&self, id: String) -> Option<String>` returns the fingerprint to ask about, and `fn answer_hand_over(&self, id: String, yes: bool)`), and `apps/opnterm-android/app/src/main/java/io/github/stevy2191/opnterm/ui/VaultScreens.kt` (the question after unlock). Test: `crates/opnterm-web-core` unit tests, `tests/web` Chromium spec, `crates/opnterm-mobile/tests/`, and a JVM test next to `SessionBackTest.kt`.

**Decisions:** Both apps follow Task 9: the same question, the same texts, registering new workspaces first, and calling `delete_workspace` after a deletion. The admin page's user list shows `Unlock once in the app to switch over.` next to each account whose `moved` is false.

- [ ] **Step 1: Write the failing tests:**
  - `fn the_web_page_asks_once_then_moves()` in web-core, with a fake fetch.
  - A Chromium spec in `tests/web` that unlocks a seeded unmoved account, sees the exact question, clicks `Hand over`, and sees the banner go away. Extend `apps/opnterm-server/examples/web_e2e_seed.rs` so it seeds that account, with a generated key.
  - `fn the_phone_asks_before_handing_over()` in `opnterm-mobile`.
  - A Compose test that the dialog shows the exact text.
  - In the web spec, the admin page shows the unlock text for an unmoved account.
- [ ] **Step 2:** Run them. Expected: FAIL.
- [ ] **Step 3:** Implement. Use theme tokens only, and check the web budget with the existing size check.
- [ ] **Step 4:** Run `cargo test -p opnterm-web-core -p opnterm-mobile`, the wasm clippy, the web spec and `./gradlew test` in `apps/opnterm-android`. Expected: pass.
- [ ] **Step 5:** Commit `feat(web, android): hand server workspaces to the server after unlock`. Push Tasks 7 to 10 and wait for green CI.

---

## Part 4: the server does the work

When this part ends, moved accounts get tunnels, checks, schedules and sessions from their workspace hosts. Unmoved accounts get `Unlock once in the app to switch over.`. Level 1 and 2 code is still present but no longer used.

### Task 11: The server reads a workspace and resolves hosts

**Files:**
- Create `crates/opnterm-core/src/hub_target.rs`. Move `effective` and `jump_hops` here from `crates/opnterm-state/src/host_draft.rs`. Move `sealed_hop` and `server_target` here from `crates/opnterm-state/src/server_route.rs`. Move `known_keys` and `algorithm_names` here from `crates/opnterm-sync/src/server_run.rs`. The old places call the new ones.
- Create `apps/opnterm-server/src/hub/open.rs`.
- Test: `crates/opnterm-core/tests/hub_target.rs` (the moved `opnterm-state/tests/jump.rs` cases keep passing) and `apps/opnterm-server/tests/hub.rs`.

**Interfaces, produces:**

```rust
// opnterm-core::hub_target
pub fn effective(host: &Host, snap: &WorkspaceSnapshot, ws: &Workspace) -> EffectiveSettings;
pub fn target_for(host: &Host, snap: &WorkspaceSnapshot, ws: &Workspace) -> Result<ss::Target, String>;
pub fn monitor_for(host: &Host, snap: &WorkspaceSnapshot, ws: &Workspace) -> (bool /* metrics */, MonitorScope);

// server hub::open
pub(crate) struct Opened { pub workspace: Workspace, pub snap: WorkspaceSnapshot, pub revision: u64 }
pub(crate) async fn workspace(state: &State, uid: &str, ws: Uuid) -> Result<Arc<Opened>, AppError>;
pub(crate) async fn host(state: &State, uid: &str, host: Uuid) -> Result<(Arc<Opened>, Host), AppError>;
pub(crate) async fn target(state: &State, uid: &str, host: Uuid) -> Result<ss::Target, AppError>;
pub(crate) async fn moved_accounts(state: &State) -> Result<Vec<String>, AppError>;
```

**Decisions:**
- `target_for` no longer takes `forwards`. Port forwards in the host's own settings still run on the device and do not block the server.
- `workspace` opens every `seal = 2` item of W with `HubKeys`. It checks that each item's `workspace` column equals the envelope's `workspace`, and refuses the item otherwise. It builds the snapshot the way `VaultView::decrypt` does.
- The cache is in memory, `Arc<Opened>` per (user, workspace), and is dropped when the account's `sync_revision` changes. Never write it to disk and never `Debug`-print it.
- `host` searches only moved workspaces of the account. An account that is not moved gets `ErrorCode::NotMoved` with the message `Unlock once in the app to switch over.`
- If `target_for` fails, its text becomes `AppError::Told(Forbidden, why)`, for example "asks for its login when connecting, which the server can't do".

- [ ] **Step 1: Write the failing tests:**

```rust
// opnterm-core
fn folder_and_workspace_defaults_reach_the_target()   // credential from the folder; algorithms from the workspace
fn jump_hosts_nest_first_hop_innermost()              // two jumps, addresses 192.0.2.10/.11
fn ask_every_time_and_agent_are_refused()             // exact texts kept from server_route
// server tests/hub.rs
fn the_server_reads_a_moved_host()                    // seeded with a generated sessions key and workspace key:
                                                      // target(host).address == "192.0.2.10", the right username
fn an_item_filed_under_another_workspace_is_refused() // workspace column W1, envelope says W2 → not in the snapshot
fn an_unmoved_account_is_told_to_unlock()             // NotMoved, message "Unlock once in the app to switch over."
fn nothing_readable_reaches_disk_or_the_log()         // password "pw-made-up-123" absent from the db file and server output
```

- [ ] **Step 2:** Run `cargo test -p opnterm-core --test hub_target` and `cargo test -p opnterm-server --test hub`. Expected: FAIL.
- [ ] **Step 3:** Implement. Copy the server's existing "no secret on disk" scan from `tests/security.rs`.
- [ ] **Step 4:** Run `cargo test --workspace --features gpui_platform/runtime_shaders`. Expected: pass.
- [ ] **Step 5:** Commit `feat(server): read moved workspaces and resolve their hosts`.

### Task 12: Server sessions by host id, and host keys handed back

**Files:** Modify `crates/opnterm-proto/src/server_sessions.rs` (`StartRequest.host: Option<Uuid>` replaces `handoff` and `stored`. `Running.level` stays for now and Task 14 removes it), `apps/opnterm-server/src/sessions/{live,work}.rs` (use `hub::open::target`), `crates/opnterm-sync/src/server_run.rs` (start by host id, no sealing), `crates/opnterm-state/src/server_route.rs`, `crates/opnterm-web-core/src/connect.rs`, and `crates/opnterm-mobile/src/server_sessions.rs`. Test: `apps/opnterm-server/tests/server_sessions_live.rs`, `crates/opnterm-sync/tests/`.

**Decisions:**
- `StartResponse::HostKeyUnknown` and `HostKeyChanged` keep their shape. The app asks the person as it does now, saves the trust as a `KnownHost` record, runs a sync round so the server sees it, and then starts again. The tab stays in its "checking the host key" state meanwhile.
- `work::ssh` (unattended) maps `HostKeyUnknown` and `HostKeyChanged` to `WorkError::Host`. It is never retried, and the caller sends a notice (Task 13).
- The admin's server-wide switch and the per-account permission still gate sessions. `permitted()` takes no level.
- An app falls back to connecting directly when the server answers `NotMoved`, is unreachable, or refuses, just as it does for `Unavailable` today.

- [ ] **Step 1: Write the failing tests:** `fn a_session_starts_by_host_id()` (an SSH test server on 127.0.0.1 with a generated host key, already trusted in the seeded workspace), `fn a_new_host_key_comes_back_to_the_app()` (no `KnownHost` → `HostKeyUnknown`; push the record, start again → `Started`), `fn a_changed_host_key_is_refused()`, and `fn not_moved_falls_back_to_direct()` in opnterm-sync (`StartError::Unavailable` with `NOT_MOVED`).
- [ ] **Step 2:** Run `cargo test -p opnterm-server --test server_sessions_live`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p opnterm-server -p opnterm-sync -p opnterm-state -p opnterm-web-core -p opnterm-mobile`. Expected: pass.
- [ ] **Step 5:** Commit `feat: server sessions start from the workspace's own host`.

### Task 13: Tunnels, monitoring and schedules on workspace hosts, and the old rows linked

**Files:** Create `apps/opnterm-server/src/hub/link.rs`. Modify `apps/opnterm-server/src/db.rs` (one migration), `apps/opnterm-server/src/sessions/{tunnels,monitor,schedules,work}.rs`, `crates/opnterm-proto/src/level2.rs` (`ScheduleRequest` gets `snippet: Uuid` instead of `name` and `body`; `Scheduled` gets `snippet: Uuid` and `off_reason: Option<String>`), and the schedule editors in `crates/opnterm-ui`, `apps/opnterm-web` and `crates/opnterm-mobile`. Test: `apps/opnterm-server/tests/server_sessions_stored.rs`, renamed to `tests/hub_work.rs`.

**Migration** (SQLite cannot drop a foreign key, so rebuild):

```sql
-- server_tunnels and metrics_samples: the same columns, no FOREIGN KEY to stored_credentials.
-- scheduled_snippets: the same, plus snippet BLOB and off_reason TEXT, with name and body kept
-- until link.rs runs (body stays encrypted with the data key).
```

**Decisions:**
- **Monitoring:** `monitor::round` walks `hub::open::moved_accounts`. For each workspace host where `monitor_for(...).0` is true, it gets the scope from `monitor_for`. `stored::all` and `Kept` are no longer used.
- **Tunnels:** rows stay keyed by (user, host). `tunnels::start_all` and `refresh` take the credential from `hub::open::target`. A tunnel whose host is gone stops with the reason `Its host was deleted.` The row is kept.
- **Schedules:** a run reads the snippet item's current body. If the host or snippet is gone, the server sets `enabled = 0` and `off_reason` to `Its host was deleted.` or `Its snippet was deleted.` and sends one notice. The row is not deleted. Run output keeps its encryption with the data key.
- **Unattended host key:** when the key is new or changed, the tunnel, check or run stops and sends one notice through `notify.rs`: `<host>: the host key is new or changed. Connect once from an app to check it.`
- **Linking** (`link::account(state, uid)`, run when an account becomes moved and at start for moved accounts that are not linked yet):
  - Each schedule whose `snippet` is NULL gets the snippet in its host's workspace whose name and decrypted body are equal. With no match, the schedule turns off with `off_reason = "Pick its snippet again to turn it on."`.
  - Tunnels and metrics need nothing more, because their `host` is already the vault host id.
- An account that is not moved: every endpoint and loop answers or skips with `NotMoved`, and the apps show `Unlock once in the app to switch over.`

- [ ] **Step 1: Write the failing tests** against SSH test servers on 127.0.0.1:

```rust
fn monitoring_follows_the_hosts_setting()       // host with metrics on in its folder → samples appear; turn off in item → stop
fn a_tunnel_survives_the_move()                 // row from before (seeded by old migration) → forwards to 127.0.0.1 after link
fn an_old_schedule_finds_its_snippet()          // seeded old row, same name/body snippet → snippet set, runs
fn an_old_schedule_without_its_snippet_turns_off() // off_reason "Pick its snippet again to turn it on."
fn editing_the_snippet_changes_what_runs()
fn a_deleted_host_turns_its_schedule_off()      // off_reason "Its host was deleted.", row still listed
fn an_unknown_host_key_stops_and_notifies()     // no KnownHost → no run, one notice with the exact text
fn an_unmoved_account_runs_nothing()            // no samples, no tunnel, NotMoved on the list endpoints
```

- [ ] **Step 2:** Run `cargo test -p opnterm-server --test hub_work`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p opnterm-server -p opnterm-ui -p opnterm-web-core -p opnterm-mobile --features gpui_platform/runtime_shaders` and the wasm clippy. Expected: pass.
- [ ] **Step 5:** Commit `feat(server): tunnels, checks and schedules use the workspace's hosts`. Push Tasks 11 to 13 and wait for green CI.

---

## Part 5: level 1 and level 2 go

When this part ends, there is no handoff, no kept credential, and no per-host or per-folder server sessions setting. Only the admin's switch and the per-account permission are left.

### Task 14: Remove them from the server and the protocol

**Files:**
- Delete `apps/opnterm-server/src/sessions/stored.rs`, the handoff code in `sessions/mod.rs`, the `/v1/server-sessions/handoff` and `/v1/server-sessions/stored*` routes, and their tests (`tests/server_sessions_stored.rs` once its useful cases have moved to `hub_work.rs`).
- Modify `apps/opnterm-server/src/db.rs` with one migration: `DROP TABLE stored_credentials`, and `DELETE FROM settings WHERE key = 'server_sessions_stored'`.
- Modify `crates/opnterm-proto/src/server_sessions.rs`: remove `Level`, `SealedBundle`, `HandoffResponse` and the bundle `seal`/`open`, and keep `generate_secret`, `public_key` and `fingerprint`. `Policy` becomes `{ on: bool }`.
- Modify `crates/opnterm-proto/src/level2.rs`: remove `StoreRequest`, `ScopeRequest`, `Stored`, `StoredList` and `MonitorExtras`.
- Modify `sessions/{live,attach,screen}.rs`, `api/admin.rs` and `admin_cli.rs`.
- Test: `apps/opnterm-server/tests/{server_sessions,security}.rs`.

**Decisions:**
- The admin's switch keeps the `server_sessions_per_session` settings key, so an existing server keeps its choice. Its label is `Server sessions`. A new server has it on.
- `server_sessions_log.level` is still written as `"hub"` for new rows, so old rows still read.

- [ ] **Step 1: Write the failing tests:** `fn the_old_endpoints_are_gone()` (handoff and stored paths → 404), `fn the_admin_switch_turns_everything_off()` (off: start, tunnels and schedules answer `ServerSessionsOff`; the monitor loop skips), and `fn upgrading_drops_kept_credentials()` (a database at the previous version with a `stored_credentials` row migrates, and the table is gone).
- [ ] **Step 2:** Run `cargo test -p opnterm-server`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the full checks from Global Constraints. Expected: pass.
- [ ] **Step 5:** Commit `refactor(server)!: remove level 1 handoffs and level 2 kept credentials`.

### Task 15: Remove them from the apps

**Files:**
- Remove `ServerSessions` and the `server_sessions` field from `crates/opnterm-core/src/{model,inherit,forms,export}.rs`, along with `keeps_credential`, `InheritField::ServerSessions` and `changed_scopes`. Old items keep the field through the unknown-field overlay.
- Delete `crates/opnterm-ui/src/{level2_dialogs.rs,workspace_settings/level2.rs}` and their uses in `server_sessions.rs`, `folder_panel.rs`, `host_editor/routing.rs` and `workspace_settings.rs`.
- Delete `crates/opnterm-sync/src/level2.rs`, apart from the tunnel, schedule and metrics calls, which move to `crates/opnterm-sync/src/hub_work.rs`.
- Delete `apps/opnterm-web/src/kept.rs` and the server sessions choice in `apps/opnterm-web/src/host_editor/{routing,monitoring}.rs`.
- Remove the same from `crates/opnterm-mobile/src/{server_sessions,hosts_about}.rs`, and from the Android `HostEditor.kt`, `HostEditorSection.kt` and `SettingsPages.kt`.
- Test: `crates/opnterm-core/tests/{inherit,export}.rs`, `crates/opnterm-state/tests/sidebar.rs`, web spec, and Android JVM tests.

**Decisions:**
- **Connect from** (`Route::Direct`/`ViaServer`) is the only per-host choice left. The **Server** badge shows for every host whose tab runs on the server, with nothing to turn on.
- Settings › Server keeps the sessions key row (`sessions_key_view`). Its access text has one case for "on", which reads `The server runs sessions, tunnels and checks for your server workspaces.`

- [ ] **Step 1: Write the failing tests:** `fn old_items_with_the_setting_still_load()` (a host JSON with `"server_sessions": {"Value": "Stored"}` loads, and saving keeps the key), and `fn no_page_offers_keeping_a_credential()`. The second is a web spec and a JVM test, and both check that the texts `Kept`, `Keep on server` and `Per session` are absent.
- [ ] **Step 2:** Run them. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the full checks from Global Constraints, the web spec and `./gradlew test`. Expected: pass.
- [ ] **Step 5:** Commit `refactor!: remove the server sessions setting and kept credentials from the apps`. Push Tasks 14 and 15 and wait for green CI.

---

## Part 6: the docs

### Task 16: Security model, server guide and release notes

**Files:** Modify `docs/SECURITY-MODEL.md`, `docs/SERVER.md`, `docs/INSTALLING.md` and `docs/FEATURES.md`. Create `docs/superpowers/plans/RELEASE-NOTES-hub.md` for Sean to paste into the release, which he decides.

**What they must say** (plain words, short sentences):
- **SECURITY-MODEL:** The server can read its workspaces. Someone who takes over the running server, or gets its database and its sessions key together, can read every host and credential in them. The database or a backup alone holds them only encrypted. Local workspaces never reach the server. Replace the level 1 and level 2 rows of the table with one row for "a moved account". The "not yet reviewed" notes stay.
- **SERVER:** The sessions key is required. Keep a copy of `.env` apart from backups. Explain what losing it means: features stop until the next unlock, and nothing is lost. Explain rotation with `OPNTERM_SESSIONS_KEY_PREVIOUS`. Remove the level 1 and level 2 sections, and describe the admin switch.
- **Release notes:** Update every app and the server together. Old apps say "Update the app or the server", new ones say `Update OpnTerm to keep syncing.`, and both mean "update". Unlock once in each account and answer the question. A server without a sessions key does not start. Give the one command to make one.

- [ ] **Step 1:** Run `grep -rn -i "level 1\|level 2\|kept credential\|handoff" docs/*.md`. Expected: matches, which show what to change.
- [ ] **Step 2:** Write the changes.
- [ ] **Step 3:** Run the same grep. Expected: no matches outside history sections and `docs/superpowers/`.
- [ ] **Step 4:** Commit `docs: the server is the hub`. Push and wait for green CI.
