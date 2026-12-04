// SPDX-License-Identifier: GPL-3.0-or-later
//! Backing up and restoring (`.opnbackup`), the parts the app and the web
//! page share: the passphrase check, error texts, the new names restored
//! workspaces get, and the restore plan's texts. Reading profiles and
//! skins, and applying a restore, are the app's (`opnterm-state`).

use crate::backup::{AppBackup, BACKUP_EXTENSION, BackupError, BackupServerAccount};
use crate::export::MIN_PASSPHRASE_CHARS;
use crate::ids::WorkspaceId;
use crate::workspace_names::{MAX_WORKSPACE_NAME, validate_workspace_name};

/// A restore's note on the backup's host keys.
pub const HOST_KEYS_NOTE: &str =
    "Host keys in the backup are trusted, in the restored workspaces only.";

/// `OpnTerm-backup-2026-12-02.opnbackup`, for the date `2026-12-02`.
pub fn backup_file_name_on(date: &str) -> String {
    format!("OpnTerm-backup-{date}.{BACKUP_EXTENSION}")
}

/// The backup passphrase from the dialog: at least 12 characters, typed
/// twice.
pub fn backup_passphrase(passphrase: &str, confirm: &str) -> Result<(), String> {
    if passphrase.chars().count() < MIN_PASSPHRASE_CHARS {
        return Err(format!(
            "The passphrase needs at least {MIN_PASSPHRASE_CHARS} characters."
        ));
    }
    if passphrase != confirm {
        return Err("The passphrases do not match.".into());
    }
    Ok(())
}

/// Clear text for a backup file error.
pub fn backup_error_text(e: &BackupError) -> String {
    match e {
        BackupError::NotABackup => "This is not an OpnTerm backup file.".into(),
        BackupError::IsExportFile => "This is a workspace export (.opnterm), not a backup. \
             Use Import\u{2026} on a workspace to bring it in."
            .into(),
        BackupError::NewerMajor { found, supported } => format!(
            "This backup was made by a newer version of OpnTerm (backup format {found}; this \
             version reads format {supported}). Update OpnTerm, then restore it."
        ),
        BackupError::NewerExport { .. } => "This backup was made by a newer version of \
             OpnTerm. Update OpnTerm, then restore it."
            .into(),
        BackupError::WrongPassphrase => {
            "Wrong passphrase, or the file is damaged. Try again.".into()
        }
        BackupError::PassphraseTooShort => e.to_string(),
        BackupError::Json(_) => "The backup is damaged and cannot be restored.".into(),
    }
}

/// What happens to a profile or skin from the backup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ItemAction {
    Add,
    /// The same one is already here.
    AlreadyThere,
    /// A different one with this id is here; it is kept.
    KeepExisting,
    /// It cannot be read (the reason).
    Invalid(String),
}

/// Why a restored workspace gets another name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Renamed {
    /// A workspace here already has the name: " (restored)" is added.
    Taken,
    /// The name in the backup is not a valid workspace name (empty, too
    /// long, control characters).
    Invalid,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedWorkspace {
    /// Index into the backup's workspaces.
    pub index: usize,
    /// The name it gets here.
    pub name: String,
    /// Its name in the backup.
    pub original: String,
    /// Why it got another name, if it did.
    pub renamed: Option<Renamed>,
    pub hosts: usize,
    pub credentials: usize,
    pub snippets: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestorePlan {
    pub workspaces: Vec<PlannedWorkspace>,
    pub profiles: Vec<(String, ItemAction)>,
    pub skins: Vec<(String, ItemAction)>,
    pub has_settings: bool,
    /// Replace this computer's settings with the backup's (the dialog's
    /// checkbox; on by default on a first launch only).
    pub replace_settings: bool,
    pub server_accounts: Vec<BackupServerAccount>,
}

/// `name`, or "`name` (restored)" (then "(restored 2)", …) when a
/// workspace here already has it (ignoring case). Long names are cut so
/// the result stays a valid workspace name.
pub fn restored_name(name: &str, taken: &[String]) -> String {
    let base = validate_workspace_name(name).unwrap_or_else(|_| "Restored workspace".into());
    let is_taken = |n: &str| {
        taken
            .iter()
            .any(|t| t.trim().to_lowercase() == n.to_lowercase())
    };
    if !is_taken(&base) {
        return base;
    }
    for i in 1.. {
        let suffix = if i == 1 {
            " (restored)".to_string()
        } else {
            format!(" (restored {i})")
        };
        let keep = MAX_WORKSPACE_NAME.saturating_sub(suffix.chars().count());
        let cut: String = base.chars().take(keep).collect();
        let n = format!("{}{suffix}", cut.trim_end());
        if !is_taken(&n) {
            return n;
        }
    }
    unreachable!("some suffix is free")
}

/// The workspaces of `backup` as they are restored next to
/// `existing_names`: each a new workspace, a taken name getting
/// " (restored)" (nothing is merged or overwritten).
pub fn plan_workspaces(backup: &AppBackup, existing_names: &[String]) -> Vec<PlannedWorkspace> {
    let mut taken: Vec<String> = existing_names.to_vec();
    backup
        .workspaces
        .iter()
        .enumerate()
        .map(|(index, w)| {
            let name = restored_name(&w.name, &taken);
            let renamed = match validate_workspace_name(&w.name) {
                Err(_) => Some(Renamed::Invalid),
                Ok(n) if n != name => Some(Renamed::Taken),
                Ok(_) => None,
            };
            taken.push(name.clone());
            let b = &w.bundle;
            PlannedWorkspace {
                index,
                name,
                original: w.name.clone(),
                renamed,
                hosts: b.hosts.len(),
                credentials: b.credentials.len(),
                snippets: b.snippets.len(),
            }
        })
        .collect()
}

fn plural(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

impl RestorePlan {
    fn count(items: &[(String, ItemAction)], a: &ItemAction) -> usize {
        items.iter().filter(|(_, x)| x == a).count()
    }

    /// "2 workspaces: 14 hosts, 3 credentials, 5 snippets".
    pub fn headline(&self) -> String {
        let sum = |f: fn(&PlannedWorkspace) -> usize| self.workspaces.iter().map(f).sum::<usize>();
        format!(
            "{}: {}, {}, {}",
            plural(self.workspaces.len(), "workspace", "workspaces"),
            plural(sum(|w| w.hosts), "host", "hosts"),
            plural(sum(|w| w.credentials), "credential", "credentials"),
            plural(sum(|w| w.snippets), "snippet", "snippets"),
        )
    }

    /// The preview's lines under the headline.
    pub fn notes(&self) -> Vec<String> {
        let mut out = self.rename_notes();
        self.item_notes(&mut out);
        out
    }

    /// The workspaces that get another name, and why.
    pub fn rename_notes(&self) -> Vec<String> {
        let mut out = Vec::new();
        for w in &self.workspaces {
            match w.renamed {
                Some(Renamed::Taken) => out.push(format!(
                    "A workspace called \u{201c}{}\u{201d} is already here: it is added as \u{201c}{}\u{201d}.",
                    w.original.trim(),
                    w.name
                )),
                Some(Renamed::Invalid) => out.push(format!(
                    "A workspace in the backup has a name OpnTerm cannot use: it is added as \u{201c}{}\u{201d}.",
                    w.name
                )),
                None => {}
            }
        }
        out
    }

    fn item_notes(&self, out: &mut Vec<String>) {
        let profiles_new = Self::count(&self.profiles, &ItemAction::Add);
        let profiles_kept = Self::count(&self.profiles, &ItemAction::KeepExisting);
        out.push(format!(
            "Highlighting profiles: {} to add{}.",
            profiles_new,
            if profiles_kept > 0 {
                format!(", {profiles_kept} kept as they are here (same id)")
            } else {
                String::new()
            }
        ));
        let skins_new = Self::count(&self.skins, &ItemAction::Add);
        let skins_kept = Self::count(&self.skins, &ItemAction::KeepExisting);
        out.push(format!(
            "Skins: {} to add{}.",
            skins_new,
            if skins_kept > 0 {
                format!(", {skins_kept} kept as they are here (same name)")
            } else {
                String::new()
            }
        ));
        let invalid = self
            .profiles
            .iter()
            .chain(&self.skins)
            .filter(|(_, a)| matches!(a, ItemAction::Invalid(_)))
            .count();
        if invalid > 0 {
            out.push(format!(
                "{} cannot be read and will be skipped.",
                plural(invalid, "profile or skin", "profiles or skins")
            ));
        }
        if !self.has_settings {
            out.push("The backup has no settings.".into());
        }
        out.push(HOST_KEYS_NOTE.to_string());
    }
}

/// "Sign in to opnterm.example.com as me@example.com (workspaces: Team)".
pub fn server_reminders(accounts: &[BackupServerAccount]) -> Vec<String> {
    accounts
        .iter()
        .map(|a| {
            let mut t = format!("{} on {}", a.email, a.server_url);
            if !a.workspaces.is_empty() {
                t.push_str(&format!(" ({})", a.workspaces.join(", ")));
            }
            t
        })
        .collect()
}

/// What a restore did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RestoreOutcome {
    pub workspaces: Vec<(WorkspaceId, String)>,
    pub profiles_added: usize,
    pub skins_added: usize,
    pub settings_replaced: bool,
    pub errors: Vec<String>,
}

impl RestoreOutcome {
    /// The Done step's text.
    pub fn summary(&self) -> String {
        let mut parts = vec![plural(
            self.workspaces.len(),
            "workspace restored",
            "workspaces restored",
        )];
        if self.profiles_added > 0 {
            parts.push(plural(
                self.profiles_added,
                "highlighting profile",
                "highlighting profiles",
            ));
        }
        if self.skins_added > 0 {
            parts.push(plural(self.skins_added, "skin", "skins"));
        }
        if self.settings_replaced {
            parts.push("settings replaced".into());
        }
        format!("{}.", parts.join(", "))
    }
}
