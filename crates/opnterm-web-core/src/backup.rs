// SPDX-License-Identifier: GPL-3.0-or-later
//! Back up OpnTerm… and Restore from backup… in the web page, with the
//! app's file (`opnterm_core::backup`) and rules (`backup_flow`): the file
//! is made and read in the tab. A restore makes **new workspaces** of this
//! account from the backup's (a name already here gets " (restored)"),
//! saved as changes that sync like every other edit; nothing is merged or
//! overwritten. Highlighting profiles, skins and settings in a backup are
//! the app's: the page lists them and leaves them out.

use crate::edit::Change;
use crate::import::plan_changes;
use crate::view::VaultView;
use opnterm_core::backup::{AppBackup, BackupWorkspace, write_backup};
use opnterm_core::backup_flow::{
    HOST_KEYS_NOTE, PlannedWorkspace, RestoreOutcome, RestorePlan, backup_passphrase,
    plan_workspaces,
};
use opnterm_core::export::{ConflictPolicy, Selection, export_bundle, plan_import};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::model::{HostSettings, Inheritable};
use opnterm_core::repo::WorkspaceSnapshot;

/// The backup of every workspace this page has unlocked, with their
/// passwords and keys (`created_at`: seconds since the epoch).
pub fn make_backup(view: &VaultView, created_at: i64) -> AppBackup {
    let mut b = AppBackup::new(created_at);
    b.workspaces = view
        .workspaces
        .iter()
        .map(|w| BackupWorkspace {
            name: w.name().to_string(),
            defaults: w.workspace_ref().defaults.clone(),
            bundle: export_bundle(&w.snapshot(), &Selection::default(), true),
        })
        .collect();
    b
}

/// Back up OpnTerm…: the `.opnbackup` file, sealed with `passphrase`
/// (typed twice, at least 12 characters, as in the app).
pub fn back_up(
    view: &VaultView,
    passphrase: &str,
    confirm: &str,
    created_at: i64,
) -> Result<Vec<u8>, String> {
    backup_passphrase(passphrase, confirm)?;
    write_backup(&make_backup(view, created_at), passphrase)
        .map_err(|e| format!("Could not back up: {e}."))
}

/// What the page restores: the backup's workspaces as new ones next to
/// this account's.
pub fn restore_plan(backup: &AppBackup, view: &VaultView) -> Vec<PlannedWorkspace> {
    let names: Vec<String> = view
        .workspaces
        .iter()
        .map(|w| w.name().to_string())
        .collect();
    plan_workspaces(backup, &names)
}

/// The lines under the list: renamed workspaces, what the page leaves out,
/// and the host keys.
pub fn restore_notes(backup: &AppBackup, planned: &[PlannedWorkspace]) -> Vec<String> {
    let plan = RestorePlan {
        workspaces: planned.to_vec(),
        profiles: Vec::new(),
        skins: Vec::new(),
        has_settings: backup.settings.is_some(),
        replace_settings: false,
        server_accounts: Vec::new(),
    };
    let mut out = plan.rename_notes();
    let items = backup.highlight_profiles.len() + backup.skins.len();
    if items > 0 {
        out.push(format!(
            "{} in the backup {} left out: the web page has only the built-in ones. Restore \
             the backup in the OpnTerm app to get {}.",
            match items {
                1 => "1 highlighting profile or skin".to_string(),
                n => format!("{n} highlighting profiles and skins"),
            },
            if items == 1 { "is" } else { "are" },
            if items == 1 { "it" } else { "them" },
        ));
    }
    if backup.settings.is_some() {
        out.push(
            "The backup\u{2019}s settings are the app\u{2019}s: this page keeps its own.".into(),
        );
    }
    out.push(HOST_KEYS_NOTE.into());
    out
}

/// The new workspaces a restore makes: id and name.
pub type Restored = Vec<(WorkspaceId, String)>;

/// The changes that restore the ticked workspaces (`chosen`, from
/// [`restore_plan`]), and the new workspaces (id and name).
pub fn restore_changes(
    backup: &AppBackup,
    chosen: &[PlannedWorkspace],
) -> Result<(Vec<Change>, Restored), String> {
    let mut out = Vec::new();
    let mut made = Vec::new();
    for p in chosen {
        let Some(w) = backup.workspaces.get(p.index) else {
            continue;
        };
        let id = WorkspaceId::new();
        out.push(Change::NewWorkspace(id, p.name.clone()));
        // Host keys are trusted in the restored workspace only, as in the
        // app.
        let plan = plan_import(
            w.bundle.clone(),
            &WorkspaceSnapshot::default(),
            id,
            None,
            ConflictPolicy::KeepBoth,
            true,
        )
        .map_err(|e| format!("Could not restore \u{201c}{}\u{201d}: {e}.", p.name))?;
        let mut d = w.defaults.clone();
        plan.maps.remap_settings(&mut d, id);
        // Like importing a file: a backup never turns server sessions on.
        d.server_sessions = Inheritable::Inherit;
        plan_changes(plan, id, &mut out);
        if d != HostSettings::default() {
            out.push(Change::Defaults(id, Box::new(d)));
        }
        made.push((id, p.name.clone()));
    }
    Ok((out, made))
}

/// "2 workspaces restored." (the app's words).
pub fn restored_text(made: &[(WorkspaceId, String)]) -> String {
    RestoreOutcome {
        workspaces: made.to_vec(),
        ..RestoreOutcome::default()
    }
    .summary()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::view::WorkspaceView;
    use opnterm_core::backup::{BackupProfile, read_backup};
    use opnterm_core::ids::HostId;
    use opnterm_core::model::{Host, Protocol, Workspace, WorkspaceKind};
    use opnterm_core::order::OrderKey;

    fn ws(name: &str, hosts: &[&str]) -> WorkspaceView {
        let id = WorkspaceId::new();
        WorkspaceView {
            workspace: Some(Workspace {
                id,
                name: name.into(),
                kind: WorkspaceKind::Local,
                defaults: HostSettings {
                    scrollback: Inheritable::Value(5000),
                    ..HostSettings::default()
                },
            }),
            hosts: hosts
                .iter()
                .map(|h| Host {
                    id: HostId::new(),
                    workspace: id,
                    folder: None,
                    name: (*h).into(),
                    protocol: Protocol::Ssh,
                    address: "10.0.0.1".into(),
                    port: None,
                    order_key: OrderKey::between(None, None),
                    settings: HostSettings::default(),
                })
                .collect(),
            ..Default::default()
        }
    }

    #[test]
    fn back_up_then_restore_next_to_the_same_names() {
        let view = VaultView {
            workspaces: vec![ws("Lab", &["web", "db"]), ws("Home", &["nas"])],
            ..Default::default()
        };
        assert!(back_up(&view, "short", "short", 0).is_err());
        assert!(back_up(&view, "twelve chars!", "twelve chars?", 0).is_err());
        let bytes = back_up(&view, "twelve chars!", "twelve chars!", 1_700_000_000).unwrap();
        // The app reads it.
        let mut b = read_backup(&bytes, "twelve chars!").unwrap();
        assert_eq!(b.workspaces.len(), 2);

        b.highlight_profiles.push(BackupProfile {
            id: "mine".into(),
            toml: String::new(),
        });
        let planned = restore_plan(&b, &view);
        assert_eq!(planned[0].name, "Lab (restored)");
        assert_eq!(planned[1].name, "Home (restored)");
        let notes = restore_notes(&b, &planned);
        assert!(
            notes[0].contains("\u{201c}Lab (restored)\u{201d}"),
            "{notes:?}"
        );
        assert!(
            notes
                .iter()
                .any(|n| n.starts_with("1 highlighting profile or skin"))
        );
        assert_eq!(notes.last().unwrap(), HOST_KEYS_NOTE);

        // Only Home ticked.
        let (changes, made) = restore_changes(&b, &planned[1..]).unwrap();
        assert_eq!(made.len(), 1);
        let id = made[0].0;
        assert!(
            matches!(&changes[0], Change::NewWorkspace(w, n) if *w == id && n == "Home (restored)")
        );
        assert!(matches!(&changes[1], Change::Host(h) if h.workspace == id && h.name == "nas"));
        assert!(matches!(changes.last(), Some(Change::Defaults(w, d))
            if *w == id && d.scrollback == Inheritable::Value(5000)));
        assert_eq!(restored_text(&made), "1 workspace restored.");
    }
}
