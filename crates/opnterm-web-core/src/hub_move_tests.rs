// SPDX-License-Identifier: GPL-3.0-or-later
//! The web page hands an account's workspaces to the server (#131).

#[path = "../../opnterm-sync/tests/fake_hub/mod.rs"]
mod fake_hub;

use fake_hub::{ACCESS, SyncServer};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::repo::workspace_info_id;
use opnterm_core::secret::Secret;
use opnterm_core::store::RECORD_FORMAT;
use opnterm_core::workspace_key::workspace_key_id;
use opnterm_proto::hub::{NOT_MOVED, WorkspaceState};
use opnterm_proto::server_sessions::public_key;
use opnterm_proto::{Seal, UserInfo};
use opnterm_sync::envelope::{Envelope, seal};
use opnterm_sync::pin::fingerprint;
use opnterm_sync::{Method, ServerClient, Session, SignedIn};
use opnterm_vault::{KdfParams, create_server_vault};
use serde_json::json;
use uuid::Uuid;

use crate::account::{WebAccount, pinned_sessions_key};
use crate::edit::Change;

const W: WorkspaceId = WorkspaceId(Uuid::from_u128(0xa1));

/// An unmoved account with the workspace "Lab", signed in and unlocked.
fn page(server: &SyncServer, user: Uuid) -> WebAccount<&SyncServer> {
    let kdf = KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };
    let (vault, header, ..) = create_server_vault("the web page's password", kdf).unwrap();
    let info = Envelope {
        workspace: W.0,
        kind: "workspace_info".into(),
        format: RECORD_FORMAT,
        deleted: false,
        updated_at_ms: 1,
        payload: Some(json!({"name": "Lab"})),
    };
    let id = workspace_info_id(W);
    server.put_raw(id, 1, seal(&vault, id, 1, &info));
    let session = Session {
        user: UserInfo {
            id: user,
            email: "me@example.test".into(),
            is_admin: false,
            totp_enabled: false,
            recovery_enrolled: None,
            username: None,
        },
        access_token: Secret::from(ACCESS),
        access_expires_at: u64::MAX / 2,
        refresh_token: Secret::from("refresh-token-of-the-test-account"),
    };
    let me = SignedIn {
        session,
        vault,
        header,
    };
    WebAccount::new(
        ServerClient::new(server),
        me,
        "https://opnterm.example.test",
    )
}

fn names(a: &WebAccount<&SyncServer>) -> Vec<String> {
    a.view()
        .workspaces
        .iter()
        .map(|w| w.name().to_string())
        .collect()
}

#[tokio::test]
async fn the_web_page_asks_once_then_moves() {
    let user = Uuid::from_u128(0xacc1);
    let server = SyncServer::new(user);
    let mut a = page(&server, user);
    let key = public_key(&server.state().secret);
    let puts = || {
        let s = server.state();
        s.requests
            .iter()
            .filter(|r| r.method == Method::Put)
            .count()
    };
    // It asks, and shows the vault meanwhile.
    a.sync().await.unwrap();
    assert_eq!(a.hand_over_question(), Some(fingerprint(&key).as_str()));
    assert_eq!(a.hand_over_note(), Some((NOT_MOVED.to_string(), false)));
    assert_eq!(names(&a), ["Lab"]);
    a.sync().await.unwrap();
    assert_eq!(puts(), 0);
    assert_eq!(pinned_sessions_key(user).await, None);
    // Not now, then after all.
    a.answer_hand_over(false);
    a.sync().await.unwrap();
    assert_eq!(a.hand_over_question(), None);
    assert_eq!(a.hand_over_note(), Some((NOT_MOVED.to_string(), true)));
    a.ask_hand_over_again();
    a.sync().await.unwrap();
    a.answer_hand_over(true);
    a.sync().await.unwrap();
    {
        let s = server.state();
        let sent = |m, p: String| s.requests.iter().any(|r| r.method == m && r.path == p);
        assert!(sent(Method::Put, format!("/v1/workspaces/{}", W.0)));
        assert!(sent(Method::Post, format!("/v1/workspaces/{}/done", W.0)));
        assert!(s.moved);
        assert_eq!(s.items[&workspace_info_id(W)].seal, Seal::Workspace);
    }
    assert_eq!(pinned_sessions_key(user).await, Some(key));
    assert_eq!((a.hand_over_question(), a.hand_over_note()), (None, None));
    assert_eq!(names(&a), ["Lab"], "opened with the workspace's key");
}

#[tokio::test]
async fn a_workspace_made_or_deleted_on_the_page_follows() {
    let user = Uuid::from_u128(0xacc2);
    let server = SyncServer::new(user);
    let mut a = page(&server, user);
    a.sync().await.unwrap();
    a.answer_hand_over(true);
    a.sync().await.unwrap();
    // A new one is handed over before its name is pushed, without asking.
    let new = WorkspaceId(Uuid::from_u128(0xb2));
    a.change(Change::NewWorkspace(new, "Work".into()), 5)
        .unwrap();
    let r = a.sync().await.unwrap();
    assert!(r.rejected.is_empty() && a.unsynced() == 0, "{r:?}");
    assert_eq!(a.hand_over_question(), None);
    {
        let s = server.state();
        assert_eq!(s.workspaces[&new.0].state, WorkspaceState::Moved);
        assert_eq!(s.items[&workspace_info_id(new)].seal, Seal::Workspace);
    }
    // Deleted: only the marker stays, on the server and here.
    a.change(Change::DeleteWorkspace(new), 6).unwrap();
    let r = a.sync().await.unwrap();
    assert!(r.rejected.is_empty() && a.unsynced() == 0, "{r:?}");
    assert_eq!(names(&a), ["Lab"]);
    {
        let s = server.state();
        assert!(!s.workspaces.contains_key(&new.0));
        assert!(!s.items.contains_key(&workspace_key_id(new)));
        assert!(s.items[&workspace_info_id(new)].deleted);
    }
    assert!(a.cache().removing.is_empty());
    assert!(a.cache().current(&workspace_key_id(new)).is_none());
    a.sync().await.unwrap();
    assert_eq!(names(&a), ["Lab"]);
}
