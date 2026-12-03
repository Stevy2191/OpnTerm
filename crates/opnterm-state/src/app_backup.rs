// SPDX-License-Identifier: GPL-3.0-or-later
//! Backing up and restoring the whole app (`.opnbackup`): what goes into a
//! backup, the restore plan (new workspace names, which profiles and skins
//! are added), applying it, and the dialog texts. The file format is in
//! `opnterm-core` (`backup`).
//!
//! A backup holds every unlocked Local workspace with its secrets, the
//! settings, the user's highlighting profiles and imported skins. Server
//! workspaces are only listed (account and server) so a restore can say
//! where to sign in. It never holds a master password, recovery key,
//! sign-in, Dashboard samples or session logs.

use std::io::Write as _;
use std::path::{Path, PathBuf};

use opnterm_core::backup::{
    AppBackup, BACKUP_EXTENSION, BackupError, BackupFile, BackupProfile, BackupServerAccount,
    BackupSkin, BackupWorkspace,
};
use opnterm_core::export::{ConflictPolicy, Selection, export_bundle};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::{HostSettings, WorkspaceKind};
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_highlight::{parse_profile, to_toml};
use opnterm_skin::package::{self as skin_package, PackageError};
use opnterm_vault::{UnlockedVault, VaultHeader};

use crate::appdata::{AppData, DataError};
use crate::profiles::ProfileLibrary;
use crate::settings::{AUTO_LOCK_NEVER, Settings, SettingsFile};
use crate::unlock::{PasswordIssue, check_new_password};
use crate::workspace_names::{MAX_WORKSPACE_NAME, validate_workspace_name};

/// `OpnTerm-backup-2026-12-02.opnbackup`.
pub fn backup_file_name(date: chrono::NaiveDate) -> String {
    format!(
        "OpnTerm-backup-{}.{BACKUP_EXTENSION}",
        date.format("%Y-%m-%d")
    )
}

/// The backup passphrase from the dialog: at least 12 characters, typed
/// twice.
pub fn backup_passphrase(passphrase: &str, confirm: &str) -> Result<(), String> {
    match check_new_password(passphrase, confirm) {
        Ok(()) => Ok(()),
        Err(PasswordIssue::TooShort { min }) => {
            Err(format!("The passphrase needs at least {min} characters."))
        }
        Err(PasswordIssue::Mismatch) => Err("The passphrases do not match.".into()),
    }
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

// ----- making a backup -----

/// What the app holds that goes into a backup, read on the UI thread; the
/// slow part (encrypting) runs elsewhere.
#[derive(Clone, Debug, Default)]
pub struct BackupSources {
    /// Unlocked Local workspaces: name, defaults, contents.
    pub workspaces: Vec<(String, HostSettings, WorkspaceSnapshot)>,
    /// Local workspaces left out because they are locked.
    pub locked: Vec<String>,
    pub server_accounts: Vec<BackupServerAccount>,
}

/// What the Back up dialog lists: names only, no workspace contents (the
/// dialog draws this every frame; [`BackupSources`] with the secrets is
/// read only when the file is written).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BackupContents {
    /// Unlocked Local workspaces.
    pub workspaces: Vec<String>,
    /// Local workspaces left out because they are locked.
    pub locked: Vec<String>,
    pub server_accounts: Vec<BackupServerAccount>,
}

impl BackupContents {
    pub fn from_data(data: &AppData) -> Self {
        let mut out = BackupContents::default();
        for w in data.workspaces() {
            if !matches!(w.kind, WorkspaceKind::Local) || data.account_of(w.id).is_some() {
                continue;
            }
            if data.is_unlocked(w.id) {
                out.workspaces.push(w.name.clone());
            } else {
                out.locked.push(w.name.clone());
            }
        }
        out.server_accounts = server_accounts(data);
        out
    }
}

fn server_accounts(data: &AppData) -> Vec<BackupServerAccount> {
    data.accounts()
        .iter()
        .map(|a| BackupServerAccount {
            email: a.email.clone(),
            server_url: a.url.clone(),
            workspaces: data
                .workspaces_of(a.id)
                .into_iter()
                .filter_map(|w| data.workspace(w).map(|w| w.name.clone()))
                .collect(),
        })
        .collect()
}

impl BackupSources {
    pub fn from_data(data: &AppData) -> Self {
        let mut out = BackupSources::default();
        for w in data.workspaces() {
            if !matches!(w.kind, WorkspaceKind::Local) || data.account_of(w.id).is_some() {
                continue;
            }
            match data.snapshot(w.id) {
                Some(s) => out
                    .workspaces
                    .push((w.name.clone(), w.defaults.clone(), s.clone())),
                None => out.locked.push(w.name.clone()),
            }
        }
        out.server_accounts = server_accounts(data);
        out
    }
}

/// Builds the backup (with every secret of the included workspaces).
pub fn build_backup(
    sources: &BackupSources,
    settings_json: Option<String>,
    highlight_profiles: Vec<BackupProfile>,
    skins: Vec<BackupSkin>,
    created_at: i64,
) -> AppBackup {
    let mut b = AppBackup::new(created_at);
    b.workspaces = sources
        .workspaces
        .iter()
        .map(|(name, defaults, snap)| BackupWorkspace {
            name: name.clone(),
            defaults: defaults.clone(),
            bundle: export_bundle(snap, &Selection::default(), true),
        })
        .collect();
    b.server_accounts = sources.server_accounts.clone();
    b.settings = settings_json;
    b.highlight_profiles = highlight_profiles;
    b.skins = skins;
    b
}

/// The user's own highlighting profiles (built-ins come with the app).
pub fn backup_profiles(lib: &ProfileLibrary) -> Vec<BackupProfile> {
    lib.user
        .iter()
        .map(|p| BackupProfile {
            id: p.id.clone(),
            toml: to_toml(p),
        })
        .collect()
}

/// Largest skin folder taken into a backup: the `.opnskin` package limit.
pub const MAX_SKIN_BYTES: u64 = skin_package::MAX_TOTAL_BYTES;

/// Reads every imported skin in `dir` (`<data>/skins`). Hidden folders
/// (an install in progress) and links are skipped. A folder that breaks
/// the `.opnskin` package rules (too large, a file skins may not hold, no
/// valid `skin.toml`) is reported in the second list and left out.
pub fn read_skins(dir: &Path) -> (Vec<BackupSkin>, Vec<String>) {
    let mut skins = Vec::new();
    let mut skipped = Vec::new();
    let Ok(rd) = std::fs::read_dir(dir) else {
        return (skins, skipped);
    };
    let mut ids: Vec<String> = rd
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| valid_skin_id(n))
        .collect();
    ids.sort();
    for id in ids {
        let mut files = Vec::new();
        let mut total = 0u64;
        let ok = read_tree(&dir.join(&id), "", &mut files, &mut total).is_ok()
            && skin_package::check_files(
                files
                    .iter()
                    .map(|f| (f.path.clone(), f.data.clone()))
                    .collect(),
            )
            .is_ok();
        if !ok {
            skipped.push(id);
            continue;
        }
        files.sort_by(|a, b| a.path.cmp(&b.path));
        skins.push(BackupSkin { id, files });
    }
    (skins, skipped)
}

/// Reads a skin folder, checking sizes before reading anything: a file
/// over the package's per-file limit, or a folder over [`MAX_SKIN_BYTES`]
/// or [`skin_package::MAX_FILES`], is an error.
fn read_tree(
    dir: &Path,
    prefix: &str,
    out: &mut Vec<BackupFile>,
    total: &mut u64,
) -> std::io::Result<()> {
    let too_large = || std::io::Error::other("the skin is too large");
    for e in std::fs::read_dir(dir)?.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let t = e.file_type()?;
        if t.is_dir() {
            read_tree(&e.path(), &rel, out, total)?;
        } else if t.is_file() {
            let len = e.metadata()?.len();
            if len > skin_package::MAX_FILE_BYTES || out.len() >= skin_package::MAX_FILES {
                return Err(too_large());
            }
            *total += len;
            if *total > MAX_SKIN_BYTES {
                return Err(too_large());
            }
            let data = std::fs::read(e.path())?;
            if data.len() as u64 != len {
                // Changed while reading: count what was read.
                *total = *total - len + data.len() as u64;
                if data.len() as u64 > skin_package::MAX_FILE_BYTES || *total > MAX_SKIN_BYTES {
                    return Err(too_large());
                }
            }
            out.push(BackupFile { path: rel, data });
        }
    }
    Ok(())
}

/// A skin id that is one plain folder name.
fn valid_skin_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 100
        && !id.starts_with('.')
        && id
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' '))
}

// ----- the restore plan -----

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

fn profile_action(p: &BackupProfile, existing: &[BackupProfile]) -> ItemAction {
    let parsed = match parse_profile(&p.toml) {
        Ok(x) => x,
        Err(e) => return ItemAction::Invalid(e.to_string()),
    };
    if parsed.id != p.id {
        return ItemAction::Invalid("its id does not match its file".into());
    }
    match existing.iter().find(|e| e.id == p.id) {
        None => ItemAction::Add,
        Some(e) => {
            let same = parse_profile(&e.toml).is_ok_and(|x| to_toml(&x) == to_toml(&parsed));
            if same {
                ItemAction::AlreadyThere
            } else {
                ItemAction::KeepExisting
            }
        }
    }
}

/// A backup's skin as a checked package (the `.opnskin` rules), installed
/// under its folder name from the backup.
fn skin_package(s: &BackupSkin) -> Result<skin_package::SkinPackage, String> {
    if !valid_skin_id(&s.id) {
        return Err("its name is not a valid folder name".into());
    }
    let files = s
        .files
        .iter()
        .map(|f| (f.path.clone(), f.data.clone()))
        .collect();
    let mut pkg = skin_package::check_files(files).map_err(|e| e.to_string())?;
    pkg.id = s.id.clone();
    Ok(pkg)
}

fn skin_action(s: &BackupSkin, existing: &[BackupSkin]) -> ItemAction {
    if let Err(e) = skin_package(s) {
        return ItemAction::Invalid(e);
    }
    match existing.iter().find(|e| e.id == s.id) {
        None => ItemAction::Add,
        Some(e) => {
            let mut a = s.files.clone();
            let mut b = e.files.clone();
            a.sort_by(|x, y| x.path.cmp(&y.path));
            b.sort_by(|x, y| x.path.cmp(&y.path));
            if a == b {
                ItemAction::AlreadyThere
            } else {
                ItemAction::KeepExisting
            }
        }
    }
}

/// Plans a restore: every Local workspace becomes a new workspace (a name
/// already here gets " (restored)"; nothing is merged or overwritten);
/// profiles and skins are added unless one with the same id is here.
pub fn plan_restore(
    backup: &AppBackup,
    existing_names: &[String],
    existing_profiles: &[BackupProfile],
    existing_skins: &[BackupSkin],
    first_launch: bool,
) -> RestorePlan {
    let mut taken: Vec<String> = existing_names.to_vec();
    let workspaces = backup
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
        .collect();
    RestorePlan {
        workspaces,
        profiles: backup
            .highlight_profiles
            .iter()
            .map(|p| (p.id.clone(), profile_action(p, existing_profiles)))
            .collect(),
        skins: backup
            .skins
            .iter()
            .map(|s| (s.id.clone(), skin_action(s, existing_skins)))
            .collect(),
        has_settings: backup.settings.is_some(),
        replace_settings: first_launch && backup.settings.is_some(),
        server_accounts: backup.server_accounts.clone(),
    }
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
        out.push(
            "Host keys in the backup are trusted, in the restored workspaces only.".to_string(),
        );
        out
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

// ----- applying it -----

/// Which master password the restored workspaces get.
pub enum RestoreVault {
    /// A vault just made for the restore (first launch, or no Local
    /// workspace is unlocked): the first workspace gets it, the others
    /// share it.
    Fresh(UnlockedVault, VaultHeader),
    /// The same as this unlocked Local workspace.
    Like(WorkspaceId),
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

/// Creates the planned workspaces with their contents (host keys trusted
/// in them only) and defaults. A workspace whose contents cannot be
/// imported is deleted again (and reported), so a restore never leaves a
/// half-filled workspace. With a [`RestoreVault::Fresh`] vault and no
/// workspace restored, an empty workspace named `fallback_name` is made so
/// the new vault is not lost. Returns the fresh vault when not even that
/// could be stored, so the caller can still use it.
pub fn restore_workspaces(
    data: &mut AppData,
    backup: &AppBackup,
    plan: &RestorePlan,
    vault: RestoreVault,
    fallback_name: &str,
    out: &mut RestoreOutcome,
) -> Option<(UnlockedVault, VaultHeader)> {
    // The fresh vault stays here: each workspace gets its own handle to the
    // same key, so deleting a failed one never loses the password.
    let (fresh, like) = match vault {
        RestoreVault::Fresh(v, h) => (Some((v, h)), None),
        RestoreVault::Like(w) => (None, Some(w)),
    };
    let create = |data: &mut AppData, name: &str| -> Result<WorkspaceId, DataError> {
        match (&fresh, like) {
            (Some((v, h)), _) => {
                data.add_workspace(name, WorkspaceKind::Local, v.duplicate(), h.clone())
            }
            (None, Some(w)) => data.add_local_workspace_like(name, w),
            (None, None) => Err(DataError::Locked),
        }
    };
    for p in &plan.workspaces {
        let Some(w) = backup.workspaces.get(p.index) else {
            continue;
        };
        let id = match create(data, &p.name) {
            Ok(id) => id,
            Err(e) => {
                out.errors
                    .push(format!("Could not create \u{201c}{}\u{201d}: {e}", p.name));
                continue;
            }
        };
        match data.import_mapped(id, w.bundle.clone(), ConflictPolicy::KeepBoth, true) {
            Ok((_, maps)) => {
                out.workspaces.push((id, p.name.clone()));
                let mut d = w.defaults.clone();
                maps.remap_settings(&mut d, id);
                // Like importing a file: a backup never turns server
                // sessions on.
                d.server_sessions = opnterm_core::model::Inheritable::Inherit;
                if d != HostSettings::default()
                    && let Err(e) = data.save_workspace_defaults(id, &d)
                {
                    out.errors.push(format!(
                        "Could not restore the defaults of \u{201c}{}\u{201d}: {e}",
                        p.name
                    ));
                }
            }
            Err(e) => {
                out.errors
                    .push(format!("Could not restore \u{201c}{}\u{201d}: {e}", p.name));
                if let Err(e) = data.delete_workspace(id) {
                    out.errors.push(format!(
                        "The empty workspace \u{201c}{}\u{201d} could not be removed: {e}",
                        p.name
                    ));
                    out.workspaces.push((id, p.name.clone()));
                }
            }
        }
    }
    let (v, h) = fresh?;
    if !out.workspaces.is_empty() {
        return None;
    }
    match data.add_workspace(
        fallback_name,
        WorkspaceKind::Local,
        v.duplicate(),
        h.clone(),
    ) {
        Ok(_) => None,
        Err(e) => {
            out.errors
                .push(format!("Could not create the workspace: {e}"));
            Some((v, h))
        }
    }
}

/// Saves the profiles the plan adds into `lib` (`<data>/highlight`).
pub fn restore_profiles(
    lib: &mut ProfileLibrary,
    backup: &AppBackup,
    plan: &RestorePlan,
    out: &mut RestoreOutcome,
) {
    for (id, action) in &plan.profiles {
        if *action != ItemAction::Add {
            continue;
        }
        let Some(p) = backup.highlight_profiles.iter().find(|p| &p.id == id) else {
            continue;
        };
        match parse_profile(&p.toml) {
            Ok(parsed) => match lib.save(parsed) {
                Ok(()) => out.profiles_added += 1,
                Err(e) => out.errors.push(format!(
                    "Could not save the profile \u{201c}{id}\u{201d}: {e}"
                )),
            },
            Err(e) => out.errors.push(format!(
                "Could not read the profile \u{201c}{id}\u{201d}: {e}"
            )),
        }
    }
}

/// Installs the skins the plan adds into `dir` (`<data>/skins`), checked
/// by the `.opnskin` package rules and installed like a package (a
/// temporary folder renamed into place, folders 0700, files 0600; an
/// existing skin is never replaced).
pub fn restore_skins(dir: &Path, backup: &AppBackup, plan: &RestorePlan, out: &mut RestoreOutcome) {
    for (id, action) in &plan.skins {
        if *action != ItemAction::Add {
            continue;
        }
        let Some(s) = backup.skins.iter().find(|s| &s.id == id) else {
            continue;
        };
        match write_skin(dir, s) {
            Ok(()) => out.skins_added += 1,
            Err(e) => out.errors.push(format!(
                "Could not restore the skin \u{201c}{id}\u{201d}: {e}"
            )),
        }
    }
}

fn write_skin(dir: &Path, s: &BackupSkin) -> Result<(), String> {
    let pkg = skin_package(s)?;
    crate::paths::ensure_private_dir(dir).map_err(|e| e.to_string())?;
    match skin_package::install(&pkg, dir, false) {
        Ok(_) => Ok(()),
        Err(PackageError::Exists(_)) => Err("a skin with this name is already here".into()),
        Err(e) => Err(e.to_string()),
    }
}

/// The backup's settings, read like `settings.json`.
pub fn backup_settings(backup: &AppBackup) -> Option<SettingsFile> {
    backup.settings.as_deref().map(SettingsFile::parse)
}

// ----- the file -----

/// Largest backup file a restore reads.
pub const MAX_BACKUP_FILE_BYTES: u64 = 512 * 1024 * 1024;

/// Reads a backup file, refusing one larger than
/// [`MAX_BACKUP_FILE_BYTES`] before reading it.
pub fn read_backup_file(path: &Path) -> Result<Vec<u8>, String> {
    use std::io::Read as _;
    let f = std::fs::File::open(path).map_err(|e| format!("Could not read the file: {e}"))?;
    let len = f
        .metadata()
        .map_err(|e| format!("Could not read the file: {e}"))?
        .len();
    if len > MAX_BACKUP_FILE_BYTES {
        return Err("This file is too large to be an OpnTerm backup.".into());
    }
    let mut bytes = Vec::with_capacity(len as usize);
    f.take(MAX_BACKUP_FILE_BYTES + 1)
        .read_to_end(&mut bytes)
        .map_err(|e| format!("Could not read the file: {e}"))?;
    if bytes.len() as u64 > MAX_BACKUP_FILE_BYTES {
        return Err("This file is too large to be an OpnTerm backup.".into());
    }
    Ok(bytes)
}

/// Writes the backup file atomically, readable by the user only: a new
/// temporary file next to `path` (created 0600, never an existing one),
/// written and synced, renamed over `path`, then the folder synced. A
/// failure leaves any earlier file at `path` as it was.
pub fn write_backup_file(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let dir = match path.parent() {
        Some(d) if !d.as_os_str().is_empty() => d.to_path_buf(),
        _ => PathBuf::from("."),
    };
    let base = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "backup".into());
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let (tmp, mut f) = {
        let mut n = 0u32;
        loop {
            let tmp = dir.join(format!(".{base}.{}-{n}.tmp", std::process::id()));
            match opts.open(&tmp) {
                Ok(f) => break (tmp, f),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists && n < 100 => n += 1,
                Err(e) => return Err(e),
            }
        }
    };
    let written = (|| {
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path)
    })();
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    #[cfg(unix)]
    if let Ok(d) = std::fs::File::open(&dir) {
        let _ = d.sync_all();
    }
    Ok(())
}

// ----- settings -----

/// The security-relevant settings that replacing this computer's settings
/// with `backup`'s would change, as preview lines ("Lock after: 15 minutes
/// \u{2192} never"). The preview lists them under the checkbox.
pub fn security_setting_changes(current: &Settings, backup: &Settings) -> Vec<String> {
    fn minutes(m: u32) -> String {
        if m == AUTO_LOCK_NEVER {
            "never".into()
        } else if m == 1 {
            "1 minute".into()
        } else {
            format!("{m} minutes")
        }
    }
    fn on_off(b: bool) -> &'static str {
        if b { "on" } else { "off" }
    }
    let mut out = Vec::new();
    if current.auto_lock_minutes != backup.auto_lock_minutes {
        out.push(format!(
            "Lock after inactivity: {} \u{2192} {}",
            minutes(current.auto_lock_minutes),
            minutes(backup.auto_lock_minutes)
        ));
    }
    if current.lock_on_sleep != backup.lock_on_sleep {
        out.push(format!(
            "Lock when the computer sleeps: {} \u{2192} {}",
            on_off(current.lock_on_sleep),
            on_off(backup.lock_on_sleep)
        ));
    }
    if current.update_check != backup.update_check {
        out.push(format!(
            "Check for updates: {} \u{2192} {}",
            on_off(current.update_check),
            on_off(backup.update_check)
        ));
    }
    if current.auto_update != backup.auto_update {
        out.push(format!(
            "Install updates automatically: {} \u{2192} {}",
            on_off(current.auto_update),
            on_off(backup.auto_update)
        ));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skin_ids_are_plain_folder_names() {
        assert!(!valid_skin_id(".."));
        assert!(!valid_skin_id("a/b"));
        assert!(valid_skin_id("neon-2"));
    }

    #[test]
    fn file_name_has_the_date() {
        let d = chrono::NaiveDate::from_ymd_opt(2026, 12, 2).unwrap();
        assert_eq!(backup_file_name(d), "OpnTerm-backup-2026-12-02.opnbackup");
    }
}
