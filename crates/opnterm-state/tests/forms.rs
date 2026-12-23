// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::ids::*;
use opnterm_core::inherit::InheritField;
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_state::*;

fn ws() -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: "w".into(),
        kind: WorkspaceKind::Local,
        defaults: HostSettings::default(),
    }
}

fn filled(f: &mut HostForm) {
    f.name = "web".into();
    f.address = "10.0.0.1".into();
}

#[test]
fn ssh_default_port_set_until_touched() {
    let mut f = HostForm::new_in(None);
    f.set_protocol(Protocol::Telnet);
    assert_eq!(f.port, "23");
    f.set_protocol(Protocol::Ssh);
    assert_eq!(f.port, "22");
    f.port = "2222".into();
    f.port_touched = true;
    f.set_protocol(Protocol::Telnet);
    assert_eq!(f.port, "2222");
}

#[test]
fn validation_errors() {
    let mut f = HostForm::new_in(None);
    assert_eq!(
        f.validate(),
        vec![FieldError::NameRequired, FieldError::AddressRequired]
    );
    filled(&mut f);
    assert!(f.validate().is_empty());
    for bad in ["0", "70000", "abc", "-1"] {
        f.port = bad.into();
        assert_eq!(f.validate(), vec![FieldError::PortInvalid], "{bad}");
    }
    f.port = "".into();
    assert!(f.validate().is_empty());
    f.name = "   ".into();
    assert_eq!(f.validate(), vec![FieldError::NameRequired]);
}

#[test]
fn rdp_not_available_in_1a() {
    let mut f = HostForm::new_in(None);
    filled(&mut f);
    for p in [Protocol::Rdp, Protocol::Vnc] {
        f.protocol = p;
        assert!(f.validate().contains(&FieldError::ProtocolNotAvailable));
    }
    // A serial console is available, and has no address.
    f.protocol = Protocol::Serial;
    f.address = "".into();
    assert!(f.validate().is_empty());
}

#[test]
fn to_host_new_and_edit() {
    let w = ws();
    let mut f = HostForm::new_in(None);
    filled(&mut f);
    f.name = "  web ".into();
    f.port = "".into();
    let h = f.to_host(None, w.id).unwrap();
    assert_eq!(h.name, "web");
    assert_eq!(h.port, None);
    assert_eq!(h.workspace, w.id);
    let mut f2 = HostForm::from_host(&h);
    assert_eq!(f2.port, "");
    f2.port = "2200".into();
    let h2 = f2.to_host(Some(&h), w.id).unwrap();
    assert_eq!(h2.id, h.id);
    assert_eq!(h2.order_key, h.order_key);
    assert_eq!(h2.port, Some(2200));
    let _ = OrderKey::first();
    f2.address = "".into();
    assert_eq!(
        f2.to_host(Some(&h), w.id).unwrap_err(),
        vec![FieldError::AddressRequired]
    );
}

#[test]
fn domain_user_split() {
    let mut c = CredentialForm {
        name: "n".into(),
        username: r"CORP\jdoe".into(),
        domain: "".into(),
        kind: CredentialKind::AskEveryTime,
    };
    c.normalize();
    assert_eq!((c.domain.as_str(), c.username.as_str()), ("CORP", "jdoe"));
    let mut d = CredentialForm {
        username: "jdoe@corp".into(),
        domain: "".into(),
        ..c.clone()
    };
    d.normalize();
    assert_eq!((d.domain.as_str(), d.username.as_str()), ("", "jdoe@corp"));
    c.name = " ".into();
    assert_eq!(c.validate(), vec![CredentialFieldError::NameRequired]);
}

#[test]
fn inherited_hint_text() {
    let w = ws();
    let folder = Folder {
        id: FolderId::new(),
        workspace: w.id,
        parent: None,
        name: "Network".into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults: HostSettings {
            scrollback: Inheritable::Value(500),
            ..HostSettings::default()
        },
    };
    let mut f = HostForm::new_in(Some(folder.id));
    filled(&mut f);
    let host = f.to_host(None, w.id).unwrap();
    let folders = vec![folder];
    assert_eq!(
        inherited_hint(&host, InheritField::Scrollback, &folders, &w, &[]),
        "From folder “Network”"
    );
    assert_eq!(
        inherited_hint(&host, InheritField::FontSize, &folders, &w, &[]),
        "App default"
    );
}
