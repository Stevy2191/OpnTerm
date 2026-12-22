// SPDX-License-Identifier: AGPL-3.0-or-later
//! Sync end to end: the real server binary and app devices (`AppData` over
//! their own stores) running the app's round steps over HTTP.
mod common;

use common::*;
use opnterm_core::export::Selection;
use opnterm_core::ids::*;
use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_core::repo::{KnownHostEntry, WorkspaceRepo};
use opnterm_core::secret::Secret;
use opnterm_core::server_session::ServerSessionRecord;
use opnterm_core::store::Store;
use opnterm_state::{AppData, RemoteWorkspace};
use opnterm_sync::testing::{Recorded, Recording, assert_nothing_secret};
use opnterm_sync::*;
use opnterm_vault::test_util::{account_key_bytes, recovery_key_bytes};

type Client = ServerClient<Recording<HttpTransport>>;

const PW: &str = "a long master password for the sync e2e test";
const EMAIL: &str = "admin@example.com";

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn connect(base: &str) -> Client {
    let addr = ServerAddress::parse(base).unwrap();
    ServerClient::new(Recording::new(HttpTransport::new(&addr, false).unwrap()))
        .with_kdf_floor(client_kdf())
}

fn signed_in(o: SignInOutcome) -> SignedIn {
    match o {
        SignInOutcome::SignedIn(s) => s,
        other => panic!("expected a session, got {other:?}"),
    }
}

/// One computer: its own store, signed in to one account.
struct Device {
    data: AppData,
    shared: SharedSession,
    account: AccountId,
    requests: Vec<Recorded>,
}

fn record(s: &Session, device: &str) -> ServerSessionRecord {
    ServerSessionRecord {
        email: s.user.email.clone(),
        user_id: s.user.id,
        refresh_token: s.refresh_token.clone(),
        device_name: device.into(),
        sessions_key: None,
    }
}

impl Device {
    /// Signed in as a 3.2 app does: a new account row with an empty
    /// workspace named after the email.
    fn from(base: &str, me: SignedIn, device: &str) -> Device {
        let mut data = AppData::new(Store::open_in_memory().unwrap()).unwrap();
        let rec = record(&me.session, device);
        data.add_server_workspace(&rec.email, base, me.vault, me.header, &rec)
            .unwrap();
        Device {
            data,
            account: AccountId(me.session.user.id),
            shared: SharedSession::new(me.session),
            requests: Vec::new(),
        }
    }

    fn ws(&self) -> Vec<WorkspaceId> {
        self.data.workspaces_of(self.account)
    }

    fn only_ws(&self) -> WorkspaceId {
        let w = self.ws();
        assert_eq!(w.len(), 1, "{w:?}");
        w[0]
    }

    /// One round, as the app's task runs it.
    async fn sync(&mut self, base: &str) -> Result<RoundReport, SyncError> {
        let client = connect(base);
        let a = self.account;
        let mut round = Round::new();
        let mut hooked = false;
        let r: Result<(), SyncError> = async {
            loop {
                if !hooked && round.pull_done() {
                    hooked = true;
                    let infos = round.report().workspace_infos.clone();
                    self.data.sync_pull_done(a, &infos).unwrap();
                }
                let req = {
                    let (mut st, v) = self.data.account_store(a).ok_or(SyncError::SignedOut)?;
                    round.next(&mut st, v)?
                };
                let Some(req) = req else { break };
                let resp = match req {
                    NetRequest::Pull { since } => {
                        NetResponse::Pull(pull_items(&client, &self.shared, since).await?)
                    }
                    NetRequest::Push(p) => {
                        NetResponse::Push(push_items(&client, &self.shared, &p).await?)
                    }
                };
                let (mut st, v) = self.data.account_store(a).ok_or(SyncError::SignedOut)?;
                round.handle(&mut st, v, resp)?;
            }
            Ok(())
        }
        .await;
        self.requests.extend(client.transport().requests());
        r?;
        for ws in self.data.deleted_workspaces(a).unwrap() {
            hub_move::delete_workspace(&client, &self.shared, ws.0).await?;
        }
        let report = round.into_report();
        self.data.sync_round_done(a, &report.changed, &[]).unwrap();
        Ok(report)
    }

    /// The move before a round, as the app runs it (the person agrees).
    async fn hand_over(&mut self, base: &str) -> bool {
        use opnterm_sync::hub_move::*;
        let client = connect(base);
        let mut m = Move::new(self.data.move_input(self.account).unwrap());
        let report = loop {
            let state = {
                let (_, v) = self.data.account_store(self.account).unwrap();
                m.next(v).unwrap()
            };
            match state {
                MoveState::Send(r) => {
                    let net = HubNet {
                        client: &client,
                        shared: &self.shared,
                    };
                    let resp = net.send(r).await.unwrap();
                    let (_, v) = self.data.account_store(self.account).unwrap();
                    m.handle(v, resp).unwrap();
                }
                MoveState::NeedsConfirm { .. } => m.confirm(true),
                MoveState::Finished(r) => break r,
            }
        };
        self.requests.extend(client.transport().requests());
        let moved = report.moved;
        self.data.finish_move(self.account, report).unwrap();
        moved
    }

    fn hosts(&self, ws: WorkspaceId) -> Vec<Host> {
        let mut h = self.data.snapshot(ws).unwrap().hosts.clone();
        h.sort_by(|a, b| a.name.cmp(&b.name));
        h
    }
}

async fn first_admin(s: &Server) -> (SignedIn, opnterm_vault::RecoveryKey) {
    let c = connect(&s.base);
    let tok = JoinToken::Setup(s.setup_token.clone().unwrap());
    let out = create_account_with(&c, EMAIL, PW, "Mac A", Some(tok), client_kdf())
        .await
        .unwrap();
    (signed_in(out.next), out.recovery)
}

async fn sign_in_again(base: &str, email: &str, device: &str) -> SignedIn {
    signed_in(sign_in(&connect(base), email, PW, device).await.unwrap())
}

fn host(ws: WorkspaceId, name: &str, address: &str) -> Host {
    Host {
        id: HostId::new(),
        workspace: ws,
        folder: None,
        name: name.into(),
        protocol: Protocol::Ssh,
        address: address.into(),
        port: None,
        order_key: OrderKey::first(),
        settings: HostSettings::default(),
    }
}

/// Plaintext of everything `fill` saves that must never leave the device.
const WORDS: [&str; 9] = [
    "datacenter-north-folder",
    "core-router-primary",
    "router.internal.example.net",
    "administrator-on-router",
    "hunter2-hunter2-router-password",
    "deploy-automation-user",
    "-----BEGIN OPENSSH PRIVATE KEY-----abcdefSECRETKEY",
    "show ip interface brief detail",
    "SHA256:fingerprintfingerprintfingerprint",
];

/// One of everything that syncs, secrets included.
fn fill(d: &mut AppData, ws: WorkspaceId) {
    let folder = Folder {
        id: FolderId::new(),
        workspace: ws,
        parent: None,
        name: WORDS[0].into(),
        sort_mode: SortMode::Custom,
        order_key: OrderKey::first(),
        defaults: HostSettings::default(),
    };
    d.save_folder(&folder).unwrap();
    let mut h = host(ws, WORDS[1], WORDS[2]);
    h.folder = Some(folder.id);
    h.settings.credential = CredentialChoice::Own(Box::new(Credential {
        notes: String::new(),
        id: CredentialId::new(),
        workspace: ws,
        name: "router-login".into(),
        username: WORDS[3].into(),
        domain: None,
        kind: CredentialKind::VaultPassword {
            password: Secret::from(WORDS[4]),
        },
    }));
    d.save_host(&h).unwrap();
    d.save_credential(&Credential {
        notes: String::new(),
        id: CredentialId::new(),
        workspace: ws,
        name: "deploy key".into(),
        username: WORDS[5].into(),
        domain: None,
        kind: CredentialKind::VaultKey {
            private_key: Secret::from(WORDS[6]),
            passphrase: None,
        },
    })
    .unwrap();
    d.save_snippet(&Snippet {
        save_output: false,
        hosts: Vec::new(),
        id: SnippetId::new(),
        workspace: ws,
        name: "interfaces".into(),
        body: WORDS[7].into(),
        profile: None,
        order_key: OrderKey::first(),
        folder: String::new(),
    })
    .unwrap();
    d.save_known_host(
        ws,
        &KnownHostEntry {
            host: WORDS[2].into(),
            port: 22,
            algorithm: "ssh-ed25519".into(),
            fingerprint_sha256: WORDS[8].into(),
        },
    )
    .unwrap();
    d.save_workspace_defaults(
        ws,
        &HostSettings {
            keepalive_secs: Inheritable::Value(45),
            ..Default::default()
        },
    )
    .unwrap();
}

#[test]
fn a_pushes_b_pulls_everything_and_nothing_secret_leaves() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(async {
        let (me, rk) = first_admin(&s).await;
        let account_key = account_key_bytes(&me.vault).to_vec();
        let mut a = Device::from(&s.base, me, "Mac A");
        let wa = a.only_ws();
        fill(&mut a.data, wa);
        let r = a.sync(&s.base).await.unwrap();
        assert_eq!(r.pushed, 7, "six records and the workspace name");

        let mut b = Device::from(
            &s.base,
            sign_in_again(&s.base, EMAIL, "Mac B").await,
            "Mac B",
        );
        let empty = b.only_ws();
        b.sync(&s.base).await.unwrap();
        // B dropped its empty workspace for A's.
        assert_eq!(b.only_ws(), wa);
        assert!(b.data.workspace(empty).is_none());
        assert_eq!(b.data.snapshot(wa), a.data.snapshot(wa));
        assert_eq!(
            b.data.workspace(wa).unwrap().defaults,
            a.data.workspace(wa).unwrap().defaults
        );
        assert_eq!(b.data.workspace(wa).unwrap().name, EMAIL);

        // Nothing secret in any request of either device.
        let mut secrets: Vec<(String, Vec<u8>)> = vec![
            ("password".into(), PW.as_bytes().to_vec()),
            ("account key".into(), account_key),
            ("recovery key".into(), recovery_key_bytes(&rk).to_vec()),
            ("recovery key text".into(), rk.to_display().into_bytes()),
        ];
        for w in WORDS {
            secrets.push((w.into(), w.as_bytes().to_vec()));
        }
        let store = a.data.store();
        let vault = a.data.account_vault(a.account).unwrap();
        for h in a.data.snapshot(wa).unwrap().hosts.iter() {
            let rec = store.sync_record(vault, wa, h.id.0).unwrap().unwrap();
            secrets.push((format!("host {} json", h.name), rec.payload));
        }
        let all: Vec<Recorded> = a.requests.iter().chain(&b.requests).cloned().collect();
        let refs: Vec<(&str, Vec<u8>)> = secrets
            .iter()
            .map(|(n, b)| (n.as_str(), b.clone()))
            .collect();
        assert_nothing_secret(&all, &refs);
        for r in &all {
            let body = r.body.as_ref().map(|b| b.to_string()).unwrap_or_default();
            for w in [
                "known_host",
                "snippet",
                "workspace_info",
                "\"host\"",
                "address",
            ] {
                assert!(!body.contains(w), "{w} in {}", r.path);
            }
        }
    });
}

#[test]
fn offline_edits_merge() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(async {
        let (me, _) = first_admin(&s).await;
        let mut a = Device::from(&s.base, me, "Mac A");
        let ws = a.only_ws();
        let mut h = host(ws, "web", "10.0.0.1");
        a.data.save_host(&h).unwrap();
        a.sync(&s.base).await.unwrap();
        let mut b = Device::from(
            &s.base,
            sign_in_again(&s.base, EMAIL, "Mac B").await,
            "Mac B",
        );
        b.sync(&s.base).await.unwrap();

        // Different fields of one host, both offline.
        let mut ha = h.clone();
        ha.address = "10.0.0.2".into();
        a.data.save_host(&ha).unwrap();
        let mut hb = h.clone();
        hb.name = "web-renamed".into();
        b.data.save_host(&hb).unwrap();
        a.sync(&s.base).await.unwrap();
        b.sync(&s.base).await.unwrap();
        a.sync(&s.base).await.unwrap();
        for d in [&a, &b] {
            let got = &d.hosts(ws)[0];
            assert_eq!(
                (got.name.as_str(), got.address.as_str()),
                ("web-renamed", "10.0.0.2")
            );
            assert!(d.data.conflicts(ws).unwrap().is_empty());
        }

        // The same field: the later edit wins, the device that found the
        // clash keeps the other one as a notice.
        h = a.hosts(ws)[0].clone();
        h.name = "from-a".into();
        a.data.save_host(&h).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(5));
        let mut hb = h.clone();
        hb.name = "from-b".into();
        b.data.save_host(&hb).unwrap();
        a.sync(&s.base).await.unwrap();
        let r = b.sync(&s.base).await.unwrap();
        assert_eq!(r.conflicts, 1);
        a.sync(&s.base).await.unwrap();
        assert_eq!(a.hosts(ws)[0].name, "from-b");
        assert_eq!(b.hosts(ws)[0].name, "from-b");
        let notices = b.data.conflicts(ws).unwrap();
        assert_eq!(notices.len(), 1);
        assert_eq!(notices[0].1.label, "from-a");
        // Restore brings the lost name back, and it syncs.
        b.data.restore_conflict(ws, notices[0].0).unwrap();
        assert!(b.data.conflicts(ws).unwrap().is_empty());
        b.sync(&s.base).await.unwrap();
        a.sync(&s.base).await.unwrap();
        assert_eq!(a.hosts(ws)[0].name, "from-a");
        assert_eq!(a.hosts(ws)[0].address, "10.0.0.2");
    });
}

#[test]
fn delete_on_b_reaches_a() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(async {
        let (me, _) = first_admin(&s).await;
        let mut a = Device::from(&s.base, me, "Mac A");
        let ws = a.only_ws();
        let h = host(ws, "web", "10.0.0.1");
        a.data.save_host(&h).unwrap();
        a.data.save_host(&host(ws, "db", "10.0.0.2")).unwrap();
        a.sync(&s.base).await.unwrap();
        let mut b = Device::from(
            &s.base,
            sign_in_again(&s.base, EMAIL, "Mac B").await,
            "Mac B",
        );
        b.sync(&s.base).await.unwrap();
        b.data.delete(ws, h.id.0).unwrap();
        b.sync(&s.base).await.unwrap();
        a.sync(&s.base).await.unwrap();
        let names: Vec<String> = a.hosts(ws).into_iter().map(|h| h.name).collect();
        assert_eq!(names, ["db"]);
    });
}

/// A server workspace as 3.1 left it: sign-in kept as a record of the
/// workspace, no account row.
fn store_3_1(base: &str, me: &SignedIn, device: &str, hosts: &[&str]) -> (AppData, WorkspaceId) {
    let store = Store::open_in_memory().unwrap();
    let ws = WorkspaceId::new();
    store
        .create_workspace(
            &Workspace {
                id: ws,
                name: EMAIL.into(),
                kind: WorkspaceKind::Server { url: base.into() },
                defaults: HostSettings::default(),
            },
            &me.header,
        )
        .unwrap();
    let repo = WorkspaceRepo {
        store: &store,
        vault: &me.vault,
        workspace: ws,
    };
    repo.save_server_session(&record(&me.session, device))
        .unwrap();
    for h in hosts {
        repo.save_host(&host(ws, h, "10.0.0.1")).unwrap();
    }
    (AppData::new(store).unwrap(), ws)
}

#[test]
fn upgrade_from_3_1() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(async {
        let (me_a, _) = first_admin(&s).await;
        let me_b = sign_in_again(&s.base, EMAIL, "Mac B").await;
        // Computer A has hosts, computer B an empty workspace.
        let (mut da, wa) = store_3_1(&s.base, &me_a, "Mac A", &["nas", "router"]);
        let (mut db, wb) = store_3_1(&s.base, &me_b, "Mac B", &[]);
        da.unlock_with(wa, me_a.header.unlock(PW).unwrap()).unwrap();
        db.unlock_with(wb, me_b.header.unlock(PW).unwrap()).unwrap();
        let account = AccountId(me_a.session.user.id);
        assert_eq!(da.account_of(wa), Some(account));
        assert_eq!(db.account_of(wb), Some(account));
        let mut a = Device {
            data: da,
            shared: SharedSession::new(me_a.session),
            account,
            requests: Vec::new(),
        };
        let mut b = Device {
            data: db,
            shared: SharedSession::new(me_b.session),
            account,
            requests: Vec::new(),
        };
        a.sync(&s.base).await.unwrap();
        b.sync(&s.base).await.unwrap();
        a.sync(&s.base).await.unwrap();
        // Exactly one workspace on each, with A's hosts.
        assert_eq!(a.ws(), vec![wa]);
        assert_eq!(b.ws(), vec![wa]);
        let names: Vec<String> = b.hosts(wa).into_iter().map(|h| h.name).collect();
        assert_eq!(names, ["nas", "router"]);
        assert_eq!(a.hosts(wa), b.hosts(wa));
    });
}

#[test]
fn copy_from_local_then_sync() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(async {
        let (me, _) = first_admin(&s).await;
        let mut a = Device::from(&s.base, me, "Mac A");
        let ws = a.only_ws();
        let (local, _) = a
            .data
            .create_workspace("Local", WorkspaceKind::Local, "local pw", client_kdf())
            .unwrap();
        fill(&mut a.data, local);
        let before = a.data.snapshot(local).cloned();
        let preview = a
            .data
            .copy_from_local(local, ws, &Selection::default())
            .unwrap();
        assert_eq!(
            (preview.folders, preview.hosts, preview.snippets),
            (1, 1, 1)
        );
        assert_eq!(
            a.data.snapshot(local).cloned(),
            before,
            "Local is left as is"
        );
        let copied = a.hosts(ws);
        assert_eq!(copied.len(), 1);
        // Copying again (or from a second device with the same hosts) keeps
        // the host already there: no second "(imported)" copy.
        let again = a
            .data
            .copy_from_local(local, ws, &Selection::default())
            .unwrap();
        assert_eq!(again.conflicts.len(), 1);
        let hosts = a.hosts(ws);
        assert_eq!(hosts.len(), 1, "{hosts:?}");
        assert!(!hosts[0].name.contains("(imported)"));
        assert_ne!(
            copied[0].id,
            before.as_ref().unwrap().hosts[0].id,
            "new ids"
        );
        a.sync(&s.base).await.unwrap();

        let mut b = Device::from(
            &s.base,
            sign_in_again(&s.base, EMAIL, "Mac B").await,
            "Mac B",
        );
        b.sync(&s.base).await.unwrap();
        assert_eq!(b.hosts(ws), a.hosts(ws));
        let CredentialChoice::Own(c) = &b.hosts(ws)[0].settings.credential else {
            panic!("the host's own credential came along")
        };
        assert!(matches!(
            &c.kind,
            CredentialKind::VaultPassword { password } if password.expose() == WORDS[4]
        ));
        assert_eq!(b.data.snapshot(ws).unwrap().known_hosts.len(), 1);
        // Copying into a Local workspace, or from a server one, is refused.
        assert!(
            a.data
                .copy_from_local(ws, local, &Selection::default())
                .is_err()
        );
    });
}

#[test]
fn second_account_sees_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(async {
        let (me, _) = first_admin(&s).await;
        let admin_session = SharedSession::new(me.session.clone());
        let mut a = Device::from(&s.base, me, "Mac A");
        let ws = a.only_ws();
        a.data
            .save_host(&host(ws, "secret-host", "10.9.9.9"))
            .unwrap();
        a.sync(&s.base).await.unwrap();

        let invite = admin_create_invite(&connect(&s.base), &admin_session)
            .await
            .unwrap();
        let token = parse_join_token(&invite.url, false).unwrap();
        let out = create_account_with(
            &connect(&s.base),
            "coworker@example.com",
            PW,
            "PC",
            token,
            client_kdf(),
        )
        .await
        .unwrap();
        let mut w = Device::from(&s.base, signed_in(out.next), "PC");
        let r = w.sync(&s.base).await.unwrap();
        assert_eq!(r.pulled, 0);
        let mine = w.only_ws();
        assert!(w.hosts(mine).is_empty());
        assert_ne!(mine, ws);
    });
}

#[test]
fn server_down_everything_works_then_catches_up() {
    let dir = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let s = Server::start(dir.path(), &secret);
    let rt = runtime();
    let (mut a, mut b, ws, header) = rt.block_on(async {
        let (me, _) = first_admin(&s).await;
        let mut a = Device::from(&s.base, me, "Mac A");
        let ws = a.only_ws();
        a.data.save_host(&host(ws, "web", "10.0.0.1")).unwrap();
        a.sync(&s.base).await.unwrap();
        let me_b = sign_in_again(&s.base, EMAIL, "Mac B").await;
        let header = me_b.header.clone();
        let mut b = Device::from(&s.base, me_b, "Mac B");
        b.sync(&s.base).await.unwrap();
        (a, b, ws, header)
    });
    let old_base = s.base.clone();
    s.stop();

    // B locks, unlocks from the cached header, reads, adds and edits.
    b.data.lock_all();
    b.data.unlock_with(ws, header.unlock(PW).unwrap()).unwrap();
    assert_eq!(b.hosts(ws).len(), 1);
    let mut web = b.hosts(ws)[0].clone();
    web.address = "10.0.0.5".into();
    b.data.save_host(&web).unwrap();
    b.data.save_host(&host(ws, "db", "10.0.0.6")).unwrap();
    let err = rt.block_on(b.sync(&old_base)).unwrap_err();
    assert!(matches!(err, SyncError::Network(_)), "{err:?}");
    assert_eq!(b.hosts(ws).len(), 2);
    assert_eq!(
        b.data
            .store()
            .dirty_records(b.data.account_vault(b.account).unwrap(), &[ws],)
            .unwrap()
            .len(),
        2,
        "both changes wait"
    );

    // The server is back (on a new port): both catch up.
    let s = Server::start(dir.path(), &secret);
    rt.block_on(async {
        b.sync(&s.base).await.unwrap();
        a.sync(&s.base).await.unwrap();
    });
    assert_eq!(a.hosts(ws), b.hosts(ws));
    let names: Vec<(String, String)> = a
        .hosts(ws)
        .into_iter()
        .map(|h| (h.name, h.address))
        .collect();
    assert_eq!(
        names,
        [
            ("db".into(), "10.0.0.6".into()),
            ("web".into(), "10.0.0.5".into())
        ]
    );
}

#[test]
fn new_device_gets_all_workspaces() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(async {
        let (me, _) = first_admin(&s).await;
        let mut a = Device::from(&s.base, me, "Mac A");
        let home = a.only_ws();
        a.data.save_host(&host(home, "nas", "10.0.0.1")).unwrap();
        // A second workspace of the account on A.
        let work = WorkspaceId::new();
        a.data
            .adopt_remote_workspaces(
                a.account,
                &[RemoteWorkspace {
                    id: work,
                    name: "Work".into(),
                }],
            )
            .unwrap();
        a.data.save_host(&host(work, "jira", "10.1.0.1")).unwrap();
        a.sync(&s.base).await.unwrap();

        let mut c = Device::from(
            &s.base,
            sign_in_again(&s.base, EMAIL, "Mac C").await,
            "Mac C",
        );
        c.sync(&s.base).await.unwrap();
        let mut got: Vec<(String, String)> = c
            .ws()
            .into_iter()
            .map(|w| {
                (
                    c.data.workspace(w).unwrap().name.clone(),
                    c.hosts(w)[0].name.clone(),
                )
            })
            .collect();
        got.sort();
        assert_eq!(
            got,
            [
                ("Work".to_string(), "jira".to_string()),
                (EMAIL.to_string(), "nas".to_string())
            ]
        );
    });
}

#[test]
fn create_rename_and_delete_a_workspace_reach_every_device() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(async {
        let (me, _) = first_admin(&s).await;
        let mut a = Device::from(&s.base, me, "Mac A");
        let home = a.only_ws();
        a.data.save_host(&host(home, "nas", "10.0.0.1")).unwrap();
        let work = a.data.create_server_workspace(a.account, "Work").unwrap();
        a.data.save_host(&host(work, "jira", "10.1.0.1")).unwrap();
        a.sync(&s.base).await.unwrap();
        let mut b = Device::from(
            &s.base,
            sign_in_again(&s.base, EMAIL, "Mac B").await,
            "Mac B",
        );
        b.sync(&s.base).await.unwrap();
        assert_eq!(b.data.workspace(work).unwrap().name, "Work");

        // Renamed on B, it is renamed on A.
        b.data.rename_workspace(work, "Office").unwrap();
        b.sync(&s.base).await.unwrap();
        a.sync(&s.base).await.unwrap();
        assert_eq!(a.data.workspace(work).unwrap().name, "Office");

        // Deleted on A, it is gone on B with everything in it.
        a.data.delete_workspace(work).unwrap();
        a.sync(&s.base).await.unwrap();
        b.sync(&s.base).await.unwrap();
        assert_eq!(a.ws(), vec![home]);
        assert_eq!(b.ws(), vec![home]);
        assert!(
            b.data
                .store()
                .workspaces()
                .unwrap()
                .iter()
                .all(|(w, _)| w.id != work)
        );
        assert_eq!(b.hosts(home)[0].name, "nas");
        // A new device never sees it.
        let mut c = Device::from(
            &s.base,
            sign_in_again(&s.base, EMAIL, "Mac C").await,
            "Mac C",
        );
        c.sync(&s.base).await.unwrap();
        assert_eq!(c.ws(), vec![home]);
    });
}

/// The web client (`opnterm-web-core`) edits through the same round as the
/// apps: its changes reach an app, an app's reach it, different fields
/// merge, a clash leaves a notice where it was found, and nothing secret
/// leaves the browser.
#[test]
fn web_and_app_edit_the_same_vault() {
    use opnterm_web_core::account::{SignInStep, start_sign_in};
    use opnterm_web_core::edit::Change;
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(async {
        let (me, _) = first_admin(&s).await;
        let mut app = Device::from(&s.base, me, "Mac A");
        let ws = app.only_ws();
        let h = host(ws, "web", "10.0.0.1");
        app.data.save_host(&h).unwrap();
        app.sync(&s.base).await.unwrap();

        let base = s.base.clone();
        let step = start_sign_in(
            &connect(&s.base),
            move || connect(&base),
            EMAIL,
            PW,
            &s.base,
        )
        .await
        .unwrap();
        let SignInStep::Done(mut web) = step else {
            panic!("expected to be signed in")
        };
        web.sync().await.unwrap();
        let wh = |w: &opnterm_web_core::account::WebAccount<_>| {
            w.view().workspace(ws).unwrap().host(h.id).unwrap().clone()
        };
        assert_eq!(wh(&web).address, "10.0.0.1");

        // The web renames and adds a host with a password of its own.
        web.change(
            Change::Host(Box::new(Host {
                name: "web-renamed".into(),
                ..wh(&web)
            })),
            10,
        )
        .unwrap();
        let mut added = host(ws, "added-in-browser", "10.0.0.9");
        added.settings.credential = CredentialChoice::Own(Box::new(Credential {
            notes: String::new(),
            id: CredentialId::new(),
            workspace: ws,
            name: String::new(),
            username: "browser-only-user-name".into(),
            domain: None,
            kind: CredentialKind::VaultPassword {
                password: Secret::from("browser-only-password-1234"),
            },
        }));
        web.change(Change::Host(Box::new(added.clone())), 10)
            .unwrap();
        assert_eq!(web.unsynced(), 2);
        let r = web.sync().await.unwrap();
        assert_eq!((r.pushed, web.unsynced()), (2, 0));
        app.sync(&s.base).await.unwrap();
        let names: Vec<String> = app.hosts(ws).into_iter().map(|h| h.name).collect();
        assert_eq!(names, ["added-in-browser", "web-renamed"]);

        // Different fields at once: the app moves the address, the web
        // sets a port. Both stay, on both.
        let mut ah = app.hosts(ws).into_iter().find(|x| x.id == h.id).unwrap();
        ah.address = "10.0.0.2".into();
        app.data.save_host(&ah).unwrap();
        web.change(
            Change::Host(Box::new(Host {
                port: Some(2222),
                ..wh(&web)
            })),
            20,
        )
        .unwrap();
        app.sync(&s.base).await.unwrap();
        let r = web.sync().await.unwrap();
        assert_eq!(r.conflicts, 0);
        app.sync(&s.base).await.unwrap();
        let got = app.hosts(ws).into_iter().find(|x| x.id == h.id).unwrap();
        assert_eq!((got.address.as_str(), got.port), ("10.0.0.2", Some(2222)));
        assert_eq!(
            (wh(&web).address.as_str(), wh(&web).port),
            ("10.0.0.2", Some(2222))
        );

        // The same field: the web finds the clash and keeps a notice;
        // Restore sends its copy back to the app.
        let mut ah = app.hosts(ws).into_iter().find(|x| x.id == h.id).unwrap();
        ah.name = "from-app".into();
        app.data.save_host(&ah).unwrap();
        app.sync(&s.base).await.unwrap();
        web.change(
            Change::Host(Box::new(Host {
                name: "from-web".into(),
                ..wh(&web)
            })),
            1,
        )
        .unwrap();
        let r = web.sync().await.unwrap();
        assert_eq!(r.conflicts, 1);
        assert_eq!(wh(&web).name, "from-app");
        let n = web.view().notices.clone();
        assert_eq!(n.len(), 1);
        assert_eq!(n[0].notice.label, "from-web");
        web.change(Change::Restore(n[0].id), 2).unwrap();
        web.sync().await.unwrap();
        app.sync(&s.base).await.unwrap();
        let got = app.hosts(ws).into_iter().find(|x| x.id == h.id).unwrap();
        assert_eq!(got.name, "from-web");

        // A delete in the browser reaches the app.
        web.change(Change::Delete(ws, added.id.0), 3).unwrap();
        web.sync().await.unwrap();
        app.sync(&s.base).await.unwrap();
        assert_eq!(app.hosts(ws).len(), 1);

        let sent = web.client().transport().requests();
        assert_nothing_secret(
            &sent,
            &[
                ("password", PW.as_bytes().to_vec()),
                ("host password", b"browser-only-password-1234".to_vec()),
                ("username", b"browser-only-user-name".to_vec()),
                ("host name", b"added-in-browser".to_vec()),
            ],
        );
    });
}

#[test]
fn the_look_and_imported_skins_reach_every_device_and_the_web() {
    use opnterm_core::look::{Look, SyncedSkin};
    use opnterm_web_core::account::{SignInStep, start_sign_in};
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(async {
        let (me, _) = first_admin(&s).await;
        let mut a = Device::from(&s.base, me, "Mac A");
        let ws = a.only_ws();
        let look = Look {
            theme: "system".into(),
            dark: "dracula".into(),
            accent: Some("#9b5de0".into()),
            terminal: Some("nord".into()),
            ..Look::default()
        };
        let skin = SyncedSkin {
            id: "mine".into(),
            skin_toml: "# a skin\n".into(),
            strings_toml: Some("[strings]\n".into()),
            summary: None,
        };
        a.data.save_account_look(a.account, &look).unwrap();
        assert!(a.data.save_account_skin(a.account, &skin).unwrap());
        a.sync(&s.base).await.unwrap();

        let mut b = Device::from(
            &s.base,
            sign_in_again(&s.base, EMAIL, "Mac B").await,
            "Mac B",
        );
        b.sync(&s.base).await.unwrap();
        assert_eq!(b.data.account_look(b.account).unwrap(), Some(look.clone()));
        assert_eq!(b.data.account_skins(b.account).unwrap(), vec![skin.clone()]);
        // Not a workspace on either device.
        assert_eq!(b.ws(), vec![ws]);
        assert_eq!(a.ws(), vec![ws]);

        // B changes it; A follows.
        let dark = Look {
            theme: "gruvbox-dark".into(),
            ..look.clone()
        };
        b.data.save_account_look(b.account, &dark).unwrap();
        b.sync(&s.base).await.unwrap();
        a.sync(&s.base).await.unwrap();
        assert_eq!(a.data.account_look(a.account).unwrap(), Some(dark.clone()));

        // The web page reads both, and lists only the real workspace.
        let base = s.base.clone();
        let step = start_sign_in(
            &connect(&s.base),
            move || connect(&base),
            EMAIL,
            PW,
            &s.base,
        )
        .await
        .unwrap();
        let SignInStep::Done(mut web) = step else {
            panic!("expected to be signed in")
        };
        web.sync().await.unwrap();
        assert_eq!(web.view().look, Some(dark));
        assert_eq!(web.view().skins, vec![skin]);
        assert_eq!(web.view().workspaces.len(), 1);
    });
}

/// Two devices of an account that is handed over (#131): a new one takes no
/// stray workspace along, edits and a new workspace reach the other, and a
/// deleted one leaves nothing on the server but its marker.
#[test]
fn devices_of_a_moved_account_stay_in_step() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(async {
        let (me, _) = first_admin(&s).await;
        let mut a = Device::from(&s.base, me, "Mac A");
        let home = a.only_ws();
        a.data.save_host(&host(home, "nas", "10.0.0.1")).unwrap();
        a.sync(&s.base).await.unwrap();
        assert!(a.hand_over(&s.base).await);
        a.sync(&s.base).await.unwrap();
        assert!(a.data.unregistered(a.account).unwrap().is_empty());

        let again = sign_in_again(&s.base, EMAIL, "Mac B").await;
        let mut b = Device::from(&s.base, again, "Mac B");
        assert!(b.hand_over(&s.base).await, "nothing to do");
        b.sync(&s.base).await.unwrap();
        assert_eq!(b.ws(), vec![home]);
        assert_eq!(b.hosts(home)[0].name, "nas");
        assert!(b.data.unregistered(b.account).unwrap().is_empty());

        // B makes a workspace: handed over before its records go.
        let work = b.data.create_server_workspace(b.account, "Work").unwrap();
        b.data.save_host(&host(work, "jira", "10.1.0.1")).unwrap();
        assert_eq!(b.data.unregistered(b.account).unwrap(), vec![work]);
        assert!(b.hand_over(&s.base).await);
        assert!(b.sync(&s.base).await.unwrap().rejected.is_empty());
        a.sync(&s.base).await.unwrap();
        assert_eq!(a.hosts(work)[0].name, "jira");
        assert!(a.data.unregistered(a.account).unwrap().is_empty());

        // Deleted on A.
        a.data.delete_workspace(work).unwrap();
        let r = a.sync(&s.base).await.unwrap();
        assert!(r.rejected.is_empty(), "{:?}", r.rejected);
        assert_eq!(a.ws(), vec![home]);
        b.sync(&s.base).await.unwrap();
        assert_eq!(b.ws(), vec![home]);
        // One handed over, then deleted before anything of it was pushed.
        let brief = b.data.create_server_workspace(b.account, "Brief").unwrap();
        assert!(b.hand_over(&s.base).await);
        b.data.delete_workspace(brief).unwrap();
        b.sync(&s.base).await.unwrap();
        let stored = b.data.store().workspaces().unwrap();
        assert!(stored.iter().all(|(w, _)| w.id != brief));
        let client = connect(&s.base);
        let l = opnterm_sync::hub_move::list_workspaces(&client, &a.shared)
            .await
            .unwrap();
        assert!(l.moved);
        assert_eq!(
            l.workspaces.iter().map(|w| w.id).collect::<Vec<_>>(),
            [home.0]
        );
    });
}
