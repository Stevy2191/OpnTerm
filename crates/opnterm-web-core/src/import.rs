// SPDX-License-Identifier: GPL-3.0-or-later
//! Getting hosts in from the web page, with the apps' code: an SSH config
//! file (`opnterm_core::ssh_config_import`), a workspace file made by
//! Export workspace in the app or here (`opnterm_core::export`), and
//! Duplicate. The page reads and writes the files in the tab; this turns
//! them into changes, which sync like every other edit. Nothing here is
//! sent to the server as a file.

use crate::edit::Change;
use crate::view::WorkspaceView;
use opnterm_core::export::{
    ConflictPolicy, ExportBundle, ImportPlan, ImportPreview, Selection, export, left_out_text,
    newer_hosts, plan_import,
};
use opnterm_core::export_flow::export_options;
use opnterm_core::forms::HostForm;
use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_core::ssh_config::read_ssh_config_text;
use opnterm_core::ssh_config_import::{ConfigRow, config_rows, ssh_config_plan};
use std::path::Path;

/// The largest SSH config or workspace file read (as the app's limit for
/// a config file).
pub const MAX_IMPORT_FILE: f64 = 16.0 * 1024.0 * 1024.0;

/// A browser has no home folder: `~` stays as written.
fn home() -> &'static Path {
    Path::new("~")
}

/// The hosts of an SSH config file, as the app lists them.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshImport {
    pub rows: Vec<ConfigRow>,
    /// Skipped `Match` blocks, `Include` lines not followed, settings that
    /// could not be used, and the key files the browser could not read.
    pub notes: Vec<String>,
}

/// Reads the text of an SSH config file picked on the page. `user` is the
/// user name for hosts with no `User` line (`ssh` would use yours on that
/// computer, which a browser does not know). The browser cannot read the
/// key files the config names, so every host asks for its password; the
/// notes say which keys to add under Credentials.
pub fn ssh_import(text: &str, ws: &WorkspaceView, user: &str) -> SshImport {
    let config = read_ssh_config_text(text, home(), user);
    let rows = config_rows(&config, &ws.snapshot(), home(), user, |_| None);
    let mut notes = config.notes;
    let mut keys: Vec<String> = Vec::new();
    for h in &config.hosts {
        for k in &h.identity_files {
            let name = k
                .file_name()
                .map_or_else(|| k.display().to_string(), |n| n.to_string_lossy().into());
            if !keys.contains(&name) {
                keys.push(name);
            }
        }
    }
    if !rows.is_empty() {
        notes.insert(0, keys_note(&keys));
    }
    SshImport { rows, notes }
}

fn keys_note(keys: &[String]) -> String {
    let add = "To sign in with a key, add it under Credentials and pick it for these \
               hosts after importing.";
    match keys {
        [] => format!("These hosts ask for the password when connecting. {add}"),
        [k] => format!(
            "The page cannot read key files on your computer ({k}), so these hosts ask for \
             the password when connecting. {add}"
        ),
        ks => format!(
            "The page cannot read key files on your computer ({}), so these hosts ask for \
             the password when connecting. {add}",
            ks.join(", ")
        ),
    }
}

/// Whether any host of the file has no `User` line (the page then asks
/// which user name to use).
pub fn needs_user(text: &str) -> bool {
    read_ssh_config_text(text, home(), "")
        .hosts
        .iter()
        .any(|h| h.user.is_none())
}

/// The changes that add the ticked rows to `folder` of `ws`: their
/// credentials first, then the hosts.
pub fn ssh_changes(
    rows: &[ConfigRow],
    ws: &WorkspaceView,
    folder: Option<FolderId>,
) -> Result<Vec<Change>, String> {
    let (creds, hosts) = ssh_config_plan(rows, ws.id(), folder, &ws.snapshot(), |p| {
        Err(std::io::Error::other(format!(
            "the page cannot read {}",
            p.display()
        )))
    })?;
    Ok(creds
        .into_iter()
        .map(|c| Change::Credential(Box::new(c)))
        .chain(hosts.into_iter().map(|h| Change::Host(Box::new(h))))
        .collect())
}

/// "Added 3 hosts to “Lab”." (as the app says it).
pub fn added_text(n: usize, target: &str) -> String {
    let hosts = if n == 1 {
        "1 host".to_string()
    } else {
        format!("{n} hosts")
    };
    format!("Added {hosts} to \u{201c}{target}\u{201d}.")
}

/// Export workspace: the app's `.opnterm` file of all of `ws`, with or
/// without its passwords and keys (then sealed with the passphrase).
pub fn export_workspace(
    ws: &WorkspaceView,
    include_secrets: bool,
    passphrase: &str,
    confirm: &str,
) -> Result<Vec<u8>, String> {
    let opts = export_options(include_secrets, passphrase, confirm)?;
    export(&ws.snapshot(), &Selection::default(), &opts)
        .map_err(|e| format!("Could not export: {e}"))
}

/// Said where [`export_workspace`] leaves hosts out, whose type only a newer
/// OpnTerm knows.
pub fn left_out(ws: &WorkspaceView) -> Option<String> {
    left_out_text(newer_hosts(&ws.snapshot(), &Selection::default()))
}

/// Where an import goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ImportInto {
    /// A workspace of the account, inside `folder` when given.
    Workspace(WorkspaceId, Option<FolderId>),
    /// A new workspace with this name.
    New(WorkspaceId, String),
}

/// The changes that import `bundle` (read with `read_export`), and what
/// they add. `target` is the workspace it goes into (`None` for a new
/// one, which starts empty).
pub fn import_changes(
    bundle: ExportBundle,
    target: Option<&WorkspaceView>,
    into: &ImportInto,
    policy: ConflictPolicy,
    trust_host_keys: bool,
) -> Result<(ImportPreview, Vec<Change>), String> {
    let (ws, folder, existing, mut out) = match (into, target) {
        (ImportInto::Workspace(ws, folder), Some(t)) => (*ws, *folder, t.snapshot(), Vec::new()),
        (ImportInto::Workspace(..), None) => {
            return Err("that workspace is not in this account".into());
        }
        (ImportInto::New(ws, name), _) => (
            *ws,
            None,
            WorkspaceSnapshot::default(),
            vec![Change::NewWorkspace(*ws, name.clone())],
        ),
    };
    let plan = plan_import(bundle, &existing, ws, folder, policy, trust_host_keys)
        .map_err(|e| opnterm_core::export_flow::import_error_text(&e))?;
    let preview = plan.preview.clone();
    plan_changes(plan, ws, &mut out);
    Ok((preview, out))
}

/// The changes that save `plan` (in workspace `ws`), in the order the app
/// saves them.
pub(crate) fn plan_changes(plan: ImportPlan, ws: WorkspaceId, out: &mut Vec<Change>) {
    out.extend(
        plan.networks
            .into_iter()
            .map(|n| Change::Network(Box::new(n))),
    );
    out.extend(
        plan.folders
            .into_iter()
            .map(|f| Change::Folder(Box::new(f))),
    );
    out.extend(
        plan.credentials
            .into_iter()
            .map(|c| Change::Credential(Box::new(c))),
    );
    out.extend(plan.hosts.into_iter().map(|h| Change::Host(Box::new(h))));
    out.extend(
        plan.snippets
            .into_iter()
            .map(|s| Change::Snippet(Box::new(s))),
    );
    out.extend(
        plan.known_hosts
            .into_iter()
            .map(|k| Change::KnownHost(ws, k)),
    );
}

/// Duplicate…: the form for a copy of `id`, named "<name> copy" (the
/// editor opens with it; nothing is saved until Save).
pub fn duplicate(ws: &WorkspaceView, id: HostId) -> Option<HostForm> {
    ws.host(id).map(HostForm::duplicate_of)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::export::read_export;
    use opnterm_core::model::{
        Credential, CredentialChoice, CredentialKind, Host, HostSettings, Protocol, Workspace,
        WorkspaceKind,
    };
    use opnterm_core::order::OrderKey;
    use opnterm_core::secret::Secret;

    fn view(hosts: Vec<Host>) -> WorkspaceView {
        let ws = hosts.first().map_or_else(WorkspaceId::new, |h| h.workspace);
        WorkspaceView {
            workspace: Some(Workspace {
                id: ws,
                name: "Lab".into(),
                kind: WorkspaceKind::Local,
                defaults: HostSettings::default(),
            }),
            hosts,
            ..Default::default()
        }
    }

    fn host(ws: WorkspaceId, name: &str, address: &str) -> Host {
        Host {
            id: HostId::new(),
            workspace: ws,
            folder: None,
            name: name.into(),
            protocol: Protocol::Ssh,
            address: address.into(),
            port: None,
            order_key: OrderKey::between(None, None),
            settings: HostSettings::default(),
        }
    }

    const CONFIG: &str = "Include ~/.ssh/work/*\n\
                          Host web\n  HostName 10.0.0.5\n  IdentityFile ~/.ssh/id_work\n\
                          Host db\n  HostName 10.0.0.6\n  User postgres\n";

    #[test]
    fn an_ssh_config_from_the_page() {
        let w = view(vec![host(WorkspaceId::new(), "old-db", "10.0.0.6")]);
        assert!(needs_user(CONFIG));
        let i = ssh_import(CONFIG, &w, "admin");
        assert_eq!(i.rows.len(), 2);
        assert!(i.notes[0].contains("(id_work)"), "{:?}", i.notes);
        assert!(
            i.notes
                .iter()
                .any(|n| n.starts_with("Include ~/.ssh/work/*"))
        );
        assert_eq!(i.rows[0].user, "admin");
        assert_eq!(i.rows[1].existing.as_deref(), Some("old-db"));
        let changes = ssh_changes(&i.rows, &w, None).unwrap();
        // One credential (admin, asks for the password), then web.
        assert!(matches!(&changes[0], Change::Credential(c)
            if c.username == "admin" && c.kind == CredentialKind::AskEveryTime));
        assert!(matches!(&changes[1], Change::Host(h) if h.name == "web"));
        assert_eq!(changes.len(), 2);
        assert_eq!(added_text(1, "Lab"), "Added 1 host to \u{201c}Lab\u{201d}.");
    }

    #[test]
    fn export_then_import_into_a_new_workspace() {
        let mut h = host(WorkspaceId::new(), "web", "10.0.0.5");
        h.settings.credential = CredentialChoice::Own(Box::new(Credential {
            notes: String::new(),
            id: Default::default(),
            workspace: h.workspace,
            name: "Just this host".into(),
            username: "root".into(),
            domain: None,
            kind: CredentialKind::VaultPassword {
                password: Secret::from("hunter2"),
            },
        }));
        let w = view(vec![h]);
        assert!(export_workspace(&w, true, "short", "short").is_err());
        let plain = export_workspace(&w, false, "", "").unwrap();
        let bundle = read_export(&plain, None).unwrap();
        assert_eq!(bundle.needs_secret.len(), 1);
        let sealed = export_workspace(&w, true, "twelve chars!", "twelve chars!").unwrap();
        let bundle = read_export(&sealed, Some("twelve chars!")).unwrap();
        assert!(bundle.needs_secret.is_empty());

        let new = WorkspaceId::new();
        let (p, changes) = import_changes(
            bundle.clone(),
            None,
            &ImportInto::New(new, "Copy".into()),
            ConflictPolicy::KeepBoth,
            false,
        )
        .unwrap();
        assert_eq!(p.hosts, 1);
        assert!(matches!(&changes[0], Change::NewWorkspace(id, n) if *id == new && n == "Copy"));
        assert!(matches!(&changes[1], Change::Host(h) if h.workspace == new && h.name == "web"));

        // Back into the same workspace: the host is there already.
        let (p, changes) = import_changes(
            bundle,
            Some(&w),
            &ImportInto::Workspace(w.id(), None),
            ConflictPolicy::Skip,
            false,
        )
        .unwrap();
        assert_eq!(p.conflicts.len(), 1);
        assert!(changes.is_empty());
    }

    #[test]
    fn duplicate_names_a_copy() {
        let h = host(WorkspaceId::new(), "web", "10.0.0.5");
        let id = h.id;
        let w = view(vec![h]);
        let f = duplicate(&w, id).unwrap();
        assert_eq!(f.name, "web copy");
        assert_eq!(f.address, "10.0.0.5");
        assert!(duplicate(&w, HostId::new()).is_none());
    }
}
