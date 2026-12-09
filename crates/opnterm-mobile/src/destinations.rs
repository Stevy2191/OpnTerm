// SPDX-License-Identifier: GPL-3.0-or-later
//! Backup destinations on the phone (#21), as on the desktop: SFTP and SMB
//! destinations are in the vault (they sync), folder destinations stay on
//! this phone (`folder-destinations.json` in the app's folder). Runs save
//! a device script's files, or a host script's output, to one.
//!
//! Signing in asks nothing: SFTP with the host's saved credential (an
//! unknown host key is refused), SMB with the destination's credential or
//! as a guest.

use std::path::Path;
use std::sync::Arc;

use opnterm_connect::NeverPrompt;
use opnterm_connect::dest::{Access, open};
use opnterm_core::destinations::{
    DEFAULT_PATTERN, Destination, Keep, Place, Saved, check, new_destination, parse_smb_url,
    sample_vars,
};
use opnterm_core::ids::{CredentialId, DestinationId, HostId, WorkspaceId};
use opnterm_core::model::{CredentialKind, Protocol};
use opnterm_core::output_name::{NameVars, expand};
use opnterm_state::AppData;
use zeroize::Zeroizing;

use crate::core::{Core, parse_id};
use crate::error::MobileError;

const FOLDERS_FILE: &str = "folder-destinations.json";
/// The most folder destinations kept on the phone.
const MAX_FOLDERS: usize = 100;

/// One destination in the list.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DestinationInfo {
    pub id: String,
    pub workspace_id: String,
    pub workspace: String,
    pub name: String,
    /// "folder", "sftp" or "smb".
    pub kind: String,
    /// "SFTP · backup-1:/srv/backups".
    pub summary: String,
    /// "Keep the last 30".
    pub keep: String,
    /// A folder on this phone (not in the vault).
    pub on_phone: bool,
}

/// A destination as the editor shows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct DestinationInput {
    /// `None` for a new one.
    pub id: Option<String>,
    /// `None`: the phone's own workspace.
    pub workspace_id: Option<String>,
    pub name: String,
    /// "folder", "sftp" or "smb".
    pub kind: String,
    pub folder_path: String,
    pub host_id: Option<String>,
    pub sftp_path: String,
    pub server: String,
    pub share: String,
    pub smb_path: String,
    /// `None`: as a guest.
    pub credential_id: Option<String>,
    pub pattern: String,
    /// "all", "last" or "days".
    pub keep: String,
    pub keep_n: u32,
    pub only_changed: bool,
}

/// A pasted `smb://server/share/path`, split.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SmbUrl {
    pub server: String,
    pub share: String,
    pub path: String,
}

/// `smb://server/share/path` (or `\\server\share\path`), split; `None` when
/// it is not one.
#[uniffi::export]
pub fn smb_url(text: String) -> Option<SmbUrl> {
    parse_smb_url(&text).map(|(server, share, path)| SmbUrl {
        server,
        share,
        path,
    })
}

/// What `pattern` gives for an example host: "For example: …", or what is
/// wrong with it.
#[uniffi::export]
pub fn destination_preview(pattern: String) -> String {
    let p = if pattern.trim().is_empty() {
        DEFAULT_PATTERN
    } else {
        pattern.trim()
    };
    match expand(p, &sample_vars()) {
        Ok(parts) => format!("For example: {}", parts.join("/")),
        Err(e) => e,
    }
}

fn kind_of(p: &Place) -> &'static str {
    match p {
        Place::Folder { .. } => "folder",
        Place::Sftp { .. } => "sftp",
        Place::Smb { .. } => "smb",
    }
}

/// The phone's folder destinations.
pub(crate) fn load_folders(dir: &Path) -> Vec<Destination> {
    let mut v: Vec<Destination> = std::fs::read_to_string(dir.join(FOLDERS_FILE))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default();
    v.retain(|d| matches!(d.place, Place::Folder { .. }) && check(d).is_ok());
    v.truncate(MAX_FOLDERS);
    v
}

fn save_folders(dir: &Path, v: &[Destination]) -> Result<(), MobileError> {
    let json = serde_json::to_string(v).map_err(|e| MobileError::Storage(e.to_string()))?;
    std::fs::write(dir.join(FOLDERS_FILE), json).map_err(|e| MobileError::Storage(e.to_string()))
}

/// Where `d` saves, for the list.
fn summary(d: &Destination, data: &AppData) -> String {
    let where_ = match &d.place {
        Place::Folder { path } => path.clone(),
        Place::Sftp { host, path } => {
            let name = data
                .snapshot(d.workspace)
                .and_then(|s| s.hosts.iter().find(|h| h.id == *host))
                .map_or_else(|| "a deleted host".to_string(), |h| h.name.clone());
            match path.trim() {
                "" => format!("{name}, home folder"),
                p => format!("{name}:{p}"),
            }
        }
        Place::Smb {
            server,
            share,
            path,
            ..
        } => {
            let mut s = format!("{server}/{share}");
            if !path.trim().is_empty() {
                s.push('/');
                s.push_str(path.trim().trim_matches('/'));
            }
            s
        }
    };
    format!("{} \u{b7} {where_}", d.place.kind_label())
}

fn input_of(d: &Destination) -> DestinationInput {
    let mut i = DestinationInput {
        id: Some(d.id.0.to_string()),
        workspace_id: Some(d.workspace.0.to_string()),
        name: d.name.clone(),
        kind: kind_of(&d.place).into(),
        folder_path: String::new(),
        host_id: None,
        sftp_path: String::new(),
        server: String::new(),
        share: String::new(),
        smb_path: String::new(),
        credential_id: None,
        pattern: d.pattern.clone(),
        keep: "all".into(),
        keep_n: 0,
        only_changed: d.only_changed,
    };
    match &d.place {
        Place::Folder { path } => i.folder_path = path.clone(),
        Place::Sftp { host, path } => {
            i.host_id = Some(host.0.to_string());
            i.sftp_path = path.clone();
        }
        Place::Smb {
            server,
            share,
            path,
            credential,
        } => {
            i.server = server.clone();
            i.share = share.clone();
            i.smb_path = path.clone();
            i.credential_id = credential.map(|c| c.0.to_string());
        }
    }
    (i.keep, i.keep_n) = match d.keep {
        Keep::All => ("all".into(), 0),
        Keep::Last(n) => ("last".into(), n),
        Keep::Days(n) => ("days".into(), n),
    };
    i
}

/// The unlocked workspace `id` names, else the phone's own.
fn workspace(data: &AppData, id: Option<&str>) -> Result<WorkspaceId, MobileError> {
    match id {
        Some(w) => {
            let ws = WorkspaceId(parse_id(w)?);
            if !data.is_unlocked(ws) {
                return Err(MobileError::Locked);
            }
            Ok(ws)
        }
        None => Core::unlocked_local(data),
    }
}

fn built(data: &AppData, i: &DestinationInput) -> Result<Destination, MobileError> {
    let ws = workspace(data, i.workspace_id.as_deref())?;
    let place = match i.kind.as_str() {
        "folder" => Place::Folder {
            path: i.folder_path.trim().to_string(),
        },
        "sftp" => Place::Sftp {
            host: HostId(parse_id(
                i.host_id
                    .as_deref()
                    .ok_or_else(|| MobileError::Invalid("Pick the host.".into()))?,
            )?),
            path: i.sftp_path.trim().to_string(),
        },
        "smb" => Place::Smb {
            server: i.server.trim().to_string(),
            share: i.share.trim().to_string(),
            path: i.smb_path.trim().to_string(),
            credential: match i.credential_id.as_deref() {
                Some(c) if !c.is_empty() => Some(CredentialId(parse_id(c)?)),
                _ => None,
            },
        },
        k => return Err(MobileError::Invalid(format!("No destination kind {k}."))),
    };
    let mut d = new_destination(ws, &i.name, place);
    if let Some(id) = i.id.as_deref() {
        d.id = DestinationId(parse_id(id)?);
    }
    d.pattern = match i.pattern.trim() {
        "" => DEFAULT_PATTERN.into(),
        p => p.to_string(),
    };
    d.keep = match i.keep.as_str() {
        "last" => Keep::Last(i.keep_n),
        "days" => Keep::Days(i.keep_n),
        _ => Keep::All,
    };
    d.only_changed = i.only_changed;
    check(&d).map_err(MobileError::Invalid)?;
    Ok(d)
}

impl Core {
    /// How to sign in to `d`, from the vault. The error is a sentence.
    pub(crate) fn dest_access(&self, d: &Destination) -> Result<Access, String> {
        match &d.place {
            Place::Folder { .. } => Ok(Access::Folder),
            Place::Sftp { host, .. } => {
                {
                    let data = self.data();
                    let h = data
                        .snapshot(d.workspace)
                        .ok_or("The workspace is locked. Unlock it to save there.")?
                        .hosts
                        .iter()
                        .find(|h| h.id == *host)
                        .ok_or("The destination's host was deleted.")?;
                    if h.protocol != Protocol::Ssh {
                        return Err(format!("{} is not an SSH host.", h.name));
                    }
                }
                let (target, _, _, _) = self
                    .target(&host.0.to_string(), None)
                    .map_err(|e| e.to_string())?;
                Ok(Access::Sftp {
                    target: Box::new(target),
                    prompter: Arc::new(NeverPrompt::new()),
                })
            }
            Place::Smb { credential, .. } => {
                let Some(id) = credential else {
                    return Ok(Access::Smb {
                        username: String::new(),
                        domain: String::new(),
                        password: Zeroizing::new(String::new()),
                    });
                };
                let data = self.data();
                let c = data
                    .snapshot(d.workspace)
                    .ok_or("The workspace is locked. Unlock it to save there.")?
                    .credentials
                    .iter()
                    .find(|c| c.id == *id)
                    .ok_or("The destination's credential was deleted.")?;
                let CredentialKind::VaultPassword { password } = &c.kind else {
                    return Err(format!("The credential {} has no saved password.", c.name));
                };
                Ok(Access::Smb {
                    username: c.username.clone(),
                    domain: c.domain.clone().unwrap_or_default(),
                    password: Zeroizing::new(password.expose().to_string()),
                })
            }
        }
    }

    /// The destination `id` (the vault's or the phone's).
    pub(crate) fn find_destination(&self, id: &str) -> Result<Destination, MobileError> {
        let uuid = parse_id(id)?;
        let dir = self.runs_state().dir().to_path_buf();
        if let Some(d) = load_folders(&dir).into_iter().find(|d| d.id.0 == uuid) {
            return Ok(d);
        }
        let data = self.data();
        data.workspaces()
            .iter()
            .filter(|w| data.is_unlocked(w.id))
            .find_map(|w| {
                data.destinations(w.id)
                    .iter()
                    .find(|d| d.id.0 == uuid)
                    .cloned()
            })
            .ok_or(MobileError::NotFound)
    }

    /// Saves `files` (name variables and bytes) to `d` over one connection:
    /// each file's result, or why it could not connect.
    pub(crate) async fn save_to_destination(
        &self,
        d: &Destination,
        files: &[(NameVars, Vec<u8>)],
    ) -> Result<Vec<Result<Saved, String>>, String> {
        let access = self.dest_access(d)?;
        let mut conn = open(d, access).await?;
        let mut out = Vec::new();
        for (vars, bytes) in files {
            out.push(conn.save(vars, bytes).await);
        }
        conn.close().await;
        Ok(out)
    }
}

#[uniffi::export]
impl Core {
    /// The destinations of every unlocked workspace, with the phone's
    /// folders, by workspace then name.
    pub fn destinations(&self) -> Result<Vec<DestinationInfo>, MobileError> {
        let dir = self.runs_state().dir().to_path_buf();
        let folders = load_folders(&dir);
        let data = self.data();
        Self::unlocked_local(&data)?;
        let mut out = Vec::new();
        for w in data.workspaces().iter().filter(|w| data.is_unlocked(w.id)) {
            let mut all: Vec<(&Destination, bool)> =
                data.destinations(w.id).iter().map(|d| (d, false)).collect();
            all.extend(
                folders
                    .iter()
                    .filter(|d| d.workspace == w.id)
                    .map(|d| (d, true)),
            );
            all.sort_by_key(|(d, _)| d.name.to_lowercase());
            out.extend(all.into_iter().map(|(d, on_phone)| DestinationInfo {
                id: d.id.0.to_string(),
                workspace_id: w.id.0.to_string(),
                workspace: w.name.clone(),
                name: d.name.clone(),
                kind: kind_of(&d.place).into(),
                summary: summary(d, &data),
                keep: d.keep.label(),
                on_phone,
            }));
        }
        Ok(out)
    }

    /// Destination `id`, for the editor.
    pub fn destination(&self, id: String) -> Result<DestinationInput, MobileError> {
        self.find_destination(&id).map(|d| input_of(&d))
    }

    /// Saves a destination where it belongs (a folder on the phone, the
    /// rest in the vault, moving it if its kind changed); its id.
    pub fn save_destination(&self, input: DestinationInput) -> Result<String, MobileError> {
        let dir = self.runs_state().dir().to_path_buf();
        let mut data = self.data();
        let d = built(&data, &input)?;
        let folder = matches!(d.place, Place::Folder { .. });
        let mut folders = load_folders(&dir);
        let was_folder = folders.iter().any(|x| x.id == d.id);
        if folder {
            if !was_folder && folders.len() >= MAX_FOLDERS {
                return Err(MobileError::Invalid(format!(
                    "The phone keeps at most {MAX_FOLDERS} folder destinations."
                )));
            }
            folders.retain(|x| x.id != d.id);
            folders.push(d.clone());
            save_folders(&dir, &folders)?;
            if data.destinations(d.workspace).iter().any(|x| x.id == d.id) {
                data.delete_destination(d.workspace, d.id)?;
            }
        } else {
            data.save_destination(&d)?;
            if was_folder {
                folders.retain(|x| x.id != d.id);
                save_folders(&dir, &folders)?;
            }
        }
        Ok(d.id.0.to_string())
    }

    /// Deletes destination `id` (files already saved there stay).
    pub fn delete_destination(&self, id: String) -> Result<(), MobileError> {
        let d = self.find_destination(&id)?;
        if matches!(d.place, Place::Folder { .. }) {
            let dir = self.runs_state().dir().to_path_buf();
            let mut folders = load_folders(&dir);
            folders.retain(|x| x.id != d.id);
            return save_folders(&dir, &folders);
        }
        self.data().delete_destination(d.workspace, d.id)?;
        Ok(())
    }

    /// Connects to the destination as the editor has it (nothing is
    /// written). Blocks: call it off the main thread.
    pub fn test_destination(&self, input: DestinationInput) -> Result<(), MobileError> {
        let d = built(&self.data(), &input)?;
        let access = self.dest_access(&d).map_err(MobileError::Invalid)?;
        self.runtime.block_on(async {
            let conn = open(&d, access).await.map_err(MobileError::Invalid)?;
            conn.close().await;
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn folders_round_trip_and_drop_bad_ones() {
        let dir = std::env::temp_dir().join(format!("opnterm-mdest-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        let ws = WorkspaceId(Uuid::new_v4());
        let good = new_destination(
            ws,
            "Phone",
            Place::Folder {
                path: "/storage/emulated/0/Documents/OpnTerm".into(),
            },
        );
        let mut nameless = good.clone();
        nameless.name = String::new();
        let sftp = new_destination(
            ws,
            "Lab",
            Place::Sftp {
                host: HostId(Uuid::new_v4()),
                path: String::new(),
            },
        );
        save_folders(&dir, &[good.clone(), nameless, sftp]).unwrap();
        assert_eq!(load_folders(&dir), vec![good]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn smb_urls_and_previews() {
        let u = smb_url("smb://nas/backups/net".into()).unwrap();
        assert_eq!(
            (u.server.as_str(), u.share.as_str(), u.path.as_str()),
            ("nas", "backups", "net")
        );
        assert!(smb_url("not a url".into()).is_none());
        assert!(destination_preview(String::new()).starts_with("For example: "));
        assert!(!destination_preview("{nope}".into()).starts_with("For example"));
    }

    #[test]
    fn inputs_round_trip() {
        let ws = WorkspaceId(Uuid::new_v4());
        let mut d = new_destination(
            ws,
            "NAS",
            Place::Smb {
                server: "nas".into(),
                share: "b".into(),
                path: "p".into(),
                credential: None,
            },
        );
        d.keep = Keep::Days(30);
        d.only_changed = true;
        let i = input_of(&d);
        assert_eq!(
            (i.kind.as_str(), i.keep.as_str(), i.keep_n),
            ("smb", "days", 30)
        );
        assert_eq!(i.server, "nas");
        assert!(i.only_changed);
    }
}
