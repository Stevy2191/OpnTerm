// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::model::DeviceProfile;
use opnterm_highlight::{Rule, builtin_profiles, to_toml};
use opnterm_state::*;

fn names(lib: &ProfileLibrary) -> Vec<String> {
    lib.all().iter().map(|p| p.name.clone()).collect()
}

#[test]
fn load_builtins_only() {
    let dir = tempfile::tempdir().unwrap();
    let lib = ProfileLibrary::load(&dir.path().join("highlight"));
    assert_eq!(
        names(&lib),
        [
            "Cisco IOS",
            "Junos",
            "Linux",
            "macOS",
            "UniFi EdgeSwitch",
            "Windows"
        ]
    );
    assert!(lib.problems.is_empty());
}

#[test]
fn user_overrides_builtin() {
    let dir = tempfile::tempdir().unwrap();
    let mut lib = ProfileLibrary::load(dir.path());
    let mut p = builtin_profiles()[0].clone();
    p.name = "My IOS".into();
    p.rules.push(Rule::new("extra", "foo"));
    lib.save(p.clone()).unwrap();
    let again = ProfileLibrary::load(dir.path());
    assert_eq!(
        names(&again),
        [
            "Junos",
            "Linux",
            "macOS",
            "My IOS",
            "UniFi EdgeSwitch",
            "Windows"
        ]
    );
    assert_eq!(again.get("cisco-ios"), Some(&p));
    assert!(again.is_override("cisco-ios"));
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(dir.path().join("cisco-ios.toml"))
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
}

#[test]
fn delete_override_restores_builtin() {
    let dir = tempfile::tempdir().unwrap();
    let mut lib = ProfileLibrary::load(dir.path());
    let mut p = builtin_profiles()[1].clone();
    p.name = "Mine".into();
    lib.save(p).unwrap();
    lib.delete("junos").unwrap();
    assert_eq!(lib.get("junos").unwrap().name, "Junos");
    assert!(!dir.path().join("junos.toml").exists());
    // Built-ins cannot be deleted.
    lib.delete("linux").unwrap();
    assert!(lib.get("linux").is_some());
}

#[test]
fn invalid_and_newer_files_reported_untouched() {
    let dir = tempfile::tempdir().unwrap();
    let bad = b"this is not toml [";
    let newer = b"version = 9\nid = \"x\"\nname = \"X\"\n";
    std::fs::write(dir.path().join("bad.toml"), bad).unwrap();
    std::fs::write(dir.path().join("newer.toml"), newer).unwrap();
    let lib = ProfileLibrary::load(dir.path());
    assert_eq!(lib.problems.len(), 2);
    assert!(
        lib.problems
            .iter()
            .any(|(_, e)| e.contains("newer OpnTerm"))
    );
    assert_eq!(std::fs::read(dir.path().join("bad.toml")).unwrap(), bad);
    assert_eq!(std::fs::read(dir.path().join("newer.toml")).unwrap(), newer);
}

#[test]
fn import_export_roundtrip() {
    let dir = tempfile::tempdir().unwrap();
    let out = tempfile::tempdir().unwrap();
    let lib = ProfileLibrary::load(dir.path());
    let file = out.path().join("linux.toml");
    lib.export("linux", &file).unwrap();
    let text = std::fs::read_to_string(&file).unwrap().replace(
        "id = \"linux\"\nname = \"Linux\"",
        "id = \"my-linux\"\nname = \"My Linux\"",
    );
    std::fs::write(&file, text).unwrap();
    let mut lib = ProfileLibrary::load(dir.path());
    let p = lib.import(&file).unwrap();
    assert_eq!(p.id, "my-linux");
    let linux = builtin_profiles().iter().find(|b| b.id == "linux").unwrap();
    assert_eq!(p.rules, linux.rules);
    assert!(ProfileLibrary::load(dir.path()).get("my-linux").is_some());
    let broken = out.path().join("broken.toml");
    std::fs::write(&broken, "version = 1\nid = \"BAD\"\nname = \"x\"\n").unwrap();
    assert!(lib.import(&broken).is_err());
    let _ = to_toml(&p);
}

#[test]
fn choose_set_detected_none_missing() {
    let lib = ProfileLibrary::builtin_only();
    let set = DeviceProfile::Named("junos".into());
    assert_eq!(
        choose_profile(&set, &lib, &[]),
        ProfileChoice::Set("junos".into())
    );
    // Hosts saved before ids existed store the display name.
    let legacy = DeviceProfile::Named("Juniper Junos".into());
    assert_eq!(
        choose_profile(&legacy, &lib, &[]),
        ProfileChoice::Set("junos".into())
    );
    let cisco = DeviceProfile::Named("Cisco IOS".into());
    assert_eq!(
        choose_profile(&cisco, &lib, &[]),
        ProfileChoice::Set("cisco-ios".into())
    );
    assert_eq!(
        choose_profile(&DeviceProfile::Auto, &lib, &["Switch#"]),
        ProfileChoice::Detected("cisco-ios".into())
    );
    assert_eq!(
        choose_profile(&DeviceProfile::Auto, &lib, &["nothing"]),
        ProfileChoice::None
    );
    let gone = DeviceProfile::Named("old-switch".into());
    let c = choose_profile(&gone, &lib, &[]);
    assert_eq!(c, ProfileChoice::MissingSet("old-switch".into()));
    assert_eq!(c.id(), None);
    assert_eq!(c.label(&lib).unwrap(), "old-switch (missing)");
}

#[test]
fn status_shows_device_label() {
    let lib = ProfileLibrary::builtin_only();
    assert_eq!(
        ProfileChoice::Detected("cisco-ios".into())
            .label(&lib)
            .unwrap(),
        "Cisco IOS \u{b7} auto-detected"
    );
    assert_eq!(
        ProfileChoice::Set("cisco-ios".into()).label(&lib).unwrap(),
        "Cisco IOS"
    );
    assert_eq!(ProfileChoice::None.label(&lib), None);
}

#[test]
fn device_choices_list_profiles() {
    let lib = ProfileLibrary::builtin_only();
    let c = device_choices_in(&lib);
    assert_eq!(c[0], DeviceProfile::Auto);
    assert_eq!(c[1], DeviceProfile::Named("cisco-ios".into()));
    assert_eq!(device_label_in(&lib, &c[1]), "Cisco IOS");
    assert_eq!(
        device_label_in(&lib, &DeviceProfile::Named("Linux".into())),
        "Linux"
    );
}
