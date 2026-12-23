// SPDX-License-Identifier: GPL-3.0-or-later
//! Saving switch configs (#161): the setting, and which switches it takes.
//! Made-up names.

use opnterm_core::config_targets::{RunSave, folder_targets, host_offers_save, save_places};
use opnterm_core::destinations::{
    Copies, Destination, Keep, Place, Saved, check_config_folder, check_config_name,
    config_destination, config_name_example, new_destination,
};
use opnterm_core::ids::*;
use opnterm_core::inherit::{Source, folder_chain, resolve};
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::output_name::{NameVars, expand};

fn ws() -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: "Lab".into(),
        kind: WorkspaceKind::Local,
        defaults: HostSettings::default(),
    }
}

fn folder(ws: &Workspace, name: &str, parent: Option<FolderId>) -> Folder {
    Folder {
        id: FolderId::new(),
        workspace: ws.id,
        parent,
        name: name.into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults: HostSettings::default(),
    }
}

fn host(ws: &Workspace, name: &str, folder: Option<FolderId>, protocol: Protocol) -> Host {
    Host {
        id: HostId::new(),
        workspace: ws.id,
        folder,
        name: name.into(),
        address: "192.0.2.10".into(),
        port: None,
        protocol,
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

fn save(d: &Destination, folder: &str) -> Inheritable<Option<ConfigSave>> {
    Inheritable::Value(Some(ConfigSave {
        destination: d.id,
        label: d.name.clone(),
        folder: folder.into(),
        name: DEFAULT_CONFIG_NAME.into(),
    }))
}

fn nas(ws: &Workspace) -> Destination {
    let mut d = new_destination(
        ws.id,
        "NAS",
        Place::Smb {
            server: "nas.example".into(),
            share: "backups".into(),
            path: String::new(),
            credential: None,
        },
    );
    d.keep = Keep::Last(10);
    d
}

fn named(id: &str) -> Inheritable<DeviceProfile> {
    Inheritable::Value(DeviceProfile::Named(id.into()))
}

fn can_save(id: &str) -> bool {
    matches!(id, "cisco-ios" | "edgeswitch")
}

fn vars() -> NameVars {
    NameVars {
        host: "core-sw-01".into(),
        folder: vec!["ATS".into()],
        date: "2026-12-21".into(),
        time: "10-40-38".into(),
        job: "Save config".into(),
        file: "core-sw-01.cfg".into(),
    }
}

#[test]
fn folder_setting_is_inherited() {
    let ws = ws();
    let d = nas(&ws);
    let mut network = folder(&ws, "Network", None);
    network.defaults.config_save = save(&d, "Switch Configs");
    let mut ats = folder(&ws, "ATS", Some(network.id));
    ats.defaults.config_save = save(&d, "Switch Configs/ATS/Switches");
    let folders = [network.clone(), ats.clone()];
    let of = |f: FolderId| {
        let h = host(&ws, "core-sw-01", Some(f), Protocol::Ssh);
        let e = resolve(&h, &folder_chain(&folders, h.folder), &ws, &[]);
        (e.config_save.value.unwrap().folder, e.config_save.source)
    };
    assert_eq!(
        of(ats.id),
        ("Switch Configs/ATS/Switches".into(), Source::Folder(ats.id))
    );
    assert_eq!(
        of(network.id),
        ("Switch Configs".into(), Source::Folder(network.id))
    );
}

#[test]
fn old_records_load_without_it() {
    let mut v = serde_json::to_value(HostSettings::default()).unwrap();
    v.as_object_mut().unwrap().remove("config_save").unwrap();
    let s: HostSettings = serde_json::from_value(v).unwrap();
    assert_eq!(s.config_save, Inheritable::Inherit);
    // The name came later than the destination would: it has a default.
    let c: ConfigSave =
        serde_json::from_value(serde_json::json!({"destination": DestinationId::new()})).unwrap();
    assert_eq!(c.name, DEFAULT_CONFIG_NAME);
    assert_eq!(c.folder, "");
}

#[test]
fn bad_folders_are_refused() {
    for bad in [
        "../x",
        "/abs",
        "a//b",
        "a/{host}",
        "a/..",
        "a/ .. /b",
        "a/",
        "\\\\nas\\x",
    ] {
        assert!(check_config_folder(bad).is_err(), "{bad}");
    }
    assert_eq!(
        check_config_folder("Switch Configs\\ATS").unwrap(),
        "Switch Configs/ATS"
    );
    assert_eq!(check_config_folder("  ").unwrap(), "");
}

#[test]
fn config_names() {
    for good in ["{host}.cfg", "{folder}-{host} {date}.txt"] {
        assert_eq!(check_config_name(good).unwrap(), good);
    }
    for bad in [
        "",
        "{date}.cfg",
        "a/{host}.cfg",
        "{file}-{host}",
        "{job}-{host}",
        "{nope}-{host}",
        "..{host}",
    ] {
        assert!(check_config_name(bad).is_err(), "{bad}");
    }
    assert!(
        check_config_name("{date}.cfg")
            .unwrap_err()
            .contains("needs {host}")
    );
    assert_eq!(config_name_example("{host}.cfg").unwrap(), "core-sw-01.cfg");
}

#[test]
fn config_destination_pattern() {
    let ws = ws();
    let d = nas(&ws);
    let Inheritable::Value(Some(mut s)) = save(&d, "Switch Configs/ATS") else {
        unreachable!()
    };
    let c = config_destination(&d, &s).unwrap();
    assert!(c.only_changed);
    assert_eq!(c.keep, d.keep);
    assert_eq!(c.place, d.place);
    assert_eq!(
        expand(&c.pattern, &vars()).unwrap().join("/"),
        "Switch Configs/ATS/core-sw-01 2026-12-21_10-40-38.cfg"
    );
    let copies = Copies::of(&c.pattern, &vars()).unwrap();
    assert!(copies.matches("core-sw-01 2026-12-14_09-02-11.cfg"));
    assert!(!copies.matches("core-sw-02 2026-12-14_09-02-11.cfg"));
    // In the destination's own folder.
    s.folder = String::new();
    s.name = "{host}.cfg".into();
    assert_eq!(config_destination(&d, &s).unwrap().pattern, "{host}.cfg");
    let saved = Saved::Unchanged {
        same_as: "core-sw-01.cfg".into(),
    };
    assert_eq!(
        saved.line(),
        "Unchanged since core-sw-01.cfg, not saved again"
    );
    // Never what was not checked.
    s.folder = "../elsewhere".into();
    assert!(config_destination(&d, &s).is_err());
}

#[test]
fn folder_targets_takes_switches_only() {
    let ws = ws();
    let ats = folder(&ws, "ATS", None);
    let mut switches = folder(&ws, "Switches", Some(ats.id));
    switches.defaults.device_profile = named("edgeswitch");
    let other = folder(&ws, "Other", None);
    let mut core = host(&ws, "core-sw-01", Some(ats.id), Protocol::Ssh);
    core.settings.device_profile = named("cisco-ios");
    let mut nvr = host(&ws, "nvr-01", Some(ats.id), Protocol::Ssh);
    nvr.settings.device_profile = named("linux");
    let edge = host(&ws, "edge-sw-02", Some(switches.id), Protocol::Telnet);
    let mut ap = host(&ws, "ap-01", Some(switches.id), Protocol::Ssh);
    ap.settings.device_profile = Inheritable::Value(DeviceProfile::Auto);
    let mut away = host(&ws, "core-sw-09", Some(other.id), Protocol::Ssh);
    away.settings.device_profile = named("cisco-ios");
    let hosts = [core.clone(), nvr, edge.clone(), ap.clone(), away];
    let folders = [ats.clone(), switches, other];
    assert_eq!(
        folder_targets(ats.id, &ws, &hosts, &folders, can_save),
        [core.id, edge.id]
    );
    // An unknown one is tried when asked for by itself.
    assert!(host_offers_save(&ap, &DeviceProfile::Auto, can_save));
    assert!(!host_offers_save(
        &ap,
        &DeviceProfile::Named("linux".into()),
        can_save
    ));
    let rdp = host(&ws, "win-01", None, Protocol::Rdp);
    assert!(!host_offers_save(
        &rdp,
        &DeviceProfile::Named("cisco-ios".into()),
        can_save
    ));
}

#[test]
fn each_switch_has_its_own_place_or_a_reason() {
    let ws = ws();
    let d = nas(&ws);
    let mut a = host(&ws, "core-sw-01", None, Protocol::Ssh);
    a.settings.config_save = save(&d, "ATS");
    let mut b = host(&ws, "edge-sw-02", None, Protocol::Ssh);
    b.settings.config_save = save(&d, "Annex");
    // A folder on another computer is not in this one's list.
    let mut c = host(&ws, "edge-sw-03", None, Protocol::Ssh);
    let mut away = nas(&ws);
    away.name = "Office PC".into();
    c.settings.config_save = save(&away, "");
    let e = host(&ws, "edge-sw-04", None, Protocol::Ssh);
    let m = save_places(&[&a, &b, &c, &e], &ws, &[], std::slice::from_ref(&d));
    assert!(m[&a.id].as_ref().unwrap().pattern.starts_with("ATS/"));
    assert!(m[&b.id].as_ref().unwrap().pattern.starts_with("Annex/"));
    assert_eq!(
        m[&c.id].as_ref().unwrap_err(),
        "Save configs to uses Office PC, which is on another computer. Choose a destination on this one."
    );
    assert!(m[&e.id].as_ref().unwrap_err().contains("Choose where"));
    let save = RunSave::PerHost(m);
    assert!(save.of(a.id).unwrap().is_some());
    assert!(save.of(c.id).is_err());
    assert!(save.of(HostId::new()).is_err());
    assert_eq!(RunSave::WithRun.of(a.id), Ok(None));
}
