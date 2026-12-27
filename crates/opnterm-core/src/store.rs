// SPDX-License-Identifier: GPL-3.0-or-later
//! SQLite-backed storage. Record payloads are encrypted by the caller
//! (see `repo.rs`); this layer only sees ciphertext and metadata.
#[cfg(feature = "sqlite")]
use crate::ids::WorkspaceId;
#[cfg(feature = "sqlite")]
use crate::model::{Workspace, WorkspaceKind};
use opnterm_vault::VaultError;
#[cfg(feature = "sqlite")]
use opnterm_vault::VaultHeader;
#[cfg(feature = "sqlite")]
use rusqlite::{Connection, OptionalExtension, params};
#[cfg(feature = "sqlite")]
use std::path::Path;
#[cfg(feature = "sqlite")]
use uuid::Uuid;

/// Format number written into every record row.
pub const RECORD_FORMAT: u16 = 1;

/// Migrations, indexed by `PRAGMA user_version` (entry `n` upgrades n -> n+1).
#[cfg(feature = "sqlite")]
const MIGRATIONS: &[&str] = &[
    "
    CREATE TABLE workspaces(
        id BLOB PRIMARY KEY,
        name TEXT NOT NULL,
        kind TEXT NOT NULL,
        vault_header TEXT NOT NULL
    );
    CREATE TABLE records(
        id BLOB PRIMARY KEY,
        workspace BLOB NOT NULL,
        kind TEXT NOT NULL,
        version INTEGER NOT NULL,
        format INTEGER NOT NULL,
        ciphertext BLOB NOT NULL,
        updated_at INTEGER NOT NULL,
        deleted INTEGER NOT NULL DEFAULT 0
    );
    CREATE INDEX records_workspace_kind ON records(workspace, kind);
",
    "
    UPDATE records SET updated_at = updated_at * 1000;
    CREATE TABLE accounts(
        id BLOB PRIMARY KEY,
        url TEXT NOT NULL,
        email TEXT NOT NULL,
        vault_header TEXT NOT NULL,
        session BLOB
    );
    ALTER TABLE workspaces ADD COLUMN account BLOB;
    CREATE TABLE sync_state(
        workspace BLOB NOT NULL,
        record_id BLOB NOT NULL,
        synced_version INTEGER NOT NULL,
        base BLOB NOT NULL,
        PRIMARY KEY(workspace, record_id)
    );
    CREATE TABLE sync_meta(
        account BLOB PRIMARY KEY,
        server_revision INTEGER NOT NULL,
        last_sync INTEGER
    );
",
    // Device-local Dashboard data (see `metrics_store.rs`): never synced,
    // never in a snapshot or an export.
    "
    CREATE TABLE host_metrics(
        workspace BLOB NOT NULL,
        host BLOB NOT NULL,
        sample TEXT NOT NULL,
        PRIMARY KEY(workspace, host)
    );
    CREATE TABLE activity(
        id INTEGER PRIMARY KEY,
        workspace BLOB,
        host BLOB,
        at INTEGER NOT NULL,
        kind TEXT NOT NULL,
        detail TEXT
    );
",
    // Device-local Metrics page data (see `metrics_history.rs`): never
    // synced, never in a snapshot or an export.
    "
    CREATE TABLE metrics_history(
        workspace BLOB NOT NULL,
        host BLOB NOT NULL,
        at INTEGER NOT NULL,
        cpu REAL,
        mem_used INTEGER,
        mem_total INTEGER,
        disk_used INTEGER,
        disk_total INTEGER,
        net_in INTEGER,
        net_out INTEGER,
        disk_read INTEGER,
        disk_write INTEGER,
        PRIMARY KEY(workspace, host, at)
    ) WITHOUT ROWID;
    CREATE INDEX metrics_history_at ON metrics_history(at);
    CREATE TABLE host_detail_latest(
        workspace BLOB NOT NULL,
        host BLOB NOT NULL,
        at INTEGER NOT NULL,
        detail TEXT NOT NULL,
        PRIMARY KEY(workspace, host)
    );
",
    // Device-local Discovery data (see `discovery_store.rs`): remembered
    // networks and their devices. Never synced, never in a snapshot, a
    // backup or an export.
    "
    CREATE TABLE discovery_networks(
        id INTEGER PRIMARY KEY,
        subnet TEXT NOT NULL,
        gateway_mac TEXT,
        wifi TEXT,
        name TEXT,
        first_seen INTEGER NOT NULL,
        last_seen INTEGER NOT NULL
    );
    CREATE TABLE discovery_devices(
        network INTEGER NOT NULL,
        key TEXT NOT NULL,
        data TEXT NOT NULL,
        PRIMARY KEY(network, key)
    ) WITHOUT ROWID;
",
    // Items a pull left out because this version does not know their kind
    // (`SkippedKinds` as JSON; `NULL`: none). A version that knows one of
    // the kinds pulls again from where they start.
    "
    ALTER TABLE sync_meta ADD COLUMN skipped TEXT;
",
    // Which rollback of the server this device has settled (`RollbackNote`
    // as JSON).
    "
    ALTER TABLE sync_meta ADD COLUMN rollback TEXT;
",
    // Shared workspaces (#131, `shared_store.rs`): which of an account's are
    // shared (`SharedMark` as JSON), and who last changed each record. Their
    // place in their own stream is kept in `sync_meta`, under their own id.
    "
    CREATE TABLE shared_workspaces(
        workspace BLOB PRIMARY KEY,
        account BLOB NOT NULL,
        mark TEXT NOT NULL
    );
    ALTER TABLE sync_state ADD COLUMN changed_by BLOB;
",
];

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StoreError {
    NewerFormat {
        found: u16,
        supported: u16,
    },
    Crypto(VaultError),
    Sql(String),
    Corrupt(String),
    /// A host of a type only a newer OpnTerm knows can't be saved.
    NewerHost,
}

impl std::fmt::Display for StoreError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NewerFormat { found, supported } => write!(
                f,
                "data was written by a newer OpnTerm (format {found}, this version supports up to {supported})"
            ),
            Self::Crypto(e) => write!(f, "decryption failed: {e}"),
            Self::Sql(e) => write!(f, "database error: {e}"),
            Self::Corrupt(e) => write!(f, "corrupt data: {e}"),
            Self::NewerHost => f.write_str(crate::model::UPDATE_TO_OPEN),
        }
    }
}

impl std::error::Error for StoreError {}

#[cfg(feature = "sqlite")]
impl From<rusqlite::Error> for StoreError {
    fn from(e: rusqlite::Error) -> Self {
        Self::Sql(e.to_string())
    }
}

impl From<VaultError> for StoreError {
    fn from(e: VaultError) -> Self {
        Self::Crypto(e)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecordKind {
    Folder,
    Host,
    Credential,
    KnownHost,
    WorkspaceDefaults,
    Snippet,
    /// The sign-in of a server workspace (its refresh token). Device-local:
    /// never part of the snapshot, exports, or what sync uploads.
    ServerSession,
    /// A losing copy kept after a sync clash. Device-local like `ServerSession`.
    SyncConflict,
    /// A workspace's synced name; deleting it deletes the workspace.
    WorkspaceInfo,
    /// A WireGuard network (`crate::network::Network`).
    Network,
    /// This device's own key for a network. Device-local like
    /// `ServerSession`.
    NetworkKey,
    /// The account's look (`crate::look::Look`), in its Personal workspace.
    Look,
    /// An imported skin's text files (`crate::look::SyncedSkin`).
    Skin,
    /// A script in the library (`crate::scripts::Script`, #18).
    Script,
    /// A backup destination (`crate::destinations::Destination`, #21).
    Destination,
    /// A server workspace's own key
    /// (`crate::workspace_key::WorkspaceKeyRecord`, #131). Synced, always
    /// sealed with the account key; never in the snapshot or exports.
    WorkspaceKey,
}

impl RecordKind {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Folder => "folder",
            Self::Host => "host",
            Self::Credential => "credential",
            Self::KnownHost => "known_host",
            Self::WorkspaceDefaults => "workspace_defaults",
            Self::Snippet => "snippet",
            Self::ServerSession => "server_session",
            Self::SyncConflict => "sync_conflict",
            Self::WorkspaceInfo => "workspace_info",
            Self::Network => "network",
            Self::NetworkKey => "network_key",
            Self::Look => "look",
            Self::Skin => "skin",
            Self::Script => "script",
            Self::Destination => "destination",
            Self::WorkspaceKey => "workspace_key",
        }
    }

    /// Every kind, so tests can check each one is classified on purpose.
    pub const ALL: [RecordKind; 16] = [
        Self::Folder,
        Self::Host,
        Self::Credential,
        Self::KnownHost,
        Self::WorkspaceDefaults,
        Self::Snippet,
        Self::ServerSession,
        Self::SyncConflict,
        Self::WorkspaceInfo,
        Self::Network,
        Self::NetworkKey,
        Self::Look,
        Self::Skin,
        Self::Script,
        Self::Destination,
        Self::WorkspaceKey,
    ];

    pub fn parse(s: &str) -> Option<RecordKind> {
        Self::ALL.into_iter().find(|k| k.as_str() == s)
    }

    /// The sync allowlist: only these kinds ever leave the device.
    pub fn is_synced(self) -> bool {
        match self {
            Self::Folder
            | Self::Host
            | Self::Credential
            | Self::KnownHost
            | Self::WorkspaceDefaults
            | Self::Snippet
            | Self::WorkspaceInfo
            | Self::Network
            | Self::Look
            | Self::Skin
            | Self::Script
            | Self::Destination
            | Self::WorkspaceKey => true,
            Self::ServerSession | Self::SyncConflict | Self::NetworkKey => false,
        }
    }
}

#[cfg(feature = "sqlite")]
pub struct Store {
    pub(crate) conn: Connection,
    /// In-memory state of metrics history compaction (`metrics_history.rs`).
    pub(crate) compaction: std::sync::Mutex<crate::metrics_history::Compaction>,
}

/// A copy that is whole or not there: what the WAL holds is in it.
#[cfg(feature = "sqlite")]
fn copy_with(conn: &Connection, to: &Path) -> Result<(), StoreError> {
    let io = |e: std::io::Error| StoreError::Corrupt(format!("cannot write {}: {e}", to.display()));
    let mut part = to.as_os_str().to_owned();
    part.push(".part");
    let part = std::path::PathBuf::from(part);
    let _ = std::fs::remove_file(&part);
    let name = part
        .to_str()
        .ok_or_else(|| StoreError::Corrupt("the folder's name is not text".into()))?;
    let made = conn
        .execute("VACUUM INTO ?1", params![name])
        .map_err(StoreError::from)
        .and_then(|_| {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                std::fs::set_permissions(&part, std::fs::Permissions::from_mode(0o600))
                    .map_err(io)?;
            }
            std::fs::rename(&part, to).map_err(io)
        });
    if made.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    made
}

#[cfg(feature = "sqlite")]
impl Store {
    /// Opens (or creates) the database. A database from a newer OpnTerm is
    /// refused before anything is written to it (not even the WAL switch).
    pub fn open(path: &Path) -> Result<Store, StoreError> {
        if path.exists() {
            let ro = Connection::open_with_flags(
                path,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY
                    | rusqlite::OpenFlags::SQLITE_OPEN_NO_MUTEX,
            )?;
            let version: u32 = ro.pragma_query_value(None, "user_version", |r| r.get(0))?;
            Self::check_version(version)?;
        }
        let conn = Connection::open(path)?;
        conn.pragma_update(None, "journal_mode", "WAL")?;
        Self::init(conn)
    }

    fn check_version(version: u32) -> Result<(), StoreError> {
        let supported = MIGRATIONS.len() as u32;
        if version > supported {
            return Err(StoreError::NewerFormat {
                found: version.min(u16::MAX as u32) as u16,
                supported: supported as u16,
            });
        }
        Ok(())
    }

    pub fn open_in_memory() -> Result<Store, StoreError> {
        Self::init(Connection::open_in_memory()?)
    }

    fn init(mut conn: Connection) -> Result<Store, StoreError> {
        let version: u32 = conn.pragma_query_value(None, "user_version", |r| r.get(0))?;
        Self::check_version(version)?;
        for (i, sql) in MIGRATIONS.iter().enumerate().skip(version as usize) {
            let tx = conn.transaction()?;
            tx.execute_batch(sql)?;
            tx.pragma_update(None, "user_version", i as u32 + 1)?;
            tx.commit()?;
        }
        Ok(Store {
            conn,
            compaction: Default::default(),
        })
    }

    /// The database file; `None` in memory.
    pub fn path(&self) -> Option<std::path::PathBuf> {
        self.conn
            .path()
            .filter(|p| !p.is_empty())
            .map(std::path::PathBuf::from)
    }

    /// Writes a whole copy of the database to `to`, which must not exist.
    pub fn copy_to(&self, to: &Path) -> Result<(), StoreError> {
        copy_with(&self.conn, to)
    }

    /// [`Self::copy_to`] for a database nobody has open, of any version:
    /// nothing in it is changed or migrated.
    pub fn copy_file(from: &Path, to: &Path) -> Result<(), StoreError> {
        let conn = Connection::open_with_flags(from, rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE)?;
        copy_with(&conn, to)
    }

    /// Fold the WAL into the main database file.
    pub fn checkpoint(&self) -> Result<(), StoreError> {
        self.conn
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()))?;
        Ok(())
    }

    pub fn create_workspace(&self, ws: &Workspace, header: &VaultHeader) -> Result<(), StoreError> {
        let kind =
            serde_json::to_string(&ws.kind).map_err(|e| StoreError::Corrupt(e.to_string()))?;
        let header =
            serde_json::to_string(header).map_err(|e| StoreError::Corrupt(e.to_string()))?;
        self.conn.execute(
            "INSERT INTO workspaces(id, name, kind, vault_header) VALUES (?1, ?2, ?3, ?4)",
            params![ws.id.0.as_bytes().as_slice(), ws.name, kind, header],
        )?;
        Ok(())
    }

    /// Replaces a workspace's vault header (after a password change).
    /// Unknown workspaces are an error, so a header is never silently lost.
    pub fn set_vault_header(
        &self,
        ws: WorkspaceId,
        header: &VaultHeader,
    ) -> Result<(), StoreError> {
        let header =
            serde_json::to_string(header).map_err(|e| StoreError::Corrupt(e.to_string()))?;
        let changed = self.conn.execute(
            "UPDATE workspaces SET vault_header = ?1 WHERE id = ?2",
            params![header, ws.0.as_bytes().as_slice()],
        )?;
        if changed == 0 {
            return Err(StoreError::Corrupt(format!("unknown workspace {}", ws.0)));
        }
        Ok(())
    }

    /// All workspaces with their vault headers. `Workspace::defaults` is
    /// returned as `HostSettings::default()`; the real defaults are encrypted
    /// and loaded through `WorkspaceRepo::workspace_defaults`.
    pub fn workspaces(&self) -> Result<Vec<(Workspace, VaultHeader)>, StoreError> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, kind, vault_header FROM workspaces ORDER BY name, id")?;
        let rows = stmt.query_map([], |r| {
            Ok((
                r.get::<_, Vec<u8>>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, name, kind, header) = row?;
            let id = uuid_from_blob(&id)?;
            let kind: WorkspaceKind =
                serde_json::from_str(&kind).map_err(|e| StoreError::Corrupt(e.to_string()))?;
            let header: VaultHeader =
                serde_json::from_str(&header).map_err(|e| StoreError::Corrupt(e.to_string()))?;
            out.push((
                Workspace {
                    id: WorkspaceId(id),
                    name,
                    kind,
                    defaults: Default::default(),
                },
                header,
            ));
        }
        Ok(out)
    }

    /// Renames a workspace on this device.
    pub fn rename_workspace(&self, ws: WorkspaceId, name: &str) -> Result<(), StoreError> {
        let changed = self.conn.execute(
            "UPDATE workspaces SET name = ?1 WHERE id = ?2",
            params![name, ws.0.as_bytes().as_slice()],
        )?;
        if changed == 0 {
            return Err(StoreError::Corrupt(format!("unknown workspace {}", ws.0)));
        }
        Ok(())
    }

    /// Links a workspace to its server account (`None` for Local).
    pub fn set_workspace_account(
        &self,
        ws: WorkspaceId,
        account: Option<Uuid>,
    ) -> Result<(), StoreError> {
        let changed = self.conn.execute(
            "UPDATE workspaces SET account = ?1 WHERE id = ?2",
            params![
                account.map(|a| a.as_bytes().to_vec()),
                ws.0.as_bytes().as_slice()
            ],
        )?;
        if changed == 0 {
            return Err(StoreError::Corrupt(format!("unknown workspace {}", ws.0)));
        }
        Ok(())
    }

    /// The server account a workspace belongs to; `None` for Local ones.
    pub fn workspace_account(&self, ws: WorkspaceId) -> Result<Option<Uuid>, StoreError> {
        let blob: Option<Option<Vec<u8>>> = self
            .conn
            .query_row(
                "SELECT account FROM workspaces WHERE id = ?1",
                params![ws.0.as_bytes().as_slice()],
                |r| r.get(0),
            )
            .optional()?;
        match blob {
            None => Err(StoreError::Corrupt(format!("unknown workspace {}", ws.0))),
            Some(None) => Ok(None),
            Some(Some(b)) => Ok(Some(uuid_from_blob(&b)?)),
        }
    }

    pub(crate) fn tx(&self) -> Result<rusqlite::Transaction<'_>, StoreError> {
        Ok(self.conn.unchecked_transaction()?)
    }

    #[allow(dead_code)]
    pub(crate) fn record_version(
        &self,
        workspace: WorkspaceId,
        id: Uuid,
    ) -> Result<Option<u64>, StoreError> {
        Ok(self
            .conn
            .query_row(
                "SELECT version FROM records WHERE id = ?1 AND workspace = ?2",
                params![id.as_bytes().as_slice(), workspace.0.as_bytes().as_slice()],
                |r| r.get::<_, i64>(0),
            )
            .optional()?
            .map(|v| v as u64))
    }
}

#[cfg(feature = "sqlite")]
pub(crate) fn uuid_from_blob(b: &[u8]) -> Result<Uuid, StoreError> {
    Uuid::from_slice(b).map_err(|e| StoreError::Corrupt(format!("bad uuid: {e}")))
}

#[cfg(feature = "sqlite")]
impl Store {
    /// Raw connection access for integration tests that tamper with rows.
    #[doc(hidden)]
    pub fn conn_for_tests(&self) -> &Connection {
        &self.conn
    }
}
