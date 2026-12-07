// SPDX-License-Identifier: AGPL-3.0-or-later
//! Sign-in passkeys (#70), with a software passkey: adding one takes the
//! master password; signing in needs the right site, challenge, signature
//! and user verification, skips two-factor, and each challenge works once.

mod common;

use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use common::*;
use ring::rand::SystemRandom;
use ring::signature::{ECDSA_P256_SHA256_ASN1_SIGNING, EcdsaKeyPair, KeyPair};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// The test server's public address is `http://localhost/`.
const ORIGIN: &str = "http://localhost";
const RP_ID: &str = "localhost";

/// A passkey in a passkey manager, made in software.
struct Passkey {
    pair: EcdsaKeyPair,
    id: Vec<u8>,
    count: u32,
    rng: SystemRandom,
}

/// User present and verified.
const UP_UV: u8 = 0x01 | 0x04;

fn auth_data(flags: u8, count: u32, rp_id: &str) -> Vec<u8> {
    let mut a = Sha256::digest(rp_id.as_bytes()).to_vec();
    a.push(flags);
    a.extend_from_slice(&count.to_be_bytes());
    a
}

fn client_data(kind: &str, challenge: &[u8], origin: &str) -> Vec<u8> {
    format!(
        r#"{{"type":"{kind}","challenge":"{}","origin":"{origin}"}}"#,
        URL_SAFE_NO_PAD.encode(challenge)
    )
    .into_bytes()
}

impl Passkey {
    fn new() -> Passkey {
        let rng = SystemRandom::new();
        let pkcs8 = EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, &rng).unwrap();
        let pair = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_ASN1_SIGNING, pkcs8.as_ref(), &rng)
            .unwrap();
        Passkey {
            pair,
            id: ring::rand::generate::<[u8; 16]>(&rng)
                .unwrap()
                .expose()
                .to_vec(),
            count: 0,
            rng,
        }
    }

    /// `navigator.credentials.create`: the attestation object (`none`).
    fn create(&self, options: &Value) -> Value {
        assert_eq!(options["rp_id"], RP_ID);
        let challenge = unb64(&options["challenge"]);
        let point = self.pair.public_key().as_ref();
        let mut cose = vec![0xa5, 0x01, 0x02, 0x03, 0x26, 0x20, 0x01, 0x21, 0x58, 0x20];
        cose.extend_from_slice(&point[1..33]);
        cose.extend_from_slice(&[0x22, 0x58, 0x20]);
        cose.extend_from_slice(&point[33..65]);
        let mut ad = auth_data(UP_UV | 0x40, 0, RP_ID);
        ad.extend_from_slice(&[0u8; 16]);
        ad.extend_from_slice(&(self.id.len() as u16).to_be_bytes());
        ad.extend_from_slice(&self.id);
        ad.extend_from_slice(&cose);
        let mut att = vec![0xa3, 0x63, b'f', b'm', b't', 0x64, b'n', b'o', b'n', b'e'];
        att.extend_from_slice(&[0x67, b'a', b't', b't', b'S', b't', b'm', b't', 0xa0]);
        att.extend_from_slice(&[0x68, b'a', b'u', b't', b'h', b'D', b'a', b't', b'a', 0x58]);
        att.push(ad.len() as u8);
        att.extend_from_slice(&ad);
        json!({
            "client_data_json": b64(&client_data("webauthn.create", &challenge, ORIGIN)),
            "attestation_object": b64(&att),
        })
    }

    /// `navigator.credentials.get`, with these flags, site and origin.
    fn get_with(&mut self, options: &Value, flags: u8, rp_id: &str, origin: &str) -> Value {
        let challenge = unb64(&options["challenge"]);
        self.count += 1;
        let ad = auth_data(flags, self.count, rp_id);
        let cd = client_data("webauthn.get", &challenge, origin);
        let mut msg = ad.clone();
        msg.extend_from_slice(&Sha256::digest(&cd));
        let sig = self.pair.sign(&self.rng, &msg).unwrap();
        json!({
            "credential_id": b64(&self.id),
            "client_data_json": b64(&cd),
            "authenticator_data": b64(&ad),
            "signature": b64(sig.as_ref()),
            "device_name": "Web browser",
        })
    }

    fn get(&mut self, options: &Value) -> Value {
        self.get_with(options, UP_UV, RP_ID, ORIGIN)
    }
}

fn add_passkey(s: &Server, access: &str, account: &Account, pk: &Passkey, name: &str) -> Value {
    let (st, opts) = s.post_auth("/v1/account/passkeys/start", access, &json!({}));
    assert_eq!(st, 200, "{opts}");
    let mut body = pk.create(&opts);
    body["current_auth_key"] = json!(b64(&account.auth_key));
    body["name"] = json!(name);
    let (st, v) = s.post_auth("/v1/account/passkeys", access, &body);
    assert_eq!(st, 200, "{v}");
    v
}

fn start(s: &Server) -> Value {
    let (st, opts) = s.post("/v1/login/passkey/start", &json!({}));
    assert_eq!(st, 200, "{opts}");
    assert_eq!(opts["rp_id"], RP_ID);
    opts
}

#[test]
fn a_passkey_signs_in_without_the_password_or_a_code() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, v) = with_admin(dir.path());
    let token = access(&v);
    let mut pk = Passkey::new();
    // Adding one takes the master password.
    let (_, opts) = s.post_auth("/v1/account/passkeys/start", &token, &json!({}));
    let mut body = pk.create(&opts);
    body["current_auth_key"] = json!(b64(&[9u8; 32]));
    body["name"] = json!("Bitwarden");
    let (st, e) = s.post_auth("/v1/account/passkeys", &token, &body);
    assert_eq!(st, 401, "{e}");
    assert_eq!(e["code"], "invalid_credentials");
    let list = add_passkey(&s, &token, &admin, &pk, "  Bitwarden ");
    assert_eq!(list["passkeys"][0]["name"], "Bitwarden");
    // The same passkey again: refused.
    let (_, opts) = s.post_auth("/v1/account/passkeys/start", &token, &json!({}));
    assert_eq!(opts["exclude"][0], json!(b64(&pk.id)));
    let mut body = pk.create(&opts);
    body["current_auth_key"] = json!(b64(&admin.auth_key));
    body["name"] = json!("again");
    let (st, _) = s.post_auth("/v1/account/passkeys", &token, &body);
    assert_eq!(st, 400);

    // Two-factor on: a passkey sign-in still needs no code.
    let (st, setup) = s.post_auth(
        "/v1/account/totp/setup",
        &token,
        &json!({"current_auth_key": b64(&admin.auth_key)}),
    );
    assert_eq!(st, 200, "{setup}");
    let mut app = Authenticator::from_setup(&setup);
    let (st, _) = s.post_auth(
        "/v1/account/totp/confirm",
        &token,
        &json!({"code": app.code()}),
    );
    assert_eq!(st, 200);
    let (_, v) = s.post("/v1/login", &admin.login_body());
    assert_eq!(v["status"], "totp_required", "{v}");

    let opts = start(&s);
    let (st, v) = s.post("/v1/login/passkey", &pk.get(&opts));
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["status"], "ok");
    assert_eq!(v["user"]["email"], "admin@example.com");
    let new_access = access(&v);
    // The session works, and the vault comes as it is (still locked).
    let (st, vault) = s.get_auth("/v1/account/vault", &new_access);
    assert_eq!(st, 200, "{vault}");
    // The challenge works once.
    let (st, _) = s.post("/v1/login/passkey", &pk.get(&opts));
    assert_eq!(st, 401);
    // Last used is shown.
    let (_, list) = s.get_auth("/v1/account/passkeys", &new_access);
    assert!(list["passkeys"][0]["last_used_at"].is_i64(), "{list}");
    // Admins see that the account has one.
    let (_, users) = s.get_auth("/v1/admin/users", &new_access);
    assert_eq!(users["users"][0]["passkeys"], 1);
    s.stop();
}

#[test]
fn the_android_app_signs_in_with_the_sites_passkeys() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, v) = with_admin(dir.path());
    let token = access(&v);
    let mut pk = Passkey::new();
    add_passkey(&s, &token, &admin, &pk, "Phone");
    // Android lets the app use the site's passkeys because of this file.
    let (st, links) = s.get("/.well-known/assetlinks.json");
    assert_eq!(st, 200, "{links}");
    assert_eq!(
        links[0]["target"]["package_name"],
        "io.github.stevy2191.opnterm"
    );
    assert_eq!(
        links[0]["relation"],
        json!(["delegate_permission/common.get_login_creds"])
    );
    // Credential Manager's origin for the app: accepted.
    let app = "android:apk-key-hash:K_pIvvaWKo5Zf0SSVDytVdjMB5fWGS2Q6nPOn_A4h3I";
    let opts = start(&s);
    let (st, v) = s.post("/v1/login/passkey", &pk.get_with(&opts, UP_UV, RP_ID, app));
    assert_eq!(st, 200, "{v}");
    assert_eq!(v["status"], "ok");
    // Another app: refused.
    let other = "android:apk-key-hash:AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let opts = start(&s);
    let (st, _) = s.post(
        "/v1/login/passkey",
        &pk.get_with(&opts, UP_UV, RP_ID, other),
    );
    assert_eq!(st, 401);
    s.stop();
}

#[test]
fn wrong_site_origin_signature_or_verification_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, v) = with_admin(dir.path());
    let token = access(&v);
    let mut pk = Passkey::new();
    add_passkey(&s, &token, &admin, &pk, "Phone");
    let refused = |body: Value| {
        let (st, e) = s.post("/v1/login/passkey", &body);
        assert_eq!(st, 401, "{e}");
    };
    // Not verified (only present).
    let opts = start(&s);
    refused(pk.get_with(&opts, 0x01, RP_ID, ORIGIN));
    // Another site's passkey, or another page.
    let opts = start(&s);
    refused(pk.get_with(&opts, UP_UV, "evil.example", ORIGIN));
    let opts = start(&s);
    refused(pk.get_with(&opts, UP_UV, RP_ID, "https://evil.example"));
    // A made-up challenge.
    refused(pk.get(&json!({"challenge": b64(&[1u8; 32])})));
    // Another passkey's signature.
    let mut other = Passkey::new();
    other.id = pk.id.clone();
    let opts = start(&s);
    refused(other.get(&opts));
    // A counter that goes back (a copied key).
    let opts = start(&s);
    let (st, _) = s.post("/v1/login/passkey", &pk.get(&opts));
    assert_eq!(st, 200);
    pk.count = 0;
    let opts = start(&s);
    refused(pk.get(&opts));
    // An unknown passkey.
    let mut stranger = Passkey::new();
    let opts = start(&s);
    refused(stranger.get(&opts));
    s.stop();
}

#[test]
fn removed_passkeys_and_disabled_accounts_cant_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, v) = with_admin(dir.path());
    let admin_access = access(&v);
    // A second account, with a passkey.
    let user = Account::new("sam@example.com");
    set_setting(dir.path(), "registration_open", "true");
    let (st, v) = s.post("/v1/register", &user.register_body(None, None));
    assert_eq!(st, 200, "{v}");
    let user_access = access(&v);
    let mut pk = Passkey::new();
    let list = add_passkey(&s, &user_access, &user, &pk, "Laptop");
    let id = list["passkeys"][0]["id"].as_str().unwrap().to_string();
    // Disabled: refused.
    let (_, users) = s.get_auth("/v1/admin/users", &admin_access);
    let uid = users["users"][1]["id"].as_str().unwrap().to_string();
    let (st, _) = s.post_auth(
        &format!("/v1/admin/users/{uid}/disable"),
        &admin_access,
        &json!({"disabled": true}),
    );
    assert_eq!(st, 200);
    let opts = start(&s);
    let (st, e) = s.post("/v1/login/passkey", &pk.get(&opts));
    assert_eq!(st, 403, "{e}");
    assert_eq!(e["code"], "account_disabled");
    let (st, _) = s.post_auth(
        &format!("/v1/admin/users/{uid}/disable"),
        &admin_access,
        &json!({"disabled": false}),
    );
    assert_eq!(st, 200);
    // Signed in again with the password: someone else can't remove it.
    let (st, v) = s.post("/v1/login", &user.login_body());
    assert_eq!(st, 200, "{v}");
    let user_access = access(&v);
    let (st, _) = s.delete_auth(&format!("/v1/account/passkeys/{id}"), &admin_access);
    assert_eq!(st, 404);
    let (st, list) = s.delete_auth(&format!("/v1/account/passkeys/{id}"), &user_access);
    assert_eq!(st, 200, "{list}");
    assert_eq!(list["passkeys"], json!([]));
    let opts = start(&s);
    let (st, _) = s.post("/v1/login/passkey", &pk.get(&opts));
    assert_eq!(st, 401);
    let _ = admin;
    s.stop();
}

/// The web page's engine: adding a passkey checks the master password in
/// the tab first; a passkey sign-in ends signed in and locked, and the
/// master password opens the vault.
#[test]
fn the_web_engine_adds_a_passkey_and_signs_in_locked() {
    use opnterm_sync::passkey::{NewPasskey, PasskeyAssertion};
    use opnterm_sync::{HttpTransport, ServerAddress, ServerClient, SyncError};
    use opnterm_web_core::account::{SignInStep, passkey_sign_in, start_sign_in};

    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, _) = with_admin(dir.path());
    let connect = || {
        let addr = ServerAddress::parse(&s.base).unwrap();
        ServerClient::new(HttpTransport::new(&addr, false).unwrap()).with_kdf_floor(client_kdf())
    };
    let rt = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .unwrap();
    rt.block_on(async {
        let c = connect();
        let a = match start_sign_in(&c, connect, "admin@example.com", PASSWORD, ORIGIN)
            .await
            .unwrap()
        {
            SignInStep::Done(a) => a,
            _ => panic!("expected to be signed in"),
        };
        assert!(a.passkeys().await.unwrap().is_empty());
        assert!(matches!(
            a.add_passkey_start("not the password").await,
            Err(SyncError::WrongPassword)
        ));
        let opts = a.add_passkey_start(PASSWORD).await.unwrap();
        let mut pk = Passkey::new();
        let made = pk.create(&serde_json::to_value(&opts).unwrap());
        let new = NewPasskey {
            client_data_json: unb64(&made["client_data_json"]),
            attestation_object: unb64(&made["attestation_object"]),
        };
        let list = a.add_passkey(PASSWORD, "Bitwarden", new).await.unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "Bitwarden");

        let opts = opnterm_sync::passkey::passkey_sign_in_start(&c)
            .await
            .unwrap();
        let got = pk.get(&serde_json::to_value(&opts).unwrap());
        let answer = PasskeyAssertion {
            credential_id: unb64(&got["credential_id"]),
            client_data_json: unb64(&got["client_data_json"]),
            authenticator_data: unb64(&got["authenticator_data"]),
            signature: unb64(&got["signature"]),
        };
        let (mut b, part, account) = passkey_sign_in(&c, connect, answer, None, ORIGIN)
            .await
            .unwrap();
        assert!(part.is_none() && account.is_none());
        assert!(b.is_locked());
        assert_eq!(b.user().email, "admin@example.com");
        assert!(b.unlock("wrong password").is_err());
        b.unlock(PASSWORD).unwrap();
        assert!(!b.is_locked());
        let id = list[0].id;
        assert!(b.remove_passkey(id).await.unwrap().is_empty());
    });
    s.stop();
}

/// A passkey's answer to `opts`, without the sign-in's device name.
fn answer(pk: &mut Passkey, opts: &Value) -> Value {
    let mut a = pk.get(opts);
    a.as_object_mut().unwrap().remove("device_name");
    a
}

fn unlock_start(s: &Server, access: &str) -> Value {
    let (st, opts) = s.post_auth("/v1/account/device-unlocks/start", access, &json!({}));
    assert_eq!(st, 200, "{opts}");
    opts
}

#[test]
fn passkey_unlock_on_a_device_is_released_only_to_its_passkey() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, v) = with_admin(dir.path());
    let token = access(&v);
    let mut pk = Passkey::new();
    let mut other = Passkey::new();
    add_passkey(&s, &token, &admin, &pk, "Bitwarden");
    add_passkey(&s, &token, &admin, &other, "Phone");

    // Setting up takes the master password and a fresh answer.
    let opts = unlock_start(&s, &token);
    let body = json!({"current_auth_key": b64(&[9u8; 32]), "answer": answer(&mut pk, &opts)});
    let (st, e) = s.post_auth("/v1/account/device-unlocks", &token, &body);
    assert_eq!(st, 401, "{e}");
    let opts = unlock_start(&s, &token);
    let body = json!({"current_auth_key": b64(&admin.auth_key), "answer": answer(&mut pk, &opts)});
    let (st, made) = s.post_auth("/v1/account/device-unlocks", &token, &body);
    assert_eq!(st, 200, "{made}");
    let id = made["id"].as_str().unwrap().to_string();
    let part = unb64(&made["secret"]);
    assert_eq!(part.len(), 32);
    // The same challenge works once.
    let (st, _) = s.post_auth("/v1/account/device-unlocks", &token, &body);
    assert_eq!(st, 400);

    // A sign-in with that passkey, naming the device, gets the part.
    let opts = start(&s);
    let mut req = pk.get(&opts);
    req["device_unlock"] = json!(id);
    let (st, v) = s.post("/v1/login/passkey", &req);
    assert_eq!(st, 200, "{v}");
    assert_eq!(unb64(&v["device_unlock_secret"]), part);
    let token = access(&v);
    // Without naming it, or with the other passkey: nothing.
    let (_, v) = s.post("/v1/login/passkey", &pk.get(&start(&s)));
    assert!(v.get("device_unlock_secret").is_none(), "{v}");
    let mut req = other.get(&start(&s));
    req["device_unlock"] = json!(id);
    let (_, v) = s.post("/v1/login/passkey", &req);
    assert_eq!(v["status"], "ok");
    assert!(v.get("device_unlock_secret").is_none(), "{v}");

    // On the lock screen: the passkey's answer opens it, another refuses.
    let open = format!("/v1/account/device-unlocks/{id}/open");
    let opts = unlock_start(&s, &token);
    let (st, e) = s.post_auth(&open, &token, &json!({"answer": answer(&mut other, &opts)}));
    assert_eq!(st, 400, "{e}");
    let opts = unlock_start(&s, &token);
    let (st, got) = s.post_auth(&open, &token, &json!({"answer": answer(&mut pk, &opts)}));
    assert_eq!(st, 200, "{got}");
    assert_eq!(unb64(&got["secret"]), part);
    // A sign-in challenge is not an unlock challenge.
    let opts = start(&s);
    let (st, _) = s.post_auth(&open, &token, &json!({"answer": answer(&mut pk, &opts)}));
    assert_eq!(st, 400);

    // Removing the passkey removes the device's part.
    let (_, list) = s.get_auth("/v1/account/passkeys", &token);
    let pk_id = list["passkeys"][0]["id"].as_str().unwrap().to_string();
    let (st, _) = s.delete_auth(&format!("/v1/account/passkeys/{pk_id}"), &token);
    assert_eq!(st, 200);
    let opts = unlock_start(&s, &token);
    let (st, _) = s.post_auth(&open, &token, &json!({"answer": answer(&mut other, &opts)}));
    assert_eq!(st, 404);

    // Set up again with the other passkey, then turned off by the admin:
    // gone, and no new one.
    let opts = unlock_start(&s, &token);
    let body =
        json!({"current_auth_key": b64(&admin.auth_key), "answer": answer(&mut other, &opts)});
    let (st, made) = s.post_auth("/v1/account/device-unlocks", &token, &body);
    assert_eq!(st, 200, "{made}");
    let id = made["id"].as_str().unwrap().to_string();
    let (_, settings) = s.get_auth("/v1/admin/settings", &token);
    assert_eq!(settings["device_unlock"], true);
    let (_, info) = s.get("/v1/info");
    assert_eq!(info["device_unlock"], true);
    let mut off = settings.clone();
    off["device_unlock"] = json!(false);
    let (st, saved) = s.put_auth("/v1/admin/settings", &token, &off);
    assert_eq!(st, 200, "{saved}");
    assert_eq!(saved["device_unlock"], false);
    let (st, _) = s.post_auth("/v1/account/device-unlocks/start", &token, &json!({}));
    assert_eq!(st, 400);
    let mut req = other.get(&start(&s));
    req["device_unlock"] = json!(id);
    let (_, v) = s.post("/v1/login/passkey", &req);
    assert!(v.get("device_unlock_secret").is_none(), "{v}");
    off["device_unlock"] = json!(true);
    s.put_auth("/v1/admin/settings", &token, &off);
    let mut req = other.get(&start(&s));
    req["device_unlock"] = json!(id);
    let (_, v) = s.post("/v1/login/passkey", &req);
    assert!(
        v.get("device_unlock_secret").is_none(),
        "removed, not only hidden: {v}"
    );
    s.stop();
}

#[test]
fn a_new_master_password_removes_passkey_unlock() {
    let dir = tempfile::tempdir().unwrap();
    let (s, admin, v) = with_admin(dir.path());
    let token = access(&v);
    let mut pk = Passkey::new();
    add_passkey(&s, &token, &admin, &pk, "Bitwarden");
    let opts = unlock_start(&s, &token);
    let body = json!({"current_auth_key": b64(&admin.auth_key), "answer": answer(&mut pk, &opts)});
    let (st, made) = s.post_auth("/v1/account/device-unlocks", &token, &body);
    assert_eq!(st, 200, "{made}");
    let id = made["id"].as_str().unwrap().to_string();
    let (_vault, header, _rec, auth) =
        opnterm_vault::create_server_vault("a brand new master password", client_kdf()).unwrap();
    let body = json!({
        "current_auth_key": b64(&admin.auth_key),
        "new_auth_key": b64(auth.as_bytes()),
        "new_salt": b64(&header.salt),
        "new_kdf": {"m_kib": header.kdf.m_kib, "t": header.kdf.t, "p": header.kdf.p},
        "new_vault_header": b64(&serde_json::to_vec(&header).unwrap()),
    });
    let (st, v) = s.post_auth("/v1/account/password", &token, &body);
    assert_eq!(st, 200, "{v}");
    let mut req = pk.get(&start(&s));
    req["device_unlock"] = json!(id);
    let (_, v) = s.post("/v1/login/passkey", &req);
    assert_eq!(v["status"], "ok", "{v}");
    assert!(v.get("device_unlock_secret").is_none(), "{v}");
    // Removing an unknown one is no error (signing out twice).
    let t = access(&v);
    let (st, _) = s.delete_auth(&format!("/v1/account/device-unlocks/{id}"), &t);
    assert_eq!(st, 200);
    s.stop();
}

#[test]
fn unlock_with_the_account_needs_a_sessions_key_and_an_admin() {
    let dir = tempfile::tempdir().unwrap();
    let (s, _admin, v) = with_admin(dir.path());
    let token = access(&v);
    // Off by default, and no turning it on without a sessions key.
    let (_, info) = s.get("/v1/info");
    assert_eq!(info["account_unlock"], false, "{info}");
    let (_, mut settings) = s.get_auth("/v1/admin/settings", &token);
    assert_eq!(settings["account_unlock"], false, "{settings}");
    settings["account_unlock"] = json!(true);
    let (st, e) = s.put_auth("/v1/admin/settings", &token, &settings);
    assert_eq!(st, 400, "{e}");
    assert!(
        e["message"]
            .as_str()
            .unwrap()
            .contains("OPNTERM_SESSIONS_KEY"),
        "{e}"
    );
    s.stop();
}

#[test]
fn unlock_with_the_account_releases_the_keys_to_any_passkey_sign_in() {
    let dir = tempfile::tempdir().unwrap();
    let key = b64(&[7u8; 32]);
    let (s, admin, v) = with_admin_env(dir.path(), &[("OPNTERM_SESSIONS_KEY", &key)]);
    let token = access(&v);
    let mut pk = Passkey::new();
    let mut other = Passkey::new();
    add_passkey(&s, &token, &admin, &pk, "Bitwarden");
    add_passkey(&s, &token, &admin, &other, "Phone");
    let part = [5u8; 32];
    let sealed = vec![1u8, 2, 3, 4, 5, 6, 7, 8];
    let enroll = |auth: &[u8]| json!({"current_auth_key": b64(auth), "part": b64(&part), "sealed": b64(&sealed)});

    // Not allowed until an admin turns it on.
    let (st, _) = s.post_auth(
        "/v1/account/account-unlock",
        &token,
        &enroll(&admin.auth_key),
    );
    assert_eq!(st, 400);
    let (_, mut settings) = s.get_auth("/v1/admin/settings", &token);
    settings["account_unlock"] = json!(true);
    let (st, saved) = s.put_auth("/v1/admin/settings", &token, &settings);
    assert_eq!(st, 200, "{saved}");
    let (_, info) = s.get("/v1/info");
    assert_eq!(info["account_unlock"], true, "{info}");

    // Turning it on takes the master password.
    let (st, _) = s.post_auth("/v1/account/account-unlock", &token, &enroll(&[9u8; 32]));
    assert_eq!(st, 401);
    let (_, status) = s.get_auth("/v1/account/account-unlock", &token);
    assert_eq!(status["on"], false, "{status}");
    let (st, status) = s.post_auth(
        "/v1/account/account-unlock",
        &token,
        &enroll(&admin.auth_key),
    );
    assert_eq!(st, 200, "{status}");
    assert_eq!(status["on"], true);
    // The database keeps the part sealed, never as it was sent.
    {
        let c = rusqlite::Connection::open(db_path(dir.path())).unwrap();
        let kept: Vec<u8> = c
            .query_row("SELECT part FROM account_unlocks", [], |r| r.get(0))
            .unwrap();
        assert!(!kept.windows(32).any(|w| w == part), "the part is sealed");
    }

    // Any of the account's passkeys signs in with it.
    for p in [&mut pk, &mut other] {
        let (st, v) = s.post("/v1/login/passkey", &p.get(&start(&s)));
        assert_eq!(st, 200, "{v}");
        assert_eq!(unb64(&v["account_unlock"]["part"]), part);
        assert_eq!(unb64(&v["account_unlock"]["sealed"]), sealed);
    }
    // A password sign-in doesn't need it, and doesn't get it.
    let (_, v) = s.post("/v1/login", &admin.login_body());
    assert!(v.get("account_unlock").is_none(), "{v}");

    // On the lock screen: a passkey's answer to an unlock challenge.
    let opts = unlock_start(&s, &token);
    let (st, got) = s.post_auth(
        "/v1/account/account-unlock/open",
        &token,
        &json!({"answer": answer(&mut other, &opts)}),
    );
    assert_eq!(st, 200, "{got}");
    assert_eq!(unb64(&got["part"]), part);
    // A sign-in challenge is not an unlock challenge.
    let opts = start(&s);
    let (st, _) = s.post_auth(
        "/v1/account/account-unlock/open",
        &token,
        &json!({"answer": answer(&mut pk, &opts)}),
    );
    assert_eq!(st, 400);

    // Turned off by its owner: gone.
    let (st, _) = s.delete_auth("/v1/account/account-unlock", &token);
    assert_eq!(st, 200);
    let (_, v) = s.post("/v1/login/passkey", &pk.get(&start(&s)));
    assert!(v.get("account_unlock").is_none(), "{v}");
    let opts = unlock_start(&s, &token);
    let (st, _) = s.post_auth(
        "/v1/account/account-unlock/open",
        &token,
        &json!({"answer": answer(&mut pk, &opts)}),
    );
    assert_eq!(st, 404);

    // On again, then a new master password removes it.
    let (st, _) = s.post_auth(
        "/v1/account/account-unlock",
        &token,
        &enroll(&admin.auth_key),
    );
    assert_eq!(st, 200);
    let (_vault, header, _rec, auth) =
        opnterm_vault::create_server_vault("a brand new master password", client_kdf()).unwrap();
    let body = json!({
        "current_auth_key": b64(&admin.auth_key),
        "new_auth_key": b64(auth.as_bytes()),
        "new_salt": b64(&header.salt),
        "new_kdf": {"m_kib": header.kdf.m_kib, "t": header.kdf.t, "p": header.kdf.p},
        "new_vault_header": b64(&serde_json::to_vec(&header).unwrap()),
    });
    let (st, v) = s.post_auth("/v1/account/password", &token, &body);
    assert_eq!(st, 200, "{v}");
    let (_, v) = s.post("/v1/login/passkey", &pk.get(&start(&s)));
    assert_eq!(v["status"], "ok", "{v}");
    assert!(v.get("account_unlock").is_none(), "{v}");
    let token = access(&v);

    // On again (the new password), then the admin turns it off: gone for
    // every account, not only hidden.
    let (st, _) = s.post_auth(
        "/v1/account/account-unlock",
        &token,
        &enroll(auth.as_bytes()),
    );
    assert_eq!(st, 200);
    let (_, mut settings) = s.get_auth("/v1/admin/settings", &token);
    settings["account_unlock"] = json!(false);
    s.put_auth("/v1/admin/settings", &token, &settings);
    settings["account_unlock"] = json!(true);
    s.put_auth("/v1/admin/settings", &token, &settings);
    let (_, status) = s.get_auth("/v1/account/account-unlock", &token);
    assert_eq!(status["on"], false, "{status}");
    s.stop();
}
