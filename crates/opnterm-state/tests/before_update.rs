// SPDX-License-Identifier: GPL-3.0-or-later
//! Undoing an update of the desktop app (`before_update`).

use std::path::Path;

use opnterm_core::model::WorkspaceKind;
use opnterm_core::store::Store;
use opnterm_state::before_update::*;
use opnterm_state::{AppData, DB_FILE, settings_path};
use opnterm_vault::KdfParams;

const KDF: KdfParams = KdfParams {
    m_kib: 64,
    t: 1,
    p: 1,
};

/// Workspace names in the database of `dir`.
fn names(dir: &Path) -> Vec<String> {
    let s = Store::open(&dir.join(DB_FILE)).unwrap();
    let mut v: Vec<_> = s
        .workspaces()
        .unwrap()
        .into_iter()
        .map(|(w, _)| w.name)
        .collect();
    v.sort();
    v
}

fn add(dir: &Path, name: &str) {
    let mut d = AppData::open(&dir.join(DB_FILE)).unwrap();
    d.create_workspace(name, WorkspaceKind::Local, "pw", KDF)
        .unwrap();
}

fn count(dir: &Path) -> usize {
    std::fs::read_dir(dir).map(|l| l.count()).unwrap_or(0)
}

#[test]
fn an_update_is_undone_with_its_data() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    assert_eq!(at_start(dir, "0.7.1"), Started::default());
    add(dir, "before");
    std::fs::write(settings_path(dir), "old").unwrap();
    std::fs::create_dir_all(dir.join("skins/mine")).unwrap();
    std::fs::write(dir.join("skins/mine/a.toml"), "skin").unwrap();
    // Another start of the same version copies nothing.
    at_start(dir, "0.7.1");
    assert_eq!(count(&dir.join(COPIES)), 0);
    assert_eq!(going_back_to(dir, "0.7.1"), None);

    // The first start of the next version.
    assert_eq!(at_start(dir, "0.7.2"), Started::default());
    add(dir, "since");
    std::fs::write(settings_path(dir), "new").unwrap();
    std::fs::write(dir.join("skins/b.toml"), "since").unwrap();
    let k = going_back_to(dir, "0.7.2").unwrap();
    assert_eq!(k.version, "0.7.1");

    ask(dir, "0.7.2", &k).unwrap();
    let s = at_start(dir, "0.7.1");
    assert_eq!(s.went_back_from.as_deref(), Some("0.7.2"));
    assert_eq!(s.problem, None);
    assert_eq!(names(dir), ["before"]);
    assert_eq!(std::fs::read_to_string(settings_path(dir)).unwrap(), "old");
    assert!(dir.join("skins/mine/a.toml").is_file());
    assert!(!dir.join("skins/b.toml").exists());
    // The data from after the update is kept.
    let aside = std::fs::read_dir(dir.join(ASIDE))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    assert_eq!(names(&aside), ["before", "since"]);
    // Once: the next start leaves the data alone, and offers nothing.
    add(dir, "later");
    assert_eq!(at_start(dir, "0.7.1"), Started::default());
    assert_eq!(names(dir), ["before", "later"]);
    assert_eq!(going_back_to(dir, "0.7.1"), None);
}

#[test]
fn a_going_back_that_was_not_installed_changes_nothing() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    at_start(dir, "0.7.1");
    add(dir, "a");
    at_start(dir, "0.7.2");
    add(dir, "b");
    let k = going_back_to(dir, "0.7.2").unwrap();
    ask(dir, "0.7.2", &k).unwrap();
    // The same version starts again.
    assert_eq!(at_start(dir, "0.7.2"), Started::default());
    assert_eq!(names(dir), ["a", "b"]);
    // Installing the older one by hand later does not put the copy back.
    assert_eq!(at_start(dir, "0.7.1").went_back_from, None);
    assert_eq!(names(dir), ["a", "b"]);
}

#[test]
fn a_lost_copy_leaves_the_data_as_it_is() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    at_start(dir, "0.7.1");
    add(dir, "a");
    at_start(dir, "0.7.2");
    let k = going_back_to(dir, "0.7.2").unwrap();
    ask(dir, "0.7.2", &k).unwrap();
    std::fs::remove_dir_all(&k.dir).unwrap();
    let s = at_start(dir, "0.7.1");
    assert_eq!(s.went_back_from, None);
    assert!(s.problem.unwrap().contains("the copy is gone"));
    assert_eq!(names(dir), ["a"]);
}

/// From a version that did not note itself: the data is kept, but there is
/// no version to go back to.
#[test]
fn the_first_copy_does_not_know_its_version() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    add(dir, "a");
    assert_eq!(at_start(dir, "0.7.1"), Started::default());
    assert_eq!(count(&dir.join(COPIES)), 1);
    assert_eq!(going_back_to(dir, "0.7.1"), None);
}

#[test]
fn a_copy_that_cannot_be_made_is_told_and_the_newest_three_stay() {
    let t = tempfile::tempdir().unwrap();
    let dir = t.path();
    add(dir, "a");
    std::fs::write(dir.join(COPIES), "in the way").unwrap();
    let s = at_start(dir, "0.7.1");
    assert!(s.problem.unwrap().contains("no going back"));
    std::fs::remove_file(dir.join(COPIES)).unwrap();
    for v in ["0.7.2", "0.7.3", "0.7.4", "0.8.0", "0.8.1"] {
        assert_eq!(at_start(dir, v), Started::default());
    }
    assert_eq!(count(&dir.join(COPIES)), 3);
    assert_eq!(going_back_to(dir, "0.8.1").unwrap().version, "0.8.0");
}
