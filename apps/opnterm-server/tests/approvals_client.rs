// SPDX-License-Identifier: AGPL-3.0-or-later
//! Approvals (#110) from the apps' side: `opnterm_sync::approvals` against
//! the real server. A user asks, an admin opens the sealed details and
//! approves; a personal rule is approved from the asker's other device.
mod common;

use common::*;
use opnterm_core::approvals::Details;
use opnterm_core::ids::HostId;
use opnterm_proto::approvals::{ActionKind, Approvers, DEFAULT_WAIT, Rule, Scope, State};
use opnterm_sync::approvals::{self, ApprovalsInbox, Ask};
use opnterm_sync::*;
use uuid::Uuid;

type Client = ServerClient<HttpTransport>;

const PW: &str = "a long master password for the approvals test";

fn connect(s: &Server) -> Client {
    let addr = ServerAddress::parse(&s.base).unwrap();
    ServerClient::new(HttpTransport::new(&addr, false).unwrap()).with_kdf_floor(client_kdf())
}

fn signed_in(o: SignInOutcome) -> SignedIn {
    match o {
        SignInOutcome::SignedIn(s) => s,
        other => panic!("expected a session, got {other:?}"),
    }
}

fn rule(owner: Option<Uuid>, approvers: Approvers) -> Rule {
    Rule {
        id: Uuid::new_v4(),
        name: "Prod snippets".into(),
        on: true,
        order: 0,
        owner,
        kinds: vec![ActionKind::Snippet],
        risky_only: false,
        scope: Scope::Tag { tag: "prod".into() },
        applies_to: vec![],
        approvers,
        count: 1,
        self_ok: owner.is_some(),
        other_device: owner.is_some(),
        wait_secs: DEFAULT_WAIT,
    }
}

fn details(host: HostId) -> Details {
    Details {
        kind: ActionKind::Snippet,
        host: Some(host),
        host_name: "db-1".into(),
        title: "Run snippet Rotate logs".into(),
        detail: "Bash".into(),
        text: Some("sudo logrotate -f /etc/logrotate.conf".into()),
        again: None,
        device: "PC".into(),
        workspace: None,
    }
}

#[test]
fn an_admin_opens_and_approves_a_request_and_a_phone_approves_its_own() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        // The admin, and a coworker invited by them.
        let link = format!("http://localhost/setup/{}", s.setup_token.clone().unwrap());
        let token = parse_join_token(&link, false).unwrap();
        let ca = connect(&s);
        check_server(&ca).await.unwrap();
        let out = create_account_with(&ca, "admin@example.com", PW, "Laptop", token, client_kdf())
            .await
            .unwrap();
        let admin = signed_in(out.next);
        let ash = SharedSession::new(admin.session.clone());
        let invite = admin_create_invite(&ca, &ash).await.unwrap();
        let token = parse_join_token(&invite.url, false).unwrap();
        let cu = connect(&s);
        let out = create_account_with(&cu, "coworker@example.com", PW, "PC", token, client_kdf())
            .await
            .unwrap();
        let user = signed_in(out.next);
        let ush = SharedSession::new(user.session.clone());

        // Nobody has an identity yet: asking is refused before anything is sent.
        let server_rule = approvals::save_rule(
            &ca,
            &ash,
            &rule(
                None,
                Approvers {
                    admins: true,
                    people: vec![],
                },
            ),
        )
        .await
        .unwrap();
        let host = HostId(Uuid::new_v4());
        let d = details(host);
        fn ask<'a>(r: &'a Rule, host: HostId, d: &'a Details) -> Ask<'a> {
            Ask {
                rule: r,
                kind: ActionKind::Snippet,
                risky: true,
                host: Some(host),
                details: d,
            }
        }
        let mut pins = approvals::KeyPins::default();
        let listed = approvals::rules(&cu, &ush).await.unwrap();
        let held = listed
            .rules
            .iter()
            .find(|r| r.id == server_rule.id)
            .expect("the coworker sees the server rule")
            .clone();
        assert!(!listed.admin);
        let err = approvals::ask(&cu, &ush, &user.vault, &pins, ask(&held, host, &d))
            .await
            .unwrap_err();
        assert_eq!(err, SyncError::NobodyCanApprove);

        // Both make their identities (an app does this when it signs in).
        let admin_id = approvals::ensure_identity(&ca, &ash, &admin.vault)
            .await
            .unwrap();
        let user_id = approvals::ensure_identity(&cu, &ush, &user.vault)
            .await
            .unwrap();
        // Asking again returns the same identity.
        let again = approvals::ensure_identity(&ca, &ash, &admin.vault)
            .await
            .unwrap();
        assert_eq!(again.public(), admin_id.public());

        // The admin's first read shows nothing; the coworker asks.
        let mut admin_inbox = ApprovalsInbox::default();
        let first = approvals::read_requests(&ca, &ash, admin_inbox.after())
            .await
            .unwrap();
        let admin_uid = admin.session.user.id;
        let _ = admin_inbox.take(first, admin_uid);
        let asked = approvals::ask(&cu, &ush, &user.vault, &pins, ask(&held, host, &d))
            .await
            .unwrap();
        // The admin's key was seen for the first time: pinned now.
        assert_eq!(asked.new_pins.len(), 1);
        assert_eq!(
            approvals::fingerprint(&asked.new_pins[0].1.key.as_bytes().try_into().unwrap()),
            approvals::my_fingerprint(&admin_id)
        );
        pins.add_new(asked.new_pins);
        let req = asked.request;
        assert_eq!(req.state, State::Waiting);

        // The coworker opens their own request with the account key.
        let mine = approvals::open(&req, &user.vault, Some(&user_id)).unwrap();
        assert_eq!(mine, d);

        // The admin sees it once, opens the full snippet text, and approves.
        let new = approvals::read_requests(&ca, &ash, admin_inbox.after())
            .await
            .unwrap();
        let fresh = admin_inbox.take(new, admin_uid);
        assert_eq!(fresh.to_vote.len(), 1, "{fresh:?}");
        let theirs = admin_inbox.get(req.id).unwrap().clone();
        assert!(theirs.can_vote && theirs.own.is_none());
        let opened = approvals::open(&theirs, &admin.vault, Some(&admin_id)).unwrap();
        assert_eq!(
            opened.text.as_deref(),
            Some("sudo logrotate -f /etc/logrotate.conf")
        );
        // Not with the wrong identity.
        assert!(approvals::open(&theirs, &admin.vault, Some(&user_id)).is_err());
        let voted = approvals::vote(&ca, &ash, req.id, true, Some(" ok ".into()))
            .await
            .unwrap();
        assert_eq!(voted.state, State::Approved);
        assert_eq!(voted.votes[0].reason.as_deref(), Some("ok"));

        // The coworker sees it approved, runs it and says how it went.
        let mut user_inbox = ApprovalsInbox::default();
        let all = approvals::read_requests(&cu, &ush, user_inbox.after())
            .await
            .unwrap();
        let user_uid = user.session.user.id;
        let _ = user_inbox.take(all, user_uid);
        assert_eq!(user_inbox.approved_mine(user_uid).count(), 1);
        let ended = approvals::done(&cu, &ush, req.id, true).await.unwrap();
        assert_eq!(ended.state, State::Done);

        // A personal rule: approve on the phone what the PC asked.
        let me = Some(user_uid);
        let personal = approvals::save_rule(
            &cu,
            &ush,
            &rule(
                me,
                Approvers {
                    admins: false,
                    people: vec![user_uid],
                },
            ),
        )
        .await
        .unwrap();
        let req = approvals::ask(&cu, &ush, &user.vault, &pins, ask(&personal, host, &d))
            .await
            .unwrap()
            .request;
        // Not from the PC that asked.
        assert!(
            approvals::vote(&cu, &ush, req.id, true, None)
                .await
                .is_err()
        );
        let cp = connect(&s);
        let phone = signed_in(
            sign_in(&cp, "coworker@example.com", PW, "Phone")
                .await
                .unwrap(),
        );
        let psh = SharedSession::new(phone.session.clone());
        let listed = approvals::requests(&cp, &psh, None).await.unwrap();
        let on_phone = listed.requests.iter().find(|r| r.id == req.id).unwrap();
        assert!(on_phone.can_vote && !on_phone.from_here);
        let opened = approvals::open(on_phone, &phone.vault, None).unwrap();
        assert_eq!(opened, d);
        let voted = approvals::vote(&cp, &psh, req.id, true, None)
            .await
            .unwrap();
        assert_eq!(voted.state, State::Approved);
    });
}
