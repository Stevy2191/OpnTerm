// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server backups and restore against the real `opnterm-server` binary.
mod common;

use common::*;
use serde_json::{Value, json};
use std::path::Path;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const STATUS: &str = "/v1/admin/backup";
const RUN: &str = "/v1/admin/backup/run";
const KEY: &str = "/v1/admin/backup/key";
const PROBE: &str = "/v1/admin/backup/probe";

fn code(v: &Value) -> &str {
    v["code"]
        .as_str()
        .unwrap_or_else(|| panic!("no error code in {v}"))
}

struct Setup {
    s: Server,
    admin: Account,
    at: String,
    secret: String,
    data: tempfile::TempDir,
    backups: tempfile::TempDir,
}

fn setup() -> Setup {
    setup_with(&[])
}

fn setup_with(extra: &[(&str, &str)]) -> Setup {
    let data = tempfile::tempdir().unwrap();
    let backups = tempfile::tempdir().unwrap();
    let secret = random_secret();
    let dir = backups.path().to_str().unwrap().to_string();
    let mut env: Vec<(&str, &str)> = vec![("OPNTERM_BACKUP_DIR", &dir)];
    env.extend_from_slice(extra);
    let s = Server::start_with(data.path(), &secret, &env);
    let admin = Account::new("admin@example.com");
    let tok = s.setup_token.clone().unwrap();
    let (st, v) = s.post("/v1/register", &admin.register_body(Some(&tok), None));
    assert_eq!(st, 200, "{v}");
    Setup {
        at: access(&v),
        s,
        admin,
        secret,
        data,
        backups,
    }
}

fn settings(target: Value) -> Value {
    json!({"schedule": {"every": "daily", "hour": 3}, "keep": 2, "target": target})
}

impl Setup {
    fn save(&self, settings: Value) -> (u16, Value) {
        self.s.put_auth(
            STATUS,
            &self.at,
            &json!({"settings": settings, "current_auth_key": b64(&self.admin.auth_key)}),
        )
    }

    fn new_key(&self) -> String {
        let (st, v) = self.s.post_auth(
            KEY,
            &self.at,
            &json!({"current_auth_key": b64(&self.admin.auth_key)}),
        );
        assert_eq!(st, 200, "{v}");
        v["key"].as_str().unwrap().to_string()
    }

    /// "Back up now", then wait for it to finish.
    fn backup_now(&self) -> Value {
        let (st, v) = self.s.post_auth(RUN, &self.at, &json!({}));
        assert_eq!(st, 200, "{v}");
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            let (st, v) = self.s.get_auth(STATUS, &self.at);
            assert_eq!(st, 200, "{v}");
            if !v["running"].as_bool().unwrap() && v["last_run"].is_object() {
                return v;
            }
            assert!(Instant::now() < deadline, "backup did not finish: {v}");
            std::thread::sleep(Duration::from_millis(50));
        }
    }
}

fn restore(data: &Path, key: &str, secret: Option<&str>, args: &[&str]) -> (bool, String) {
    let mut c = Command::new(env!("CARGO_BIN_EXE_opnterm-server"));
    c.env_clear()
        .env("OPNTERM_DATA", data)
        .env("OPNTERM_BACKUP_KEY", key)
        .arg("restore")
        .args(args)
        .stdin(Stdio::null());
    if let Some(s) = secret {
        c.env("OPNTERM_SECRET_KEY", s);
    }
    let out = c.output().unwrap();
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status.success(), s)
}

#[test]
fn status_before_any_settings() {
    let t = setup();
    let (st, v) = t.s.get_auth(STATUS, &t.at);
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["settings"], Value::Null);
    assert_eq!(v["key_id"], Value::Null);
    assert_eq!(v["running"], false);
    assert_eq!(v["local_available"], true);
    assert_eq!(v["backups"], json!([]));
    let pk = v["sftp_public_key"].as_str().unwrap();
    assert!(pk.starts_with("ssh-ed25519 "), "{pk}");
    // The same key on every call.
    assert_eq!(t.s.get_auth(STATUS, &t.at).1["sftp_public_key"], pk);
    // Nothing can run yet.
    let (st, v) = t.s.post_auth(RUN, &t.at, &json!({}));
    assert_eq!((st, code(&v)), (400, "bad_request"));
}

#[test]
fn admins_only_and_changes_need_the_password() {
    let t = setup();
    set_setting(t.data.path(), "registration_open", "true");
    let member = Account::new("m@example.com");
    let (_, v) = t.s.post("/v1/register", &member.register_body(None, None));
    let m = access(&v);
    for (st, v) in [
        t.s.get_auth(STATUS, &m),
        t.s.post_auth(RUN, &m, &json!({})),
        t.s.post_auth(KEY, &m, &json!({"current_auth_key": b64(&member.auth_key)})),
        t.s.post_auth(PROBE, &m, &json!({"host": "127.0.0.1", "port": 22})),
    ] {
        assert_eq!((st, code(&v)), (403, "forbidden"));
    }
    let (st, _) = t.s.get(STATUS);
    assert_eq!(st, 401);
    // A wrong password (auth key) changes nothing.
    let wrong = json!({"settings": settings(json!({"kind": "local"})),
                       "current_auth_key": b64(&[9; 32])});
    let (st, v) = t.s.put_auth(STATUS, &t.at, &wrong);
    assert_eq!((st, code(&v)), (401, "invalid_credentials"));
    let (st, v) =
        t.s.post_auth(KEY, &t.at, &json!({"current_auth_key": b64(&[9; 32])}));
    assert_eq!((st, code(&v)), (401, "invalid_credentials"));
    let (st, v) = t.s.put_auth(
        STATUS,
        &t.at,
        &json!({"settings": settings(json!({"kind": "local"}))}),
    );
    assert_eq!((st, code(&v)), (400, "bad_request"), "{v}");
    assert_eq!(t.s.get_auth(STATUS, &t.at).1["settings"], Value::Null);
    assert_eq!(t.s.get_auth(STATUS, &t.at).1["key_id"], Value::Null);
}

#[test]
fn settings_validation() {
    let t = setup();
    for bad in [
        json!({"schedule": {"every": "daily", "hour": 24}, "keep": 2, "target": {"kind": "local"}}),
        json!({"schedule": {"every": "weekly", "weekday": 7, "hour": 1}, "keep": 2, "target": {"kind": "local"}}),
        json!({"schedule": {"every": "off"}, "keep": 0, "target": {"kind": "local"}}),
        json!({"schedule": {"every": "off"}, "keep": 366, "target": {"kind": "local"}}),
        settings(
            json!({"kind": "sftp", "host": "nas", "port": 22, "username": "b",
                        "directory": "/x", "host_key": ""}),
        ),
    ] {
        let (st, v) = t.save(bad.clone());
        assert_eq!((st, code(&v)), (400, "bad_request"), "{bad}");
    }
    let (st, v) = t.save(settings(json!({"kind": "local"})));
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["settings"]["keep"], 2);
    // No key yet: nothing is scheduled.
    assert_eq!(v["next_run_at"], Value::Null);
}

#[test]
fn back_up_now_keep_and_restore() {
    let t = setup();
    t.save(settings(json!({"kind": "local"})));
    let key = t.new_key();
    assert_eq!(key.len(), 64, "{key}");
    let (_, st) = t.s.get_auth(STATUS, &t.at);
    assert_eq!(st["key_id"].as_str().unwrap().len(), 16);
    assert!(st["next_run_at"].as_i64().unwrap() > now());
    // Some data to find again.
    t.s.post_auth(
        "/v1/sync/items",
        &t.at,
        &json!({"items": [{"id": "00000000-0000-0000-0000-000000000001", "base_version": 0,
                           "version": 1, "deleted": false, "ciphertext": b64(b"before backup")}]}),
    );
    let v = t.backup_now();
    assert_eq!(v["last_run"]["ok"], true, "{v}");
    let file = v["last_run"]["file"].as_str().unwrap().to_string();
    assert!(file.starts_with("opnterm-backup-") && file.ends_with(".obak"));
    assert_eq!(v["backups"].as_array().unwrap().len(), 1);
    let path = t.backups.path().join(&file);
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(v["backups"][0]["size"], bytes.len());
    // Encrypted: none of the database or the secret is readable.
    let text = String::from_utf8_lossy(&bytes);
    for leak in [
        "admin@example.com",
        "SQLite format",
        &t.secret,
        "before backup",
    ] {
        assert!(!text.contains(leak), "{leak} readable in the backup");
    }
    assert!(text.starts_with("OPNTERM-BACKUP"));
    // Nothing left behind in the data dir.
    let names: Vec<String> = std::fs::read_dir(t.data.path())
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        names.iter().all(|n| n.starts_with("opnterm-server.db")),
        "{names:?}"
    );

    // Keep 2: the third backup removes the oldest (names are per second).
    for _ in 0..2 {
        std::thread::sleep(Duration::from_millis(1100));
        assert_eq!(t.backup_now()["last_run"]["ok"], true);
    }
    let v = t.s.get_auth(STATUS, &t.at).1;
    assert_eq!(v["backups"].as_array().unwrap().len(), 2);
    assert!(!path.exists(), "oldest backup pruned");
    let newest = v["backups"][0]["name"].as_str().unwrap().to_string();

    // Change data after the backup, then restore into a fresh data dir.
    let out = t.s.output().join("\n");
    assert!(!out.contains(&key), "backup key in the log");
    let fresh = tempfile::tempdir().unwrap();
    let backup = t.backups.path().join(&newest);
    let backup = backup.to_str().unwrap();
    let (ok, msg) = restore(fresh.path(), &key, None, &["--check", backup]);
    assert!(ok, "{msg}");
    assert!(!db_path(fresh.path()).exists());
    let (ok, msg) = restore(fresh.path(), "AAAA-BBBB", None, &[backup]);
    assert!(!ok && msg.contains("not a backup key"), "{msg}");
    let other = "0000-0000-0000-0000-0000-0000-0000-0000-0000-0000-0000-0000-0000";
    let (ok, msg) = restore(fresh.path(), other, None, &[backup]);
    assert!(!ok && msg.contains("different backup key"), "{msg}");
    let (ok, msg) = restore(fresh.path(), &key, None, &[backup]);
    assert!(ok, "{msg}");
    // The secret key comes back in a private file for .env.
    let restored_secret =
        std::fs::read_to_string(fresh.path().join("restored-secret-key")).unwrap();
    assert!(msg.contains("OPNTERM_SECRET_KEY"), "{msg}");
    use base64::Engine;
    let b64e = base64::engine::general_purpose::URL_SAFE_NO_PAD;
    assert_eq!(
        b64e.decode(restored_secret.trim()).unwrap(),
        b64e.decode(&t.secret).unwrap()
    );
    // The restored server works: same accounts, same items, same tokens.
    let s2 = Server::start(fresh.path(), &t.secret);
    let (st, v) = app_login(&s2, &t.admin.email, PASSWORD);
    assert_eq!(st, 200, "{v}");
    let (_, pull) = s2.get_auth("/v1/sync/items", &access(&v));
    assert_eq!(unb64(&pull["items"][0]["ciphertext"]), b"before backup");
    let (_, st) = s2.get_auth(STATUS, &access(&v));
    assert_eq!(st["settings"]["keep"], 2, "backup settings restored too");
    drop(s2);
    // Restoring over an existing database needs --force and keeps it.
    let (ok, msg) = restore(fresh.path(), &key, Some(&t.secret), &[backup]);
    assert!(!ok && msg.contains("--force"), "{msg}");
    let (ok, msg) = restore(fresh.path(), &key, Some(&t.secret), &["--force", backup]);
    assert!(ok, "{msg}");
    assert!(msg.contains("already matches"), "{msg}");
}

#[test]
fn missing_local_folder_is_reported() {
    let t = setup_with(&[]);
    let gone = t.backups.path().to_path_buf();
    t.save(settings(json!({"kind": "local"})));
    t.new_key();
    std::fs::remove_dir_all(&gone).unwrap();
    let v = t.backup_now();
    assert_eq!(v["last_run"]["ok"], false);
    assert_eq!(v["local_available"], false);
    let msg = v["last_run"]["message"].as_str().unwrap();
    assert!(msg.contains("does not exist"), "{msg}");
}

#[test]
fn a_new_key_opens_new_backups_only() {
    let t = setup();
    t.save(settings(json!({"kind": "local"})));
    let k1 = t.new_key();
    let f1 = t.backup_now()["last_run"]["file"]
        .as_str()
        .unwrap()
        .to_string();
    let k2 = t.new_key();
    assert_ne!(k1, k2);
    std::thread::sleep(Duration::from_millis(1100));
    let f2 = t.backup_now()["last_run"]["file"]
        .as_str()
        .unwrap()
        .to_string();
    let d = tempfile::tempdir().unwrap();
    let p = |f: &str| t.backups.path().join(f).to_str().unwrap().to_string();
    assert!(restore(d.path(), &k1, None, &["--check", &p(&f1)]).0);
    assert!(!restore(d.path(), &k1, None, &["--check", &p(&f2)]).0);
    assert!(restore(d.path(), &k2, None, &["--check", &p(&f2)]).0);
}

#[test]
fn probe_needs_a_reachable_host() {
    let t = setup();
    // A closed port on this machine.
    let port = std::net::TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let (st, v) =
        t.s.post_auth(PROBE, &t.at, &json!({"host": "127.0.0.1", "port": port}));
    assert_eq!((st, code(&v)), (400, "bad_request"), "{v}");
    let (st, v) =
        t.s.post_auth(PROBE, &t.at, &json!({"host": "", "port": 22}));
    assert_eq!((st, code(&v)), (400, "bad_request"), "{v}");
}

/// Needs the Docker fixtures (tests/fixtures/compose.yml): sshd-modern on
/// port 2222 with user `opnterm` and the test key in authorized_keys.
#[test]
#[ignore = "needs docker"]
fn sftp_backup_with_pinned_host_key() {
    use russh::keys::ssh_key::LineEnding;
    let fixture = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../tests/fixtures/keys/id_ed25519"
    );
    let pem = std::fs::read_to_string(fixture).unwrap();
    let key = russh::keys::decode_secret_key(&pem, Some("opnterm")).unwrap();
    let keydir = tempfile::tempdir().unwrap();
    let keyfile = keydir.path().join("key");
    std::fs::write(&keyfile, key.to_openssh(LineEnding::LF).unwrap().as_bytes()).unwrap();
    let t = setup_with(&[("OPNTERM_TEST_SFTP_KEY", keyfile.to_str().unwrap())]);
    let (st, probe) =
        t.s.post_auth(PROBE, &t.at, &json!({"host": "127.0.0.1", "port": 2222}));
    assert_eq!(st, 200, "{probe}");
    let fp = probe["host_key"].as_str().unwrap().to_string();
    assert!(fp.starts_with("SHA256:"), "{fp}");
    let dir = format!("/tmp/opnterm-backup-test-{}", now());
    // The folder must exist on the SFTP server: create it over SSH.
    let mkdir = Command::new("docker")
        .args([
            "exec",
            "-u",
            "opnterm",
            "opnterm-sshd-modern",
            "mkdir",
            "-p",
            &dir,
        ])
        .status()
        .unwrap();
    assert!(mkdir.success());
    let target = |host_key: &str| {
        settings(json!({"kind": "sftp", "host": "127.0.0.1", "port": 2222,
                        "username": "opnterm", "directory": dir, "host_key": host_key}))
    };
    // A wrong pinned key: refused, nothing uploaded.
    t.save(target("SHA256:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA"));
    t.new_key();
    let v = t.backup_now();
    assert_eq!(v["last_run"]["ok"], false, "{v}");
    assert!(
        v["last_run"]["message"]
            .as_str()
            .unwrap()
            .contains("host key"),
        "{v}"
    );
    t.save(target(&fp));
    for _ in 0..3 {
        let v = t.backup_now();
        assert_eq!(v["last_run"]["ok"], true, "{v}");
        std::thread::sleep(Duration::from_millis(1100));
    }
    let v = t.s.get_auth(STATUS, &t.at).1;
    let files = v["backups"].as_array().unwrap();
    assert_eq!(files.len(), 2, "{v}");
    let ls = Command::new("docker")
        .args(["exec", "opnterm-sshd-modern", "ls", "-a", &dir])
        .output()
        .unwrap();
    let ls = String::from_utf8_lossy(&ls.stdout);
    assert_eq!(ls.matches(".obak").count(), 2, "{ls}");
    assert!(!ls.contains("partial"), "{ls}");
}
