// SPDX-License-Identifier: GPL-3.0-or-later
//! What the page's editors offer and check: folder paths, hosts to connect
//! through, saved credentials and who uses them, what a setting inherits
//! (shown the way the apps show it), and where a new item goes.

use crate::view::WorkspaceView;
use opnterm_core::credentials::{credential_usage, signs_in_with, used_by_label};
use opnterm_core::ids::{CredentialId, FolderId, HostId};
use opnterm_core::inherit::{
    EffectiveSettings, ResolvedCredential, Source, Sourced, above, above_defaults, folder_chain,
    resolve, source_label,
};
use opnterm_core::jump::jump_chain;
use opnterm_core::model::{
    DeviceProfile, Folder, Host, HostSettings, Inheritable, Protocol, Workspace,
};
use opnterm_core::order::{NodeRef, OrderKey, natural_cmp, sorted_children};

/// Where a setting is edited, for what it would inherit.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    /// A host (new ones have an id too) in `folder`.
    Host {
        id: HostId,
        folder: Option<FolderId>,
    },
    /// A folder's defaults: what it gets from `parent` and up.
    Folder { parent: Option<FolderId> },
    /// The workspace's defaults: what the app does with nothing set.
    Workspace,
    /// The workspace's defaults for one device type: what every host gets.
    Kind,
}

/// What each setting the page edits would be when left on "Inherit".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Inherited {
    /// "Admin · From folder “Lab” · user root · Password in vault".
    pub credential: String,
    /// "gateway (From folder “Lab”)" or "Direct connection (App default)".
    pub jump: String,
    /// The jump host itself, when there is one.
    pub jump_value: Option<HostId>,
    /// "Off (App default)".
    pub tmux: String,
    /// The value itself.
    pub tmux_value: bool,
    /// "Auto-detect (App default)".
    pub device: String,
    /// "On (From folder “Lab”)".
    pub metrics: String,
    /// The value itself.
    pub metrics_value: bool,
    /// "Modern only (App default)".
    pub algorithms: String,
    /// The policy itself (where a custom set starts from).
    pub algorithms_value: opnterm_core::algorithms::AlgorithmPolicy,
    /// "5000 lines (App default)".
    pub scrollback: String,
    /// "Skin default (App default)" or "14 pt (From folder “Lab”)".
    pub font_size: String,
    /// "Off (App default)".
    pub log_session: String,
    /// "On (App default)".
    pub sudo_autofill: String,
}

/// What a host's SSH algorithm choice is, in words.
pub fn algorithms_label(p: &opnterm_core::algorithms::AlgorithmPolicy) -> &'static str {
    use opnterm_core::algorithms::AlgorithmPolicy;
    if *p == AlgorithmPolicy::modern() {
        "Modern only"
    } else if *p == AlgorithmPolicy::with_legacy() {
        "Also older ones"
    } else {
        "A custom set"
    }
}

fn on_off(on: bool, from: String) -> String {
    format!("{} ({from})", if on { "On" } else { "Off" })
}

/// Why a custom algorithm set can't be saved: a kind with nothing on.
pub fn algorithms_problem(p: &opnterm_core::algorithms::AlgorithmPolicy) -> Option<String> {
    use opnterm_core::algorithms::{AlgKind, SshAlgorithm};
    let on = p.effective();
    [
        AlgKind::Kex,
        AlgKind::HostKey,
        AlgKind::Cipher,
        AlgKind::Mac,
    ]
    .into_iter()
    .find(|k| !on.iter().any(|a: &SshAlgorithm| a.kind() == *k))
    .map(|k| {
        format!(
            "Turn on at least one {} algorithm: a connection needs one of each kind.",
            algorithm_kind_name(k)
        )
    })
}

/// "key exchange", "host key", "cipher" or "MAC".
pub fn algorithm_kind_name(k: opnterm_core::algorithms::AlgKind) -> &'static str {
    use opnterm_core::algorithms::AlgKind;
    match k {
        AlgKind::Kex => "key exchange",
        AlgKind::HostKey => "host key",
        AlgKind::Cipher => "cipher",
        AlgKind::Mac => "MAC",
    }
}

fn credential_text(c: &Sourced<ResolvedCredential>, from: String) -> String {
    match &c.value {
        ResolvedCredential::Saved(c) | ResolvedCredential::Own(c) => {
            let name = if c.name.is_empty() {
                "Just this host"
            } else {
                c.name.as_str()
            };
            let mut s = format!("{name} \u{b7} {from}");
            if !c.username.is_empty() {
                s.push_str(&format!(" \u{b7} user {}", c.username));
            }
            s.push_str(&format!(" \u{b7} {}", signs_in_with(c)));
            s
        }
        ResolvedCredential::AskEveryTime => format!("Ask each time \u{b7} {from}"),
        ResolvedCredential::MissingSaved(_) => format!("A deleted credential \u{b7} {from}"),
    }
}

/// Everything `at` would resolve to with nothing set on it but its device
/// type (`device`): what it inherits from the folders above, the workspace's
/// Host defaults (for the type, then for every host) and the app's. The host
/// editor's "from X" notes read this.
pub fn effective_above(
    ws: &WorkspaceView,
    at: Layer,
    device: &Inheritable<DeviceProfile>,
) -> EffectiveSettings {
    resolve_above(ws, at, device).0
}

fn resolve_above(
    ws: &WorkspaceView,
    at: Layer,
    device: &Inheritable<DeviceProfile>,
) -> (EffectiveSettings, HostId) {
    let (id, folder) = match at {
        Layer::Host { id, folder } => (id, folder),
        Layer::Folder { parent } => (HostId(uuid::Uuid::nil()), parent),
        Layer::Workspace | Layer::Kind => (HostId(uuid::Uuid::nil()), None),
    };
    let probe = Host {
        id,
        workspace: ws.id(),
        folder,
        name: String::new(),
        protocol: Protocol::Ssh,
        address: String::new(),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings {
            device_profile: device.clone(),
            ..HostSettings::default()
        },
    };
    let bare;
    let (chain, workspace): (Vec<_>, &Workspace) = match at {
        Layer::Workspace | Layer::Kind => {
            let kind = (at == Layer::Kind).then_some("");
            bare = above_defaults(ws.workspace_ref(), kind);
            (Vec::new(), &bare)
        }
        _ => (folder_chain(&ws.folders, folder), ws.workspace_ref()),
    };
    (above(&probe, &chain, workspace, &ws.credentials), id)
}

/// What `at` inherits.
pub fn inherited(ws: &WorkspaceView, at: Layer, device: &Inheritable<DeviceProfile>) -> Inherited {
    let (e, id) = resolve_above(ws, at, device);
    let from = |s| source_label(s, &ws.folders);
    let jump_name = match e.jump_host.value {
        Some(j) if j != id => ws
            .host(j)
            .map_or_else(|| "a deleted host".to_string(), |h| h.name.clone()),
        _ => "Direct connection".to_string(),
    };
    Inherited {
        credential: credential_text(&e.credential, from(&e.credential.source)),
        jump: format!("{jump_name} ({})", from(&e.jump_host.source)),
        jump_value: e.jump_host.value.filter(|j| *j != id),
        tmux_value: e.tmux.value,
        tmux: format!(
            "{} ({})",
            if e.tmux.value { "On" } else { "Off" },
            from(&e.tmux.source)
        ),
        device: format!(
            "{} ({})",
            crate::look::device_label(&e.device_profile.value),
            from(&e.device_profile.source)
        ),
        metrics: format!(
            "{} ({})",
            if e.metrics.value { "On" } else { "Off" },
            from(&e.metrics.source)
        ),
        metrics_value: e.metrics.value,
        algorithms: format!(
            "{} ({})",
            algorithms_label(&e.algorithms.value),
            from(&e.algorithms.source)
        ),
        algorithms_value: e.algorithms.value.clone(),
        scrollback: format!(
            "{} lines ({})",
            e.scrollback.value,
            from(&e.scrollback.source)
        ),
        font_size: if e.font_size.source == opnterm_core::inherit::Source::App {
            format!("Skin default ({})", from(&e.font_size.source))
        } else {
            format!("{} pt ({})", e.font_size.value, from(&e.font_size.source))
        },
        log_session: on_off(e.log_session.value, from(&e.log_session.source)),
        sudo_autofill: on_off(e.sudo_autofill.value, from(&e.sudo_autofill.source)),
    }
}

pub use opnterm_core::forms::{main_mount_setting, parse_env};

/// "SHA256:q3FhZ1...T8xw": a long fingerprint keeps its ends.
pub fn short_fingerprint(fp: &str) -> String {
    let chars: Vec<char> = fp.chars().collect();
    if chars.len() <= 24 {
        return fp.to_string();
    }
    let head: String = chars[..14].iter().collect();
    let tail: String = chars[chars.len() - 6..].iter().collect();
    format!("{head}\u{2026}{tail}")
}

/// Every folder as a path ("Servers / Web"), in tree order, leaving out
/// `except` and what is inside it (a folder cannot move into itself).
pub fn folder_paths(ws: &WorkspaceView, except: Option<FolderId>) -> Vec<(FolderId, String)> {
    fn walk(
        ws: &WorkspaceView,
        parent: Option<FolderId>,
        prefix: &str,
        except: Option<FolderId>,
        out: &mut Vec<(FolderId, String)>,
        depth: usize,
    ) {
        if depth > ws.folders.len() {
            return;
        }
        let mode = parent
            .and_then(|p| ws.folder(p))
            .map_or(opnterm_core::model::SortMode::Custom, |f| f.sort_mode);
        for node in sorted_children(&ws.folders, &[], parent, mode) {
            let NodeRef::Folder(id) = node else { continue };
            if Some(id) == except {
                continue;
            }
            let Some(f) = ws.folder(id) else { continue };
            let path = if prefix.is_empty() {
                f.name.clone()
            } else {
                format!("{prefix} / {}", f.name)
            };
            out.push((id, path.clone()));
            walk(ws, Some(id), &path, except, out, depth + 1);
        }
    }
    let mut out = Vec::new();
    walk(ws, None, "", except, &mut out, 0);
    out
}

/// The hosts a host can connect through: SSH hosts other than itself, by
/// name.
pub fn jump_targets(ws: &WorkspaceView, me: Option<HostId>) -> Vec<(HostId, String)> {
    let mut v: Vec<&Host> = ws
        .hosts
        .iter()
        .filter(|h| h.protocol == Protocol::Ssh && Some(h.id) != me)
        .collect();
    v.sort_by(|a, b| natural_cmp(&a.name, &b.name));
    v.into_iter()
        .map(|h| (h.id, format!("{} ({})", h.name, h.address)))
        .collect()
}

/// The saved credentials to pick from: "Admin · Password in vault".
pub fn credential_choices(ws: &WorkspaceView) -> Vec<(CredentialId, String)> {
    ws.credentials
        .iter()
        .map(|c| (c.id, format!("{} \u{b7} {}", c.name, signs_in_with(c))))
        .collect()
}

/// One line of the credentials list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CredentialRow {
    pub id: CredentialId,
    pub name: String,
    pub username: String,
    pub signs_in: String,
    /// "Folder “Lab” → 3 hosts", "Not used".
    pub used_by: String,
    /// Hosts that would lose it if it were deleted.
    pub hosts: usize,
}

pub fn credential_rows(ws: &WorkspaceView) -> Vec<CredentialRow> {
    let snap = ws.snapshot();
    ws.credentials
        .iter()
        .map(|c| {
            let u = credential_usage(&snap, ws.workspace_ref(), c.id);
            CredentialRow {
                id: c.id,
                name: c.name.clone(),
                username: c.username.clone(),
                signs_in: signs_in_with(c),
                used_by: used_by_label(&u),
                hosts: u.total_hosts(),
            }
        })
        .collect()
}

/// The key for a new folder (`folder`) or host placed after the last of
/// its kind in `parent` (as the apps place them).
pub fn next_order_key(ws: &WorkspaceView, parent: Option<FolderId>, folder: bool) -> OrderKey {
    let last = if folder {
        ws.folders
            .iter()
            .filter(|f| f.parent == parent)
            .map(|f| &f.order_key)
            .max()
    } else {
        ws.hosts
            .iter()
            .filter(|h| h.folder == parent)
            .map(|h| &h.order_key)
            .max()
    };
    OrderKey::between(last, None)
}

/// The key for a new snippet, after the last.
pub fn next_snippet_key(ws: &WorkspaceView) -> OrderKey {
    OrderKey::between(ws.snippets.iter().map(|s| &s.order_key).max(), None)
}

/// Whether `host`, saved as it is, can be reached: its "Connect through"
/// hosts exist and do not go round in a circle. The error is in plain
/// words.
pub fn check_jump(ws: &WorkspaceView, host: &Host) -> Result<(), String> {
    let mut hosts: Vec<Host> = ws
        .hosts
        .iter()
        .filter(|h| h.id != host.id)
        .cloned()
        .collect();
    hosts.push(host.clone());
    let jump_of = |h: &Host| {
        let chain = folder_chain(&ws.folders, h.folder);
        resolve(h, &chain, ws.workspace_ref(), &ws.credentials)
            .jump_host
            .value
    };
    let target = hosts.last().expect("pushed above");
    jump_chain(target, &hosts, jump_of)
        .map(|_| ())
        .map_err(|e| format!("Connect through: {e}."))
}

/// [`check_jump`] for hosts saved together, against each other too.
pub fn check_jumps(ws: &WorkspaceView, hosts: &[Host]) -> Result<(), String> {
    let mut after = ws.clone();
    for h in &mut after.hosts {
        if let Some(new) = hosts.iter().find(|n| n.id == h.id) {
            *h = new.clone();
        }
    }
    hosts
        .iter()
        .try_for_each(|h| check_jump(&after, h).map_err(|e| format!("{}: {e}", h.name)))
}

/// [`check_jump`] for every host inside `folder`, as it would be saved.
pub fn check_folder_jump(ws: &WorkspaceView, folder: &Folder) -> Result<(), String> {
    let mut after = ws.clone();
    match after.folders.iter_mut().find(|f| f.id == folder.id) {
        Some(f) => *f = folder.clone(),
        None => after.folders.push(folder.clone()),
    }
    let inside = hosts_inside(&after, folder.id);
    check_jumps(&after, &inside)
}

/// The hosts in `folder` and the folders inside it.
pub fn hosts_inside(ws: &WorkspaceView, folder: FolderId) -> Vec<Host> {
    ws.hosts
        .iter()
        .filter(|h| {
            folder_chain(&ws.folders, h.folder)
                .iter()
                .any(|f| f.id == folder)
        })
        .cloned()
        .collect()
}

/// Whose sudo password `at` uses without one of its own.
pub fn sudo_above(ws: &WorkspaceView, at: Layer) -> Option<Source> {
    match at {
        Layer::Workspace | Layer::Kind => None,
        Layer::Host { folder, .. } | Layer::Folder { parent: folder } => {
            folder_chain(&ws.folders, folder)
                .iter()
                .find(|f| f.defaults.about.sudo_password.is_some())
                .map(|f| Source::Folder(f.id))
        }
    }
}

/// What deleting a folder takes with it: (folders inside, hosts inside).
pub fn folder_contents(ws: &WorkspaceView, folder: FolderId) -> (usize, usize) {
    let inside = |mut f: Option<FolderId>| {
        for _ in 0..=ws.folders.len() {
            match f {
                Some(id) if id == folder => return true,
                Some(id) => f = ws.folder(id).and_then(|x| x.parent),
                None => return false,
            }
        }
        false
    };
    let folders = ws
        .folders
        .iter()
        .filter(|f| f.id != folder && inside(Some(f.id)))
        .count();
    let hosts = ws.hosts.iter().filter(|h| inside(h.folder)).count();
    (folders, hosts)
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::ids::WorkspaceId;
    use opnterm_core::model::{
        Credential, CredentialChoice, CredentialKind, Folder, Inheritable, SortMode, WorkspaceKind,
    };
    use uuid::Uuid;

    fn ws() -> WorkspaceView {
        let id = WorkspaceId(Uuid::from_u128(0xa000));
        let folder = |n: u128, parent: Option<u128>, name: &str| Folder {
            id: FolderId(Uuid::from_u128(n)),
            workspace: id,
            parent: parent.map(|p| FolderId(Uuid::from_u128(p))),
            name: name.into(),
            sort_mode: SortMode::Alphabetical,
            order_key: OrderKey::first(),
            defaults: HostSettings::default(),
        };
        let host = |n: u128, folder: Option<u128>, name: &str, p: Protocol| Host {
            id: HostId(Uuid::from_u128(n)),
            workspace: id,
            folder: folder.map(|f| FolderId(Uuid::from_u128(f))),
            name: name.into(),
            protocol: p,
            address: format!("{name}.lan"),
            port: None,
            order_key: OrderKey::first(),
            settings: HostSettings::default(),
        };
        let admin = Credential {
            notes: String::new(),
            id: CredentialId(Uuid::from_u128(50)),
            workspace: id,
            name: "Admin".into(),
            username: "root".into(),
            domain: None,
            kind: CredentialKind::VaultPassword {
                password: "x".into(),
            },
        };
        let mut lab = folder(1, None, "Lab");
        lab.defaults.credential = CredentialChoice::Saved(admin.id);
        lab.defaults.jump_host = Inheritable::Value(Some(HostId(Uuid::from_u128(10))));
        lab.defaults.tmux = Inheritable::Value(true);
        lab.defaults.font_size = Inheritable::Value(15.0);
        WorkspaceView {
            scripts: Vec::new(),
            destinations: Vec::new(),
            networks: Vec::new(),
            workspace: Some(Workspace {
                id,
                name: "Home".into(),
                kind: WorkspaceKind::Server { url: "x".into() },
                defaults: HostSettings::default(),
            }),
            folders: vec![lab, folder(2, Some(1), "Web"), folder(3, None, "Apps")],
            hosts: vec![
                host(10, None, "gateway", Protocol::Ssh),
                host(11, Some(2), "nginx", Protocol::Ssh),
                host(12, None, "switch", Protocol::Telnet),
            ],
            credentials: vec![admin],
            known_hosts: Vec::new(),
            snippets: Vec::new(),
        }
    }

    fn id(n: u128) -> FolderId {
        FolderId(Uuid::from_u128(n))
    }

    #[test]
    fn the_hosts_inside_a_folder_are_found_however_deep() {
        let w = ws();
        let names = |f| -> Vec<String> {
            hosts_inside(&w, id(f))
                .into_iter()
                .map(|h| h.name)
                .collect()
        };
        assert_eq!(names(1), ["nginx"]);
        assert_eq!(names(2), ["nginx"]);
        assert!(names(3).is_empty());
    }

    #[test]
    fn a_folder_cannot_send_its_hosts_through_themselves() {
        let w = ws();
        let mut lab = w.folders[0].clone();
        assert_eq!(check_folder_jump(&w, &lab), Ok(()));
        // Not SSH, so nothing connects through it.
        lab.defaults.jump_host = Inheritable::Value(Some(HostId(Uuid::from_u128(12))));
        let e = check_folder_jump(&w, &lab).unwrap_err();
        assert!(e.starts_with("nginx: Connect through:"), "{e}");
        // A folder with no hosts has nothing to check.
        let mut apps = w.folders[2].clone();
        apps.defaults.jump_host = Inheritable::Value(Some(HostId(Uuid::from_u128(12))));
        assert_eq!(check_folder_jump(&w, &apps), Ok(()));
    }

    #[test]
    fn hosts_saved_together_are_checked_against_each_other() {
        let w = ws();
        let (mut a, mut b) = (w.hosts[0].clone(), w.hosts[1].clone());
        a.settings.jump_host = Inheritable::Value(Some(b.id));
        b.settings.jump_host = Inheritable::Value(None);
        assert_eq!(check_jumps(&w, &[a.clone(), b.clone()]), Ok(()));
        b.settings.jump_host = Inheritable::Value(Some(a.id));
        assert!(check_jumps(&w, &[a, b]).is_err());
    }

    #[test]
    fn the_nearest_folder_with_a_sudo_password_gives_it() {
        let mut w = ws();
        let inside = |n| Layer::Host {
            id: HostId(Uuid::from_u128(11)),
            folder: Some(id(n)),
        };
        assert_eq!(sudo_above(&w, inside(2)), None);
        w.folders[0].defaults.about.sudo_password = Some("pw".into());
        assert_eq!(sudo_above(&w, inside(2)), Some(Source::Folder(id(1))));
        assert_eq!(
            sudo_above(
                &w,
                Layer::Folder {
                    parent: Some(id(1))
                }
            ),
            Some(Source::Folder(id(1)))
        );
        assert_eq!(sudo_above(&w, Layer::Workspace), None);
    }

    #[test]
    fn the_main_disk_keeps_what_was_set_and_writes_nothing_new() {
        assert_eq!(main_mount_setting("", false), Inheritable::Inherit);
        assert_eq!(main_mount_setting("  ", false), Inheritable::Inherit);
        assert_eq!(main_mount_setting("", true), Inheritable::Value(None));
        assert_eq!(
            main_mount_setting(" /data ", true),
            Inheritable::Value(Some("/data".into()))
        );
    }

    #[test]
    fn an_environment_variable_is_name_equals_value() {
        assert_eq!(parse_env("LANG=C"), Ok(("LANG".into(), "C".into())));
        assert_eq!(parse_env(" A_1 = x y "), Ok(("A_1".into(), " x y".into())));
        assert!(parse_env("nope").is_err());
        assert!(parse_env("1A=x").is_err());
        assert!(parse_env("A-B=x").is_err());
    }

    #[test]
    fn a_long_fingerprint_keeps_its_ends() {
        assert_eq!(short_fingerprint("SHA256:abc"), "SHA256:abc");
        let fp = "SHA256:q3FhZ1xxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxxT8xw";
        let short = short_fingerprint(fp);
        assert!(short.starts_with("SHA256:q3FhZ1"));
        assert!(short.contains('\u{2026}'));
        assert!(short.ends_with("xT8xw"));
        assert!(short.chars().count() < fp.chars().count());
    }

    #[test]
    fn effective_above_resolves_what_a_layer_inherits() {
        use opnterm_core::inherit::Source;
        let w = ws();
        let lab = FolderId(Uuid::from_u128(1));
        let web = FolderId(Uuid::from_u128(2));
        // A new host in "Web" inherits tmux from "Lab", two levels up.
        let e = effective_above(
            &w,
            Layer::Host {
                id: HostId(Uuid::from_u128(99)),
                folder: Some(web),
            },
            &Inheritable::Inherit,
        );
        assert!(e.tmux.value);
        assert_eq!(e.tmux.source, Source::Folder(lab));
        // The workspace's own layer inherits only the app defaults.
        let e = effective_above(&w, Layer::Workspace, &Inheritable::Inherit);
        assert_eq!(e.tmux.source, Source::App);
        // The new synced field resolves to its app default, 60 s.
        assert_eq!(e.status_check_secs.value, Some(60));
    }

    #[test]
    fn inherited_values_say_where_they_come_from() {
        let w = ws();
        let i = inherited(
            &w,
            Layer::Host {
                id: HostId(Uuid::from_u128(11)),
                folder: Some(FolderId(Uuid::from_u128(2))),
            },
            &Inheritable::Inherit,
        );
        assert_eq!(
            i.credential,
            "Admin \u{b7} From folder \u{201c}Lab\u{201d} \u{b7} user root \u{b7} Password in vault"
        );
        assert_eq!(i.jump, "gateway (From folder \u{201c}Lab\u{201d})");
        assert_eq!(i.tmux, "On (From folder \u{201c}Lab\u{201d})");
        // The gateway inside Lab would go through itself: direct.
        let g = inherited(
            &w,
            Layer::Host {
                id: HostId(Uuid::from_u128(10)),
                folder: Some(FolderId(Uuid::from_u128(1))),
            },
            &Inheritable::Inherit,
        );
        assert!(g.jump.starts_with("Direct connection"));
        let top = inherited(&w, Layer::Workspace, &Inheritable::Inherit);
        assert_eq!(top.tmux, "Off (App default)");
        assert_eq!(top.device, "Auto-detect (App default)");
        assert!(
            top.credential.starts_with("Ask each time"),
            "{}",
            top.credential
        );
        let f = inherited(&w, Layer::Folder { parent: None }, &Inheritable::Inherit);
        assert_eq!(f.jump, "Direct connection (App default)");

        // The Terminal tab's settings.
        assert_eq!(i.font_size, "15 pt (From folder \u{201c}Lab\u{201d})");
        assert_eq!(top.font_size, "Skin default (App default)");
        assert!(
            top.scrollback.ends_with(" lines (App default)"),
            "{}",
            top.scrollback
        );
        assert!(top.log_session.ends_with("(App default)"));
        assert!(top.sudo_autofill.ends_with("(App default)"));
    }

    #[test]
    fn a_custom_algorithm_set_needs_one_of_each_kind() {
        use opnterm_core::algorithms::{AlgorithmPolicy, SshAlgorithm};
        assert_eq!(algorithms_problem(&AlgorithmPolicy::modern()), None);
        let mut p = AlgorithmPolicy::modern();
        p.enabled.remove(&SshAlgorithm::HmacSha2_256Etm);
        p.enabled.remove(&SshAlgorithm::HmacSha2_256);
        // HMAC-SHA1 is on, but legacy is off: no MAC is left.
        p.enabled.insert(SshAlgorithm::HmacSha1);
        assert!(
            algorithms_problem(&p)
                .unwrap()
                .contains("one MAC algorithm")
        );
        p.legacy_enabled = true;
        assert_eq!(algorithms_problem(&p), None);
        assert_eq!(algorithms_label(&p), "A custom set");
    }

    #[test]
    fn folders_targets_credentials_and_keys() {
        let w = ws();
        let paths: Vec<String> = folder_paths(&w, None).into_iter().map(|(_, p)| p).collect();
        // The top level keeps its custom order, as the host list does.
        assert_eq!(paths, ["Lab", "Lab / Web", "Apps"]);
        // Lab cannot go into itself or into Web.
        let paths: Vec<String> = folder_paths(&w, Some(FolderId(Uuid::from_u128(1))))
            .into_iter()
            .map(|(_, p)| p)
            .collect();
        assert_eq!(paths, ["Apps"]);
        let t: Vec<String> = jump_targets(&w, Some(HostId(Uuid::from_u128(10))))
            .into_iter()
            .map(|(_, n)| n)
            .collect();
        assert_eq!(t, ["nginx (nginx.lan)"]);
        assert_eq!(
            credential_choices(&w)[0].1,
            "Admin \u{b7} Password in vault"
        );
        let rows = credential_rows(&w);
        assert_eq!(
            rows[0].used_by,
            "Folder \u{201c}Lab\u{201d} \u{2192} 1 host"
        );
        assert_eq!(rows[0].hosts, 1);
        assert!(next_order_key(&w, None, false) > OrderKey::first());
        assert_eq!(folder_contents(&w, FolderId(Uuid::from_u128(1))), (1, 1));
    }

    #[test]
    fn jump_loops_are_caught() {
        let w = ws();
        let mut gw = w.host(HostId(Uuid::from_u128(10))).unwrap().clone();
        assert!(check_jump(&w, &gw).is_ok());
        // The gateway through nginx, which goes through the gateway.
        gw.settings.jump_host = Inheritable::Value(Some(HostId(Uuid::from_u128(11))));
        let e = check_jump(&w, &gw).unwrap_err();
        assert!(e.starts_with("Connect through:"), "{e}");
        gw.settings.jump_host = Inheritable::Value(Some(HostId(Uuid::from_u128(99))));
        assert!(check_jump(&w, &gw).is_err());
    }
}
