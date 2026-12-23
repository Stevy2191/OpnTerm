// SPDX-License-Identifier: GPL-3.0-or-later
//! The host editor's other two uses on the phone: a folder, whose settings
//! the hosts inside follow, and several hosts at once, where only what is
//! changed is saved. Same rows, order and rules as the desktop and web.

use opnterm_core::about::{Colour, Icon, Look};
use opnterm_core::bulk_edit::BulkEdit;
use opnterm_core::host_editor::{
    RowId, Section, Target, applies, back_text, from_text, rows, section_rows,
};
use opnterm_core::ids::{CredentialId, FolderId, HostId, WorkspaceId};
use opnterm_core::inherit::{Source, folder_chain, resolve, sudo_password_source};
use opnterm_core::model::{
    Credential, CredentialChoice, CredentialKind, Folder, Host, HostSettings, Inheritable, Protocol,
};
use opnterm_core::repo::WorkspaceSnapshot;
use opnterm_core::secret::Secret;
use opnterm_state::AppData;
use opnterm_state::host_draft::jump_preview;

use crate::core::{Core, parse_id};
use crate::error::MobileError;
use crate::host_sections::{
    EditorRow, EditorSection, HostSectionsInfo, HostSectionsInput, SettingOpt, apply_sections,
    editor_row, sections_info,
};
use crate::networks::{NetworkChoice, NetworkPick};

/// How a folder's hosts, or several hosts, sign in.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum LoginEdit {
    /// Left as it is.
    Keep,
    /// None of its own.
    Inherit,
    /// A saved credential.
    Saved { id: String },
    /// Its own username and password; `None` keeps the saved password.
    Password {
        username: String,
        password: Option<String>,
    },
}

/// A note under row `row`.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RowNote {
    pub row: String,
    pub text: String,
}

/// What the editor of a folder, or of several hosts, opens with.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SharedEdit {
    pub title: String,
    pub workspace_id: String,
    /// The folder's name and the folder it is in (empty: the top).
    pub name: String,
    pub parent_id: String,
    pub sections: Vec<EditorSection>,
    pub rows: Vec<EditorRow>,
    pub info: HostSectionsInfo,
    /// "none", "credential", "password" or "key".
    pub sign_in: String,
    pub credential_id: String,
    pub username: String,
    /// Where the login comes from without one here, with its button.
    pub login_from: String,
    pub login_back: String,
    pub has_sudo_password: bool,
    /// `own`: `Some("")` connects directly, else a host's id.
    pub jump_host: SettingOpt,
    pub network: NetworkChoice,
    /// The networks of its workspace, after the inherited one.
    pub network_picks: Vec<NetworkPick>,
    pub network_from: String,
    pub network_back: String,
    pub colour: Option<String>,
    pub icon: Option<String>,
    /// How many hosts inside have their own value of a row.
    pub own_inside: Vec<RowNote>,
}

/// What the editor of a folder, or of several hosts, saves.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SharedInput {
    pub name: String,
    pub parent_id: String,
    pub sections: HostSectionsInput,
    pub login: LoginEdit,
    /// `None` keeps the saved one, `Some("")` removes it.
    pub sudo_password: Option<String>,
    /// `None` inherits, `Some("")` connects directly, else a host's id.
    pub jump_host: Option<String>,
    pub network: NetworkChoice,
    pub colour: Option<String>,
    pub icon: Option<String>,
    /// Tags to add, where Files opens, the terminal's colours (several
    /// hosts only). Empty leaves them.
    pub tags: Vec<String>,
    pub files_path: String,
    pub terminal_theme: String,
    /// A folder: rows its hosts follow from now on. Several hosts: rows
    /// put back to what their folder says.
    pub back: Vec<String>,
}

/// Edited on the desktop: the lists of ciphers, and where switch configs
/// are saved (the phone does not save them).
const NOT_ON_THE_PHONE: [RowId; 2] = [RowId::AlgorithmLists, RowId::SaveConfigsTo];

fn target_rows(target: Target) -> Vec<EditorRow> {
    rows()
        .iter()
        .filter(|r| applies(target, r.id) && !NOT_ON_THE_PHONE.contains(&r.id))
        .map(editor_row)
        .collect()
}

fn row_ids(names: &[String]) -> Vec<RowId> {
    rows()
        .iter()
        .map(|r| r.id)
        .filter(|id| names.contains(&format!("{id:?}")))
        .collect()
}

/// The sections of `target`, with how many rows `s` sets in each.
fn target_sections(target: Target, s: &HostSettings) -> Vec<EditorSection> {
    opnterm_core::host_editor::sections(target)
        .into_iter()
        .map(|sec| {
            let set = section_rows(sec)
                .filter(|r| applies(target, r.id) && BulkEdit::has_own(r.id, s))
                .count();
            EditorSection {
                id: format!("{sec:?}"),
                label: sec.label().into(),
                summary: match (target, set) {
                    (Target::Many, _) => String::new(),
                    (_, 0) => "Nothing set here".into(),
                    (_, n) => format!("{n} set here"),
                },
            }
        })
        .collect()
}

/// Applies the parts of `input` that are not in its sections to `s`.
fn apply_shared(
    s: &mut HostSettings,
    input: &SharedInput,
    snap: &WorkspaceSnapshot,
    ws: WorkspaceId,
    name: &str,
) -> Result<(), MobileError> {
    apply_sections(s, &input.sections, Protocol::Ssh)?;
    match &input.login {
        LoginEdit::Keep => {}
        LoginEdit::Inherit => s.credential = CredentialChoice::Inherit,
        LoginEdit::Saved { id } => {
            let id = CredentialId(parse_id(id)?);
            if !snap.credentials.iter().any(|c| c.id == id) {
                return Err(MobileError::Invalid(
                    "Choose a saved credential of this workspace.".into(),
                ));
            }
            s.credential = CredentialChoice::Saved(id);
        }
        LoginEdit::Password { username, password } => {
            let (id, old) = match &s.credential {
                CredentialChoice::Own(c) => (
                    c.id,
                    match &c.kind {
                        CredentialKind::VaultPassword { password } => Some(password.clone()),
                        _ => None,
                    },
                ),
                _ => (CredentialId::new(), None),
            };
            let password = match password {
                Some(p) if p.is_empty() => None,
                Some(p) => Some(Secret::from(p.clone())),
                None => old,
            };
            s.credential = CredentialChoice::Own(Box::new(Credential {
                id,
                workspace: ws,
                name: format!("{name} login"),
                username: username.trim().into(),
                domain: None,
                notes: String::new(),
                kind: password.map_or(CredentialKind::AskEveryTime, |password| {
                    CredentialKind::VaultPassword { password }
                }),
            }));
        }
    }
    match input.sudo_password.as_deref() {
        None => {}
        Some("") => s.about.sudo_password = None,
        Some(p) => s.about.sudo_password = Some(Secret::from(p.to_string())),
    }
    let jump = match input.jump_host.as_deref() {
        None => Inheritable::Inherit,
        Some("") => Inheritable::Value(None),
        Some(id) => {
            let id = HostId(parse_id(id)?);
            if !snap
                .hosts
                .iter()
                .any(|h| h.id == id && h.protocol == Protocol::Ssh)
            {
                return Err(MobileError::Invalid(
                    "A jump host is an SSH host of the same workspace.".into(),
                ));
            }
            Inheritable::Value(Some(id))
        }
    };
    if s.jump_host != jump {
        s.jump_host = jump;
        s.about.then_through.clear();
    }
    // An unchanged setting is kept even when its network was deleted.
    if crate::networks::choice_of(&s.network) != input.network {
        s.network = crate::networks::setting_of(&input.network, &snap.networks)?;
    }
    s.about.look = Look::new(
        input.colour.as_deref().and_then(Colour::from_key),
        input.icon.as_deref().and_then(Icon::from_key),
    );
    Ok(())
}

/// What several hosts change, from the editor.
fn bulk_of(
    input: &SharedInput,
    snap: &WorkspaceSnapshot,
    ws: WorkspaceId,
) -> Result<BulkEdit, MobileError> {
    let mut bulk = BulkEdit::default();
    let s = &mut bulk.settings;
    apply_shared(s, input, snap, ws, "Shared")?;
    s.about.tags = opnterm_core::about::clean_tags(input.tags.iter().map(String::as_str));
    let files = input.files_path.trim();
    s.about.files_path = (!files.is_empty()).then(|| files.to_string());
    let theme = &input.terminal_theme;
    s.about.terminal_theme = (!theme.is_empty()).then(|| theme.clone());
    // A row put back is hidden, so what was picked there before is dropped.
    for id in row_ids(&input.back) {
        bulk.reset(id);
    }
    Ok(bulk)
}

/// The folder and its workspace.
fn find_folder(data: &AppData, id: &str) -> Result<(WorkspaceId, Folder), MobileError> {
    let id = FolderId(parse_id(id)?);
    data.workspaces()
        .iter()
        .filter_map(|w| Some((w.id, data.snapshot(w.id)?)))
        .find_map(|(ws, s)| Some((ws, s.folders.iter().find(|f| f.id == id)?.clone())))
        .ok_or(MobileError::NotFound)
}

fn inside(snap: &WorkspaceSnapshot, folder: FolderId) -> Vec<Host> {
    let (_, ids) = opnterm_state::subtree(snap, folder);
    snap.hosts
        .iter()
        .filter(|h| ids.contains(&h.id))
        .cloned()
        .collect()
}

/// The chosen hosts, which share one workspace.
fn find_hosts(data: &AppData, ids: &[String]) -> Result<(WorkspaceId, Vec<Host>), MobileError> {
    let mut found: Option<WorkspaceId> = None;
    let mut hosts = Vec::new();
    for id in ids {
        let uuid = parse_id(id)?;
        let ws = Core::host_workspace(data, uuid)?;
        if found.is_some_and(|w| w != ws) {
            return Err(MobileError::Invalid(
                "Choose hosts of one workspace to edit them together.".into(),
            ));
        }
        found = Some(ws);
        let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
        hosts.extend(snap.hosts.iter().find(|h| h.id.0 == uuid).cloned());
    }
    Ok((found.ok_or(MobileError::NotFound)?, hosts))
}

/// Why one of `hosts` could not connect through its jump host in `snap`.
fn jump_problem(
    data: &AppData,
    ws: WorkspaceId,
    snap: &WorkspaceSnapshot,
    hosts: &[Host],
) -> Result<(), MobileError> {
    let w = data.workspace(ws).ok_or(MobileError::NotFound)?;
    for h in hosts {
        jump_preview(h, snap, w).map_err(|e| {
            MobileError::Invalid(format!("Jump host: {} could not connect: {e}.", h.name))
        })?;
    }
    Ok(())
}

/// The editor of `settings` for `target`, inside folder `parent`.
fn shared(
    data: &AppData,
    ws: WorkspaceId,
    target: Target,
    parent: Option<FolderId>,
    settings: &HostSettings,
) -> Result<SharedEdit, MobileError> {
    let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
    let w = data.workspace(ws).ok_or(MobileError::NotFound)?;
    let host = crate::host_sections::bare_host(ws, parent, settings.clone());
    let info = sections_info(&host, &snap.folders, w, data.snippets(ws));
    let bare = crate::host_sections::bare_host(ws, parent, HostSettings::default());
    let chain = folder_chain(&snap.folders, parent);
    let above = resolve(&bare, &chain, w, &snap.credentials);
    let from = |s: &Source| from_text(s, &snap.folders);
    let jump_name = |id: HostId| {
        snap.hosts
            .iter()
            .find(|h| h.id == id)
            .map_or("a deleted host".to_string(), |h| h.name.clone())
    };
    let (sign_in, credential_id, username) = match &settings.credential {
        CredentialChoice::Inherit => ("none", String::new(), String::new()),
        CredentialChoice::Saved(id) => ("credential", id.0.to_string(), String::new()),
        CredentialChoice::Own(c) => (
            match c.kind {
                CredentialKind::VaultKey { .. } => "key",
                _ => "password",
            },
            String::new(),
            c.username.clone(),
        ),
    };
    let look = &settings.about.look;
    Ok(SharedEdit {
        title: String::new(),
        workspace_id: ws.0.to_string(),
        name: String::new(),
        parent_id: parent.map(|p| p.0.to_string()).unwrap_or_default(),
        sections: target_sections(target, settings),
        rows: target_rows(target),
        info,
        sign_in: sign_in.into(),
        credential_id,
        username,
        login_from: from(&above.credential.source),
        login_back: back_text(&above.credential.source).into(),
        has_sudo_password: settings.about.sudo_password.is_some(),
        jump_host: SettingOpt {
            own: match settings.jump_host {
                Inheritable::Inherit => None,
                Inheritable::Value(None) => Some(String::new()),
                Inheritable::Value(Some(id)) => Some(id.0.to_string()),
            },
            inherited: format!(
                "{} \u{b7} {}",
                above.jump_host.value.map_or("None".to_string(), jump_name),
                from(&above.jump_host.source)
            ),
            back: back_text(&above.jump_host.source).into(),
        },
        network: crate::networks::choice_of(&settings.network),
        network_picks: opnterm_state::networks::network_choices(&snap.networks)
            .into_iter()
            .map(|(label, id)| NetworkPick {
                label,
                choice: crate::networks::choice_of(&Inheritable::Value(id)),
            })
            .collect(),
        network_from: format!(
            "{} \u{b7} {}",
            opnterm_state::networks::network_label(above.network.value, &snap.networks),
            from(&above.network.source)
        ),
        network_back: back_text(&above.network.source).into(),
        colour: look.colour().map(|c| c.key().to_string()),
        icon: look.icon().map(|i| i.key().to_string()),
        own_inside: Vec::new(),
    })
}

#[uniffi::export]
impl Core {
    /// Opens the editor on folder `folder_id`.
    pub fn folder_edit(&self, folder_id: String) -> Result<SharedEdit, MobileError> {
        let data = self.data();
        let (ws, folder) = find_folder(&data, &folder_id)?;
        let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
        let hosts = inside(snap, folder.id);
        let mut e = shared(&data, ws, Target::Folder, folder.parent, &folder.defaults)?;
        e.title = "Edit folder".into();
        e.name = folder.name.clone();
        e.own_inside = rows()
            .iter()
            .filter(|r| {
                applies(Target::Folder, r.id)
                    && !matches!(r.id, RowId::ColourIcon | RowId::SaveConfigsTo)
            })
            .filter_map(|r| {
                let n = hosts
                    .iter()
                    .filter(|h| BulkEdit::has_own(r.id, &h.settings))
                    .count();
                (n > 0).then(|| RowNote {
                    row: format!("{:?}", r.id),
                    text: BulkEdit::own_text(n),
                })
            })
            .collect();
        Ok(e)
    }

    /// Saves folder `folder_id`, and makes the hosts inside follow it in
    /// the rows of `input.back`.
    pub fn save_folder_edit(
        &self,
        folder_id: String,
        input: SharedInput,
    ) -> Result<(), MobileError> {
        let mut data = self.data();
        let (ws, mut folder) = find_folder(&data, &folder_id)?;
        let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
        folder.name = input.name.trim().to_string();
        if folder.name.is_empty() {
            return Err(MobileError::Invalid("Enter a name for the folder.".into()));
        }
        let parent = match input.parent_id.as_str() {
            "" => None,
            p => Some(FolderId(parse_id(p)?)),
        };
        if parent != folder.parent {
            let (below, _) = opnterm_state::subtree(snap, folder.id);
            if let Some(p) = parent
                && (below.contains(&p) || !snap.folders.iter().any(|f| f.id == p))
            {
                return Err(MobileError::Invalid(
                    "A folder can\u{2019}t be inside itself.".into(),
                ));
            }
            folder.parent = parent;
            folder.order_key = opnterm_state::next_order_key(snap, parent, true);
        }
        let name = folder.name.clone();
        apply_shared(&mut folder.defaults, &input, snap, ws, &name)?;
        let mut after = snap.clone();
        if let Some(f) = after.folders.iter_mut().find(|f| f.id == folder.id) {
            *f = folder.clone();
        }
        let changed = BulkEdit::following(row_ids(&input.back))
            .apply(&inside(snap, folder.id))
            .map_err(MobileError::Invalid)?;
        for h in &mut after.hosts {
            if let Some(new) = changed.iter().find(|n| n.id == h.id) {
                *h = new.clone();
            }
        }
        jump_problem(&data, ws, &after, &inside(&after, folder.id))?;
        data.save_folder(&folder)?;
        data.save_hosts(ws, &changed)?;
        Ok(())
    }

    /// Opens the empty editor for the hosts `ids`.
    pub fn hosts_edit(&self, ids: Vec<String>) -> Result<SharedEdit, MobileError> {
        let data = self.data();
        let (ws, hosts) = find_hosts(&data, &ids)?;
        let mut e = shared(&data, ws, Target::Many, None, &HostSettings::default())?;
        e.title = BulkEdit::title(hosts.len());
        Ok(e)
    }

    /// The rows `input` changes on the hosts `ids`. Empty while something
    /// typed can't be saved: saving says why.
    pub fn hosts_edit_changes(&self, ids: Vec<String>, input: SharedInput) -> Vec<String> {
        let data = self.data();
        let Ok((ws, _)) = find_hosts(&data, &ids) else {
            return Vec::new();
        };
        let Some(snap) = data.snapshot(ws) else {
            return Vec::new();
        };
        let Ok(bulk) = bulk_of(&input, snap, ws) else {
            return Vec::new();
        };
        rows()
            .iter()
            .filter(|r| applies(Target::Many, r.id) && bulk.changes(r.id))
            .map(|r| format!("{:?}", r.id))
            .collect()
    }

    /// Saves what `input` changes to every host of `ids`; returns how many
    /// changed.
    pub fn save_hosts_edit(
        &self,
        ids: Vec<String>,
        input: SharedInput,
    ) -> Result<u32, MobileError> {
        let mut data = self.data();
        let (ws, hosts) = find_hosts(&data, &ids)?;
        let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
        let bulk = bulk_of(&input, snap, ws)?;
        let changed = bulk.apply(&hosts).map_err(MobileError::Invalid)?;
        if bulk.changes(RowId::JumpHosts) {
            let mut after = snap.clone();
            for h in &mut after.hosts {
                if let Some(new) = changed.iter().find(|n| n.id == h.id) {
                    *h = new.clone();
                }
            }
            jump_problem(&data, ws, &after, &changed)?;
        }
        data.save_hosts(ws, &changed)?;
        Ok(changed.len() as u32)
    }

    /// Where the sudo password of host `host_id` would come from without
    /// one of its own, in folder `folder_id`: "From folder Lab".
    pub fn sudo_password_from(&self, workspace_id: String, folder_id: String) -> Option<String> {
        let data = self.data();
        let ws = WorkspaceId(parse_id(&workspace_id).ok()?);
        let folder = parse_id(&folder_id).ok().map(FolderId);
        let snap = data.snapshot(ws)?;
        let bare = crate::host_sections::bare_host(ws, folder, HostSettings::default());
        let source = sudo_password_source(&bare, &folder_chain(&snap.folders, folder))?;
        Some(from_text(&source, &snap.folders))
    }
}

/// The heading over the sections after Basics.
#[uniffi::export]
pub fn more_settings_title() -> String {
    opnterm_core::host_editor::MORE_SETTINGS.into()
}

/// The id of the section shown first, open.
#[uniffi::export]
pub fn basics_section() -> String {
    format!("{:?}", Section::Basics)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::host_sections::unchanged;

    struct Bench {
        _dir: tempfile::TempDir,
        core: std::sync::Arc<Core>,
        lab: String,
        web1: String,
        web2: String,
    }

    /// Two hosts in the folder Lab.
    fn bench() -> Bench {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
        core.create_vault("correct horse".into()).unwrap();
        let ws = core.data().workspaces()[0].id.0.to_string();
        let lab = core.new_folder(ws.clone(), None, "Lab".into()).unwrap();
        let add = |name: &str, address: &str| {
            let ws = WorkspaceId(parse_id(&ws).unwrap());
            let folder = Some(FolderId(parse_id(&lab).unwrap()));
            let mut h = crate::host_sections::bare_host(ws, folder, HostSettings::default());
            h.name = name.into();
            h.address = address.into();
            core.data().save_host(&h).unwrap();
            h.id.0.to_string()
        };
        let web1 = add("web1", "192.0.2.11");
        let web2 = add("web2", "192.0.2.12");
        Bench {
            _dir: dir,
            core,
            lab,
            web1,
            web2,
        }
    }

    /// Saves nothing new: what `e` opened with.
    fn same(e: &SharedEdit) -> SharedInput {
        SharedInput {
            name: e.name.clone(),
            parent_id: e.parent_id.clone(),
            sections: unchanged(&e.info),
            login: LoginEdit::Keep,
            sudo_password: None,
            jump_host: e.jump_host.own.clone(),
            network: e.network.clone(),
            colour: e.colour.clone(),
            icon: e.icon.clone(),
            tags: Vec::new(),
            files_path: String::new(),
            terminal_theme: String::new(),
            back: Vec::new(),
        }
    }

    fn host(b: &Bench, id: &str) -> Host {
        find_hosts(&b.core.data(), &[id.to_string()])
            .unwrap()
            .1
            .remove(0)
    }

    #[test]
    fn a_folders_sudo_password_reaches_its_hosts() {
        let b = bench();
        let e = b.core.folder_edit(b.lab.clone()).unwrap();
        assert_eq!(e.name, "Lab");
        assert!(e.rows.iter().any(|r| r.id == "SudoPassword"));
        assert!(!e.rows.iter().any(|r| r.id == "Address"));
        let mut i = same(&e);
        i.sudo_password = Some("s3cret".into());
        b.core.save_folder_edit(b.lab.clone(), i).unwrap();
        assert!(b.core.folder_edit(b.lab.clone()).unwrap().has_sudo_password);
        assert!(!b.core.behaviour_of(&b.web1).unwrap().sudo_off);
        let ws = e.workspace_id.clone();
        assert_eq!(
            b.core.sudo_password_from(ws.clone(), b.lab.clone()),
            Some("From folder Lab".into())
        );
        assert_eq!(b.core.sudo_password_from(ws, String::new()), None);
    }

    #[test]
    fn saving_a_folder_unchanged_changes_nothing() {
        let b = bench();
        let e = b.core.folder_edit(b.lab.clone()).unwrap();
        let before = find_folder(&b.core.data(), &b.lab).unwrap().1;
        b.core.save_folder_edit(b.lab.clone(), same(&e)).unwrap();
        assert_eq!(find_folder(&b.core.data(), &b.lab).unwrap().1, before);
    }

    #[test]
    fn hosts_with_their_own_value_can_follow_the_folder() {
        let b = bench();
        let mut h = host(&b, &b.web1);
        h.settings.tmux = Inheritable::Value(false);
        b.core.data().save_host(&h).unwrap();
        let e = b.core.folder_edit(b.lab.clone()).unwrap();
        assert_eq!(
            e.own_inside,
            [RowNote {
                row: "Tmux".into(),
                text: "1 host inside has its own.".into()
            }]
        );
        let mut i = same(&e);
        i.sections.tmux = Some(true);
        i.back = vec!["Tmux".into()];
        b.core.save_folder_edit(b.lab.clone(), i).unwrap();
        assert_eq!(host(&b, &b.web1).settings.tmux, Inheritable::Inherit);
    }

    #[test]
    fn a_folder_needs_a_name_and_cant_be_inside_itself() {
        let b = bench();
        let e = b.core.folder_edit(b.lab.clone()).unwrap();
        for bad in [
            SharedInput {
                name: " ".into(),
                ..same(&e)
            },
            SharedInput {
                parent_id: b.lab.clone(),
                ..same(&e)
            },
        ] {
            assert!(b.core.save_folder_edit(b.lab.clone(), bad).is_err());
        }
    }

    #[test]
    fn a_folder_refuses_a_jump_host_its_hosts_cant_use() {
        let b = bench();
        let e = b.core.folder_edit(b.lab.clone()).unwrap();
        // The bastion is reached through web1, which is inside: a circle.
        let mut bastion = host(&b, &b.web2);
        bastion.id = HostId::new();
        bastion.name = "bastion".into();
        bastion.folder = None;
        bastion.settings.jump_host = Inheritable::Value(host(&b, &b.web1).id.into());
        b.core.data().save_host(&bastion).unwrap();
        let mut i = same(&e);
        i.jump_host = Some(bastion.id.0.to_string());
        assert!(b.core.save_folder_edit(b.lab.clone(), i).is_err());
    }

    #[test]
    fn several_hosts_get_only_what_was_changed() {
        let b = bench();
        let mut h = host(&b, &b.web1);
        h.settings.scrollback = Inheritable::Value(500);
        h.settings.about.tags = vec!["old".into()];
        b.core.data().save_host(&h).unwrap();
        let ids = vec![b.web1.clone(), b.web2.clone()];
        let e = b.core.hosts_edit(ids.clone()).unwrap();
        assert_eq!(e.title, "Edit 2 hosts");
        assert_eq!(e.info.scrollback.own, "", "it opens empty");
        let mut i = same(&e);
        assert!(b.core.hosts_edit_changes(ids.clone(), i.clone()).is_empty());
        i.sections.tmux = Some(true);
        i.sudo_password = Some("s3cret".into());
        i.tags = vec!["prod".into()];
        i.login = LoginEdit::Password {
            username: "admin".into(),
            password: Some("pw".into()),
        };
        assert_eq!(
            b.core.hosts_edit_changes(ids.clone(), i.clone()),
            ["SignInAs", "SudoPassword", "Tags", "Tmux"]
        );
        assert_eq!(b.core.save_hosts_edit(ids.clone(), i).unwrap(), 2);
        for id in &ids {
            let s = host(&b, id).settings;
            assert_eq!(s.tmux, Inheritable::Value(true));
            assert!(s.about.sudo_password.is_some());
            assert!(matches!(&s.credential, CredentialChoice::Own(c) if c.username == "admin"));
        }
        let s = host(&b, &b.web1).settings;
        assert_eq!(s.scrollback, Inheritable::Value(500));
        assert_eq!(s.about.tags, ["old", "prod"]);
        // Back to the folder's.
        let mut i = same(&e);
        i.sections.tmux = Some(false); // picked first, then put back
        i.back = vec!["Scrollback".into(), "Tmux".into()];
        assert_eq!(b.core.save_hosts_edit(ids, i).unwrap(), 2);
        let s = host(&b, &b.web1).settings;
        assert_eq!(s.scrollback, Inheritable::Inherit);
        assert_eq!(s.tmux, Inheritable::Inherit);
        assert!(s.about.sudo_password.is_some());
    }
}
