// SPDX-License-Identifier: GPL-3.0-or-later
//! The encrypted envelope of a synced item. The server sees only the id,
//! the version and the ciphertext; kind, workspace, timestamps and payload
//! are inside the encryption (AAD = id + version, so an item cannot be
//! moved to another id or version). Items of a workspace with a key of its
//! own (#131) are sealed with that key and bound to the workspace too.

use opnterm_core::ids::WorkspaceId;
use opnterm_core::store::{RECORD_FORMAT, RecordKind};
use opnterm_core::sync_store::LocalRecord;
use opnterm_vault::{UnlockedVault, WorkspaceKey};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::SyncError;

#[derive(Clone, PartialEq, Serialize, Deserialize)]
pub struct Envelope {
    /// The workspace the item belongs to (items are stored per account).
    #[serde(rename = "w")]
    pub workspace: Uuid,
    /// `RecordKind::as_str`.
    #[serde(rename = "k")]
    pub kind: String,
    /// `RECORD_FORMAT` of the app that wrote it.
    #[serde(rename = "f")]
    pub format: u16,
    #[serde(rename = "x")]
    pub deleted: bool,
    /// When the item was last changed (ms since the epoch); the later edit
    /// wins a clash.
    #[serde(rename = "t")]
    pub updated_at_ms: i64,
    /// The record's JSON; `None` for a deleted item.
    #[serde(rename = "d")]
    pub payload: Option<Value>,
}

impl std::fmt::Debug for Envelope {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Envelope")
            .field("workspace", &self.workspace)
            .field("kind", &self.kind)
            .field("format", &self.format)
            .field("deleted", &self.deleted)
            .field("updated_at_ms", &self.updated_at_ms)
            .field("payload", &self.payload.as_ref().map(|_| "<redacted>"))
            .finish()
    }
}

impl Envelope {
    /// The envelope of a local record (its payload parsed as JSON).
    pub fn from_local(r: &LocalRecord) -> Result<Envelope, SyncError> {
        let payload = if r.deleted {
            None
        } else {
            Some(
                serde_json::from_slice(&r.payload)
                    .map_err(|e| SyncError::Protocol(format!("local record is not JSON: {e}")))?,
            )
        };
        Ok(Envelope {
            workspace: r.workspace.0,
            kind: r.kind.as_str().to_string(),
            format: RECORD_FORMAT,
            deleted: r.deleted,
            updated_at_ms: r.updated_at_ms,
            payload,
        })
    }

    /// Its kind is one this version knows (a newer app may write kinds an
    /// older one does not: those are skipped, see [`open`]).
    pub fn known_kind(&self) -> bool {
        RecordKind::parse(&self.kind).is_some()
    }

    /// The local record this envelope becomes at `version`.
    pub fn to_local(&self, id: Uuid, version: u64) -> Result<LocalRecord, SyncError> {
        let kind = RecordKind::parse(&self.kind)
            .filter(|k| k.is_synced())
            .ok_or_else(|| SyncError::Protocol("item of a kind that does not sync".into()))?;
        let payload = match (&self.payload, self.deleted) {
            (_, true) => Vec::new(),
            (Some(v), false) => serde_json::to_vec(v)
                .map_err(|e| SyncError::Protocol(format!("item payload: {e}")))?,
            (None, false) => return Err(SyncError::Protocol("item without payload".into())),
        };
        Ok(LocalRecord {
            workspace: WorkspaceId(self.workspace),
            id,
            kind,
            version,
            deleted: self.deleted,
            payload,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

/// The key an item is sealed with.
#[derive(Clone, Copy)]
pub enum ItemKey<'a> {
    Account(&'a UnlockedVault),
    /// A workspace's own key, and the workspace it is for.
    Workspace(Uuid, &'a WorkspaceKey),
}

impl ItemKey<'_> {
    fn encrypt(self, id: Uuid, version: u64, plain: &[u8]) -> Vec<u8> {
        match self {
            Self::Account(v) => v.encrypt_item(id, version, plain),
            Self::Workspace(ws, k) => k.encrypt_item(id, version, ws, plain),
        }
    }

    fn decrypt(self, id: Uuid, version: u64, ct: &[u8]) -> Result<Zeroizing<Vec<u8>>, SyncError> {
        match self {
            Self::Account(v) => v.decrypt_item(id, version, ct),
            Self::Workspace(ws, k) => k.decrypt_item(id, version, ws, ct),
        }
        .map(Zeroizing::new)
        .map_err(|_| SyncError::Protocol("an item did not decrypt".into()))
    }

    /// An item sealed with a workspace's key must say it belongs there.
    fn check(self, workspace: Uuid) -> Result<(), SyncError> {
        match self {
            Self::Workspace(ws, _) if ws != workspace => Err(SyncError::Protocol(
                "an item names another workspace".into(),
            )),
            _ => Ok(()),
        }
    }
}

/// Seals `env`, bound to `id` and `version` (and the workspace, with a
/// workspace's key).
pub fn seal_with(key: ItemKey<'_>, id: Uuid, version: u64, env: &Envelope) -> Vec<u8> {
    // Serializing a struct of strings, numbers and JSON values cannot fail.
    let json = Zeroizing::new(serde_json::to_vec(env).unwrap_or_default());
    key.encrypt(id, version, &json)
}

/// [`seal_with`] the account key.
pub fn seal(vault: &UnlockedVault, id: Uuid, version: u64, env: &Envelope) -> Vec<u8> {
    seal_with(ItemKey::Account(vault), id, version, env)
}

/// [`open_with`] the account key.
pub fn open(
    vault: &UnlockedVault,
    id: Uuid,
    version: u64,
    ct: &[u8],
) -> Result<Envelope, SyncError> {
    open_with(ItemKey::Account(vault), id, version, ct)
}

/// An item's workspace and whether it is a deletion marker, read without
/// minding its format or kind.
pub(crate) fn peek(
    key: ItemKey<'_>,
    id: Uuid,
    version: u64,
    ct: &[u8],
) -> Result<(Uuid, bool), SyncError> {
    #[derive(Deserialize)]
    struct Peek {
        w: Uuid,
        #[serde(default)]
        x: bool,
    }
    let plain = key.decrypt(id, version, ct)?;
    let Peek { w, x } = serde_json::from_slice(&plain)
        .map_err(|_| SyncError::Protocol("an item is not an envelope".into()))?;
    key.check(w)?;
    Ok((w, x))
}

/// Seals an item again with another key: opens it with `from`, seals the
/// same bytes with `to` at `to_version`, and returns them with the
/// envelope's workspace. It reads nothing but the workspace, so items of a
/// newer format or an unknown kind and deletion markers come out byte for
/// byte.
pub fn reseal_raw(
    from: ItemKey<'_>,
    to: ItemKey<'_>,
    id: Uuid,
    from_version: u64,
    to_version: u64,
    ct: &[u8],
) -> Result<(Vec<u8>, Uuid), SyncError> {
    #[derive(Deserialize)]
    struct Peek {
        w: Uuid,
    }
    let plain = from.decrypt(id, from_version, ct)?;
    let Peek { w } = serde_json::from_slice(&plain)
        .map_err(|_| SyncError::Protocol("an item is not an envelope".into()))?;
    from.check(w)?;
    to.check(w)?;
    Ok((to.encrypt(id, to_version, &plain), w))
}

/// Opens an item. Refuses one that fails to decrypt for this id and
/// version (tampered, or moved to another id or version), was written in
/// a newer format, has a kind this version knows never syncs, names
/// another workspace than its key is for, or is inconsistent. An item of a
/// kind this version does not know (a newer app wrote it) opens: the
/// caller skips it ([`Envelope::known_kind`]).
pub fn open_with(
    key: ItemKey<'_>,
    id: Uuid,
    version: u64,
    ct: &[u8],
) -> Result<Envelope, SyncError> {
    let json = key.decrypt(id, version, ct)?;
    let env: Envelope = serde_json::from_slice(&json)
        .map_err(|_| SyncError::Protocol("an item is not an envelope".into()))?;
    key.check(env.workspace)?;
    if env.format > RECORD_FORMAT {
        return Err(SyncError::NewerFormat { found: env.format });
    }
    if RecordKind::parse(&env.kind).is_some_and(|k| !k.is_synced()) {
        return Err(SyncError::Protocol(
            "item of a kind that does not sync".into(),
        ));
    }
    if env.deleted == env.payload.is_some() {
        return Err(SyncError::Protocol("inconsistent item".into()));
    }
    Ok(env)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_vault::{KdfParams, create_server_vault};
    use serde_json::json;

    fn vault() -> UnlockedVault {
        let kdf = KdfParams {
            m_kib: 64,
            t: 1,
            p: 1,
        };
        create_server_vault("pw", kdf).unwrap().0
    }

    fn env(ws: Uuid) -> Envelope {
        Envelope {
            workspace: ws,
            kind: "host".into(),
            format: RECORD_FORMAT,
            deleted: false,
            updated_at_ms: 1_700_000_000_000,
            payload: Some(json!({"name": "router", "address": "10.0.0.1"})),
        }
    }

    #[test]
    fn envelope_carries_workspace() {
        let v = vault();
        let ws = Uuid::new_v4();
        let id = Uuid::new_v4();
        let ct = seal(&v, id, 3, &env(ws));
        assert_eq!(open(&v, id, 3, &ct).unwrap().workspace, ws);
        // Short keys on the wire (inside the encryption).
        let text = serde_json::to_string(&env(ws)).unwrap();
        assert!(text.contains("\"w\":") && text.contains("\"d\":"));
    }

    #[test]
    fn seal_open_round_trip() {
        let v = vault();
        let id = Uuid::new_v4();
        let e = env(Uuid::new_v4());
        assert_eq!(open(&v, id, 1, &seal(&v, id, 1, &e)).unwrap(), e);
        let tomb = Envelope {
            deleted: true,
            payload: None,
            ..e
        };
        assert_eq!(open(&v, id, 2, &seal(&v, id, 2, &tomb)).unwrap(), tomb);
        // Nothing readable in the ciphertext.
        let ct = seal(&v, id, 1, &env(Uuid::new_v4()));
        assert!(!ct.windows(6).any(|w| w == b"router"));
    }

    #[test]
    fn open_rejects_wrong_version_or_id() {
        let v = vault();
        let id = Uuid::new_v4();
        let ct = seal(&v, id, 2, &env(Uuid::new_v4()));
        assert!(matches!(open(&v, id, 3, &ct), Err(SyncError::Protocol(_))));
        assert!(matches!(
            open(&v, Uuid::new_v4(), 2, &ct),
            Err(SyncError::Protocol(_))
        ));
        assert!(matches!(
            open(&vault(), id, 2, &ct),
            Err(SyncError::Protocol(_))
        ));
        assert!(matches!(
            open(&v, id, 2, b"garbage"),
            Err(SyncError::Protocol(_))
        ));
    }

    #[test]
    fn open_rejects_newer_format() {
        let v = vault();
        let id = Uuid::new_v4();
        let e = Envelope {
            format: RECORD_FORMAT + 1,
            ..env(Uuid::new_v4())
        };
        assert!(matches!(
            open(&v, id, 1, &seal(&v, id, 1, &e)),
            Err(SyncError::NewerFormat { found }) if found == RECORD_FORMAT + 1
        ));
    }

    #[test]
    fn open_rejects_unsynced_kind() {
        let v = vault();
        let id = Uuid::new_v4();
        // Kinds this version knows are device-local.
        for kind in ["server_session", "sync_conflict"] {
            let e = Envelope {
                kind: kind.into(),
                ..env(Uuid::new_v4())
            };
            assert!(matches!(
                open(&v, id, 1, &seal(&v, id, 1, &e)),
                Err(SyncError::Protocol(_))
            ));
        }
    }

    #[test]
    fn unknown_kind_opens_but_is_not_applied() {
        let v = vault();
        let id = Uuid::new_v4();
        let e = Envelope {
            kind: "future_kind".into(),
            ..env(Uuid::new_v4())
        };
        let opened = open(&v, id, 1, &seal(&v, id, 1, &e)).unwrap();
        assert!(!opened.known_kind());
        assert!(env(Uuid::new_v4()).known_kind());
        // It never becomes a local record.
        assert!(matches!(
            opened.to_local(id, 1),
            Err(SyncError::Protocol(_))
        ));
    }

    #[test]
    fn open_rejects_inconsistent_tombstone() {
        let v = vault();
        let id = Uuid::new_v4();
        let e = Envelope {
            deleted: true,
            ..env(Uuid::new_v4())
        };
        assert!(open(&v, id, 1, &seal(&v, id, 1, &e)).is_err());
    }

    #[test]
    fn local_record_round_trip() {
        let ws = Uuid::new_v4();
        let id = Uuid::new_v4();
        let e = env(ws);
        let r = e.to_local(id, 4).unwrap();
        assert_eq!(r.version, 4);
        assert_eq!(r.kind, RecordKind::Host);
        assert_eq!(Envelope::from_local(&r).unwrap(), e);
        let debug = format!("{e:?}");
        assert!(!debug.contains("router"));
    }

    #[test]
    fn a_workspace_sealed_item_names_its_workspace() {
        let (ws, other) = (Uuid::new_v4(), Uuid::new_v4());
        let k = WorkspaceKey::generate();
        let id = Uuid::new_v4();
        let ct = seal_with(ItemKey::Workspace(ws, &k), id, 1, &env(ws));
        let opened = open_with(ItemKey::Workspace(ws, &k), id, 1, &ct).unwrap();
        assert_eq!(opened, env(ws));
        assert!(open_with(ItemKey::Workspace(other, &k), id, 1, &ct).is_err());
        let lying = seal_with(ItemKey::Workspace(ws, &k), id, 1, &env(other));
        assert!(matches!(
            open_with(ItemKey::Workspace(ws, &k), id, 1, &lying),
            Err(SyncError::Protocol(m)) if m == "an item names another workspace"
        ));
        assert!(open(&vault(), id, 1, &ct).is_err());
    }

    #[test]
    fn reseal_keeps_newer_items_byte_for_byte() {
        let v = vault();
        let (ws, id) = (Uuid::new_v4(), Uuid::new_v4());
        let k = WorkspaceKey::generate();
        let plain = format!(
            r#"{{"w":"{ws}","k":"future_kind","f":{},"x":false,"t":1,"d":{{"z":1}},"extra":true}}"#,
            RECORD_FORMAT + 1
        );
        let ct = v.encrypt_item(id, 4, plain.as_bytes());
        let to = ItemKey::Workspace(ws, &k);
        let (out, w) = reseal_raw(ItemKey::Account(&v), to, id, 4, 5, &ct).unwrap();
        assert_eq!(w, ws);
        assert_eq!(k.decrypt_item(id, 5, ws, &out).unwrap(), plain.as_bytes());
        let wrong = ItemKey::Workspace(Uuid::new_v4(), &k);
        assert!(matches!(
            reseal_raw(ItemKey::Account(&v), wrong, id, 4, 5, &ct),
            Err(SyncError::Protocol(m)) if m == "an item names another workspace"
        ));
    }

    #[test]
    fn reseal_from_a_workspace_refuses_another_workspaces_item() {
        let v = vault();
        let (ws, id) = (Uuid::new_v4(), Uuid::new_v4());
        let k = WorkspaceKey::generate();
        let from = ItemKey::Workspace(ws, &k);
        let ct = seal_with(from, id, 1, &env(ws));
        let (back, w) = reseal_raw(from, ItemKey::Account(&v), id, 1, 2, &ct).unwrap();
        assert_eq!((w, open(&v, id, 2, &back).unwrap()), (ws, env(ws)));
        let lying = seal_with(from, id, 1, &env(Uuid::new_v4()));
        assert!(reseal_raw(from, ItemKey::Account(&v), id, 1, 2, &lying).is_err());
    }
}
