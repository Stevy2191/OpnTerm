// SPDX-License-Identifier: AGPL-3.0-or-later
//! An account whose workspace is handed over to the server (#131), with
//! hosts made in the test.

use super::*;
use opnterm_core::ids::{CredentialId, HostId, SnippetId, WorkspaceId};
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::{KnownHostEntry, workspace_info_id};
use opnterm_core::workspace_key::workspace_key_id;
use opnterm_proto::hub::seal_workspace_key;
use opnterm_sync::Envelope;
use opnterm_vault::WorkspaceKey;
use uuid::Uuid;

pub fn env(ws: Uuid, kind: &str, payload: impl serde::Serialize) -> Envelope {
    Envelope {
        workspace: ws,
        kind: kind.into(),
        format: opnterm_core::store::RECORD_FORMAT,
        deleted: false,
        updated_at_ms: 1,
        payload: Some(serde_json::to_value(payload).unwrap()),
    }
}

/// A host without a login.
pub fn host(ws: Uuid, name: &str, protocol: Protocol, address: &str, port: u16) -> Host {
    Host {
        id: HostId::new(),
        workspace: WorkspaceId(ws),
        folder: None,
        name: name.into(),
        protocol,
        address: address.into(),
        port: Some(port),
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

pub fn snippet(ws: Uuid, name: &str, body: &str) -> Snippet {
    Snippet {
        id: SnippetId::new(),
        workspace: WorkspaceId(ws),
        name: name.into(),
        body: body.into(),
        profile: None,
        order_key: OrderKey::first(),
        hosts: Vec::new(),
        save_output: false,
        folder: String::new(),
    }
}

/// The login [`ssh_host`] takes.
pub fn ops_login(ws: Uuid) -> Credential {
    login(ws, ssh_host::USER, ssh_host::PASSWORD)
}

pub fn login(ws: Uuid, username: &str, password: &str) -> Credential {
    Credential {
        id: CredentialId::new(),
        workspace: WorkspaceId(ws),
        name: "ops login".into(),
        username: username.into(),
        domain: None,
        kind: CredentialKind::VaultPassword {
            password: password.into(),
        },
        notes: String::new(),
    }
}

pub fn known(port: u16, fingerprint: &str) -> KnownHostEntry {
    KnownHostEntry {
        host: "127.0.0.1".into(),
        port,
        algorithm: "ssh-ed25519".into(),
        fingerprint_sha256: fingerprint.into(),
    }
}

/// A workspace of the account `user` signed in with `at`, handed over.
pub struct Moved {
    pub ws: Uuid,
    pub key: WorkspaceKey,
}

impl Moved {
    /// Hands over an empty workspace "Lab".
    pub fn new(s: &Server, at: &str, user: Uuid) -> Moved {
        let m = Moved::moving(s, at, user);
        m.done(s, at);
        m
    }

    /// The workspace "Lab" on its way: [`Moved::done`] ends the move.
    pub fn moving(s: &Server, at: &str, user: Uuid) -> Moved {
        let ws = Uuid::new_v4();
        let m = Moved {
            ws,
            key: WorkspaceKey::generate(),
        };
        m.register(s, at, user);
        let id = workspace_key_id(WorkspaceId(ws));
        push(
            s,
            at,
            vec![
                json!({"id": id, "base_version": 0, "version": 1, "deleted": false,
                       "ciphertext": b64(b"sealed"), "workspace": ws, "seal": "account"}),
            ],
        );
        let info = env(ws, "workspace_info", json!({"name": "Lab"}));
        m.put(s, at, workspace_info_id(WorkspaceId(ws)), &info);
        m
    }

    pub fn done(&self, s: &Server, at: &str) {
        let (st, v) = s.post_auth(&format!("/v1/workspaces/{}/done", self.ws), at, &json!({}));
        assert_eq!((st, &v["account_moved"]), (200, &json!(true)), "{v}");
    }

    /// Hands its key over (again).
    pub fn register(&self, s: &Server, at: &str, user: Uuid) {
        let (st, v) = s.get_auth("/v1/workspaces", at);
        assert_eq!(st, 200, "{v}");
        let to: [u8; 32] = unb64(&v["sessions_key"]).try_into().unwrap();
        let sealed = seal_workspace_key(&to, user, self.ws, self.key.as_bytes()).unwrap();
        let (st, v) = s.put_auth(
            &format!("/v1/workspaces/{}", self.ws),
            at,
            &json!({"key_fp": self.key.fingerprint(), "sealed": sealed}),
        );
        assert_eq!(st, 200, "{v}");
    }

    /// Files a new record.
    pub fn put(&self, s: &Server, at: &str, id: Uuid, e: &Envelope) {
        self.put_over(s, at, id, 0, e);
    }

    /// Files a record over its version `base`.
    pub fn put_over(&self, s: &Server, at: &str, id: Uuid, base: u64, e: &Envelope) {
        let plain = serde_json::to_vec(e).unwrap();
        let ct = self.key.encrypt_item(id, base + 1, self.ws, &plain);
        push(
            s,
            at,
            vec![json!({"id": id, "base_version": base, "version": base + 1,
                       "deleted": e.deleted, "ciphertext": b64(&ct),
                       "workspace": self.ws, "seal": "workspace"})],
        );
    }

    /// Deletes the record `id`, now at version `base`.
    pub fn delete(&self, s: &Server, at: &str, id: Uuid, base: u64, kind: &str) {
        let mut e = env(self.ws, kind, json!(null));
        (e.deleted, e.payload) = (true, None);
        self.put_over(s, at, id, base, &e);
    }

    /// Files a snippet; returns its id.
    pub fn snippet(&self, s: &Server, at: &str, name: &str, body: &str) -> Uuid {
        let one = snippet(self.ws, name, body);
        self.put(s, at, one.id.0, &env(self.ws, "snippet", &one));
        one.id.0
    }

    pub fn put_host(&self, s: &Server, at: &str, h: &Host) -> Uuid {
        self.put(s, at, h.id.0, &env(self.ws, "host", h));
        h.id.0
    }

    /// Trusts a host key; returns the record's id.
    pub fn trust(&self, s: &Server, at: &str, port: u16, fingerprint: &str) -> Uuid {
        let id = Uuid::new_v4();
        let e = env(self.ws, "known_host", known(port, fingerprint));
        self.put(s, at, id, &e);
        id
    }

    /// A Telnet host on 127.0.0.1.
    pub fn telnet(&self, s: &Server, at: &str, port: u16) -> Uuid {
        let h = host(self.ws, "switch", Protocol::Telnet, "127.0.0.1", port);
        self.put_host(s, at, &h)
    }

    /// A PowerShell host on 127.0.0.1, reached through `jump` if any.
    pub fn windows(&self, s: &Server, at: &str, port: u16, jump: Option<Uuid>) -> Uuid {
        let cred = login(self.ws, "CORP\\admin", "pw-made-up-2");
        self.put(s, at, cred.id.0, &env(self.ws, "credential", &cred));
        let mut h = host(self.ws, "win-01", Protocol::WinRm, "127.0.0.1", port);
        h.settings.credential = CredentialChoice::Saved(cred.id);
        h.settings.jump_host = Inheritable::Value(jump.map(HostId));
        self.put_host(s, at, &h)
    }

    /// Trusts a certificate.
    pub fn trust_certificate(&self, s: &Server, at: &str, port: u16, fingerprint: &str) {
        let mut k = known(port, fingerprint);
        k.algorithm = "x509-sha256".into();
        self.put(s, at, Uuid::new_v4(), &env(self.ws, "known_host", k));
    }

    /// An SSH host on 127.0.0.1 that signs in as [`ssh_host::USER`].
    pub fn ssh(&self, s: &Server, at: &str, port: u16) -> Uuid {
        self.ssh_as(s, at, port, &ops_login(self.ws))
    }

    pub fn ssh_as(&self, s: &Server, at: &str, port: u16, cred: &Credential) -> Uuid {
        self.put(s, at, cred.id.0, &env(self.ws, "credential", cred));
        let mut h = host(self.ws, "web", Protocol::Ssh, "127.0.0.1", port);
        h.settings.credential = CredentialChoice::Saved(cred.id);
        self.put_host(s, at, &h)
    }
}

pub fn push(s: &Server, at: &str, items: Vec<Value>) {
    let (st, v) = s.post_auth("/v1/sync/items", at, &json!({ "items": items }));
    assert_eq!(st, 200, "{v}");
    for r in v["results"].as_array().unwrap() {
        assert_eq!(r["status"], "accepted", "{v}");
    }
}
