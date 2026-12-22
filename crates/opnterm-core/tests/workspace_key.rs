// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::ids::WorkspaceId;
use opnterm_core::store::RecordKind;
use opnterm_core::workspace_key::{WorkspaceKeyRecord, workspace_key_id};
use opnterm_vault::WorkspaceKey;
use uuid::Uuid;

#[test]
fn workspace_key_record_round_trips_and_hides_the_key() {
    let k = WorkspaceKey::from_bytes([3; 32]);
    let r = WorkspaceKeyRecord::new(&k);
    let back: WorkspaceKeyRecord =
        serde_json::from_str(&serde_json::to_string(&r).unwrap()).unwrap();
    assert_eq!(back.key().unwrap().as_bytes(), &[3; 32]);
    assert_eq!(back.fingerprint, k.fingerprint());
    assert!(!format!("{r:?}").contains(&r.key));
}

#[test]
fn a_damaged_key_record_has_no_key() {
    for key in ["", "not base64!", "AAAA"] {
        let r: WorkspaceKeyRecord =
            serde_json::from_value(serde_json::json!({"key": key, "fingerprint": "wk:0"})).unwrap();
        assert!(r.key().is_none(), "{key}");
    }
}

#[test]
fn every_device_files_the_key_under_the_same_id() {
    let ws = WorkspaceId(Uuid::from_u128(5));
    assert_eq!(
        workspace_key_id(ws),
        Uuid::new_v5(&ws.0, b"opnterm workspace key")
    );
    assert!(RecordKind::WorkspaceKey.is_synced());
    assert_eq!(
        RecordKind::parse("workspace_key"),
        Some(RecordKind::WorkspaceKey)
    );
}
