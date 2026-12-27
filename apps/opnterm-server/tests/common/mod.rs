// SPDX-License-Identifier: AGPL-3.0-or-later
//! Test harness: runs the real `opnterm-server` binary on a temp data dir.
#![allow(dead_code)]

pub mod moved;
pub mod ssh_host;
pub mod windows;

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use opnterm_vault::{KdfParams, VaultHeader, create_server_vault, derive_auth_key};
use reqwest::blocking::Client;
use serde_json::{Value, json};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub const PASSWORD: &str = "correct horse battery staple";

/// Cheap client-side KDF params so tests stay fast (the server accepts m >= 8p).
pub fn client_kdf() -> KdfParams {
    KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    }
}

pub fn random_secret() -> String {
    let mut b = [0u8; 32];
    getrandom::fill(&mut b).unwrap();
    URL_SAFE_NO_PAD.encode(b)
}

pub fn db_path(dir: &Path) -> PathBuf {
    dir.join("opnterm-server.db")
}

pub struct Server {
    child: Child,
    pub base: String,
    pub setup_token: Option<String>,
    pub lines: Arc<Mutex<Vec<String>>>,
    pub client: Client,
}

fn command(dir: &Path, secret: &str) -> Command {
    command_with(dir, secret, &[])
}

/// The sessions key of a test's server: made from its secret key, so it is
/// the same after a restart.
pub fn sessions_key(secret: &str) -> String {
    use sha2::Digest;
    b64(&sha2::Sha256::digest(format!("sessions {secret}")))
}

fn command_with(dir: &Path, secret: &str, extra: &[(&str, &str)]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_opnterm-server"));
    c.env_clear()
        .env("OPNTERM_DATA", dir)
        .env("OPNTERM_PORT", "0")
        .env("OPNTERM_SECRET_KEY", secret)
        .env("OPNTERM_SESSIONS_KEY", sessions_key(secret))
        .env("OPNTERM_PUBLIC_URL", "http://localhost/");
    for (k, v) in extra {
        c.env(k, v);
    }
    c
}

/// Runs `opnterm-server ARGS...` on `dir` (a command, not the server);
/// returns the exit status, stdout and stderr.
pub fn run_args(dir: &Path, secret: &str, args: &[&str]) -> (ExitStatus, String, String) {
    let out = command(dir, secret)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .expect("run opnterm-server");
    (
        out.status,
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

impl Server {
    pub fn start(dir: &Path, secret: &str) -> Server {
        Self::start_with(dir, secret, &[])
    }

    pub fn start_with(dir: &Path, secret: &str, extra: &[(&str, &str)]) -> Server {
        let mut child = command_with(dir, secret, extra)
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .expect("spawn opnterm-server");
        let mut out = BufReader::new(child.stdout.take().unwrap());
        let mut seen = Vec::new();
        let mut setup_token = None;
        let addr = loop {
            let mut line = String::new();
            if out.read_line(&mut line).unwrap() == 0 {
                panic!("server exited before listening; output: {seen:#?}");
            }
            let line = line.trim_end().to_string();
            if let Some(link) = line.strip_prefix("setup link: ") {
                let tok = link
                    .strip_prefix("http://localhost/#setup=")
                    .unwrap_or_else(|| panic!("unexpected setup link {link}"));
                setup_token = Some(tok.to_string());
            }
            if let Some(link) = line.strip_prefix("for the OpnTerm app instead: ") {
                assert!(
                    link.starts_with("http://localhost/setup/"),
                    "unexpected app setup link {link}"
                );
            }
            if let Some(a) = line.strip_prefix("listening on ") {
                break a.to_string();
            }
            seen.push(line);
        };
        let lines = Arc::new(Mutex::new(seen));
        let l2 = lines.clone();
        std::thread::spawn(move || {
            for line in out.lines() {
                let Ok(line) = line else { break };
                l2.lock().unwrap().push(line);
            }
        });
        let port = addr.rsplit(':').next().unwrap();
        Server {
            child,
            base: format!("http://127.0.0.1:{port}"),
            setup_token,
            lines,
            client: Client::builder()
                .timeout(Duration::from_secs(30))
                .build()
                .unwrap(),
        }
    }

    pub fn get(&self, path: &str) -> (u16, Value) {
        let r = self
            .client
            .get(format!("{}{path}", self.base))
            .header("OpnTerm-Api", "4")
            .send()
            .unwrap();
        parse(r)
    }

    pub fn get_auth(&self, path: &str, access: &str) -> (u16, Value) {
        let r = self
            .client
            .get(format!("{}{path}", self.base))
            .header("OpnTerm-Api", "4")
            .bearer_auth(access)
            .send()
            .unwrap();
        parse(r)
    }

    pub fn post(&self, path: &str, body: &Value) -> (u16, Value) {
        let r = self
            .client
            .post(format!("{}{path}", self.base))
            .header("OpnTerm-Api", "4")
            .json(body)
            .send()
            .unwrap();
        parse(r)
    }

    pub fn post_auth(&self, path: &str, access: &str, body: &Value) -> (u16, Value) {
        let r = self
            .client
            .post(format!("{}{path}", self.base))
            .header("OpnTerm-Api", "4")
            .bearer_auth(access)
            .json(body)
            .send()
            .unwrap();
        parse(r)
    }

    pub fn put_auth(&self, path: &str, access: &str, body: &Value) -> (u16, Value) {
        let r = self
            .client
            .put(format!("{}{path}", self.base))
            .header("OpnTerm-Api", "4")
            .bearer_auth(access)
            .json(body)
            .send()
            .unwrap();
        parse(r)
    }

    pub fn delete_auth(&self, path: &str, access: &str) -> (u16, Value) {
        let r = self
            .client
            .delete(format!("{}{path}", self.base))
            .header("OpnTerm-Api", "4")
            .bearer_auth(access)
            .send()
            .unwrap();
        parse(r)
    }

    /// POST as if relayed by the local (trusted) proxy for client `ip`.
    pub fn post_from(&self, ip: &str, path: &str, body: &Value) -> (u16, Value) {
        let r = self
            .client
            .post(format!("{}{path}", self.base))
            .header("OpnTerm-Api", "4")
            .header("X-Forwarded-For", ip)
            .json(body)
            .send()
            .unwrap();
        parse(r)
    }

    /// Raw POST response (to read headers).
    pub fn post_raw(&self, path: &str, body: &Value) -> reqwest::blocking::Response {
        self.client
            .post(format!("{}{path}", self.base))
            .header("OpnTerm-Api", "4")
            .json(body)
            .send()
            .unwrap()
    }

    /// SIGTERM, then wait for a clean exit.
    pub fn stop(mut self) -> ExitStatus {
        let pid = self.child.id().to_string();
        Command::new("kill").args(["-TERM", &pid]).status().unwrap();
        let deadline = Instant::now() + Duration::from_secs(10);
        loop {
            if let Some(st) = self.child.try_wait().unwrap() {
                return st;
            }
            assert!(Instant::now() < deadline, "server did not stop on SIGTERM");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// Stops it, runs `between` on its data, and starts it again at the same
    /// address.
    pub fn restart(self, dir: &Path, secret: &str, between: impl FnOnce()) -> Server {
        let port = self.base.rsplit(':').next().unwrap().to_string();
        self.stop();
        between();
        Self::start_with(dir, secret, &[("OPNTERM_PORT", &port)])
    }

    pub fn output(&self) -> Vec<String> {
        self.lines.lock().unwrap().clone()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Run the binary expecting it to refuse to start; returns (status, stdout+stderr).
pub fn run_expect_exit(dir: &Path, secret: &str) -> (ExitStatus, String) {
    let out = command(dir, secret)
        .stdin(Stdio::null())
        .output()
        .expect("run opnterm-server");
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status, s)
}

/// [`run_expect_exit`] with extra environment variables.
pub fn run_expect_exit_with(
    dir: &Path,
    secret: &str,
    extra: &[(&str, &str)],
) -> (ExitStatus, String) {
    let mut cmd = command(dir, secret);
    for (k, v) in extra {
        cmd.env(k, v);
    }
    let out = cmd
        .stdin(Stdio::null())
        .output()
        .expect("run opnterm-server");
    let mut s = String::from_utf8_lossy(&out.stdout).into_owned();
    s.push_str(&String::from_utf8_lossy(&out.stderr));
    (out.status, s)
}

fn parse(r: reqwest::blocking::Response) -> (u16, Value) {
    let status = r.status().as_u16();
    let text = r.text().unwrap();
    let v = serde_json::from_str(&text).unwrap_or(Value::String(text));
    (status, v)
}

pub fn b64(b: &[u8]) -> String {
    URL_SAFE_NO_PAD.encode(b)
}

pub fn unb64(v: &Value) -> Vec<u8> {
    URL_SAFE_NO_PAD.decode(v.as_str().unwrap()).unwrap()
}

/// A new account as the app would create it: header + auth key, never the password.
pub struct Account {
    pub email: String,
    pub header: VaultHeader,
    pub auth_key: [u8; 32],
}

impl Account {
    pub fn new(email: &str) -> Account {
        let (_vault, header, _recovery, auth) =
            create_server_vault(PASSWORD, client_kdf()).unwrap();
        Account {
            email: email.into(),
            header,
            auth_key: *auth.as_bytes(),
        }
    }

    pub fn register_body(&self, setup: Option<&str>, invite: Option<&str>) -> Value {
        json!({
            "email": self.email,
            "auth_key": b64(&self.auth_key),
            "salt": b64(&self.header.salt),
            "kdf": {"m_kib": self.header.kdf.m_kib, "t": self.header.kdf.t, "p": self.header.kdf.p},
            "vault_header": b64(&serde_json::to_vec(&self.header).unwrap()),
            "setup_token": setup,
            "invite_token": invite,
            "device_name": "  Test Mac  ",
        })
    }

    pub fn login_body(&self) -> Value {
        login_body(&self.email, &self.auth_key)
    }
}

pub fn login_body(email: &str, key: &[u8]) -> Value {
    json!({"email": email, "auth_key": b64(key), "device_name": "Test Mac"})
}

/// Sign in like the app: prelogin, derive the auth key from the password, login.
pub fn app_login(s: &Server, email: &str, password: &str) -> (u16, Value) {
    let (st, pre) = s.post("/v1/prelogin", &json!({"email": email}));
    assert_eq!(st, 200, "{pre}");
    let salt: [u8; 16] = unb64(&pre["salt"]).try_into().unwrap();
    let kdf = KdfParams {
        m_kib: pre["kdf"]["m_kib"].as_u64().unwrap() as u32,
        t: pre["kdf"]["t"].as_u64().unwrap() as u32,
        p: pre["kdf"]["p"].as_u64().unwrap() as u32,
    };
    let key = derive_auth_key(password, &salt, &kdf).unwrap();
    s.post("/v1/login", &login_body(email, key.as_bytes()))
}

/// Start a fresh server and create the admin through the setup token.
pub fn with_admin(dir: &Path) -> (Server, Account, Value) {
    with_admin_env(dir, &[])
}

/// [`with_admin`] with extra environment variables for the server.
pub fn with_admin_env(dir: &Path, extra: &[(&str, &str)]) -> (Server, Account, Value) {
    let s = Server::start_with(dir, &random_secret(), extra);
    let admin = Account::new("admin@example.com");
    let tok = s.setup_token.clone().expect("setup link printed");
    let (st, v) = s.post("/v1/register", &admin.register_body(Some(&tok), None));
    assert_eq!(st, 200, "{v}");
    (s, admin, v)
}

pub fn set_setting(dir: &Path, key: &str, value: &str) {
    let c = rusqlite::Connection::open(db_path(dir)).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    c.execute(
        "UPDATE settings SET value = ?2 WHERE key = ?1",
        rusqlite::params![key, value],
    )
    .unwrap();
}

pub fn sha256(s: &str) -> Vec<u8> {
    use sha2::Digest;
    sha2::Sha256::digest(s.as_bytes()).to_vec()
}

/// Insert an invite the way the admin endpoint (step 4) will: only the hash is stored.
pub fn insert_invite(dir: &Path, token: &str, expires: i64) {
    let c = rusqlite::Connection::open(db_path(dir)).unwrap();
    c.busy_timeout(Duration::from_secs(5)).unwrap();
    let now = now();
    c.execute(
        "INSERT INTO invites (token_hash, created_by, created, expires, used) VALUES (?1, NULL, ?2, ?3, 0)",
        rusqlite::params![sha256(token), now, expires],
    )
    .unwrap();
}

pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64
}

pub fn access(v: &Value) -> String {
    v["access_token"]
        .as_str()
        .unwrap_or_else(|| panic!("no access token in {v}"))
        .to_string()
}

pub fn refresh(v: &Value) -> String {
    v["refresh_token"]
        .as_str()
        .unwrap_or_else(|| panic!("no refresh token in {v}"))
        .to_string()
}

/// An authenticator app: computes codes from the secret the server returned,
/// never reusing a time step (the server rejects replays).
pub struct Authenticator {
    pub secret: Vec<u8>,
    pub secret_base32: String,
    totp: totp_rs::Totp,
    last: Option<u64>,
}

impl Authenticator {
    pub fn from_setup(v: &Value) -> Authenticator {
        let b32 = v["secret_base32"].as_str().unwrap_or_else(|| panic!("{v}"));
        let secret = totp_rs::Secret::try_from_base32(b32).unwrap().to_vec();
        let totp = totp_rs::Builder::new()
            .with_secret(secret.clone())
            .build()
            .unwrap();
        Authenticator {
            secret,
            secret_base32: b32.to_string(),
            totp,
            last: None,
        }
    }

    pub fn code_at_step(&self, step: u64) -> String {
        self.totp.generate(step * 30).to_string()
    }

    /// A code for the current or next step (both accepted with skew 1), newer
    /// than any code given out before. Waits for the clock if needed.
    pub fn code(&mut self) -> String {
        loop {
            let cur = now() as u64 / 30;
            let step = match self.last {
                None => cur,
                Some(l) => cur.max(l + 1),
            };
            if step <= cur + 1 {
                self.last = Some(step);
                return self.code_at_step(step);
            }
            std::thread::sleep(Duration::from_millis(200));
        }
    }

    pub fn last_step(&self) -> Option<u64> {
        self.last
    }
}

/// A 6-digit code that is not valid for any step near now.
pub fn wrong_code(a: &Authenticator) -> String {
    let cur = now() as u64 / 30;
    let valid: Vec<String> = (cur - 2..=cur + 2).map(|s| a.code_at_step(s)).collect();
    (0..1_000_000)
        .map(|n| format!("{n:06}"))
        .find(|c| !valid.contains(c))
        .unwrap()
}

/// Replaces the files in `to` by the ones in `from`.
pub fn replace_data(from: &Path, to: &Path) {
    for e in std::fs::read_dir(to).unwrap() {
        let p = e.unwrap().path();
        if p.is_file() {
            std::fs::remove_file(p).unwrap();
        }
    }
    for e in std::fs::read_dir(from).unwrap() {
        let e = e.unwrap();
        if e.path().is_file() {
            std::fs::copy(e.path(), to.join(e.file_name())).unwrap();
        }
    }
}

/// What `opnterm-server rollback` does to the data: the older files, and
/// the note that they are older.
pub fn put_back(older: &Path, data: &Path) {
    replace_data(older, data);
    std::fs::write(
        data.join("rolled-back"),
        format!(r#"{{"id":"{}","at":{}}}"#, "ab".repeat(16), now()),
    )
    .unwrap();
}
