// SPDX-License-Identifier: AGPL-3.0-or-later
//! `opnterm-server create-admin` and `reset-admin-password`: the installer's
//! admin account, made on the server's machine instead of through a setup
//! link.
//!
//! The account waits for its first sign-in: it has a user name, an email
//! and a temporary password, and nothing else (no vault, no keys). Only a
//! slow hash of the password's auth key is stored, made the way the apps
//! make it, so the sign-in is the usual one. Signing in with it leads to
//! choosing the master password (the vault is made on the device), after
//! which the temporary password stops working. It is good for
//! [`PENDING_SECS`].

use crate::{config, crypto, db, now};
use opnterm_proto::{normalize_email, normalize_username};
use opnterm_vault::{KdfParams, derive_auth_key};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use zeroize::Zeroizing;

/// How long a temporary password works.
pub const PENDING_SECS: i64 = 24 * 60 * 60;
/// Characters of a temporary password: no 0/O, 1/l/I.
const ALPHABET: &[u8] = b"ABCDEFGHJKMNPQRSTUVWXYZabcdefghijkmnpqrstuvwxyz23456789";
/// Its length (about 115 bits).
const PASSWORD_LEN: usize = 20;
/// What the apps derive the auth key with (the prelogin default).
const KDF: KdfParams = KdfParams {
    m_kib: 65536,
    t: 3,
    p: 1,
};

pub const CREATE_USAGE: &str = "usage: opnterm-server create-admin --username NAME --email ADDRESS
Makes the server's admin account, waiting for its first sign-in, and prints
its temporary password once (good for 24 hours). Sign in on the server's web
page with the user name or the email and that password, then choose the
master password. Run again before then for a new password (the account is
made again with the names given). Refused once an account is in use.";

pub const RESET_USAGE: &str = "usage: opnterm-server reset-admin-password
A new temporary password for the admin account the installer made, while it
still waits for its first sign-in (good for 24 hours again). An account in
use has a master password: a forgotten one takes the recovery key.";

/// What to print: the account and its temporary password.
pub struct Created {
    pub username: String,
    pub email: String,
    pub password: Zeroizing<String>,
    pub expires: i64,
}

impl Created {
    /// The lines to print. The password is on a line of its own after
    /// `temporary password: ` (install.sh reads it from there).
    pub fn lines(&self) -> Vec<String> {
        vec![
            format!("admin account: {} ({})", self.username, self.email),
            format!("temporary password: {}", self.password.as_str()),
            format!("good until: {}", utc_text(self.expires)),
        ]
    }
}

fn utc_text(at: i64) -> String {
    let (y, m, d) = crate::backup::schedule::civil(at.div_euclid(86_400));
    let secs = at.rem_euclid(86_400);
    format!(
        "{y:04}-{m:02}-{d:02} {:02}:{:02} UTC",
        secs / 3600,
        secs % 3600 / 60
    )
}

/// A new temporary password, uniformly from [`ALPHABET`].
fn new_password() -> Zeroizing<String> {
    let mut out = Zeroizing::new(String::with_capacity(PASSWORD_LEN));
    // Rejection sampling: bytes past the last whole multiple are skipped.
    let limit = 256 - 256 % ALPHABET.len();
    while out.len() < PASSWORD_LEN {
        for b in crypto::random_bytes::<32>() {
            if (b as usize) < limit && out.len() < PASSWORD_LEN {
                out.push(ALPHABET[b as usize % ALPHABET.len()] as char);
            }
        }
    }
    out
}

/// The salt, the KDF and the stored hash for `password`: the apps' auth
/// key (one Argon2 run on the client's parameters), hashed as the server
/// hashes every auth key.
fn credential(password: &str) -> Result<([u8; 16], String), String> {
    let salt = crypto::random_bytes::<16>();
    let key = derive_auth_key(password, &salt, &KDF).map_err(|e| e.to_string())?;
    let hash = crypto::hash_auth_key(key.as_bytes()).map_err(|e| e.to_string())?;
    Ok((salt, hash))
}

fn open_db() -> Result<Connection, String> {
    let data_dir: std::path::PathBuf = std::env::var("OPNTERM_DATA")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or_else(|| config::DEFAULT_DATA.into())
        .into();
    let path = data_dir.join(config::DB_FILE);
    db::open(&data_dir, &path).map_err(|e| format!("cannot open database {}: {e}", path.display()))
}

/// `create-admin --username NAME --email ADDRESS`.
pub fn create_admin(args: &[String]) -> Result<Vec<String>, String> {
    let (mut username, mut email) = (None, None);
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let (flag, inline) = match a.split_once('=') {
            Some((f, v)) => (f, Some(v.to_string())),
            None => (a.as_str(), None),
        };
        let mut value = || inline.clone().or_else(|| it.next().cloned());
        match flag {
            "--username" => username = value(),
            "--email" => email = value(),
            _ => return Err(format!("unknown option {a}\n{CREATE_USAGE}")),
        }
    }
    let username = username.ok_or(CREATE_USAGE)?;
    let email = email.ok_or(CREATE_USAGE)?;
    let username = normalize_username(&username).ok_or(
        "a user name is 1 to 32 letters, digits, dots, dashes or underscores, starting with a letter or a digit",
    )?;
    let email = normalize_email(&email).ok_or("that is not an email address")?;
    let mut c = open_db()?;
    let created = create_pending_admin(&mut c, &username, &email, now())?;
    Ok(created.lines())
}

/// `reset-admin-password`.
pub fn reset_admin_password(args: &[String]) -> Result<Vec<String>, String> {
    if let Some(a) = args.first() {
        return Err(format!("unknown option {a}\n{RESET_USAGE}"));
    }
    let mut c = open_db()?;
    Ok(reset_pending_admin(&mut c, now())?.lines())
}

fn sql(e: impl std::fmt::Display) -> String {
    format!("database error: {e}")
}

/// Makes the pending admin (replacing one that still waits); refused when
/// any account is in use.
pub fn create_pending_admin(
    c: &mut Connection,
    username: &str,
    email: &str,
    now: i64,
) -> Result<Created, String> {
    let password = new_password();
    let (salt, hash) = credential(&password)?;
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sql)?;
    let in_use: i64 = tx
        .query_row(
            "SELECT COUNT(*) FROM users WHERE pending_until IS NULL",
            [],
            |r| r.get(0),
        )
        .map_err(sql)?;
    if in_use > 0 {
        return Err(
            "this server already has accounts: sign in on its web page, and add \
                    people from Settings, Users and invites"
                .into(),
        );
    }
    tx.execute("DELETE FROM users WHERE pending_until IS NOT NULL", [])
        .map_err(sql)?;
    // The setup link is no longer needed.
    tx.execute("DELETE FROM setup", []).map_err(sql)?;
    let server_sessions = db::get_setting(&tx, crate::sessions::NEW_ACCOUNTS_SETTING)
        .map_err(|e| format!("{e:?}"))?;
    let expires = now + PENDING_SECS;
    tx.execute(
        "INSERT INTO users (id, email, auth_hash, kdf_salt, kdf_m, kdf_t, kdf_p, vault_header,
                            totp_enabled, is_admin, created, disabled, server_sessions,
                            username, pending_until)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, x'', 0, 1, ?8, 0, ?9, ?10, ?11)",
        params![
            uuid::Uuid::new_v4().to_string(),
            email,
            hash,
            &salt[..],
            KDF.m_kib,
            KDF.t,
            KDF.p,
            now,
            server_sessions,
            username,
            expires
        ],
    )
    .map_err(sql)?;
    tx.commit().map_err(sql)?;
    Ok(Created {
        username: username.into(),
        email: email.into(),
        password,
        expires,
    })
}

/// A new temporary password for the pending admin.
pub fn reset_pending_admin(c: &mut Connection, now: i64) -> Result<Created, String> {
    // Asked first (cheap): the installer asks at every upgrade.
    pending_admin(c)?;
    let password = new_password();
    let (salt, hash) = credential(&password)?;
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(sql)?;
    let (id, username, email) = pending_admin(&tx)?;
    let expires = now + PENDING_SECS;
    tx.execute(
        "UPDATE users SET auth_hash = ?2, kdf_salt = ?3, pending_until = ?4 WHERE id = ?1",
        params![id, hash, &salt[..], expires],
    )
    .map_err(sql)?;
    // Sign-ins started with the old password end here.
    tx.execute("DELETE FROM challenges WHERE user_id = ?1", [&id])
        .map_err(sql)?;
    crate::limit::clear_account(&tx, &email).map_err(|e| format!("{e:?}"))?;
    tx.commit().map_err(sql)?;
    Ok(Created {
        username,
        email,
        password,
        expires,
    })
}

/// The admin account waiting for its first sign-in: id, user name, email.
fn pending_admin(c: &Connection) -> Result<(String, String, String), String> {
    c.query_row(
        "SELECT id, username, email FROM users
         WHERE pending_until IS NOT NULL AND is_admin = 1",
        [],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    )
    .optional()
    .map_err(sql)?
    .ok_or_else(|| {
        "no admin account waits for its first sign-in. An account in use signs in with \
         its master password; a forgotten one takes the recovery key"
            .into()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passwords_are_long_and_unambiguous() {
        let a = new_password();
        let b = new_password();
        assert_eq!(a.len(), PASSWORD_LEN);
        assert_ne!(*a, *b);
        assert!(a.bytes().all(|c| ALPHABET.contains(&c)));
        for c in "0O1lI".chars() {
            assert!(!ALPHABET.contains(&(c as u8)), "{c}");
        }
    }

    #[test]
    fn utc_text_reads_like_a_date() {
        assert_eq!(utc_text(0), "1970-01-01 00:00 UTC");
        assert_eq!(utc_text(1_796_515_200 + 3_660), "2026-12-06 01:01 UTC");
    }
}
