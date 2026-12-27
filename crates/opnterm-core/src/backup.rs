// SPDX-License-Identifier: GPL-3.0-or-later
//! `.opnbackup` files: a backup of the whole app (every Local workspace with
//! its secrets, the settings, highlighting profiles and imported skins),
//! always encrypted with a passphrase. See `docs/export-format.md`.
//!
//! The format has a major and a minor version. A newer minor only adds
//! fields this version ignores; a newer major is refused.

use base64::Engine as _;
use base64::engine::general_purpose::STANDARD as B64;
use opnterm_vault::{VaultError, open_with_passphrase_aad, seal_with_passphrase_aad};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::export::{ExportBundle, FORMAT_BEFORE_WINRM, FORMAT_VERSION, MIN_PASSPHRASE_CHARS};
use crate::model::HostSettings;

pub const BACKUP_MAGIC: &[u8; 8] = b"OPNBKUP\0";
/// Magic of a workspace export (`.opnterm`), recognised to say so.
const EXPORT_MAGIC: &[u8; 8] = b"OPNTERM\0";
const HEADER_LEN: usize = 8 + 2 + 2 + 1;
/// The newest format this version reads; 2 has PowerShell hosts.
pub const BACKUP_MAJOR: u16 = 2;
/// The oldest, and what a backup without PowerShell hosts is written as.
const BACKUP_MAJOR_BEFORE_WINRM: u16 = 1;
pub const BACKUP_MINOR: u16 = 0;
const FLAG_ENCRYPTED: u8 = 1;
/// File name extension, without the dot.
pub const BACKUP_EXTENSION: &str = "opnbackup";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupVersion {
    pub major: u16,
    pub minor: u16,
}

/// The whole backup (the decrypted payload).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct AppBackup {
    pub format: BackupVersion,
    pub app_version: String,
    /// Seconds since the epoch.
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub workspaces: Vec<BackupWorkspace>,
    /// Server accounts: only where to sign in again, no data.
    #[serde(default)]
    pub server_accounts: Vec<BackupServerAccount>,
    /// The settings file's JSON text (`settings.json`).
    #[serde(default)]
    pub settings: Option<String>,
    #[serde(default)]
    pub highlight_profiles: Vec<BackupProfile>,
    #[serde(default)]
    pub skins: Vec<BackupSkin>,
}

/// A Local workspace: its name, defaults and contents (an export bundle
/// with secrets).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct BackupWorkspace {
    pub name: String,
    #[serde(default)]
    pub defaults: HostSettings,
    pub bundle: ExportBundle,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupServerAccount {
    pub email: String,
    pub server_url: String,
    /// The account's workspace names (for the reminder only).
    #[serde(default)]
    pub workspaces: Vec<String>,
}

/// A user highlighting profile, as its TOML file.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupProfile {
    pub id: String,
    pub toml: String,
}

/// An imported skin: every file of its folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupSkin {
    pub id: String,
    pub files: Vec<BackupFile>,
}

/// A file, by its path relative to the skin folder (`/`-separated).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BackupFile {
    pub path: String,
    #[serde(with = "b64")]
    pub data: Vec<u8>,
}

mod b64 {
    use super::*;
    pub fn serialize<S: serde::Serializer>(v: &[u8], s: S) -> Result<S::Ok, S::Error> {
        s.serialize_str(&B64.encode(v))
    }
    pub fn deserialize<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<u8>, D::Error> {
        let t = String::deserialize(d)?;
        B64.decode(t.as_bytes()).map_err(serde::de::Error::custom)
    }
}

impl AppBackup {
    /// An empty backup of this version.
    pub fn new(created_at: i64) -> Self {
        AppBackup {
            format: BackupVersion {
                major: BACKUP_MAJOR_BEFORE_WINRM,
                minor: BACKUP_MINOR,
            },
            app_version: crate::VERSION.to_owned(),
            created_at,
            workspaces: Vec::new(),
            server_accounts: Vec::new(),
            settings: None,
            highlight_profiles: Vec::new(),
            skins: Vec::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BackupError {
    NotABackup,
    /// A workspace export (`.opnterm`) was given instead.
    IsExportFile,
    NewerMajor {
        found: u16,
        supported: u16,
    },
    /// A workspace inside uses an export format this version cannot read.
    NewerExport {
        found: u16,
    },
    WrongPassphrase,
    PassphraseTooShort,
    Json(String),
}

impl std::fmt::Display for BackupError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotABackup => write!(f, "this is not an OpnTerm backup file"),
            Self::IsExportFile => write!(
                f,
                "this is a workspace export (.opnterm), not a backup; use Import\u{2026} on a workspace instead"
            ),
            Self::NewerMajor { found, supported } => write!(
                f,
                "this backup was made by a newer OpnTerm (backup format {found}.x; this version reads {supported}.x). Update OpnTerm to restore it"
            ),
            Self::NewerExport { found } => write!(
                f,
                "a workspace in this backup uses a newer export format ({found}). Update OpnTerm to restore it"
            ),
            Self::WrongPassphrase => write!(f, "wrong passphrase, or the file is damaged"),
            Self::PassphraseTooShort => write!(
                f,
                "the passphrase must be at least {MIN_PASSPHRASE_CHARS} characters"
            ),
            Self::Json(e) => write!(f, "the backup is damaged: {e}"),
        }
    }
}

impl std::error::Error for BackupError {}

/// Encrypts `backup` with `passphrase` (Argon2id + XChaCha20-Poly1305, as
/// an export with secrets). Slow: run it off the UI thread.
pub fn write_backup(backup: &AppBackup, passphrase: &str) -> Result<Vec<u8>, BackupError> {
    if passphrase.chars().count() < MIN_PASSPHRASE_CHARS {
        return Err(BackupError::PassphraseTooShort);
    }
    // Through a `Value`, as the web page writes records (see `export`).
    let mut value = serde_json::to_value(backup).map_err(|e| BackupError::Json(e.to_string()))?;
    let newer = |w: &BackupWorkspace| w.bundle.format > FORMAT_BEFORE_WINRM;
    let major = if backup.workspaces.iter().any(newer) {
        BACKUP_MAJOR
    } else {
        backup.format.major
    };
    value["format"]["major"] = major.into();
    let json = serde_json::to_vec(&value).map(Zeroizing::new);
    crate::json::wipe(value);
    let json = json.map_err(|e| BackupError::Json(e.to_string()))?;
    let mut out = header(major, backup.format.minor);
    // The 13-byte header is authenticated: changing it fails to decrypt.
    let sealed = seal_with_passphrase_aad(passphrase, &out, &json);
    out.extend_from_slice(&sealed);
    Ok(out)
}

fn header(major: u16, minor: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEADER_LEN);
    out.extend_from_slice(BACKUP_MAGIC);
    out.extend_from_slice(&major.to_be_bytes());
    out.extend_from_slice(&minor.to_be_bytes());
    out.push(FLAG_ENCRYPTED);
    out
}

/// Checks the file header without the passphrase: is it a backup this
/// version can read? Returns its version.
pub fn backup_version(bytes: &[u8]) -> Result<BackupVersion, BackupError> {
    if bytes.len() >= 8 && &bytes[..8] == EXPORT_MAGIC {
        return Err(BackupError::IsExportFile);
    }
    if bytes.len() < HEADER_LEN || &bytes[..8] != BACKUP_MAGIC {
        return Err(BackupError::NotABackup);
    }
    let major = u16::from_be_bytes([bytes[8], bytes[9]]);
    let minor = u16::from_be_bytes([bytes[10], bytes[11]]);
    if major == 0 {
        return Err(BackupError::NotABackup);
    }
    if major > BACKUP_MAJOR {
        return Err(BackupError::NewerMajor {
            found: major,
            supported: BACKUP_MAJOR,
        });
    }
    if bytes[12] & FLAG_ENCRYPTED == 0 {
        // Backups are always encrypted; a plain one was not written by OpnTerm.
        return Err(BackupError::NotABackup);
    }
    Ok(BackupVersion { major, minor })
}

/// Decrypts and reads a backup. Slow: run it off the UI thread.
pub fn read_backup(bytes: &[u8], passphrase: &str) -> Result<AppBackup, BackupError> {
    backup_version(bytes)?;
    let json = Zeroizing::new(
        open_with_passphrase_aad(passphrase, &bytes[..HEADER_LEN], &bytes[HEADER_LEN..]).map_err(
            |e| match e {
                VaultError::Malformed => BackupError::NotABackup,
                _ => BackupError::WrongPassphrase,
            },
        )?,
    );
    // Peek at the version first: a newer major may not parse at all.
    #[derive(Deserialize)]
    struct Head {
        format: BackupVersion,
    }
    let value: serde_json::Value =
        serde_json::from_slice(&json).map_err(|e| BackupError::Json(e.to_string()))?;
    let head = Head::deserialize(&value);
    let head: Head = match head {
        Ok(h) => h,
        Err(e) => {
            crate::json::wipe(value);
            return Err(BackupError::Json(e.to_string()));
        }
    };
    if head.format.major > BACKUP_MAJOR {
        crate::json::wipe(value);
        return Err(BackupError::NewerMajor {
            found: head.format.major,
            supported: BACKUP_MAJOR,
        });
    }
    // `from_value` moves the strings into the backup: the `Value` keeps no
    // copy of a secret.
    let backup: AppBackup =
        serde_json::from_value(value).map_err(|e| BackupError::Json(e.to_string()))?;
    if let Some(w) = backup
        .workspaces
        .iter()
        .find(|w| w.bundle.format > FORMAT_VERSION)
    {
        return Err(BackupError::NewerExport {
            found: w.bundle.format,
        });
    }
    Ok(backup)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::{Selection, export_bundle};
    use crate::ids::{CredentialId, WorkspaceId};
    use crate::model::{Credential, CredentialKind};
    use crate::repo::WorkspaceSnapshot;
    use crate::secret::Secret;

    const PASS: &str = "correct horse battery";

    fn sample() -> AppBackup {
        let ws = WorkspaceId::new();
        let snap = WorkspaceSnapshot {
            credentials: vec![Credential {
                notes: String::new(),
                id: CredentialId::new(),
                workspace: ws,
                name: "root".into(),
                username: "root".into(),
                domain: None,
                kind: CredentialKind::VaultPassword {
                    password: Secret::from("hunter2-secret"),
                },
            }],
            ..Default::default()
        };
        let mut b = AppBackup::new(1_700_000_000);
        b.workspaces.push(BackupWorkspace {
            name: "Home".into(),
            defaults: HostSettings::default(),
            bundle: export_bundle(&snap, &Selection::default(), true),
        });
        b.server_accounts.push(BackupServerAccount {
            email: "me@example.com".into(),
            server_url: "https://opnterm.example.com".into(),
            workspaces: vec!["Team".into()],
        });
        b.settings = Some("{\"version\":1}".into());
        b.highlight_profiles.push(BackupProfile {
            id: "mine".into(),
            toml: "id = \"mine\"\n".into(),
        });
        b.skins.push(BackupSkin {
            id: "neon".into(),
            files: vec![BackupFile {
                path: "fonts/a.ttf".into(),
                data: vec![0, 1, 2, 255],
            }],
        });
        b
    }

    #[test]
    fn round_trip_keeps_secrets_and_is_encrypted() {
        let b = sample();
        let bytes = write_backup(&b, PASS).unwrap();
        assert_eq!(&bytes[..8], BACKUP_MAGIC);
        // Nothing readable in the file.
        let hay = String::from_utf8_lossy(&bytes);
        assert!(!hay.contains("hunter2-secret"));
        assert!(!hay.contains("Home"));
        let back = read_backup(&bytes, PASS).unwrap();
        assert_eq!(back, b);
        match &back.workspaces[0].bundle.credentials[0].kind {
            CredentialKind::VaultPassword { password } => {
                assert_eq!(password.expose(), "hunter2-secret")
            }
            k => panic!("unexpected {k:?}"),
        }
        assert!(back.workspaces[0].bundle.needs_secret.is_empty());
    }

    #[test]
    fn wrong_passphrase_is_refused() {
        let bytes = write_backup(&sample(), PASS).unwrap();
        assert_eq!(
            read_backup(&bytes, "not the passphrase"),
            Err(BackupError::WrongPassphrase)
        );
    }

    #[test]
    fn short_passphrase_is_refused() {
        assert_eq!(
            write_backup(&sample(), "short"),
            Err(BackupError::PassphraseTooShort)
        );
    }

    #[test]
    fn newer_major_is_refused_before_the_passphrase() {
        let mut bytes = write_backup(&sample(), PASS).unwrap();
        bytes[8..10].copy_from_slice(&3u16.to_be_bytes());
        let e = BackupError::NewerMajor {
            found: 3,
            supported: BACKUP_MAJOR,
        };
        assert_eq!(backup_version(&bytes), Err(e.clone()));
        assert_eq!(read_backup(&bytes, "anything at all"), Err(e.clone()));
        assert!(e.to_string().contains("newer OpnTerm"));
    }

    #[test]
    fn newer_major_inside_is_refused() {
        let mut json: serde_json::Value = serde_json::to_value(sample()).unwrap();
        json["format"]["major"] = 3.into();
        let mut bytes = header(1, 0);
        bytes.extend_from_slice(&seal_with_passphrase_aad(
            PASS,
            &header(1, 0),
            json.to_string().as_bytes(),
        ));
        assert_eq!(
            read_backup(&bytes, PASS),
            Err(BackupError::NewerMajor {
                found: 3,
                supported: BACKUP_MAJOR
            })
        );
    }

    #[test]
    fn newer_minor_with_unknown_fields_reads() {
        let mut json: serde_json::Value = serde_json::to_value(sample()).unwrap();
        json["format"]["minor"] = 7.into();
        json["something_new"] = serde_json::json!({"a": 1});
        json["workspaces"][0]["also_new"] = true.into();
        let mut bytes = header(1, 7);
        bytes.extend_from_slice(&seal_with_passphrase_aad(
            PASS,
            &header(1, 7),
            json.to_string().as_bytes(),
        ));
        assert_eq!(
            backup_version(&bytes),
            Ok(BackupVersion { major: 1, minor: 7 })
        );
        let b = read_backup(&bytes, PASS).unwrap();
        assert_eq!(b.format.minor, 7);
        assert_eq!(b.workspaces[0].name, "Home");
    }

    #[test]
    fn header_is_authenticated() {
        let bytes = write_backup(&sample(), PASS).unwrap();
        // Changing the minor version (still readable) or a reserved flag
        // bit makes decryption fail.
        let mut minor = bytes.clone();
        minor[10..12].copy_from_slice(&5u16.to_be_bytes());
        assert_eq!(read_backup(&minor, PASS), Err(BackupError::WrongPassphrase));
        let mut flags = bytes.clone();
        flags[12] |= 0x80;
        assert_eq!(read_backup(&flags, PASS), Err(BackupError::WrongPassphrase));
        assert!(read_backup(&bytes, PASS).is_ok());
    }

    #[test]
    fn other_files_are_recognised() {
        assert_eq!(backup_version(b"hello"), Err(BackupError::NotABackup));
        assert_eq!(
            backup_version(b"OPNTERM\0\x00\x01\x00{}"),
            Err(BackupError::IsExportFile)
        );
        // A plain (unencrypted) body is not a backup OpnTerm wrote.
        let mut plain = BACKUP_MAGIC.to_vec();
        plain.extend_from_slice(&[0, 1, 0, 0, 0]);
        plain.extend_from_slice(b"{}");
        assert_eq!(backup_version(&plain), Err(BackupError::NotABackup));
    }

    #[test]
    fn only_a_backup_with_a_powershell_host_gets_the_next_format() {
        let mut b = sample();
        let bytes = write_backup(&b, PASS).unwrap();
        assert_eq!(backup_version(&bytes).unwrap().major, 1);
        assert_eq!(read_backup(&bytes, PASS).unwrap().format.major, 1);
        b.workspaces[0].bundle.format = crate::export::FORMAT_VERSION;
        let bytes = write_backup(&b, PASS).unwrap();
        assert_eq!(backup_version(&bytes).unwrap().major, 2);
        assert_eq!(read_backup(&bytes, PASS).unwrap().format.major, 2);
    }
}
