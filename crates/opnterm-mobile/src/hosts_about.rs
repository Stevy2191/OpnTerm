// SPDX-License-Identifier: GPL-3.0-or-later
//! A host's About on the phone (#103): tags, colour and icon, the host it
//! is listed under, Features, notes, the sudo password, the jump hosts
//! after the first and Connect from; folders with their look; the status
//! the server sees; and moving, tagging and ordering hosts.

use std::collections::HashSet;

use opnterm_core::about::{Colour, Feature, HostAbout, HostHas, Icon, Look, clean_tags};
use opnterm_core::export::Selection;
use opnterm_core::ids::{FolderId, HostId, WorkspaceId};
use opnterm_core::model::{Host, Protocol};
use opnterm_core::order::OrderKey;
use opnterm_core::secret::Secret;
use opnterm_metrics::Attention;
use opnterm_metrics::api::ServerMetrics;
use opnterm_state::AppData;

use crate::core::{Core, parse_id};
use crate::error::MobileError;

/// A feature of a host, as its row and editor show it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FeatureState {
    /// "terminal", "files", "tmux" or "tunnels".
    pub key: String,
    pub title: String,
    /// Shown: its own setting, else what the host has.
    pub on: bool,
    /// Set on the host (not automatic).
    pub set: bool,
    /// Possible over the host's protocol.
    pub possible: bool,
}

/// A host's About, as the list and editor show it.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct HostAboutInfo {
    /// Its folder, `None` at the top of its workspace.
    pub folder_id: Option<String>,
    pub tags: Vec<String>,
    /// A colour's key ("moss") and its RGB.
    pub colour: Option<String>,
    pub colour_rgb: Option<u32>,
    /// An icon's key ("database") and its SVG path on a 16 × 16 grid.
    pub icon: Option<String>,
    pub icon_path: Option<String>,
    /// The host it is listed under, when that host is there.
    pub parent_id: Option<String>,
    pub notes: String,
    pub has_sudo_password: bool,
    /// Jump hosts after the first, in order.
    pub then_through: Vec<String>,
    /// Connect from Automatic: the phone when it reaches the host.
    pub automatic: bool,
    pub features: Vec<FeatureState>,
    /// Its place in the user's own order (compares as text).
    pub order_key: String,
    /// How it signs in: "password", "key", "credential" (a saved one) or
    /// "none" (its folder's or workspace's, else asked).
    pub sign_in: String,
    /// The saved credential it signs in with.
    pub credential_id: Option<String>,
    /// The folder Files opens in (#103); empty: home.
    pub files_path: String,
    /// Its terminals' own colour theme (#112); `None`: the app's.
    pub terminal_theme: Option<String>,
    /// The buttons its card shows (the HostButtons board): its protocol's
    /// ([`opnterm_core::main_layout::host_actions`]) that its Features
    /// show. Metrics is on for every SSH host here.
    pub actions: Vec<crate::main_layout::HostAction>,
}

/// A feature set on the host (`on`) or left automatic (`None`).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FeatureSetting {
    pub key: String,
    pub on: Option<bool>,
}

/// Changes to a host's About, saved with the host.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostAboutInput {
    /// Its folder: `None` leaves it, `Some("")` the top of its workspace.
    pub folder_id: Option<String>,
    pub tags: Vec<String>,
    /// A colour's key, or `None`.
    pub colour: Option<String>,
    /// An icon's key, or `None`.
    pub icon: Option<String>,
    /// Listed under this host, or `None` (its folder).
    pub parent_id: Option<String>,
    pub notes: String,
    /// `None` keeps the saved one, `Some("")` removes it.
    pub sudo_password: Option<String>,
    pub then_through: Vec<String>,
    pub automatic: bool,
    pub features: Vec<FeatureSetting>,
    /// The folder Files opens in (#103): `None` leaves it, empty: home.
    #[uniffi(default = None)]
    pub files_path: Option<String>,
    /// Its terminals' colour theme (#112): `None` leaves it, empty: the
    /// app's.
    #[uniffi(default = None)]
    pub terminal_theme: Option<String>,
}

/// A colour or an icon to choose from.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct LookChoice {
    pub key: String,
    pub title: String,
    /// The colour (colours only).
    pub rgb: Option<u32>,
    /// The SVG path (icons only).
    pub path: Option<String>,
}

/// A folder, as the host list shows it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FolderInfo {
    pub id: String,
    pub workspace_id: String,
    pub name: String,
    /// "Datacenter / Core".
    pub path: String,
    pub parent_id: Option<String>,
    pub colour_rgb: Option<u32>,
    pub icon_path: Option<String>,
    pub order_key: String,
}

/// What the server sees of a host it monitors.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostStatusInfo {
    pub host_id: String,
    /// "up", "down" or "attention".
    pub status: String,
}

/// The About of host `h`, for the phone.
pub(crate) fn about_info(h: &Host, hosts: &[Host], tmux: bool) -> HostAboutInfo {
    let a = &h.settings.about;
    let has = HostHas {
        protocol: h.protocol,
        tmux,
        forwards: !h.settings.forwards.is_empty(),
    };
    HostAboutInfo {
        folder_id: h.folder.map(|f| f.0.to_string()),
        tags: a.tags.clone(),
        colour: a.look.colour().map(|c| c.key().to_string()),
        colour_rgb: a.look.colour().map(Colour::rgb),
        icon: a.look.icon().map(|i| i.key().to_string()),
        icon_path: a.look.icon().map(|i| i.svg_path().to_string()),
        parent_id: opnterm_core::about::parent_of_host(h, hosts).map(|p| p.0.to_string()),
        notes: a.notes.clone(),
        has_sudo_password: a.sudo_password.is_some(),
        then_through: a.then_through.iter().map(|i| i.0.to_string()).collect(),
        automatic: a.automatic,
        features: Feature::ALL
            .into_iter()
            .map(|f| FeatureState {
                key: f.key().into(),
                title: f.title().into(),
                on: a.features.shows(f, has),
                set: a.features.get(f).is_some(),
                possible: f.possible(h.protocol),
            })
            .collect(),
        order_key: h.order_key.0.clone(),
        sign_in: match &h.settings.credential {
            opnterm_core::model::CredentialChoice::Inherit => "none",
            opnterm_core::model::CredentialChoice::Saved(_) => "credential",
            opnterm_core::model::CredentialChoice::Own(c) => match c.kind {
                opnterm_core::model::CredentialKind::VaultKey { .. } => "key",
                _ => "password",
            },
        }
        .into(),
        credential_id: match &h.settings.credential {
            opnterm_core::model::CredentialChoice::Saved(id) => Some(id.0.to_string()),
            _ => None,
        },
        files_path: a.files_path.clone().unwrap_or_default(),
        terminal_theme: a.terminal_theme.clone(),
        actions: opnterm_core::main_layout::card_actions(
            h.protocol,
            &a.features,
            opnterm_core::main_layout::CardHas {
                forwards: has.forwards,
                tunnel_running: false,
                metrics: h.protocol == Protocol::Ssh,
            },
        )
        .into_iter()
        .map(Into::into)
        .collect(),
    }
}

/// Applies `input` to `host` (in workspace snapshot `hosts`).
pub(crate) fn apply_about(
    host: &mut Host,
    input: HostAboutInput,
    hosts: &[Host],
    folders: &[opnterm_core::model::Folder],
) -> Result<(), MobileError> {
    if let Some(f) = input.folder_id {
        host.folder = if f.is_empty() {
            None
        } else {
            let id = FolderId(parse_id(&f)?);
            if !folders.iter().any(|x| x.id == id) {
                return Err(MobileError::NotFound);
            }
            Some(id)
        };
    }
    let mut a: HostAbout = host.settings.about.clone();
    a.tags = clean_tags(input.tags.iter().map(String::as_str));
    a.look = Look::new(
        input.colour.as_deref().and_then(Colour::from_key),
        input.icon.as_deref().and_then(Icon::from_key),
    );
    a.parent = match input.parent_id.filter(|p| !p.is_empty()) {
        None => None,
        Some(p) => {
            let id = HostId(parse_id(&p)?);
            let parent = hosts
                .iter()
                .find(|x| x.id == id)
                .ok_or(MobileError::NotFound)?;
            if !opnterm_core::about::can_list_under(host.id, parent, hosts) {
                return Err(MobileError::Invalid(
                    "A host can't be listed under itself or a host listed under it.".into(),
                ));
            }
            Some(id)
        }
    };
    a.notes = input.notes.trim_end().to_string();
    match input.sudo_password {
        Some(p) if p.is_empty() => a.sudo_password = None,
        Some(p) => a.sudo_password = Some(Secret::from(p)),
        None => {}
    }
    let mut seen = HashSet::new();
    a.then_through = Vec::new();
    for t in input.then_through {
        let id = HostId(parse_id(&t)?);
        let ok = id != host.id
            && hosts
                .iter()
                .any(|x| x.id == id && x.protocol == Protocol::Ssh);
        if !ok {
            return Err(MobileError::Invalid(
                "A jump host is another SSH host of the same workspace.".into(),
            ));
        }
        if seen.insert(id) {
            a.then_through.push(id);
        }
    }
    a.automatic = input.automatic;
    if let Some(p) = input.files_path {
        let p = p.trim();
        a.files_path = (!p.is_empty() && p != "~").then(|| p.to_string());
    }
    if let Some(t) = input.terminal_theme {
        a.terminal_theme = (!t.is_empty()).then_some(t);
    }
    for f in input.features {
        if let Some(feat) = Feature::ALL.into_iter().find(|x| x.key() == f.key) {
            a.features.set(feat, f.on);
        }
    }
    host.settings.about = a;
    Ok(())
}

/// The status of each host `m` monitors.
pub(crate) fn statuses(
    m: &ServerMetrics,
    scopes: &crate::dashboard::Scopes,
) -> Vec<HostStatusInfo> {
    m.hosts
        .iter()
        .map(|h| (h, crate::dashboard::scoped_attention(h, scopes)))
        .map(|(h, attention)| HostStatusInfo {
            host_id: h.latest.host.0.to_string(),
            status: if attention.contains(&Attention::Down) {
                "down"
            } else if attention.is_empty() {
                "up"
            } else {
                "attention"
            }
            .into(),
        })
        .collect()
}

#[uniffi::export]
impl Core {
    /// The colours a host or folder can have.
    pub fn colour_choices(&self) -> Vec<LookChoice> {
        Colour::ALL
            .into_iter()
            .map(|c| LookChoice {
                key: c.key().into(),
                title: c.title().into(),
                rgb: Some(c.rgb()),
                path: None,
            })
            .collect()
    }

    /// The icons a host or folder can have.
    pub fn icon_choices(&self) -> Vec<LookChoice> {
        Icon::ALL
            .into_iter()
            .map(|i| LookChoice {
                key: i.key().into(),
                title: i.title().into(),
                rgb: None,
                path: Some(i.svg_path().into()),
            })
            .collect()
    }

    /// The folders of the unlocked workspaces.
    pub fn folders(&self) -> Vec<FolderInfo> {
        let data = self.data();
        let mut out = Vec::new();
        for w in data.workspaces().iter().filter(|w| data.is_unlocked(w.id)) {
            let Some(snap) = data.snapshot(w.id) else {
                continue;
            };
            for f in &snap.folders {
                let chain = opnterm_core::inherit::folder_chain(&snap.folders, Some(f.id));
                let path = chain
                    .iter()
                    .rev()
                    .map(|x| x.name.as_str())
                    .collect::<Vec<_>>()
                    .join(" / ");
                let look = &f.defaults.about.look;
                out.push(FolderInfo {
                    id: f.id.0.to_string(),
                    workspace_id: w.id.0.to_string(),
                    name: f.name.clone(),
                    path,
                    parent_id: f.parent.map(|p| p.0.to_string()),
                    colour_rgb: look.colour().map(Colour::rgb),
                    icon_path: look.icon().map(|i| i.svg_path().into()),
                    order_key: f.order_key.0.clone(),
                });
            }
        }
        out
    }

    /// What the signed-in servers see of the hosts they monitor (#103,
    /// folders' online/total and the status filter). Empty when none
    /// does; a server that can't be reached is left out.
    pub fn host_statuses(&self) -> Vec<HostStatusInfo> {
        let live = self.servers().live_clients();
        let scopes = crate::dashboard::alert_scopes(&self.data());
        let mut out = Vec::new();
        for (client, shared) in live {
            let m = self
                .runtime
                .block_on(opnterm_sync::level2::server_metrics(&client, &shared))
                .ok()
                .and_then(|v| serde_json::from_value::<ServerMetrics>(v).ok());
            if let Some(m) = m {
                out.extend(statuses(&m, &scopes));
            }
        }
        out
    }

    /// Moves hosts to folder `folder_id` (`None`: the top) of workspace
    /// `workspace_id`; to another workspace, with what they need (#88).
    pub fn move_hosts(
        &self,
        ids: Vec<String>,
        workspace_id: String,
        folder_id: Option<String>,
    ) -> Result<u32, MobileError> {
        let target = WorkspaceId(parse_id(&workspace_id)?);
        let into = folder_id
            .filter(|f| !f.is_empty())
            .map(|f| parse_id(&f).map(FolderId))
            .transpose()?;
        // A folder's Monitoring settings may differ from the old one's: the
        // server learns what the moved hosts resolve to now.
        let before = Self::scopes_before(&self.data(), target);
        let moved = move_hosts_in(&mut self.data(), &ids, target, into)?;
        if moved > 0
            && let Some(before) = before
        {
            self.push_changed_scopes(target, &before);
        }
        Ok(moved)
    }

    /// Makes a folder in workspace `workspace_id` (inside `parent_id`, or
    /// at the top); returns its id.
    pub fn new_folder(
        &self,
        workspace_id: String,
        parent_id: Option<String>,
        name: String,
    ) -> Result<String, MobileError> {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(MobileError::Invalid("Enter a name".into()));
        }
        let ws = WorkspaceId(parse_id(&workspace_id)?);
        let mut data = self.data();
        let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
        let parent = parent_id
            .filter(|p| !p.is_empty())
            .map(|p| parse_id(&p).map(FolderId))
            .transpose()?;
        if parent.is_some_and(|p| !snap.folders.iter().any(|f| f.id == p)) {
            return Err(MobileError::NotFound);
        }
        let last = snap
            .folders
            .iter()
            .filter(|f| f.parent == parent)
            .map(|f| &f.order_key)
            .max();
        let f = opnterm_core::model::Folder {
            id: FolderId::new(),
            workspace: ws,
            parent,
            name,
            sort_mode: opnterm_core::model::SortMode::Custom,
            order_key: OrderKey::between(last, None),
            defaults: Default::default(),
        };
        data.save_folder(&f)?;
        Ok(f.id.0.to_string())
    }

    /// Adds `tag` to each host.
    pub fn tag_hosts(&self, ids: Vec<String>, tag: String) -> Result<(), MobileError> {
        let mut data = self.data();
        for id in ids {
            let uuid = parse_id(&id)?;
            let ws = Self::host_workspace(&data, uuid)?;
            let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
            let Some(mut h) = snap.hosts.iter().find(|h| h.id.0 == uuid).cloned() else {
                continue;
            };
            let a = &mut h.settings.about;
            a.tags = clean_tags(a.tags.iter().map(String::as_str).chain([tag.as_str()]));
            data.save_host(&h)?;
        }
        Ok(())
    }

    /// Moves host `id` in the user's own order: right after `after` (a
    /// host of the same folder), or first when `None`.
    pub fn reorder_host(&self, id: String, after: Option<String>) -> Result<(), MobileError> {
        let mut data = self.data();
        let uuid = parse_id(&id)?;
        let ws = Self::host_workspace(&data, uuid)?;
        let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
        let mut h = snap
            .hosts
            .iter()
            .find(|h| h.id.0 == uuid)
            .cloned()
            .ok_or(MobileError::NotFound)?;
        let mut keys: Vec<&OrderKey> = snap
            .hosts
            .iter()
            .filter(|x| x.folder == h.folder && x.id != h.id)
            .map(|x| &x.order_key)
            .collect();
        keys.sort();
        let after_key = match after {
            Some(a) => {
                let a = parse_id(&a)?;
                Some(
                    &snap
                        .hosts
                        .iter()
                        .find(|x| x.id.0 == a)
                        .ok_or(MobileError::NotFound)?
                        .order_key,
                )
            }
            None => None,
        };
        let next = match after_key {
            Some(k) => keys.iter().find(|x| **x > k).copied(),
            None => keys.first().copied(),
        };
        h.order_key = OrderKey::between(after_key, next);
        data.save_host(&h)?;
        Ok(())
    }
}

fn move_hosts_in(
    data: &mut AppData,
    ids: &[String],
    target: WorkspaceId,
    into: Option<FolderId>,
) -> Result<u32, MobileError> {
    let mut moved = 0u32;
    // By the workspace each host is in now.
    let mut by_ws: Vec<(WorkspaceId, Vec<HostId>)> = Vec::new();
    for id in ids {
        let uuid = parse_id(id)?;
        let ws = Core::host_workspace(data, uuid)?;
        match by_ws.iter_mut().find(|(w, _)| *w == ws) {
            Some((_, v)) => v.push(HostId(uuid)),
            None => by_ws.push((ws, vec![HostId(uuid)])),
        }
    }
    for (ws, hosts) in by_ws {
        if ws == target {
            let snap = data.snapshot(ws).ok_or(MobileError::Locked)?;
            if into.is_some_and(|f| !snap.folders.iter().any(|x| x.id == f)) {
                return Err(MobileError::NotFound);
            }
            let mut key = snap
                .hosts
                .iter()
                .filter(|h| h.folder == into)
                .map(|h| h.order_key.clone())
                .max();
            let changed: Vec<Host> = snap
                .hosts
                .iter()
                .filter(|h| hosts.contains(&h.id) && h.folder != into)
                .cloned()
                .map(|mut h| {
                    h.folder = into;
                    let k = OrderKey::between(key.as_ref(), None);
                    h.order_key = k.clone();
                    key = Some(k);
                    h
                })
                .collect();
            moved += hosts.len() as u32;
            data.save_hosts(ws, &changed)?;
        } else {
            let n = data.move_to(
                ws,
                target,
                &Selection {
                    folders: Vec::new(),
                    hosts,
                },
                into,
            )?;
            moved += n as u32;
        }
    }
    Ok(moved)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_metrics::api::HostMetrics;

    #[test]
    fn statuses_read_down_attention_and_up() {
        let host = |n: u128, attention: Vec<Attention>| HostMetrics {
            latest: serde_json::from_value(serde_json::json!({
                "host": uuid::Uuid::from_u128(n), "at_ms": 1, "source": "Server",
                "status": "Up", "rtt_ms": null,
            }))
            .unwrap(),
            attention,
            alert_since_ms: None,
        };
        let m = ServerMetrics {
            hosts: vec![
                host(1, vec![Attention::Down]),
                host(2, vec![]),
                host(3, vec![Attention::HostKeyChanged]),
            ],
            ..Default::default()
        };
        let s: Vec<_> = statuses(&m, &Default::default())
            .into_iter()
            .map(|s| s.status)
            .collect();
        assert_eq!(s, ["down", "up", "attention"]);
    }
}
