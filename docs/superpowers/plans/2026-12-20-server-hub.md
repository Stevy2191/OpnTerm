<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# The Server Becomes the Hub (#131, piece 1) Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** Each server workspace gets its own key that the server holds too. After one unlock, the server runs tunnels, Dashboard checks, scheduled snippets and server sessions from the workspace's own hosts and credentials. Level 1 and level 2 go away.

**Architecture:** `opnterm-vault` gets a per-workspace key and an item AAD that names the workspace. The apps keep that key as an account-sealed sync item (`workspace_key`). They seal it to the server's sessions key and register it in a new `workspaces` table. The server opens a workspace's items in memory only. It resolves hosts with the same `opnterm-core` code the apps use. It builds the `server_sessions::Target` that `sessions::connect` already takes, so the code that connects stays as it is.

**Tech Stack:** Rust, rusqlite (server), axum, XChaCha20-Poly1305 + X25519 + HKDF-SHA256 (existing crates), GPUI (desktop), Leptos/wasm (web), uniffi + Compose (Android).

**Spec:** `docs/superpowers/specs/2026-12-20-server-hub-design.md`. Its section "Settled after the builder check" is binding. Where it and an earlier section differ, it wins. Pre-flight rulings: `.superpowers/sdd/2026-12-20-server-hub/preflight.md`.

## Global Constraints

- Follow `CLAUDE.md`. Commit on `main` as Stevy2191, with conventional messages and no Claude trailers. Leave untracked files that are not yours alone, because another builder works in the same tree.
- SPDX header on every new source file. Use `// SPDX-License-Identifier: AGPL-3.0-or-later` in `apps/opnterm-server` and `# SPDX-License-Identifier: AGPL-3.0-or-later` in `deploy/`. Use GPL-3.0-or-later everywhere else.
- **No new external crates.** Use what the workspace already has: `chacha20poly1305`, `hkdf`, `sha2`, `curve25519-dalek` through `opnterm-proto`'s `seal` feature, and `uuid` v5. A new dependency edge on an existing workspace crate is allowed, but the task that adds it must name it. This plan adds only one: `opnterm-server` gets `opnterm-sync` in `[dependencies]` (Task 11). The server must still build without GPUI. Check with `cargo tree -p opnterm-server -e normal | grep -c gpui`, which must print `0`.
- Before each push run `cargo fmt --check`, `cargo clippy --workspace --all-targets --features gpui_platform/runtime_shaders -- -D warnings` and `cargo test --workspace --features gpui_platform/runtime_shaders`. Web changes also need `cargo clippy -p opnterm-web-core -p opnterm-web --target wasm32-unknown-unknown -- -D warnings`. CI runs the same checks without the feature flag, and that flag is only needed on Sean's Mac.
- **Every task leaves CI green.** Push after each part, and wait for green before the next one.
- **Tests use only loopback or made-up addresses** (127.0.0.1, `192.0.2.0/24`, `example.test`). Sessions keys and workspace keys are generated in the test. Never read a real key file, `.env`, host or gateway.
- **Every test has a body with real assertions** that use the values given here. No test may be only a name and a comment.
- **Never log secrets or opened item contents.** Do not log workspace keys, sealed or opened item bodies, `Target` secrets, or snapshots. Every new type that holds a key gets a redacting `Debug`, like `ServerKeys`.
- The server opens items in memory only. It never writes them out readable.
- Colours come from theme tokens only. The web bundle stays under 3584 KiB gzipped.
- User-facing words are plain English in short sentences. These strings are fixed and each has one home, the constants in `opnterm_proto::hub` (Task 2). Every app, the server and the tests use those constants:
  - `NOT_MOVED = "Unlock once in the app to switch over."`
  - `UPDATE_TO_SYNC = "Update OpnTerm to keep syncing."`
  - `HAND_OVER_QUESTION = "Hand your server workspaces to this server? Its key: "`. It is followed by `pin::fingerprint` of the sessions key (`SHA256:...`).
- Local workspaces never reach the server. No new code path may read, push or register a `WorkspaceKind::Local` workspace.
- "Unlock with the account", run history, approvals, passkey unlock, account recovery and admin escrow keep their account-level keys, unchanged.
- No release. Sean decides when to release. API version 2 breaks old apps on purpose, so the parts below go out together in one release.

## Review Focus

1. **A device that is far behind, or new, pulls a workspace's items.** The workspace's key item must open before any item sealed with that key, also when a page boundary falls between them. Nothing is dropped. (Tasks 5, 7)
2. **Another device edits a host while a move is running,** including a device that has no workspace key yet. The edit is kept, and the workspace still becomes "moved". (Tasks 6, 8)
3. **The server's key file is lost or replaced.** The items stay as they are. Server features stop and show `NOT_MOVED`. The next unlock hands over the same workspace keys without sealing items again, and a changed key that is not pinned is refused with both fingerprints shown. (Tasks 6, 8)
4. **Old leftovers on the server:** deleted items, kinds this app does not know, items written by a newer app, and items of deleted workspaces. The move must still finish, and those items are sealed again byte for byte. (Tasks 3, 8)
5. **A host the server can't run:** its key is new or changed, its login is asked for when connecting, it uses an agent or a proxy command, it has port forwards, or its schedule's host or snippet was deleted. Sessions connect directly and say why. Tunnels and checks stop and send a notice. A schedule turns off with a message. Nothing is deleted or dropped silently. (Tasks 11, 12, 13)

## Files

| File | Responsibility |
|---|---|
| `crates/opnterm-vault/src/workspace_key.rs` (new) | `WorkspaceKey`, its fingerprint, the workspace item AAD, sealing an item |
| `crates/opnterm-proto/src/hub.rs` (new) | Wire types of `/v1/workspaces`, the fixed texts, and sealing a workspace key to the sessions key (`seal` feature) |
| `crates/opnterm-core/src/workspace_key.rs` (new) | The `workspace_key` record: its id and payload |
| `crates/opnterm-core/src/hub_target.rs` (new) | Host → `Target` from a snapshot, for the server |
| `crates/opnterm-sync/src/envelope.rs` | Seal and open with either key, and seal raw bytes again |
| `crates/opnterm-sync/src/snapshot.rs` (new) | Opened envelopes → workspace snapshots, shared by the web page and the server |
| `crates/opnterm-sync/src/hub_move.rs` (new) | The move, as a step machine like `engine::Round` |
| `apps/opnterm-server/src/hub/{mod,keys,api,open,link}.rs` (new) | The workspaces table and its endpoints, keys in memory and rotation, opening a workspace, linking old rows |
| `apps/opnterm-server/src/api/sync.rs` | Push checks and the per-item seal marker |
| `apps/opnterm-server/src/sessions/{work,live,tunnels,monitor,schedules}.rs` | Run from workspace hosts instead of `stored::open` |

---

## Part 1: keys and the item format

When this part ends, the libraries can seal and open with workspace keys. Nothing uses them yet, so the apps behave as before.

### Task 1: The workspace key

**Files:** Create `crates/opnterm-vault/src/workspace_key.rs`. Modify `crates/opnterm-vault/src/lib.rs` (`mod` and `pub use`). Test: `crates/opnterm-vault/tests/primitives.rs`.

**Interfaces, produces:**

```rust
pub struct WorkspaceKey(Key32);                 // Debug: exactly "WorkspaceKey(<redacted>)"
impl WorkspaceKey {
    pub fn generate() -> WorkspaceKey;
    pub fn from_bytes(b: [u8; 32]) -> WorkspaceKey;
    pub fn as_bytes(&self) -> &[u8; 32];
    pub fn duplicate(&self) -> WorkspaceKey;   // like UnlockedVault::duplicate; no Clone
    pub fn fingerprint(&self) -> String;        // "wk:" + lowercase hex of 16 bytes of HKDF-SHA256(key, info "opnterm workspace key id")
    pub fn encrypt_item(&self, id: Uuid, version: u64, ws: Uuid, plain: &[u8]) -> Vec<u8>;
    pub fn decrypt_item(&self, id: Uuid, version: u64, ws: Uuid, sealed: &[u8]) -> Result<Vec<u8>, VaultError>;
}
pub fn workspace_item_aad(id: Uuid, version: u64, ws: Uuid) -> [u8; 40]; // id ‖ version BE ‖ ws
```

The fingerprint tells "the same key handed over again" from "another key". It is derived with HKDF, so it reveals nothing about the key. It is hex because `opnterm-vault` has no base64.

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
    assert_eq!(WorkspaceKey::generate().decrypt_item(id, 3, ws, &ct), Err(VaultError::Tampered));
}
#[test]
fn account_and_workspace_seals_do_not_mix() {
    let k = WorkspaceKey::from_bytes([5; 32]);
    let (id, ws) = (Uuid::new_v4(), Uuid::new_v4());
    let acct = Key32::from_bytes([5; 32]);
    let by_account = seal(&acct, &item_aad(id, 1), b"x");
    assert_eq!(k.decrypt_item(id, 1, ws, &by_account), Err(VaultError::Tampered));
    let by_ws = k.encrypt_item(id, 1, ws, b"x");
    assert_eq!(open(&acct, &item_aad(id, 1), &by_ws), Err(VaultError::Tampered));
    assert_eq!(&workspace_item_aad(id, 1, ws)[..24], &item_aad(id, 1)[..]);
    assert_eq!(&workspace_item_aad(id, 1, ws)[24..], ws.as_bytes());
}
#[test]
fn fingerprint_is_stable_and_hides_the_key() {
    let k = WorkspaceKey::from_bytes([7; 32]);
    assert_eq!(k.fingerprint(), WorkspaceKey::from_bytes([7; 32]).fingerprint());
    assert_ne!(k.fingerprint(), WorkspaceKey::from_bytes([8; 32]).fingerprint());
    assert!(k.fingerprint().starts_with("wk:"));
    assert_eq!(k.fingerprint().len(), 3 + 32);
    assert!(!k.fingerprint().contains(&"07".repeat(4)));
    assert_eq!(format!("{k:?}"), "WorkspaceKey(<redacted>)");
    assert_eq!(k.duplicate().as_bytes(), &[7; 32]);
}
```

- [ ] **Step 2:** Run `cargo test -p opnterm-vault --test primitives`. Expected: does not compile, because `WorkspaceKey` is not found.
- [ ] **Step 3:** Implement with `aead::seal` and `aead::open`. Make `Key32::from_bytes` available to the test if it is not public already.
- [ ] **Step 4:** Run `cargo test -p opnterm-vault`. Expected: pass.
- [ ] **Step 5:** Commit `feat(vault): a key of its own for each server workspace`.

### Task 2: Sealing a workspace key to the server, and the wire types

**Files:**
- Create `crates/opnterm-proto/src/hub.rs`.
- Modify `crates/opnterm-proto/src/lib.rs`: `pub mod hub`, `paths`, `SyncItem`, `PushItem`, `ApiError`, `ErrorCode` and `AdminUser`.
- Modify `crates/opnterm-proto/src/server_sessions.rs`: `mod seal` becomes `pub(crate) mod seal`, and `fn key` becomes `pub(crate) fn derive(shared, ephemeral, server, info: &[u8])`. The bundle code passes its own `INFO`.
- Update every struct literal of the changed types with `workspace: None, seal: Seal::Account` or `key_fp: None`. `SyncItem`/`PushItem` literals: `apps/opnterm-server/src/api/sync.rs`, `apps/opnterm-server/examples/web_e2e_seed.rs`, `apps/opnterm-server/tests/web_account.rs`, `crates/opnterm-sync/src/engine.rs`, `crates/opnterm-sync/tests/sync.rs`, `crates/opnterm-web-core/src/{edit,cache}.rs`, `crates/opnterm-state/tests/sync_common/mod.rs`, `crates/opnterm-proto/tests/sync_types.rs`. `ApiError` literals: `apps/opnterm-server/src/error.rs`, `crates/opnterm-proto/tests/proto.rs`, `crates/opnterm-state/tests/{account,server_flow}.rs`, `crates/opnterm-sync/tests/{common/mod,flows}.rs`. `AdminUser`: the server's `api/admin.rs` builder.
- Run `grep -rn 'SyncItem {\|PushItem {\|ApiError {\|AdminUser {' crates apps --include='*.rs'` before and after to be sure none is missed.
- Test: `crates/opnterm-proto/tests/{seal,proto,sync_types}.rs`.

**Interfaces, produces:**

```rust
// lib.rs
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Seal { #[default] Account, Workspace }
// SyncItem and PushItem each gain:
#[serde(default, skip_serializing_if = "Option::is_none")] pub workspace: Option<Uuid>,
#[serde(default)] pub seal: Seal,
// ApiError gains (WorkspaceTaken carries the key the server kept):
#[serde(default, skip_serializing_if = "Option::is_none")] pub key_fp: Option<String>,
// AdminUser gains #[serde(default)] pub moved: bool,
// ErrorCode gains WorkspaceMoved (409), WorkspaceTaken (409), NotMoved (403)
pub mod paths { pub const WORKSPACES: &str = "/v1/workspaces"; }   // also "/v1/workspaces/{id}" and "/v1/workspaces/{id}/done"

// hub.rs
pub const NOT_MOVED: &str = "Unlock once in the app to switch over.";
pub const UPDATE_TO_SYNC: &str = "Update OpnTerm to keep syncing.";
pub const HAND_OVER_QUESTION: &str = "Hand your server workspaces to this server? Its key: ";
pub const KEY_FORMAT: u32 = 1;
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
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

All the wire structs derive `Clone, Debug, PartialEq, Serialize, Deserialize`.

**Decisions:**
- The seal is the level 2 seal: ephemeral X25519, `seal::derive` with info `opnterm workspace key v1`, and XChaCha20-Poly1305. The AAD is info ‖ format ‖ fingerprint length and fingerprint ‖ user ‖ workspace ‖ ephemeral. `seal::derive` stays when the bundle code goes in Task 14.
- `seal` on the wire says which key sealed the item. `workspace` is the app's claim of which workspace the item belongs to. Pulled items that were stored before the move have `workspace: None`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_workspace_key_opens_only_for_its_account_and_workspace() {
    let secret = generate_secret(); let public = public_key(&secret);
    let (user, ws, key) = (Uuid::new_v4(), Uuid::new_v4(), [9u8; 32]);
    let s = seal_workspace_key(&public, user, ws, &key).unwrap();
    assert_eq!(s.key, fingerprint(&public));
    assert_eq!(*open_workspace_key(&secret, &s).unwrap(), key);
    assert!(open_workspace_key(&secret, &SealedWorkspaceKey { user: Uuid::new_v4(), ..s.clone() }).is_err());
    assert!(open_workspace_key(&secret, &SealedWorkspaceKey { workspace: Uuid::new_v4(), ..s.clone() }).is_err());
    assert!(open_workspace_key(&generate_secret(), &s).is_err());
}
#[test]
fn a_bundle_is_not_a_workspace_key() {
    let secret = generate_secret(); let public = public_key(&secret);
    let (user, host) = (Uuid::new_v4(), Uuid::new_v4());
    let b = seal(&public, user, host, Level::Stored, 1_700_000_000, &target()).unwrap();
    let s = SealedWorkspaceKey { format: KEY_FORMAT, key: b.key.clone(), user, workspace: host,
        ephemeral: b.ephemeral.clone(), sealed: b.sealed.clone() };
    assert!(open_workspace_key(&secret, &s).is_err());
}
#[test]
fn older_sync_items_still_parse() {
    let i: SyncItem = serde_json::from_value(json!({"id": ID, "version": 2, "revision": 5, "ciphertext": "AAAA"})).unwrap();
    assert_eq!((i.workspace, i.seal), (None, Seal::Account));
}
#[test]
fn seal_round_trips() {
    let p = PushItem { workspace: Some(WS), seal: Seal::Workspace, ..push() };
    let v = serde_json::to_value(&p).unwrap();
    assert_eq!(v["seal"], "workspace");
    assert_eq!(serde_json::from_value::<PushItem>(v).unwrap(), p);
}
#[test]
fn workspace_taken_carries_the_kept_key() {
    let e: ApiError = serde_json::from_value(json!({"code": "workspace_taken", "message": "m", "key_fp": "wk:00"})).unwrap();
    assert_eq!((e.code, e.key_fp.as_deref()), (ErrorCode::WorkspaceTaken, Some("wk:00")));
    assert_eq!(ErrorCode::WorkspaceTaken.http_status(), 409);
    assert_eq!(ErrorCode::NotMoved.http_status(), 403);
}
```

- [ ] **Step 2:** Run `cargo test -p opnterm-proto --features seal`. Expected: does not compile.
- [ ] **Step 3:** Implement. Leave `API_VERSION` at 1 here.
- [ ] **Step 4:** Run `cargo test --workspace --features gpui_platform/runtime_shaders`. Expected: pass, with every literal updated.
- [ ] **Step 5:** Commit `feat(proto): workspace keys for the server, and which key sealed an item`.

### Task 3: The `workspace_key` record and envelopes sealed with it

**Files:**
- Create `crates/opnterm-core/src/workspace_key.rs`.
- Modify `crates/opnterm-core/src/{lib,store}.rs`: add `RecordKind::WorkspaceKey`, `"workspace_key"`, synced, and `ALL` grows to 16.
- Modify `crates/opnterm-core/src/export.rs`: leave the kind out.
- Modify `crates/opnterm-web-core/src/view.rs`: `VaultView::decrypt`'s `match` skips the new kind.
- Modify `crates/opnterm-sync/src/envelope.rs`.
- Update every other exhaustive `match` over `RecordKind` that the compiler names.
- Test: unit tests in `envelope.rs`, `crates/opnterm-core/tests/export.rs`, and the classification test in `crates/opnterm-core/src/store.rs`.

**Interfaces, produces:**

```rust
// opnterm-core
pub fn workspace_key_id(ws: WorkspaceId) -> Uuid;            // Uuid::new_v5(&ws.0, b"opnterm workspace key")
#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct WorkspaceKeyRecord { pub key: String /* base64, 32 bytes */, pub fingerprint: String }
impl WorkspaceKeyRecord { pub fn new(k: &WorkspaceKey) -> Self; pub fn key(&self) -> Option<WorkspaceKey>; }
// Debug: "WorkspaceKeyRecord { fingerprint: .., key: <redacted> }"

// opnterm-sync envelope
pub enum ItemKey<'a> { Account(&'a UnlockedVault), Workspace(Uuid, &'a WorkspaceKey) }
pub fn seal_with(key: ItemKey<'_>, id: Uuid, version: u64, env: &Envelope) -> Vec<u8>;
pub fn open_with(key: ItemKey<'_>, id: Uuid, version: u64, ct: &[u8]) -> Result<Envelope, SyncError>;
/// Opens with `from`, seals the same bytes with `to` at `to_version`, and returns
/// them with the envelope's workspace. Never parses beyond `{"w": ..}`:
/// newer formats, unknown kinds and deletion markers come out byte for byte.
pub fn reseal_raw(from: ItemKey<'_>, to: ItemKey<'_>, id: Uuid, from_version: u64,
                  to_version: u64, ct: &[u8]) -> Result<(Vec<u8>, Uuid), SyncError>;
// seal/open stay as wrappers of ItemKey::Account
```

**Decisions:**
- There is one `workspace_key` record per workspace, with id `workspace_key_id(ws)`, filed under that workspace. It is always sealed with the **account** key, so every device of the account can open it.
- `open_with(ItemKey::Workspace(ws, k), ..)` refuses an envelope whose `workspace` is not `ws`, with `SyncError::Protocol("an item names another workspace")`. `reseal_raw` refuses the same way when `to` is `Workspace(ws, ..)` and the peeked `w` is not `ws`.
- The record is never shown in a workspace, never exported, and never part of `WorkspaceSnapshot`.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn a_workspace_sealed_item_names_its_workspace() {
    let (ws, other) = (Uuid::new_v4(), Uuid::new_v4());
    let k = WorkspaceKey::generate(); let id = Uuid::new_v4();
    let ct = seal_with(ItemKey::Workspace(ws, &k), id, 1, &env(ws));
    assert_eq!(open_with(ItemKey::Workspace(ws, &k), id, 1, &ct).unwrap().workspace, ws);
    assert!(open_with(ItemKey::Workspace(other, &k), id, 1, &ct).is_err());
    let lying = seal_with(ItemKey::Workspace(ws, &k), id, 1, &env(other));
    assert!(matches!(open_with(ItemKey::Workspace(ws, &k), id, 1, &lying), Err(SyncError::Protocol(_))));
    assert!(open(&vault(), id, 1, &ct).is_err());
}
#[test]
fn reseal_keeps_newer_items_byte_for_byte() {
    let v = vault(); let (ws, id) = (Uuid::new_v4(), Uuid::new_v4()); let k = WorkspaceKey::generate();
    let plain = format!(r#"{{"w":"{ws}","k":"future_kind","f":{},"x":false,"t":1,"d":{{"z":1}},"extra":true}}"#, RECORD_FORMAT + 1);
    let ct = v.encrypt_item(id, 4, plain.as_bytes());
    let (out, w) = reseal_raw(ItemKey::Account(&v), ItemKey::Workspace(ws, &k), id, 4, 5, &ct).unwrap();
    assert_eq!(w, ws);
    assert_eq!(k.decrypt_item(id, 5, ws, &out).unwrap(), plain.as_bytes());
    assert!(reseal_raw(ItemKey::Account(&v), ItemKey::Workspace(Uuid::new_v4(), &k), id, 4, 5, &ct).is_err());
}
#[test]
fn workspace_key_record_round_trips_and_hides_the_key() {
    let k = WorkspaceKey::from_bytes([3; 32]);
    let r = WorkspaceKeyRecord::new(&k);
    let back: WorkspaceKeyRecord = serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
    assert_eq!(back.key().unwrap().as_bytes(), &[3; 32]);
    assert_eq!(back.fingerprint, k.fingerprint());
    assert!(!format!("{r:?}").contains(&r.key));
}
#[test]
fn workspace_key_kind_is_synced_and_not_exported() {
    assert!(RecordKind::WorkspaceKey.is_synced());
    assert_eq!(RecordKind::parse("workspace_key"), Some(RecordKind::WorkspaceKey));
    // export of a workspace holding a workspace_key record: no "workspace_key" in the JSON
}
```

Give the last test a real export call: use the existing helper in `crates/opnterm-core/tests/export.rs` on a store with one host and one `workspace_key` record, and assert that the output does not contain `"workspace_key"`.

- [ ] **Step 2:** Run `cargo test -p opnterm-sync --lib envelope` and `cargo test -p opnterm-core`. Expected: does not compile.
- [ ] **Step 3:** Implement. `reseal_raw` peeks with `#[derive(Deserialize)] struct Peek { w: Uuid }`. Serde ignores the other fields, and the peek never writes anything back.
- [ ] **Step 4:** Run `cargo test --workspace --features gpui_platform/runtime_shaders`. Expected: pass.
- [ ] **Step 5:** Commit `feat(sync): seal a workspace's items with its own key`. Push Tasks 1 to 3 and wait for green CI.

---

## Part 2: the server keeps workspaces

When this part ends, the server has the table, the checks and the move endpoints. No app calls them yet, and accounts that are not moved sync exactly as before. Level 1 and 2 still run. API version 2 ships here, together with the apps built from the same commit.

### Task 4: The sessions key is required

**Files:**
- Modify `apps/opnterm-server/src/config.rs`: `sessions_key: Zeroizing<[u8; 32]>`.
- Modify `apps/opnterm-server/src/lib.rs`: `AppState.sessions_key: sessions::SessionsKey`.
- Modify every place that uses `state.sessions_key` as an `Option`: `sessions/{mod,stored,monitor,schedules}.rs`, `api/{info,auth,passkey}.rs` (`auth.rs:240,731`, `passkey.rs:88,592`).
- Modify `apps/opnterm-server/tests/common/mod.rs`. `command_with` always sets a generated `OPNTERM_SESSIONS_KEY` unless `extra` sets one, so `Server::start_with`, `run_args` and `run_expect_exit` all get it.
- Update the tests that expected a server without a key: `tests/server_sessions.rs:70-100`, `tests/passkeys.rs:~540-555`, and `tests/server_sessions_stored.rs:491`.
- Test: `config.rs` unit tests and `apps/opnterm-server/tests/api.rs`.

**Decisions:**
- The config error without a key reads: `OPNTERM_SESSIONS_KEY is required. Make one with: openssl rand -base64 32, and put it in .env (deploy/install.sh does this for new installs).`
- `deploy/install.sh` already calls `ensure_sessions_key` on install (line 2414). If the upgrade path does not call it, add the call there and keep the AGPL header.
- `/v1/info` always publishes the key.

- [ ] **Step 1: Write the failing tests**

```rust
#[test]
fn sessions_key_is_required() {
    let e = cfg(&[]).err().unwrap();
    assert!(e.contains("OPNTERM_SESSIONS_KEY is required"));
    assert!(e.contains("openssl rand -base64 32"));
}
// tests/api.rs
#[test]
fn a_server_without_a_sessions_key_stops() {
    let dir = tempdir();
    let (status, stderr) = run_expect_exit_with(dir.path(), &random_secret(), &[("OPNTERM_SESSIONS_KEY", "")]);
    assert!(!status.success());
    assert!(stderr.contains("openssl rand -base64 32"));
}
```

Change the old `fn sessions_key()` test so its empty case expects this error. In the updated no-key tests, assert that `/v1/info` returns `sessions_key` with 32 bytes.

- [ ] **Step 2:** Run `cargo test -p opnterm-server --lib config`. Expected: FAIL.
- [ ] **Step 3:** Implement. Remove the `Option` branches that answered `ServerSessionsOff` for "no key".
- [ ] **Step 4:** Run `cargo test -p opnterm-server`. Expected: pass.
- [ ] **Step 5:** Commit `feat(server)!: the sessions key is required`.

### Task 5: The workspaces table, the seal marker and the push checks

**Files:** Modify `apps/opnterm-server/src/db.rs` (one new migration), `apps/opnterm-server/src/api/sync.rs`, `apps/opnterm-server/src/error.rs` (`UnsupportedApiVersion`'s message becomes `hub::UPDATE_TO_SYNC`), `crates/opnterm-proto/src/lib.rs` (`API_VERSION = 2`), `crates/opnterm-sync/src/error.rs` (`version_text`), `crates/opnterm-proto/tests/proto.rs`, and `crates/opnterm-sync/tests/flows.rs:434`. Test: `apps/opnterm-server/tests/sync.rs`.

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

**Push rules** (`push_one`, per item, before the version check). `look` is `opnterm_core::look::account_look_workspace(AccountId(uid))`, `key_item(W)` is `workspace_key_id(W)`, `info(W)` is `workspace_info_id(W)`, and "moved" is `users.hub_moved IS NOT NULL`:

| Item | Accepted when | Otherwise |
|---|---|---|
| `Seal::Account`, `workspace: None` | the account is not moved (the apps of Parts 1–2 still send this) | `Rejected WorkspaceMoved` |
| `Seal::Workspace`, `workspace: None` | never | `Rejected BadRequest` |
| `Seal::Workspace`, W | W is a row of this account, and `key_item(W)` is already stored | `Rejected BadRequest` (W with no row is refused, as the spec says) |
| `Seal::Account`, W = `look` | always | |
| `Seal::Account`, id = `key_item(W)` | base 0 only (the key is written once) | `Rejected BadRequest` |
| `Seal::Account`, id = `info(W)`, `deleted: true` | always (a deletion marker anyone of the account can read; see Task 6) | |
| `Seal::Account`, other W | the account is not moved and W has no row, or W is `moving` | `Rejected WorkspaceMoved` |

Pulls return `workspace` and `seal` (0 and 1 → `Account`). A push stores `seal` as 1 or 2. A row of seal 0 stays 0 until a push replaces it.

- [ ] **Step 1: Write the failing tests** in `tests/sync.rs`, with raw JSON pushes and made-up ids. Mark accounts and workspaces moved by writing to the database through the test's db path, as other tests there do.

```rust
#[test] fn an_unmoved_account_syncs_as_before() {
    // push {workspace: absent, seal: absent} → accepted; pull shows seal "account", no workspace
}
#[test] fn a_moved_account_needs_the_workspace_named() {
    // hub_moved set: push without workspace → rejected, code "workspace_moved"
}
#[test] fn a_moved_workspace_takes_only_its_key() {
    // row W 'moved', key_item(W) stored: Account push to W → "workspace_moved";
    // Workspace push to W → accepted; pull: seal "workspace", workspace == W
}
#[test] fn workspace_seal_needs_a_registered_workspace() {
    // Workspace push for W with no row → "bad_request"; row but no key item → "bad_request"
}
#[test] fn the_look_stays_account_sealed() {
    // moved account: Account push to account_look_workspace(uid) → accepted
}
#[test] fn the_key_item_is_written_once() {
    // key_item(W) base 0 → accepted; base 1 → "bad_request"
}
#[test] fn a_workspace_deletion_marker_may_use_the_account_key() {
    // W moved: Account push of info(W), deleted true → accepted; deleted false → "workspace_moved"
}
#[test] fn old_rows_pull_as_account_sealed() {
    // a row inserted with seal 0, workspace NULL → pull JSON has no "workspace" and "seal": "account"
}
#[test] fn an_old_app_is_told_to_update() {
    // header OpnTerm-Api: 1 → 400, code "unsupported_api_version", message == UPDATE_TO_SYNC
}
```

Each comment above names exactly what the test body asserts. Write it out with `post_auth` and `assert_eq!` on the status, `results[0].status`, `results[0].code`, and the pulled fields.

- [ ] **Step 2:** Run `cargo test -p opnterm-server --test sync`. Expected: FAIL.
- [ ] **Step 3:** Implement. `version_text(Some(v)) if v > API_VERSION` and `version_text(None)` both return `UPDATE_TO_SYNC`. Old apps keep their own built-in text, which this cannot change. Update `proto.rs` to `assert_eq!(API_VERSION, 2)`, and `flows.rs:434` to `.contains(UPDATE_TO_SYNC)`.
- [ ] **Step 4:** Run `cargo test --workspace --features gpui_platform/runtime_shaders`. Expected: pass. The apps still push `workspace: None` to accounts that are not moved, and that is accepted.
- [ ] **Step 5:** Commit `feat(server)!: file items by workspace and refuse old seals in moved workspaces`.

### Task 6: The move endpoints, the server's copy of the keys, and rotation

**Files:**
- Create `apps/opnterm-server/src/hub/{mod,keys,api}.rs`.
- Move `stored::rotate` and `reseal_column` into `hub/keys.rs`. `lib.rs:148` calls `hub::keys::rotate` instead, and `stored.rs` keeps only a `reseal_bundles` helper that `rotate` calls until Task 14.
- Modify `apps/opnterm-server/src/api/mod.rs` (routes), `apps/opnterm-server/src/lib.rs` (`AppState.hub_keys`), `apps/opnterm-server/src/error.rs` (`AppError::Taken(String)` → `WorkspaceTaken` with `key_fp`), and `apps/opnterm-server/src/api/admin.rs` (`AdminUser.moved`).
- Test: create `apps/opnterm-server/tests/hub.rs`.

**Interfaces, produces:**
- `GET /v1/workspaces` → `WorkspaceList`.
- `PUT /v1/workspaces/{id}` with `RegisterRequest` → `WorkspaceRow`:
  - With no row, it registers W as `moving`, both before and after the account is moved. A new workspace starts `moving`, and the app calls done right away.
  - A row with the same `key_fp` gets new `sealed` and `sealed_to`. This covers a retry and a lost key file.
  - A row with another `key_fp` answers `409 WorkspaceTaken` with `ApiError.key_fp` = the stored one.
  - `sealed.user` must equal the caller and `sealed.workspace` must equal `{id}`, or the answer is `403 Forbidden`.
  - `sealed.key` must equal the current sessions key's fingerprint, or the answer is `409 SessionsKeyChanged`.
  - The server opens the sealed key right away. If it does not open, the answer is `400`.
- `POST /v1/workspaces/{id}/done` → `DoneResponse`. `left` = rows with `workspace = W AND seal = 1 AND id != key_item(W) AND id != info(W)`, plus every `seal = 0` row of the account. The server cannot tell which workspace an old row belongs to, so it must count them all, to keep the spec's "none of its items is still sealed the old way". When `left` is 0, W becomes `moved`. The account becomes moved (`users.hub_moved = now`) when every row is `moved`.
- `DELETE /v1/workspaces/{id}` removes the row, the server's sealed key and every item of W, except the deletion marker `info(W)`. This exception refines the spec so that devices that are behind still learn W is gone. The stored `info(W)` must be `deleted = 1` with `seal = 1` (Task 5), or the answer is `409`. The server needs no workspace key for this, so it works after a lost key file.
- `hub::keys::HubKeys` holds `Mutex<HashMap<(String, Uuid), Arc<WorkspaceKey>>>`, with `fn get(&self, state: &State, uid: &str, ws: Uuid) -> Result<Arc<WorkspaceKey>, AppError>`. It is filled when the server opens a sealed copy and emptied for a workspace when its row changes. A copy whose `sealed_to` is not the current key gives `AppError::Api(NotMoved, NOT_MOVED)`.
- `hub::keys::rotate(state) -> Result<usize, AppError>` runs at start:
  - workspace keys sealed to `sessions_key_previous` are sealed again to the current key;
  - kept bundles (until Task 14), `scheduled_snippets.body`, `snippet_runs.output` and `account_unlocks.part` are sealed again with `reseal_column`, as today;
  - workspace keys that open with neither key stay as they are, and `server_can_open` is false for them.

- [ ] **Step 1: Write the failing tests** in `tests/hub.rs`. Each test makes a sessions key and workspace keys in the test. Seal items with `opnterm-vault` and `opnterm-proto` directly, since `opnterm-sync` is a dev-dependency already.

```rust
#[test] fn register_then_done_moves_the_account() {
    // PUT W (fresh key) → state "moving"; push key_item(W) then 2 Workspace items;
    // POST done → {workspace_moved: true, account_moved: true, left: 0}; GET → moved true
}
#[test] fn done_waits_for_items_still_sealed_the_old_way() {
    // register W, push 1 Account item tagged W → done.left == 1, workspace_moved false
}
#[test] fn old_rows_hold_every_workspace() {
    // a seal-0 row (inserted before register) → done.left == 1, workspace_moved false, account_moved false
}
#[test] fn the_first_device_wins() {
    // PUT W key A → ok; PUT W key B → 409 "workspace_taken", key_fp == A.fingerprint(); PUT W key A again → 200
}
#[test] fn a_lost_key_file_needs_one_hand_over() {
    // restart with a new OPNTERM_SESSIONS_KEY: GET shows server_can_open false; item ciphertexts equal before/after;
    // PUT same key_fp sealed to the new key → server_can_open true
}
#[test] fn rotation_reseals_workspace_keys_and_run_output() {
    // restart with new key + OPNTERM_SESSIONS_KEY_PREVIOUS=old: server_can_open true;
    // an "Unlock with the account" part stored before still opens (existing account_unlocks test flow)
}
#[test] fn a_key_sealed_to_another_server_is_refused()   // sealed.key = fp of another key → 409 "sessions_key_changed"
#[test] fn someone_elses_workspace_key_is_refused()      // sealed.user = other account → 403 "forbidden"
#[test] fn deleting_a_workspace_keeps_only_its_marker() {
    // W with 3 items; DELETE before the marker → 409; push info(W) deleted (Account) → DELETE 200;
    // pull since 0 lists only info(W) for W; GET has no row W
}
#[test] fn the_admin_list_shows_who_is_moved() // AdminUser.moved false, then true after done
```

Write each body with the server helpers in `tests/common`. The comments list the exact assertions.

- [ ] **Step 2:** Run `cargo test -p opnterm-server --test hub`. Expected: does not compile.
- [ ] **Step 3:** Implement. Log only ids, states and fingerprints.
- [ ] **Step 4:** Run `cargo test -p opnterm-server`. Expected: pass. The existing rotation tests in `tests/server_sessions_stored.rs` and `tests/passkeys.rs` must still pass.
- [ ] **Step 5:** Commit `feat(server): register workspace keys and move accounts step by step`. Push Tasks 4 to 6 and wait for green CI.

---

## Part 3: the apps do the move

When this part ends, unlocking an account on any app moves it after one question. From then on, sync uses workspace keys. The server only stores the keys so far: level 1 and 2 still serve the features.

### Task 7: Sync with workspace keys

**Files:**
- Modify `crates/opnterm-sync/src/engine.rs` (`SyncStore`, `Round`).
- Modify `crates/opnterm-core/src/sync_store.rs` to load the key records.
- Modify `crates/opnterm-web-core/src/{view,cache,account,edit}.rs`.
- Modify the push and pull mapping in `crates/opnterm-sync/src/account.rs`.
- Create `crates/opnterm-sync/tests/fake_hub/mod.rs`. Move the `SyncServer` fake there from `tests/sync.rs`, and put `#![allow(dead_code)]` at its top. `tests/sync.rs` keeps its own `PASSWORD` and `kdf()`, and `tests/common/mod.rs` is left alone.
- Test: `crates/opnterm-sync/tests/sync.rs` and the `crates/opnterm-web-core` unit tests.

**Interfaces:**
- Consumes `ItemKey`, `seal_with`, `open_with`, `workspace_key_id` and `WorkspaceKeyRecord` (Task 3).
- Produces `SyncStore::workspace_keys(&self) -> Result<Vec<(WorkspaceId, WorkspaceKey)>, StoreError>`. `AccountStore` implements it from the `workspace_key` records of `self.workspaces`.
- Produces `pub fn item_key<'a>(vault: &'a UnlockedVault, keys: &'a HashMap<WorkspaceId, WorkspaceKey>, item: &SyncItem) -> Result<ItemKey<'a>, SyncError>`. `Seal::Workspace` with `workspace: None`, or with a key not held, gives `SyncError::Protocol("a workspace key is missing")`.
- `fake_hub::SyncServer` applies Task 5's push rules and answers the four `/v1/workspaces` calls the way Task 6 does.

**Decisions:**
- **Push:**
  - A `workspace_key` record and a record of the look workspace are sealed with the account key.
  - A record of a workspace whose key this device holds is sealed with the workspace key.
  - Any other record is sealed with the account key.
  - Every `PushItem` carries `workspace: Some(r.workspace)`.
  - `plan_batch` sends dirty `workspace_key` records in a request of their own, before any other record, so a key always reaches the server before the items it opens.
- **Pull:** `apply_page` first opens every `workspace_key` item in the page and adds its key to the round's keys. Then it handles the rest in order. A conflict's `current` opens the same way.
- **The stored base** (`SyncStore::base`, the server's ciphertext of the last version) opens with the workspace key when the device holds one for that workspace and the item is not a `workspace_key` record. If that fails, it opens with the account key, since the base may predate the move.
- `Rejected WorkspaceMoved` is handled like a conflict: pull again, then retry once in pass 2.
- The web page's `VaultView::decrypt` does the same two passes over the `ItemCache`.

- [ ] **Step 1: Write the failing tests**

```rust
#[tokio::test] async fn a_new_device_reads_a_moved_workspace() {
    // device A moved W (key item rev 1, 3 hosts rev 2..4); device B pulls since 0 with page size 1
    // → B.snap(W).hosts.len() == 3, names equal A's
}
#[tokio::test] async fn a_key_in_the_same_page_opens_items_after_it() {
    // key item and 2 hosts in one page → applied, report.pulled == 3
}
#[tokio::test] async fn edits_in_a_moved_workspace_use_its_key() {
    // after a key is held: dirty host → recorded PushItem has seal Workspace, workspace Some(W);
    // the key item, when dirty, is in an earlier request than any Workspace item
}
#[tokio::test] async fn the_look_stays_on_the_account_key()     // recorded PushItem for the look: seal Account, workspace Some(look)
#[tokio::test] async fn a_moved_answer_pulls_and_retries() {
    // server marks W moved after B's pull: B's Account push → workspace_moved; pass 2 pulls key, pushes Workspace → accepted
}
#[tokio::test] async fn a_base_from_before_the_move_still_merges() {
    // B edited host v1 (base account-sealed); W moved to v2 by A; B's round merges both, no Protocol error
}
#[tokio::test] async fn a_missing_key_stops_the_round_unapplied() {
    // server holds a Workspace item of W but no key item → Err(Protocol("a workspace key is missing")); B's store unchanged
}
#[test] fn the_web_page_reads_workspace_sealed_items() {
    // ItemCache with key item + 2 hosts sealed with the key → VaultView: 1 workspace, 2 hosts, unreadable 0
}
```

The comments state the assertions. Write each body with `Device` and `SyncServer` from `tests/sync.rs` and `fake_hub`.

- [ ] **Step 2:** Run `cargo test -p opnterm-sync --test sync`. Expected: does not compile.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p opnterm-sync -p opnterm-web-core -p opnterm-state` and the wasm clippy. Expected: pass.
- [ ] **Step 5:** Commit `feat(sync): seal and open items with their workspace's key`.

### Task 8: The move, shared by every app

**Files:** Create `crates/opnterm-sync/src/hub_move.rs`. Modify `crates/opnterm-sync/src/{lib,client}.rs`: add `list_workspaces`, `register_workspace`, `workspace_done` and `delete_workspace`, plus `HubNet`. Test: create `crates/opnterm-sync/tests/hub_move.rs`, plus one end-to-end test in `apps/opnterm-server/tests/hub.rs`.

**Interfaces, produces:**

```rust
pub struct MoveInput {
    pub user: Uuid,
    pub pinned: Option<[u8; 32]>,
    pub server_workspaces: Vec<WorkspaceId>,          // live WorkspaceKind::Server workspaces, Personal included
    pub keys: HashMap<WorkspaceId, WorkspaceKey>,     // workspace_key records already held
}
pub enum MoveRequest { List, Register(Uuid, RegisterRequest), Pull { since: u64 }, Push(PushRequest), Done(Uuid) }
pub enum MoveResponse { List(WorkspaceList), Register(Result<WorkspaceRow, ApiError>), Pull(PullResponse),
                        Push(PushResponse), Done(DoneResponse) }
pub enum MoveState { Send(MoveRequest), NeedsConfirm { fingerprint: String }, Finished(MoveReport) }
pub struct MoveReport { pub moved: bool, pub pin: Option<[u8; 32]>,
    pub new_keys: Vec<(WorkspaceId, WorkspaceKey, u64 /* key item version pushed */)>,
    pub dropped: Vec<WorkspaceId>, pub note: Option<&'static str> }
pub struct Move;
impl Move {
    pub fn new(input: MoveInput) -> Move;
    pub fn next(&mut self, vault: &UnlockedVault) -> Result<MoveState, SyncError>;
    pub fn handle(&mut self, vault: &UnlockedVault, resp: MoveResponse) -> Result<(), SyncError>;
    pub fn confirm(&mut self, hand_over: bool);
}
pub trait MoveNet { fn send(&self, r: MoveRequest) -> impl Future<Output = Result<MoveResponse, SyncError>>; }
pub struct HubNet<'a, T> { pub client: &'a ServerClient<T>, pub shared: &'a SharedSession }   // impl MoveNet, like SessionNet
pub const NOT_FINISHED: &str = "The switch-over is not finished. It goes on at the next sync.";
```

The UI drives the machine. It calls `next`. On `Send`, it sends the request through `HubNet` and calls `handle`. On `NeedsConfirm`, it shows `HAND_OVER_QUESTION` followed by the fingerprint, and calls `confirm`. It stops on `Finished`. No callback waits on a dialog.

**Steps of the machine:**
1. `List`. If `moved` is true and every row has `server_can_open`, finish with no changes.
2. Check the served key against `pinned` with `pin::check`.
   - `Changed`: fail with `SyncError::SessionsKey(KeyProblem::Changed {..})`, whose message shows both fingerprints.
   - `New`: `NeedsConfirm`.
   - `Matches`: `NeedsConfirm` only while the account is not moved. A hand-over after a lost key file asks nothing when the key is pinned.
   - `confirm(false)` finishes with `moved: false` and `note: Some(NOT_MOVED)`.
3. For each workspace in `server_workspaces` with no row, generate a key and `Register` it. A row with `server_can_open: false` whose key this device holds is registered again with the same key. `WorkspaceTaken` drops this device's new key for that workspace and adds it to `dropped`. The device takes the winner's key from its next pull.
4. Push the new key items, account-sealed at version 1, in a request of their own.
5. `Pull { since: 0 }` through every page. Re-seal every item that has `seal == Account`, has `workspace` None or a workspace being moved here, and is not a key item or a deletion marker of `info(W)`:
   - Use `reseal_raw` at `version + 1`, base `version`.
   - The target is `ItemKey::Workspace` when the peeked workspace is one registered here.
   - Otherwise (the look workspace, or an orphan of a deleted workspace), the target is `ItemKey::Account` and the item is tagged with the peeked workspace.
   - Unknown kinds, newer formats and deletion markers go the same way, byte for byte.
   - Push in chunks of at most `PAGE_MAX_ITEMS` and `PAGE_MAX_BYTES`. A `Conflict` is skipped: another device changed that item, and the next loop picks it up.
6. `Done` for each workspace. While any `left > 0`, go back to step 5, at most 5 times. After that, finish with `moved: false` and `note: Some(NOT_FINISHED)`.
7. The caller saves `new_keys` as `workspace_key` records **already synced** at the version pushed, so they are not pushed again (`Store::apply_synced`). It also saves `pin`, deletes the `dropped` keys, and starts a sync round.

- [ ] **Step 1: Write the failing tests** with a `MoveNet` over `fake_hub::SyncServer`, using made-up ids. Drive the machine with a small loop helper, `drive(&mut Move, &net, vault, answer: bool)`.

```rust
#[tokio::test] async fn one_device_moves_everything() {
    // 2 workspaces × 3 hosts, 1 deletion marker, 1 item of kind "future_kind", 1 item of RECORD_FORMAT+1, 1 look item
    // → report.moved; every stored item of W1/W2 except key items has seal Workspace;
    // the future_kind and newer-format items' plaintext under the new key == their old plaintext;
    // the look item has seal Account, workspace Some(look)
}
#[tokio::test] async fn two_devices_at_once_keep_the_first_key() {
    // A registers W; B's Register → WorkspaceTaken → B.report.dropped == [W]; B's next sync round opens W's items
}
#[tokio::test] async fn an_edit_during_the_move_is_kept() {
    // between A's pushes, C (no key) pushes host v2 Account-sealed tagged W → first done.left == 1;
    // loop re-seals it; final host name == C's; report.moved
}
#[tokio::test] async fn a_lost_key_file_hands_over_without_resealing() {
    // rows server_can_open false, key pinned → recorded requests: List, Register(W1), Register(W2), Done…; no Push, no NeedsConfirm
}
#[tokio::test] async fn a_changed_key_is_refused_with_both_fingerprints() {
    // pinned P, served S → Err(SessionsKey(Changed{pinned: fp(P), served: fp(S)})); no Register
}
#[tokio::test] async fn saying_no_moves_nothing() {
    // NeedsConfirm{fingerprint == fp(S)} → confirm(false) → Finished{moved: false, note: Some(NOT_MOVED)}; only List sent
}
#[tokio::test] async fn orphans_do_not_block_the_move() {
    // items of a workspace with a deleted info record → pushed with seal Account, workspace Some(orphan); account moved
}
#[tokio::test] async fn local_workspaces_are_never_registered() {
    // a Local workspace exists → no recorded request body contains its id
}
```

Add `fn an_unlocked_app_moves_an_account_end_to_end()` to `apps/opnterm-server/tests/hub.rs`. It drives `Move` with `HubNet` against a real test server and asserts that `GET /v1/workspaces` has `moved == true`.

- [ ] **Step 2:** Run `cargo test -p opnterm-sync --test hub_move`. Expected: does not compile.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test -p opnterm-sync -p opnterm-server`. Expected: pass.
- [ ] **Step 5:** Commit `feat(sync): move an account's server workspaces to their own keys`.

### Task 9: The move on the desktop

**Files:**
- Modify `crates/opnterm-state/src/{account,appdata}.rs`. Add `fn move_input(&self, a: AccountId) -> Result<MoveInput, DataError>`. Add `fn finish_move(&mut self, a: AccountId, r: MoveReport) -> Result<(), DataError>`, which saves keys as synced, saves the pin and deletes dropped keys. Add `fn unregistered(&self, a: AccountId) -> Vec<WorkspaceId>`.
- Modify `crates/opnterm-ui/src/sync_runner.rs`. It drives `Move` after unlock and before the first round, and again before a round when `unregistered` is not empty.
- Modify `crates/opnterm-ui/src/server_dialogs.rs` for the question.
- Test: `crates/opnterm-state/tests/account.rs` and `crates/opnterm-sync/tests/hub_move.rs`.

**Decisions:**
- The question is a dialog with the text `HAND_OVER_QUESTION` followed by the fingerprint in mono, and two buttons, `Hand over` and `Not now`.
- While the move runs, the account's sync dot reads `Switching over...`. If it does not finish, the workspace header and Settings › Server show `report.note`.
- A new server workspace created after the move is registered (`Register`, then its key item, then `Done`) before its records are pushed. The sync runner holds the round until `unregistered` is empty.
- Deleting a server workspace pushes its info marker account-sealed with `deleted: true`, and then calls `delete_workspace`. A `NotMoved` answer (the server lost its key) still lets delete go through, because Task 6 needs no key.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn finishing_a_move_saves_keys_and_pin() {
    // finish_move(report{new_keys:[(W,k,1)], pin:Some(P)}) → store has workspace_key W, not dirty, version 1;
    // pinned key == P
}
#[test] fn a_dropped_key_is_deleted_locally()   // report.dropped [W] → no workspace_key record for W
#[tokio::test] async fn a_new_server_workspace_is_registered_before_its_first_push() {
    // in hub_move.rs with fake_hub: create W after the move, run the runner's order (move then round)
    // → recorded requests: Register(W) index < first Push containing an item of W
}
```

- [ ] **Step 2:** Run `cargo test -p opnterm-state --test account`. Expected: FAIL.
- [ ] **Step 3:** Implement. Check it by hand in the running app against a local test server on `127.0.0.1` with a generated key.
- [ ] **Step 4:** Run `cargo test -p opnterm-state -p opnterm-ui -p opnterm-sync --features gpui_platform/runtime_shaders`. Expected: pass.
- [ ] **Step 5:** Commit `feat(desktop): hand server workspaces to the server after unlock`.

### Task 10: The move on the web page and on Android

**Files:**
- Modify `crates/opnterm-web-core/src/account.rs`. It drives `Move` after `unlock` and `unlock_with_keys`, and calls `trust_sessions_key` with the report's `pin`.
- Modify `apps/opnterm-web/src/`: the question as a modal (it calls `confirm`), the banner, and the admin page.
- Modify `crates/opnterm-mobile/src/server.rs` with `#[uniffi::export] fn pending_hand_over(&self, id: String) -> Option<String>` (the fingerprint to ask about) and `fn answer_hand_over(&self, id: String, yes: bool)`.
- Modify `apps/opnterm-android/app/src/main/java/io/github/stevy2191/opnterm/AppState.kt` (`handOverPrompt: String?`) and `ui/VaultScreens.kt` (the dialog).
- Test: `crates/opnterm-web-core` unit tests, `tests/web/w16_hub_move.py`, `crates/opnterm-mobile/tests/hub_move.rs`, and `apps/opnterm-android/app/src/test/java/io/github/stevy2191/opnterm/HandOverPromptTest.kt`.

**Decisions:** Both follow Task 9: the same question, the same texts, registering new workspaces first, and calling `delete_workspace` after a deletion. The admin page's user list shows `NOT_MOVED` next to each account whose `moved` is false.

- [ ] **Step 1: Write the failing tests:**
  - `fn the_web_page_asks_once_then_moves()` (web-core, fake fetch). The first `next` gives `NeedsConfirm` with the served fingerprint. After `confirm(true)`, the fetch log shows `PUT /v1/workspaces/{W}` and `POST .../done`, and `trust_sessions_key` was called with the key.
  - `tests/web/w16_hub_move.py`. Extend `apps/opnterm-server/examples/web_e2e_seed.rs` to seed an unmoved account with a generated key. The script unlocks it, finds the exact text `HAND_OVER_QUESTION` + the fingerprint, clicks `Hand over`, and finds no element with the text `NOT_MOVED`. On the admin page it finds `NOT_MOVED` for a second seeded, unmoved account.
  - `fn the_phone_asks_before_handing_over()` (mobile). `pending_hand_over` returns `Some(fp)`, and no `PUT` is sent until `answer_hand_over(id, true)`. After that, `pending_hand_over` is `None`.
  - `HandOverPromptTest.kt` (JVM unit test of `AppState`). Given `pendingHandOver = "SHA256:abc"`, `handOverPrompt` equals `"Hand your server workspaces to this server? Its key: SHA256:abc"`. After `answerHandOver(false)`, it is `null`.
  - Manual check on the Android emulator, recorded in the task report: unlock an unmoved account on a local test server, see the dialog with that text, tap `Hand over`, and see the banner go.
- [ ] **Step 2:** Run them. Expected: FAIL.
- [ ] **Step 3:** Implement. Use theme tokens only, and check the web budget with the existing size check.
- [ ] **Step 4:** Run `cargo test -p opnterm-web-core -p opnterm-mobile`, the wasm clippy, `tests/web/run.sh w16_hub_move.py`, and `./gradlew test` in `apps/opnterm-android`. Expected: pass.
- [ ] **Step 5:** Commit `feat(web, android): hand server workspaces to the server after unlock`. Push Tasks 7 to 10 and wait for green CI.

---

## Part 4: the server does the work

When this part ends, moved accounts get tunnels, checks, schedules and sessions from their workspace hosts. Unmoved accounts get `NOT_MOVED`. The level 1 and 2 code still compiles but is no longer used.

### Task 11: The server reads a workspace and resolves hosts

**Files:**
- Create `crates/opnterm-sync/src/snapshot.rs` with the parts-to-snapshot logic now in `VaultView::decrypt`. `crates/opnterm-web-core/src/view.rs` then uses it.
- Create `crates/opnterm-core/src/hub_target.rs`. It holds `effective` and `jump_hops`, moved from `crates/opnterm-state/src/host_draft.rs` (which now calls them), and `known_keys` and `algorithm_names`, moved from `crates/opnterm-sync/src/server_run.rs` (which re-exports them).
- Create `apps/opnterm-server/src/hub/open.rs`, and add `mod open;` in `hub/mod.rs`.
- `apps/opnterm-server/Cargo.toml` gets the new dependency edge `opnterm-sync = { path = "../../crates/opnterm-sync" }` in `[dependencies]`. Check that it pulls no GPUI, as Global Constraints says.
- Test: `crates/opnterm-core/tests/hub_target.rs` and `apps/opnterm-server/tests/hub.rs`.

**Interfaces, produces:**

```rust
// opnterm-sync::snapshot
pub struct OpenedWorkspace { pub workspace: Workspace, pub snap: WorkspaceSnapshot }
pub fn workspaces_from(envs: impl IntoIterator<Item = Envelope>, server_url: &str) -> (Vec<OpenedWorkspace>, usize /* unreadable */);

// opnterm-core::hub_target
pub enum TargetUse { Session, Unattended }
pub fn effective(host: &Host, snap: &WorkspaceSnapshot, ws: &Workspace) -> EffectiveSettings;
pub fn target_for(host: &Host, snap: &WorkspaceSnapshot, ws: &Workspace, use_: TargetUse) -> Result<ss::Target, String>;

// server hub::open
pub(crate) async fn workspace(state: &State, uid: &str, ws: Uuid) -> Result<Arc<OpenedWorkspace>, AppError>;
pub(crate) async fn host(state: &State, uid: &str, host: Uuid) -> Result<(Arc<OpenedWorkspace>, Host), AppError>;
pub(crate) async fn target(state: &State, uid: &str, host: Uuid, use_: TargetUse) -> Result<ss::Target, AppError>;
pub(crate) async fn moved_accounts(state: &State) -> Result<Vec<String>, AppError>;
pub(crate) async fn moved_workspaces(state: &State, uid: &str) -> Result<Vec<Uuid>, AppError>;
```

**Decisions:**
- `target_for` keeps every refusal and text of today's `server_target`/`sealed_hop`: a login asked for when connecting, an SSH agent, a proxy command, a missing saved credential, a non-SSH jump host, and a protocol the server doesn't run.
- With `TargetUse::Session`, a host with active port forwards (`PortForward::active(&host.forwards)` not empty) is refused with today's text `<name> has port forwards, which run on this computer`. The tab connects directly and says so. With `Unattended`, port forwards don't matter, because tunnels are the server's own forwards.
- The Monitoring scope comes from `opnterm_core::inherit::monitor_scope`, which is reused as it is.
- `workspace` opens every `seal = 2` item of W with `HubKeys`, and skips the account-sealed `info(W)` deletion marker (only its `deleted` column is read). It checks that each item's `workspace` column equals the envelope's `workspace`, and drops and counts any item that does not.
- The cache is in memory, one `Arc<OpenedWorkspace>` per (user, workspace), and is dropped when the account's `sync_revision` changes. Never write it to disk and never `Debug`-print it.
- `host` searches only moved workspaces of the account. An account that is not moved gets `AppError::Api(NotMoved, NOT_MOVED)`. A refusal from `target_for` becomes `AppError::Told(Forbidden, why)`.

- [ ] **Step 1: Write the failing tests**

```rust
// opnterm-core/tests/hub_target.rs
#[test] fn folder_and_workspace_defaults_reach_the_target() {
    // folder credential "ops"/password "pw-made-up-1", workspace algorithms ["ssh-ed25519"]
    // → t.username == "ops", t.secret == Password("pw-made-up-1"), t.algorithms == ["ssh-ed25519"], t.address == "192.0.2.10"
}
#[test] fn jump_hosts_nest_first_hop_innermost() {
    // host 192.0.2.12 through 192.0.2.11 through 192.0.2.10 → t.jump.address == "192.0.2.11", t.jump.jump.address == "192.0.2.10"
}
#[test] fn hosts_the_server_cant_run_say_why() {
    // AskEveryTime → Err contains "asks for its login when connecting"; Agent → "SSH agent";
    // proxy command → "proxy command"; forwards + Session → "has port forwards, which run on this computer";
    // forwards + Unattended → Ok
}
// server tests/hub.rs
#[test] fn the_server_reads_a_moved_host() {
    // seeded moved account → GET /v1/test/hub-target/{host} (debug build) → {"address": "192.0.2.10", "username": "ops"}
}
#[test] fn an_item_filed_under_another_workspace_is_dropped() {
    // workspace column W1, envelope says W2 → host absent from W1's snapshot
}
#[test] fn an_unmoved_account_is_told_to_unlock() // start by host id → 403 "not_moved", message == NOT_MOVED
#[test] fn nothing_readable_reaches_disk_or_the_log() {
    // after a session start: neither the db file bytes nor server output contain "pw-made-up-1"
    // (written like tests/security.rs totp_secret_sealed_at_rest)
}
```

Use the `opnterm-state/tests/jump.rs` cases that cover jumps as the model, and keep them passing.

- [ ] **Step 2:** Run `cargo test -p opnterm-core --test hub_target` and `cargo test -p opnterm-server --test hub`. Expected: FAIL.
- [ ] **Step 3:** Implement. Add a `#[cfg(debug_assertions)]` route, `GET /v1/test/hub-target/{host}`, that returns only the address and username. Task 12 removes it and turns `the_server_reads_a_moved_host` into a start by host id.
- [ ] **Step 4:** Run `cargo test --workspace --features gpui_platform/runtime_shaders`. Expected: pass.
- [ ] **Step 5:** Commit `feat(server): read moved workspaces and resolve their hosts`.

### Task 12: Server sessions by host id, and host keys handed back

**Files:**
- Modify `crates/opnterm-proto/src/server_sessions.rs`: `StartRequest` gains `host: Option<Uuid>`. `handoff` and `stored` stay until Task 14, and so do `Level` and `Running.level`.
- Modify `apps/opnterm-server/src/sessions/{mod,live,work}.rs`. A start with `host` uses `hub::open::target(.., TargetUse::Session)`. `permitted` gets a level-free form, `permitted_any(state, uid)`, beside the old one, which stays for the handoff code until Task 14. Remove Task 11's debug route.
- Modify `crates/opnterm-sync/src/server_run.rs` (start by host id, no sealing), `crates/opnterm-state/src/server_route.rs` (remove `server_target` and `sealed_hop`, now dead), `crates/opnterm-web-core/src/{connect,server}.rs` (remove `ConnectPlan::server_target`, start by id), `crates/opnterm-mobile/src/{core,server_sessions}.rs`, and `apps/opnterm-mac/src/connect.rs` (its tests of `server_target` become tests of `target_for` in Task 11's file, or go).
- Tests it changes: `apps/opnterm-server/tests/{server_sessions,server_sessions_client,server_sessions_live,mobile_client,approvals}.rs`, where they start sessions. Handoff tests stay as they are until Task 14. Also `crates/opnterm-web-core/src/connect.rs` tests (`:839`, `:863`).

**Decisions:**
- `StartResponse::HostKeyUnknown` and `HostKeyChanged` keep their shape. The app asks the person as it does now, saves the trust as a `KnownHost` record, runs a sync round so the server sees it, and then starts again. The tab stays in its "checking the host key" state meanwhile.
- `work::ssh` (unattended) maps `HostKeyUnknown` and `HostKeyChanged` to `WorkError::Host`. It is never retried, and the caller sends a notice (Task 13).
- The admin's server-wide switch and the per-account permission still gate sessions.
- The app falls back to connecting directly, and says why, when the server answers `NotMoved` or `Forbidden` with a `target_for` reason, or cannot be reached. This is the same as `Unavailable` today.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn a_session_starts_by_host_id() {
    // SSH test server on 127.0.0.1 with a generated host key, trusted in the seeded moved workspace
    // → StartResponse::Started, session.address == "127.0.0.1"
}
#[test] fn a_new_host_key_comes_back_to_the_app() {
    // no KnownHost → HostKeyUnknown{host: "127.0.0.1", fingerprint == the test key's};
    // push a KnownHost record sealed with W's key; start again → Started
}
#[test] fn a_changed_host_key_is_refused()    // KnownHost with another fingerprint → HostKeyChanged{expected, got} both set
#[tokio::test] async fn not_moved_falls_back_to_direct() {
    // opnterm-sync: server answers not_moved → StartError::Unavailable(NOT_MOVED)
}
#[tokio::test] async fn port_forwards_connect_directly_and_say_why() {
    // forbidden with "has port forwards, which run on this computer" → StartError::Unavailable(that text)
}
```

- [ ] **Step 2:** Run `cargo test -p opnterm-server --test server_sessions_live`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test --workspace --features gpui_platform/runtime_shaders`. Expected: pass.
- [ ] **Step 5:** Commit `feat: server sessions start from the workspace's own host`.

### Task 13: Tunnels, monitoring and schedules on workspace hosts, and the old rows linked

**Files:**
- Create `apps/opnterm-server/src/hub/link.rs`.
- Modify `apps/opnterm-server/src/hub/{mod,api}.rs`: `done` calls `link::account` when the account becomes moved.
- Modify `apps/opnterm-server/src/db.rs` (one migration) and `apps/opnterm-server/src/sessions/{tunnels,monitor,schedules,work}.rs`.
- Modify `crates/opnterm-proto/src/level2.rs`: `ScheduleRequest` gets `snippet: Uuid` instead of `name` and `body`, and `Scheduled` gets `snippet: Uuid` and `off_reason: Option<String>`.
- Schedule editors, the ones that survive Task 15:
  - Create `crates/opnterm-ui/src/schedules_dialog.rs`, moved out of `level2_dialogs.rs`, with a snippet picker instead of a body.
  - Create `apps/opnterm-web/src/schedules.rs`, moved out of `kept.rs`.
  - Modify `crates/opnterm-web-core/src/server.rs` and `crates/opnterm-mobile/src/server_page.rs`, which build `ScheduleRequest`.
  - Modify the Android schedule screen that calls the mobile API (`ui/OnServer.kt`).
- **Rename** `apps/opnterm-server/tests/server_sessions_stored.rs` to `apps/opnterm-server/tests/hub_work.rs`, and rewrite its tests for workspace hosts. Task 14 then only removes the level 2 cases that are left in it.

**Migration.** SQLite can't drop a foreign key, and `foreign_keys` is ON (`db.rs:653`), so `DROP TABLE scheduled_snippets` would cascade into `snippet_runs`. Save the runs first:

```sql
CREATE TABLE snippet_runs_keep AS SELECT * FROM snippet_runs;
DROP TABLE snippet_runs;
CREATE TABLE scheduled_snippets_new (
    id TEXT PRIMARY KEY, user_id TEXT NOT NULL, host TEXT NOT NULL,
    snippet BLOB, name TEXT NOT NULL, body BLOB NOT NULL, key_fp TEXT NOT NULL,
    schedule TEXT NOT NULL, enabled INTEGER NOT NULL, next_run INTEGER, created INTEGER NOT NULL,
    off_reason TEXT);
INSERT INTO scheduled_snippets_new (id, user_id, host, name, body, key_fp, schedule, enabled, next_run, created)
    SELECT id, user_id, host, name, body, key_fp, schedule, enabled, next_run, created FROM scheduled_snippets;
DROP TABLE scheduled_snippets;
ALTER TABLE scheduled_snippets_new RENAME TO scheduled_snippets;
CREATE INDEX scheduled_snippets_due ON scheduled_snippets(enabled, next_run);
CREATE TABLE snippet_runs (
    id TEXT PRIMARY KEY,
    schedule_id TEXT NOT NULL REFERENCES scheduled_snippets(id) ON DELETE CASCADE,
    at INTEGER NOT NULL, duration_ms INTEGER NOT NULL, exit INTEGER, error TEXT,
    output BLOB NOT NULL, key_fp TEXT NOT NULL, truncated INTEGER NOT NULL DEFAULT 0);
INSERT INTO snippet_runs SELECT * FROM snippet_runs_keep;
DROP TABLE snippet_runs_keep;
CREATE INDEX snippet_runs_schedule ON snippet_runs(schedule_id, at);
-- server_tunnels and metrics_samples: the same new/copy/drop/rename, with the same columns and
-- indexes as migration 7, without FOREIGN KEY ... stored_credentials (they have no children).
```

**Decisions:**
- **Monitoring:** `monitor::round` walks `moved_accounts` and `moved_workspaces`. It checks every host whose `inherit::monitor_scope(...).metrics` is true, with that scope. `stored::all` and `Kept` are no longer used.
- **Tunnels:** rows stay keyed by (user, host). `tunnels::start_all` and `refresh` take the credential from `hub::open::target(.., TargetUse::Unattended)`. A tunnel whose host is gone stops with the reason `Its host was deleted.` The row is kept.
- **Schedules:** a run reads the snippet item's current body. If the host or snippet is gone, the server sets `enabled = 0` and `off_reason` to `Its host was deleted.` or `Its snippet was deleted.`, and sends one notice. The row is not deleted. Run output keeps its encryption with the data key.
- **Unattended host key:** when the key is new or changed, the tunnel, check or run stops and sends one notice through `notify.rs`: `<host name>: the host key is new or changed. Connect once from an app to check it.`
- **Linking** (`link::account(state, uid)`) runs when an account becomes moved, and at start for moved accounts whose schedules still have `snippet` NULL. Each such schedule gets the snippet in its host's workspace whose name and decrypted body are equal. With no match, it turns off with `off_reason = "Pick its snippet again to turn it on."`. Tunnels and metrics need nothing more, because their `host` is already the vault host id.
- An account that is not moved: every endpoint answers `NotMoved` with `NOT_MOVED`, and every loop skips it.

- [ ] **Step 1: Write the failing tests** in `tests/hub_work.rs`, against SSH test servers on 127.0.0.1:

```rust
#[test] fn monitoring_follows_the_hosts_setting() {
    // folder metrics on → within 3 test ticks GET /v1/metrics lists the host; push host with metrics off → next tick stops adding samples
}
#[test] fn a_tunnel_survives_the_move() {
    // tunnel row from before (old migration seed) → after link, a TCP connect to the published 127.0.0.1 port reaches the echo server
}
#[test] fn an_old_schedule_finds_its_snippet() {
    // seeded row name "Disk", body "df -h"; workspace snippet "Disk"/"df -h" → Scheduled.snippet == its id, enabled
}
#[test] fn an_old_schedule_without_its_snippet_turns_off() {
    // no match → enabled false, off_reason == "Pick its snippet again to turn it on."
}
#[test] fn editing_the_snippet_changes_what_runs() {
    // body "echo one" → run output "one"; push body "echo two" → run now → output "two"
}
#[test] fn a_deleted_host_turns_its_schedule_off() {
    // delete the host item → after the next due tick: enabled false, off_reason == "Its host was deleted.", row still listed
}
#[test] fn an_unknown_host_key_stops_and_notifies() {
    // no KnownHost → no run recorded; exactly one notice containing "the host key is new or changed"
}
#[test] fn an_unmoved_account_runs_nothing() {
    // no samples after 3 ticks; GET schedules → 403 "not_moved"
}
#[test] fn the_migration_keeps_runs() {
    // database at the previous version with 1 schedule and 2 runs → migrates; both runs listed with their output
}
```

- [ ] **Step 2:** Run `cargo test -p opnterm-server --test hub_work`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run `cargo test --workspace --features gpui_platform/runtime_shaders`, the wasm clippy and `./gradlew test`. Expected: pass.
- [ ] **Step 5:** Commit `feat(server): tunnels, checks and schedules use the workspace's hosts`. Push Tasks 11 to 13 and wait for green CI.

---

## Part 5: level 1 and level 2 go

When this part ends, there is no handoff, no kept credential, and no per-host or per-folder server sessions setting. Only the admin's switch and the per-account permission are left.

### Task 14: Remove them from the server and the protocol

**Files:**
- Delete what is left in `apps/opnterm-server/src/sessions/stored.rs` (after Task 6 moved rotation and Task 13 moved the work). Delete the handoff code in `sessions/mod.rs`, the `/v1/server-sessions/handoff` and `/v1/server-sessions/stored*` routes, `reseal_bundles` from `hub/keys.rs::rotate`, and the old `permitted(.., Level)`.
- Remove the level 2 cases left in `tests/hub_work.rs` and the handoff cases in `tests/{server_sessions,server_sessions_client,server_sessions_live}.rs`.
- Modify `apps/opnterm-server/src/db.rs` with one migration: `DROP TABLE stored_credentials`, and `DELETE FROM settings WHERE key = 'server_sessions_stored'`.
- Modify `crates/opnterm-proto/src/server_sessions.rs`:
  - Remove `Level`, `SealedBundle`, `HandoffResponse` and the bundle seal and open.
  - Keep `generate_secret`, `public_key`, `fingerprint` and `seal::derive`.
  - `StartRequest` loses `handoff` and `stored`, and `host` becomes `Uuid`.
  - `Running` loses `level`.
  - `Policy` becomes `{ on: bool }`, and `Status` becomes `{ on: bool, allowed: bool, key: Option<B64> }`.
- Modify `crates/opnterm-proto/src/level2.rs`: remove `StoreRequest`, `ScopeRequest`, `Stored`, `StoredList` and `MonitorExtras`.
- Modify `sessions/{live,attach,screen}.rs`, `api/admin.rs` and `admin_cli.rs`.
- Modify the admin views that read `Policy` or `Status`: `crates/opnterm-ui/src/workspace_settings/server_page.rs`, `apps/opnterm-web/src/{admin,server_page}.rs`, `crates/opnterm-mobile/src/server_page.rs`, `crates/opnterm-sync/src/pin.rs` (`sessions_key_view`), and Android `ui/SettingsPages.kt`.
- Test: `apps/opnterm-server/tests/{server_sessions,security,hub_work}.rs`.

**Decisions:**
- The admin's switch keeps the `server_sessions_per_session` settings key, so an existing server keeps its choice. Its label is `Server sessions`, and a new server has it on. It and the per-account permission gate sessions, tunnels, monitoring and schedules.
- `server_sessions_log.level` is a plain `TEXT` column. New rows write `"hub"`, and old rows still read.
- `sessions_key_view` has one access text for "on": `The server runs sessions, tunnels and checks for your server workspaces.`

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn the_old_endpoints_are_gone() {
    // POST /v1/server-sessions/handoff and PUT /v1/server-sessions/stored/{id} → 404
}
#[test] fn the_admin_switch_turns_everything_off() {
    // PUT policy {on:false} → start 403 "server_sessions_off"; GET schedules 403 "server_sessions_off";
    // no new metrics samples after 3 ticks
}
#[test] fn upgrading_drops_kept_credentials() {
    // database at the previous version with a stored_credentials row → migrates;
    // sqlite_master has no stored_credentials; tunnels row still present
}
```

- [ ] **Step 2:** Run `cargo test -p opnterm-server`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the full checks from Global Constraints. Expected: pass.
- [ ] **Step 5:** Commit `refactor(server)!: remove level 1 handoffs and level 2 kept credentials`.

### Task 15: Remove them from the apps

**Files:**
- Remove `ServerSessions` and the `server_sessions` field from `crates/opnterm-core/src/{model,inherit,forms,export,host_editor}.rs`. That includes `keeps_credential`, `InheritField::ServerSessions`, `changed_scopes` and `RowId::ServerSessions` (`host_editor.rs:104,417`). Old items keep the field through the unknown-field overlay (`core/src/json.rs`).
- Delete `crates/opnterm-ui/src/level2_dialogs.rs` (only the old kept-credential dialogs are left after Task 13) and `crates/opnterm-ui/src/workspace_settings/level2.rs`. Remove their uses in `server_sessions.rs`, `folder_panel.rs`, `host_editor/routing.rs` and `workspace_settings.rs`.
- Delete `crates/opnterm-sync/src/level2.rs`. The tunnel, schedule and metrics calls move first to `crates/opnterm-sync/src/hub_work.rs`.
- Delete `apps/opnterm-web/src/kept.rs` (only the kept-credential list is left after Task 13), and remove the server sessions choice in `apps/opnterm-web/src/host_editor/{routing,monitoring}.rs`.
- Remove the same from `crates/opnterm-mobile/src/{server_sessions,hosts_about}.rs`, and from Android `ui/HostEditor.kt` and `ui/HostEditorSection.kt`.
- Test: `crates/opnterm-core/tests/{inherit,export,host_editor}.rs`, `crates/opnterm-state/tests/sidebar.rs`, and the Android JVM tests.

**Decisions:**
- **Connect from** (`Route::Direct`/`ViaServer`) is the only per-host choice left.
- The **Server** badge shows for every host whose tab runs on the server, with nothing to turn on.

- [ ] **Step 1: Write the failing tests**

```rust
#[test] fn old_items_with_the_setting_still_load() {
    // host JSON with "server_sessions": {"Value": "Stored"} → loads; saved again through the overlay,
    // the JSON still has "server_sessions": {"Value": "Stored"}
}
#[test] fn the_host_editor_has_no_server_sessions_row() {
    // opnterm_core::host_editor rows for an SSH host: no row id named "server_sessions"
    // (compare RowId::as_str of every row with "server_sessions")
}
#[test] fn folders_offer_no_server_sessions_setting() {
    // InheritField list from opnterm_core::inherit has no "server_sessions"
}
```

- [ ] **Step 2:** Run `cargo test -p opnterm-core`. Expected: FAIL.
- [ ] **Step 3:** Implement.
- [ ] **Step 4:** Run the full checks from Global Constraints, the web scripts and `./gradlew test`. Expected: pass.
- [ ] **Step 5:** Commit `refactor!: remove the server sessions setting and kept credentials from the apps`. Push Tasks 14 and 15 and wait for green CI.

---

## Part 6: the docs

### Task 16: Security model, server guide and release notes

**Files:** Modify `docs/SECURITY-MODEL.md`, `docs/SERVER.md`, `docs/INSTALLING.md` and `docs/FEATURES.md`. Create `docs/superpowers/plans/RELEASE-NOTES-hub.md` for Sean to paste into the release, which he decides.

**What they must say** (plain words, short sentences):
- **SECURITY-MODEL:**
  - The server can read its workspaces. Someone who takes over the running server, or gets its database and its sessions key together, can read every host and credential in them.
  - The database or a backup alone holds them only encrypted.
  - Local workspaces never reach the server.
  - Replace the level 1 and level 2 rows of the table with one row for "a moved account".
  - The "not yet reviewed" notes stay.
- **SERVER:**
  - The sessions key is required.
  - Keep a copy of `.env` apart from backups.
  - Explain what losing it means: features stop until the next unlock, and nothing is lost.
  - Explain rotation with `OPNTERM_SESSIONS_KEY_PREVIOUS`, and say it covers run output and "Unlock with the account" too.
  - Remove the level 1 and level 2 sections, and describe the admin switch.
- **Release notes:**
  - Update every app and the server together. Old apps say "Update the app or the server", new ones say `Update OpnTerm to keep syncing.`, and both mean "update".
  - Unlock once in each account and answer the question.
  - A server without a sessions key does not start. Give the one command to make one.

- [ ] **Step 1:** Run `grep -rn -i "level 1\|level 2\|kept credential\|handoff" docs/*.md`. Expected: matches, which show what to change.
- [ ] **Step 2:** Write the changes.
- [ ] **Step 3:** Run the same grep. Expected: no matches outside history sections and `docs/superpowers/`.
- [ ] **Step 4:** Commit `docs: the server is the hub`. Push and wait for green CI.
