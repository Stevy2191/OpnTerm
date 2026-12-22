// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_proto::*;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::json;
use uuid::Uuid;

fn rt<T: Serialize + DeserializeOwned + PartialEq + std::fmt::Debug>(v: T) {
    let s = serde_json::to_string(&v).unwrap();
    let back: T = serde_json::from_str(&s).unwrap();
    assert_eq!(v, back, "{s}");
}

fn kdf() -> KdfParamsWire {
    KdfParamsWire {
        m_kib: 65536,
        t: 3,
        p: 1,
    }
}
fn user() -> UserInfo {
    UserInfo {
        id: Uuid::nil(),
        email: "a@b.c".into(),
        is_admin: true,
        totp_enabled: false,
        recovery_enrolled: None,
        username: None,
    }
}
fn tokens() -> Tokens {
    Tokens {
        account_unlock: None,
        access_token: "at".into(),
        access_expires_in: 900,
        refresh_token: "rt".into(),
        user: user(),
        device_unlock_secret: None,
    }
}
fn admin_user() -> AdminUser {
    AdminUser {
        id: Uuid::nil(),
        email: "a@b.c".into(),
        is_admin: false,
        totp_enabled: true,
        disabled: false,
        created_at: 1,
        server_sessions: true,
        discovery: false,
        passkeys: None,
        moved: false,
    }
}

#[test]
fn b64_roundtrip_and_no_padding() {
    let b = B64::new(vec![0xff; 16]);
    let s = serde_json::to_string(&b).unwrap();
    assert_eq!(s, "\"_____________________w\"");
    assert!(!s.contains('='));
    let back: B64 = serde_json::from_str(&s).unwrap();
    assert_eq!(back, b);
    assert_eq!(back.as_bytes(), &[0xff; 16]);
    assert_eq!(back.len(), 16);
}

#[test]
fn b64_rejects_invalid() {
    assert!(serde_json::from_str::<B64>("\"!!!\"").is_err());
    assert!(serde_json::from_str::<B64>("\"AA==\"").is_err());
    assert!(serde_json::from_str::<B64>("5").is_err());
}

#[test]
fn login_response_tags() {
    let v = serde_json::to_value(LoginResponse::TotpRequired {
        challenge: "c".into(),
    })
    .unwrap();
    assert_eq!(v, json!({"status":"totp_required","challenge":"c"}));
    let v = serde_json::to_value(LoginResponse::TotpSetupRequired {
        challenge: "c".into(),
    })
    .unwrap();
    assert_eq!(v, json!({"status":"totp_setup_required","challenge":"c"}));
    let v = serde_json::to_value(LoginResponse::Ok(tokens())).unwrap();
    assert_eq!(
        v,
        json!({"status":"ok","access_token":"at","access_expires_in":900,"refresh_token":"rt",
               "user":{"id":"00000000-0000-0000-0000-000000000000","email":"a@b.c","is_admin":true,"totp_enabled":false}})
    );
    rt(LoginResponse::Ok(tokens()));
}

#[test]
fn error_code_json_and_status() {
    let e = ApiError {
        code: ErrorCode::RateLimited,
        message: "slow".into(),
        retry_after: Some(30),
        key_fp: None,
    };
    assert_eq!(
        serde_json::to_value(&e).unwrap(),
        json!({"code":"rate_limited","message":"slow","retry_after":30})
    );
    rt(e);
    use ErrorCode::*;
    let table = [
        (BadRequest, 400),
        (Unauthorized, 401),
        (InvalidCredentials, 401),
        (TotpInvalid, 401),
        (Forbidden, 403),
        (NotFound, 404),
        (RegistrationClosed, 403),
        (InviteInvalid, 400),
        (SetupTokenInvalid, 400),
        (EmailTaken, 409),
        (RateLimited, 429),
        (AccountDisabled, 403),
        (UnsupportedApiVersion, 400),
        (TwoFactorRequired, 403),
        (Internal, 500),
    ];
    for (c, s) in table {
        assert_eq!(c.http_status(), s, "{c:?}");
    }
}

#[test]
fn roundtrip_every_type() {
    let b = |n: usize| B64::new(vec![7; n]);
    rt(kdf());
    rt(InfoResponse {
        account_unlock: None,
        history_days: None,
        server_version: "0.1".into(),
        api_version: API_VERSION,
        registration_open: true,
        setup_needed: false,
        require_2fa: true,
        sessions_key: Some(b(32)),
        browser_terminals: Some(true),
        remember_days: None,
        monitoring: None,
        device_unlock: None,
    });
    rt(PreloginRequest {
        email: "a@b.c".into(),
    });
    rt(PreloginResponse {
        salt: b(16),
        kdf: kdf(),
    });
    rt(RegisterRequest {
        email: "a@b.c".into(),
        auth_key: b(32),
        salt: b(16),
        kdf: kdf(),
        vault_header: b(50),
        setup_token: Some("s".into()),
        invite_token: None,
        device_name: "mac".into(),
        recovery: Some(RecoveryEnrollRequest {
            recovery_auth: b(32),
            sealed: b(72),
        }),
    });
    rt(AccountRecoveryRequest {
        current_auth_key: b(32),
        recovery_auth: b(32),
        sealed: b(72),
    });
    rt(RecoveryStartRequest {
        email: "a@b.c".into(),
    });
    rt(RecoveryStartResponse {
        sealed: b(72),
        handoff: Some(b(72)),
    });
    rt(RecoveryResetRequest {
        email: "a@b.c".into(),
        recovery_auth: b(32),
        new_auth_key: b(32),
        new_salt: b(16),
        new_kdf: kdf(),
        new_vault_header: b(50),
        new_sealed: b(72),
        totp_code: Some("123456".into()),
    });
    // Older peers neither send nor expect the new fields.
    let old: RegisterRequest = serde_json::from_value(serde_json::json!({
        "email": "a@b.c", "auth_key": "AAAA", "salt": "AAAA",
        "kdf": {"m_kib": 65536, "t": 3, "p": 1}, "vault_header": "AAAA",
        "setup_token": null, "invite_token": null, "device_name": "mac"
    }))
    .unwrap();
    assert_eq!(old.recovery, None);
    let u = serde_json::to_value(user()).unwrap();
    assert!(u.get("recovery_enrolled").is_none(), "{u}");
    rt(LoginRequest {
        email: "a@b.c".into(),
        auth_key: b(32),
        device_name: "mac".into(),
    });
    rt(LoginResponse::TotpRequired {
        challenge: "c".into(),
    });
    rt(LoginResponse::TotpSetupRequired {
        challenge: "c".into(),
    });
    rt(TotpLoginRequest {
        challenge: "c".into(),
        code: "123456".into(),
    });
    rt(tokens());
    rt(user());
    rt(RefreshRequest {
        refresh_token: "r".into(),
    });
    rt(LogoutRequest {
        refresh_token: "r".into(),
    });
    rt(VaultResponse {
        vault_header: b(9),
        salt: b(16),
        kdf: kdf(),
    });
    rt(ChangePasswordRequest {
        current_auth_key: b(32),
        new_auth_key: b(32),
        new_salt: b(16),
        new_kdf: kdf(),
        new_vault_header: b(9),
    });
    rt(TotpSetupRequest {
        challenge: None,
        current_auth_key: None,
    });
    rt(TotpSetupRequest {
        challenge: None,
        current_auth_key: Some(b(32)),
    });
    // Both fields are optional on the wire.
    let empty: TotpSetupRequest = serde_json::from_str("{}").unwrap();
    assert_eq!(empty.challenge, None);
    assert_eq!(empty.current_auth_key, None);
    rt(TotpSetupResponse {
        secret_base32: "ABC".into(),
        otpauth_url: "otpauth://x".into(),
    });
    rt(TotpConfirmRequest {
        code: "1".into(),
        challenge: Some("c".into()),
    });
    rt(TotpConfirmResponse {
        recovery_codes: vec!["a".into(); 10],
        tokens: Some(tokens()),
    });
    rt(TotpDisableRequest {
        current_auth_key: b(32),
        code: "1".into(),
    });
    rt(AdminSettings {
        account_unlock: None,
        history_days: None,
        registration_open: false,
        require_2fa: true,
        web_client: None,
        server_sessions: None,
        signin_animation: None,
        update_check: None,
        server_sessions_new_accounts: None,
        discovery: None,
        remember_days: None,
        monitoring: None,
        device_unlock: None,
        session_limits: None,
    });
    rt(AdminSettings {
        account_unlock: None,
        history_days: None,
        registration_open: true,
        require_2fa: false,
        web_client: Some(true),
        server_sessions: Some(opnterm_proto::server_sessions::Policy {
            per_session: true,
            stored: false,
        }),
        signin_animation: None,
        update_check: None,
        server_sessions_new_accounts: None,
        discovery: None,
        remember_days: None,
        monitoring: None,
        device_unlock: None,
        session_limits: Some(opnterm_proto::server_sessions::Limits {
            max_per_user: 20,
            max_total: 200,
            idle_hours: 8,
            idle_tmux_hours: 24,
        }),
    });
    // Older peers neither send nor expect the field.
    let old: AdminSettings =
        serde_json::from_str(r#"{"registration_open":true,"require_2fa":false}"#).unwrap();
    assert_eq!(old.web_client, None);
    assert!(!serde_json::to_string(&old).unwrap().contains("web_client"));
    assert_eq!(old.server_sessions, None);
    assert_eq!(old.session_limits, None);
    assert!(
        !serde_json::to_string(&old)
            .unwrap()
            .contains("server_sessions")
    );
    // An older server's user list and info have no server-session fields.
    let u: AdminUser = serde_json::from_str(
        r#"{"id":"00000000-0000-0000-0000-000000000000","email":"a@b.c","is_admin":false,"totp_enabled":false,"disabled":false,"created_at":1}"#,
    )
    .unwrap();
    assert!(!u.server_sessions);
    rt(CreateInviteResponse {
        token: "t".into(),
        url: "u".into(),
        expires_at: 5,
    });
    rt(admin_user());
    rt(AdminUsersResponse {
        users: vec![admin_user()],
    });
    rt(DisableUserRequest { disabled: true });
    rt(Empty {});
    assert_eq!(serde_json::to_string(&Empty {}).unwrap(), "{}");
    rt(ApiError {
        code: ErrorCode::Internal,
        message: "m".into(),
        retry_after: None,
        key_fp: None,
    });
}

#[test]
fn unknown_fields_ignored() {
    let r: PreloginRequest = serde_json::from_str(r#"{"email":"a@b.c","future":1}"#).unwrap();
    assert_eq!(r.email, "a@b.c");
    let l: LoginResponse =
        serde_json::from_str(r#"{"status":"totp_required","challenge":"c","x":[1]}"#).unwrap();
    assert_eq!(
        l,
        LoginResponse::TotpRequired {
            challenge: "c".into()
        }
    );
    let _: Empty = serde_json::from_str(r#"{"a":1}"#).unwrap();
}

#[test]
fn normalize_email_cases() {
    assert_eq!(
        normalize_email(" Bob@Example.COM ").as_deref(),
        Some("bob@example.com")
    );
    for bad in ["", "a@b", "a@@b.c", "a b@c.d", "@x.y", "x@.", "x@y.", "x@"] {
        assert_eq!(normalize_email(bad), None, "{bad:?}");
    }
    let long = format!("{}@b.c", "a".repeat(251));
    assert_eq!(normalize_email(&long), None);
}

#[test]
fn admin_user_disable_path() {
    let id = Uuid::nil();
    assert_eq!(
        paths::admin_user_disable(id),
        "/v1/admin/users/00000000-0000-0000-0000-000000000000/disable"
    );
    assert_eq!(API_VERSION, 1);
    assert_eq!(API_VERSION_HEADER, "OpnTerm-Api");
    assert_eq!(paths::SETUP_PAGE, "/setup/");
}

#[test]
fn b64_debug_redacted() {
    let b = B64::new(vec![0x41, 0x42, 0x43, 0x44, 0x45]);
    let s = format!("{b:?}");
    assert_eq!(s, "B64(<5 bytes>)");
    let s = format!(
        "{:?}",
        PreloginResponse {
            salt: b,
            kdf: kdf()
        }
    );
    assert!(!s.contains("65, 66") && !s.contains("QUJD"), "{s}");
}

#[test]
fn tokens_debug_redacted() {
    let t = Tokens {
        account_unlock: Some(AccountUnlockSecret {
            part: B64(b"secret-account-part".to_vec()),
            sealed: B64(b"secret-account-keys".to_vec()),
        }),
        access_token: "secret-access-value".into(),
        access_expires_in: 900,
        refresh_token: "secret-refresh-value".into(),
        user: user(),
        device_unlock_secret: Some(B64(b"secret-unlock-part".to_vec())),
    };
    let s = format!("{t:?}");
    assert!(!s.contains("secret-access-value"), "{s}");
    assert!(!s.contains("secret-refresh-value"), "{s}");
    assert!(!s.contains("c2VjcmV0") && !s.contains("115, 101"), "{s}");
    let d = format!(
        "{:?}",
        DeviceUnlockSecret {
            id: Uuid::nil(),
            secret: B64(b"secret-unlock-part".to_vec())
        }
    );
    assert!(!d.contains("c2VjcmV0") && !d.contains("115, 101"), "{d}");
    let e = format!(
        "{:?}",
        AccountUnlockEnrollRequest {
            current_auth_key: B64(b"secret-auth-key".to_vec()),
            part: B64(b"secret-account-part".to_vec()),
            sealed: B64(b"secret-account-keys".to_vec()),
        }
    );
    assert!(!e.contains("c2VjcmV0") && !e.contains("115, 101"), "{e}");
    assert!(
        s.contains("access_expires_in: 900") && s.contains("a@b.c"),
        "{s}"
    );
    let s = format!("{:?}", LoginResponse::Ok(t));
    assert!(!s.contains("secret-"), "{s}");
}

#[test]
fn unknown_error_code_parses() {
    let e: ApiError =
        serde_json::from_value(json!({"code":"some_future_code","message":"x"})).unwrap();
    assert_eq!(e.code, ErrorCode::Unknown);
    assert_eq!(ErrorCode::Unknown.http_status(), 500);
    let e: ApiError = serde_json::from_value(json!({"code":"email_taken","message":"x"})).unwrap();
    assert_eq!(e.code, ErrorCode::EmailTaken);
}

#[test]
fn animation_ids_and_preferences() {
    for ok in [
        DEFAULT_SIGNIN_ANIMATION,
        "real_blood",
        "off",
        "a",
        "live_wire2",
    ] {
        assert!(valid_animation_id(ok), "{ok}");
    }
    for bad in ["", "Molten", "1st", "_x", "a-b", "a b", &"x".repeat(33)] {
        assert!(!valid_animation_id(bad), "{bad}");
    }
    rt(AccountPreferences {
        signin_animation: Some("real_blood".into()),
        server_signin_animation: Some(DEFAULT_SIGNIN_ANIMATION.into()),
    });
    // The server accepts and sends only these; a removed animation is not
    // known, and reads as the default (never an error).
    assert_eq!(DEFAULT_SIGNIN_ANIMATION, "match_skin");
    for ok in ["match_skin", "off", "real_blood"] {
        assert!(known_signin_animation(ok), "{ok}");
        assert_eq!(read_signin_animation(ok), ok);
    }
    for gone in [
        "molten_pour",
        "torn_open",
        "pressure_release",
        "live_wire",
        "",
        "x",
    ] {
        assert!(!known_signin_animation(gone), "{gone}");
        assert_eq!(read_signin_animation(gone), "match_skin", "{gone}");
    }
    // A PUT body: the server's default left out.
    let p: AccountPreferences = serde_json::from_value(json!({"signin_animation": null})).unwrap();
    assert_eq!(p, AccountPreferences::default());
    // Older servers send neither of the new admin settings.
    let s: AdminSettings =
        serde_json::from_value(json!({"registration_open": true, "require_2fa": false})).unwrap();
    assert_eq!((s.signin_animation, s.update_check), (None, None));
}

#[test]
fn user_names() {
    use opnterm_proto::{LoginName, normalize_username, username_from_email};
    assert_eq!(normalize_username(" Sam.Ops "), Some("sam.ops".into()));
    assert_eq!(normalize_username("a_b-c9"), Some("a_b-c9".into()));
    for bad in ["", "-x", ".x", "a b", "é", "a@b", &"x".repeat(33)] {
        assert_eq!(normalize_username(bad), None, "{bad}");
    }
    assert_eq!(username_from_email("J.Doe+ops@example.com"), "j.doe-ops");
    assert_eq!(username_from_email("+++@example.com"), "user");
    assert_eq!(
        username_from_email(&format!("{}@x.io", "a".repeat(60))).len(),
        32
    );
    assert_eq!(
        LoginName::parse(" Me@Example.com "),
        Some(LoginName::Email("me@example.com".into()))
    );
    assert_eq!(
        LoginName::parse("Admin"),
        Some(LoginName::Username("admin".into()))
    );
    assert_eq!(LoginName::parse("bad@"), None);
    assert_eq!(LoginName::parse("no spaces"), None);
}

#[test]
fn workspace_taken_carries_the_kept_key() {
    let e: ApiError = serde_json::from_value(
        json!({"code": "workspace_taken", "message": "m", "key_fp": "wk:00"}),
    )
    .unwrap();
    assert_eq!(
        (e.code, e.key_fp.as_deref()),
        (ErrorCode::WorkspaceTaken, Some("wk:00"))
    );
    assert_eq!(ErrorCode::WorkspaceTaken.http_status(), 409);
    assert_eq!(ErrorCode::WorkspaceMoved.http_status(), 409);
    assert_eq!(ErrorCode::NotMoved.http_status(), 403);
    let old: ApiError =
        serde_json::from_value(json!({"code": "forbidden", "message": "m"})).unwrap();
    assert_eq!(old.key_fp, None);
}
