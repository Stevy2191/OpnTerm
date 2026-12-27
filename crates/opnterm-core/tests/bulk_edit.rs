// SPDX-License-Identifier: GPL-3.0-or-later
//! Editing several hosts at once: only what was changed reaches them.

use opnterm_core::bulk_edit::BulkEdit;
use opnterm_core::forms::HostForm;
use opnterm_core::host_editor::{RowId, Target, applies, rows};
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::model::{Host, HostSettings, Inheritable, Protocol};
use opnterm_core::secret::Secret;

fn host(name: &str) -> Host {
    let mut f = HostForm::new_in(None);
    f.name = name.into();
    f.address = "192.0.2.1".into();
    f.to_host(None, WorkspaceId::new()).unwrap()
}

#[test]
fn an_untouched_editor_changes_nothing() {
    let b = BulkEdit::default();
    assert!(b.is_empty());
    let mut a = host("a");
    a.settings.scrollback = Inheritable::Value(77);
    assert_eq!(b.apply(std::slice::from_ref(&a)).unwrap(), vec![]);
}

#[test]
fn only_the_changed_settings_reach_the_hosts() {
    let (mut a, b) = (host("a"), host("b"));
    a.settings.scrollback = Inheritable::Value(77);
    a.settings.about.notes = "mine".into();
    let mut e = BulkEdit::default();
    e.settings.about.sudo_password = Some(Secret::from("pw"));
    e.settings.font_size = Inheritable::Value(15.0);
    assert!(e.changes(RowId::SudoPassword) && e.changes(RowId::FontSize));
    assert!(!e.changes(RowId::Scrollback));
    let out = e.apply(&[a.clone(), b.clone()]).unwrap();
    assert_eq!(out.len(), 2);
    for h in &out {
        assert_eq!(h.settings.font_size, Inheritable::Value(15.0));
        assert!(h.settings.about.sudo_password.is_some());
    }
    assert_eq!(out[0].settings.scrollback, Inheritable::Value(77));
    assert_eq!(out[0].settings.about.notes, "mine");
    assert_eq!((out[0].id, &out[0].name), (a.id, &a.name));
    assert_eq!((out[1].id, &out[1].name), (b.id, &b.name));
}

#[test]
fn a_setting_can_go_back_to_the_folders_on_all_of_them() {
    let (mut a, b) = (host("a"), host("b"));
    a.settings.tmux = Inheritable::Value(true);
    a.settings.about.sudo_password = Some(Secret::from("old"));
    a.settings.sudo_autofill = Inheritable::Value(false);
    let mut e = BulkEdit::default();
    e.reset(RowId::Tmux);
    e.reset(RowId::SudoPassword);
    assert!(!e.is_empty() && e.changes(RowId::Tmux));
    // b had neither: it is not written again.
    let out = e.apply(&[a.clone(), b]).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].settings.tmux, Inheritable::Inherit);
    assert_eq!(out[0].settings.about.sudo_password, None);
    assert_eq!(out[0].settings.sudo_autofill, Inheritable::Inherit);
}

#[test]
fn leaving_a_setting_as_it_is_undoes_either_change() {
    let mut e = BulkEdit::default();
    e.settings.tmux = Inheritable::Value(true);
    e.reset(RowId::Scrollback);
    e.leave(RowId::Tmux);
    e.leave(RowId::Scrollback);
    assert!(e.is_empty());
    assert_eq!(e.settings, HostSettings::default());
}

#[test]
fn a_value_picked_after_a_reset_wins() {
    let mut e = BulkEdit::default();
    e.reset(RowId::Tmux);
    e.settings.tmux = Inheritable::Value(true);
    let out = e.apply(&[host("a")]).unwrap();
    assert_eq!(out[0].settings.tmux, Inheritable::Value(true));
}

#[test]
fn tags_are_added_to_what_each_host_has() {
    let mut a = host("a");
    a.settings.about.tags = vec!["lab".into(), "Core".into()];
    let mut e = BulkEdit::default();
    e.settings.about.tags = vec!["core".into(), "rack 2".into()];
    let out = e.apply(&[a]).unwrap();
    assert_eq!(out[0].settings.about.tags, ["lab", "Core", "rack 2"]);
}

#[test]
fn a_host_that_is_not_ssh_gets_no_ssh_settings() {
    let mut t = host("old switch");
    t.protocol = Protocol::Telnet;
    let mut e = BulkEdit::default();
    e.settings.agent_forwarding = Inheritable::Value(true);
    assert_eq!(e.apply(std::slice::from_ref(&t)).unwrap(), vec![]);
    e.settings.scrollback = Inheritable::Value(500);
    // A switch's enable password.
    e.settings.about.sudo_password = Some(Secret::from("pw"));
    let out = e.apply(&[t]).unwrap();
    assert_eq!(out[0].settings.scrollback, Inheritable::Value(500));
    assert_eq!(out[0].settings.agent_forwarding, Inheritable::Inherit);
    assert_eq!(
        out[0].settings.about.sudo_password,
        Some(Secret::from("pw"))
    );
}

#[test]
fn a_chosen_host_cannot_be_the_jump_host_of_itself() {
    let (a, b) = (host("gate"), host("b"));
    let mut e = BulkEdit::default();
    e.settings.jump_host = Inheritable::Value(Some(a.id));
    let err = e.apply(&[a, b]).unwrap_err();
    assert!(err.contains("gate"), "{err}");
    e.settings.jump_host = Inheritable::Value(Some(HostId::new()));
    assert_eq!(e.apply(&[host("c")]).unwrap().len(), 1);
}

/// Each row offered for several hosts really is saved: a row added to the
/// editor without one here would be shown and do nothing.
#[test]
fn every_offered_row_can_be_put_back() {
    for r in rows().iter().filter(|r| applies(Target::Many, r.id)) {
        assert!(BulkEdit::handles(r.id), "{:?}", r.id);
    }
}

#[test]
fn it_says_how_many_hosts_it_saves_to() {
    assert_eq!(BulkEdit::title(3), "Edit 3 hosts");
    assert_eq!(BulkEdit::title(1), "Edit 1 host");
}

/// A folder's editor says how many hosts inside set something themselves,
/// and can make them follow the folder.
#[test]
fn hosts_with_their_own_value_can_be_made_to_follow_the_folder() {
    let (mut a, mut b, c) = (host("a"), host("b"), host("c"));
    a.settings.about.sudo_password = Some(Secret::from("a"));
    b.settings.tmux = Inheritable::Value(false);
    let own = |id| {
        [&a, &b, &c]
            .iter()
            .filter(|h| BulkEdit::has_own(id, &h.settings))
            .count()
    };
    assert_eq!(own(RowId::SudoPassword), 1);
    assert_eq!(own(RowId::Tmux), 1);
    assert_eq!(own(RowId::Scrollback), 0);
    let out = BulkEdit::following([RowId::SudoPassword])
        .apply(&[a.clone(), b.clone(), c])
        .unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].id, a.id);
    assert_eq!(out[0].settings.about.sudo_password, None);
    assert_eq!(BulkEdit::own_text(1), "1 host inside has its own.");
    assert_eq!(BulkEdit::own_text(4), "4 hosts inside have their own.");
}

/// How a serial line is set is for the consoles among the hosts, and a
/// console gets nothing that needs a network.
#[test]
fn a_serial_line_goes_to_the_consoles_only() {
    use opnterm_core::serial::SerialLine;
    let (mut console, ssh) = (host("console"), host("ssh"));
    console.protocol = Protocol::Serial;
    let fast = Inheritable::Value(SerialLine {
        speed: 115_200,
        ..SerialLine::default()
    });
    let mut e = BulkEdit::default();
    e.settings.serial_line = fast.clone();
    let out = e.apply(&[console.clone(), ssh.clone()]).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(
        (out[0].id, &out[0].settings.serial_line),
        (console.id, &fast)
    );
    let mut e = BulkEdit::default();
    e.settings.tmux = Inheritable::Value(true);
    let out = e.apply(&[console, ssh.clone()]).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].id, ssh.id);
}

#[test]
fn a_host_of_a_newer_type_is_left_alone() {
    let mut newer = host("newer");
    newer.protocol = Protocol::Unknown;
    let mut e = BulkEdit::default();
    e.settings.scrollback = Inheritable::Value(500);
    e.settings.about.tags = vec!["lab".into()];
    assert_eq!(e.apply(&[newer]).unwrap(), vec![]);
}
