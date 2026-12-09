// SPDX-License-Identifier: AGPL-3.0-or-later
//! Run history (#108) end to end: two devices of one account, the real
//! server, `opnterm_sync::history` and `opnterm_core::run_book`.
mod common;

use common::*;
use opnterm_core::run_book::AccountHistory;
use opnterm_core::run_history::{RunEntry, RunKind, RunTarget};
use opnterm_sync::testing::{Recording, assert_nothing_secret};
use opnterm_sync::*;

type Client = ServerClient<Recording<HttpTransport>>;

const PW: &str = "a long master password for the e2e test";

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap()
}

fn connect(s: &Server) -> Client {
    let addr = ServerAddress::parse(&s.base).unwrap();
    ServerClient::new(Recording::new(HttpTransport::new(&addr, false).unwrap()))
        .with_kdf_floor(client_kdf())
}

fn signed_in(o: SignInOutcome) -> SignedIn {
    match o {
        SignInOutcome::SignedIn(s) => s,
        other => panic!("expected a session, got {other:?}"),
    }
}

fn now_ms() -> i64 {
    now() * 1000
}

fn run(host: &str, at: i64, device: &str) -> RunEntry {
    let mut r = RunEntry::new(
        RunKind::Snippet,
        "Restart nginx on all",
        vec![RunTarget::new(None, host)],
        at,
    );
    r.device = device.into();
    r
}

/// Sends what `h` has queued and notes it.
async fn flush(c: &Client, shared: &SharedSession, me: &SignedIn, h: &mut AccountHistory) {
    let (sent, err) = history::send(c, shared, &me.vault, &h.outgoing()).await;
    assert!(err.is_none(), "{err:?}");
    h.sent(&sent);
}

async fn refresh(c: &Client, shared: &SharedSession, me: &SignedIn, h: &mut AccountHistory) {
    let page = history::read(c, shared, &me.vault, None, 100)
        .await
        .unwrap();
    assert_eq!(page.unreadable, 0);
    h.merge_newest(page.runs, page.more);
}

#[test]
fn two_devices_share_one_history() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(two_devices_share_one_history_with(&s, dir.path()));
}

const OUTPUT: &str = "secret-output-4242-xyz";
const HOST: &str = "web-host-alpha-01";

async fn two_devices_share_one_history_with(s: &Server, dir: &std::path::Path) {
    let link = format!("http://localhost/setup/{}", s.setup_token.clone().unwrap());
    let token = parse_join_token(&link, false).unwrap();
    let c1 = connect(s);
    check_server(&c1).await.unwrap();
    let out = create_account_with(&c1, "admin@example.com", PW, "Laptop", token, client_kdf())
        .await
        .unwrap();
    let laptop = signed_in(out.next);
    let sh1 = SharedSession::new(laptop.session.clone());
    let c2 = connect(s);
    check_server(&c2).await.unwrap();
    let phone = signed_in(
        sign_in(&c2, "admin@example.com", PW, "Phone")
            .await
            .unwrap(),
    );
    let sh2 = SharedSession::new(phone.session.clone());

    // The laptop starts a run (sent as running), then it ends.
    let mut h1 = AccountHistory::default();
    let mut r = run(HOST, now_ms() - 5_000, "Laptop");
    r.targets[0].start(r.started_ms);
    r.targets[0].append(&format!("{OUTPUT}\n"));
    h1.record(r.clone());
    flush(&c1, &sh1, &laptop, &mut h1).await;

    let mut h2 = AccountHistory::default();
    refresh(&c2, &sh2, &phone, &mut h2).await;
    assert_eq!(h2.runs.len(), 1);
    assert!(h2.runs[0].ended_ms.is_none());

    r.targets[0].exited(Some(0), r.started_ms + 2_000);
    r.finish_if_over(r.started_ms + 2_000);
    h1.record(r.clone());
    flush(&c1, &sh1, &laptop, &mut h1).await;
    refresh(&c2, &sh2, &phone, &mut h2).await;
    assert_eq!(h2.runs, vec![r.clone()]);

    // The phone runs one too; the laptop sees both, newest first.
    let p = run("db-1", now_ms() - 1_000, "Phone");
    h2.record(p.clone());
    flush(&c2, &sh2, &phone, &mut h2).await;
    refresh(&c1, &sh1, &laptop, &mut h1).await;
    assert_eq!(
        h1.runs.iter().map(|r| r.id).collect::<Vec<_>>(),
        vec![p.id, r.id]
    );

    // Pages: one at a time, then "Load more".
    let first = history::read(&c1, &sh1, &laptop.vault, None, 1)
        .await
        .unwrap();
    assert_eq!((first.runs.len(), first.more), (1, true));
    let mut paged = AccountHistory::default();
    paged.merge_newest(first.runs, first.more);
    let older = history::read(&c1, &sh1, &laptop.vault, paged.cursor(), 1)
        .await
        .unwrap();
    paged.merge_older(older.runs, older.more);
    assert_eq!(paged.runs.len(), 2);
    assert!(!paged.more_on_server);

    // The phone deletes the laptop's run: gone on the laptop at its next
    // refresh.
    h2.delete(r.id);
    flush(&c2, &sh2, &phone, &mut h2).await;
    refresh(&c1, &sh1, &laptop, &mut h1).await;
    assert!(h1.get(r.id).is_none());

    // Clear on the laptop: gone everywhere.
    h1.clear_all();
    flush(&c1, &sh1, &laptop, &mut h1).await;
    refresh(&c2, &sh2, &phone, &mut h2).await;
    assert!(h2.runs.is_empty());

    // What went over the wire never held the output, the host or the
    // snippet's name in clear.
    let secrets = [
        ("output", OUTPUT.as_bytes().to_vec()),
        ("host", HOST.as_bytes().to_vec()),
        ("title", b"Restart nginx on all".to_vec()),
    ];
    let mut all = c1.transport().requests();
    all.extend(c2.transport().requests());
    assert_nothing_secret(&all, &secrets);
    // Nor does the server's database.
    let db = std::fs::read(db_path(dir)).unwrap();
    for (_, sec) in &secrets {
        assert!(!db.windows(sec.len()).any(|w| w == sec.as_slice()));
    }
}

#[test]
fn another_accounts_entries_do_not_open() {
    let dir = tempfile::tempdir().unwrap();
    let s = Server::start(dir.path(), &random_secret());
    runtime().block_on(async {
        let link = format!("http://localhost/setup/{}", s.setup_token.clone().unwrap());
        let token = parse_join_token(&link, false).unwrap();
        let c = connect(&s);
        check_server(&c).await.unwrap();
        let a = signed_in(
            create_account_with(&c, "a@example.com", PW, "Laptop", token, client_kdf())
                .await
                .unwrap()
                .next,
        );
        let sealed = history::seal(&a.vault, &run("h", now_ms(), "Laptop")).unwrap();
        // A different vault (another account) opens nothing.
        let (other, _, _) = opnterm_vault::create_vault("pw", client_kdf()).unwrap();
        let e = opnterm_proto::history::Entry {
            id: uuid::Uuid::new_v4(),
            at: sealed.at,
            ciphertext: sealed.ciphertext.clone(),
        };
        assert!(history::open(&other, &e).is_none());
        assert!(history::open(&a.vault, &e).is_none(), "wrong id");
    });
}
