// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_core::model::{HostSettings, Workspace, WorkspaceKind};
use opnterm_proto::{ApiError, ErrorCode, InfoResponse};
use opnterm_state::*;
use opnterm_sync::{JoinToken, SyncError};

const TOK: &str = "AbCdEfGhIjKlMnOpQrStUvWxYz012345";
const PW: &str = "a long master password";

fn info(setup_needed: bool, registration_open: bool) -> InfoResponse {
    InfoResponse {
        account_unlock: None,
        history_days: None,
        server_version: "0.3.1".into(),
        api_version: 1,
        registration_open,
        setup_needed,
        require_2fa: false,
        sessions_key: None,
        browser_terminals: None,
        remember_days: None,
        monitoring: None,
        device_unlock: None,
    }
}

fn at_account(addr: &str, i: InfoResponse) -> AddServerFlow {
    let mut f = AddServerFlow::default();
    assert_eq!(f.step, ServerStep::Choose);
    f.choose_server();
    assert!(matches!(f.submit_address(addr), AddressAction::Check(_)));
    assert!(f.busy);
    f.server_checked(Ok(i));
    assert_eq!(f.step, ServerStep::Account);
    f
}

#[test]
fn found_text_matches_the_mockup() {
    assert_eq!(
        server_found_text(&info(false, false)),
        "OpnTerm server 0.3.1 found \u{b7} registration closed"
    );
    assert_eq!(
        server_found_text(&info(false, true)),
        "OpnTerm server 0.3.1 found \u{b7} registration open"
    );
    assert!(server_found_text(&info(true, false)).ends_with("waiting for its first admin"));
}

#[test]
fn bad_and_public_http_addresses_are_refused() {
    let mut f = AddServerFlow::connect();
    assert_eq!(f.submit_address("ftp://x"), AddressAction::Nothing);
    assert!(
        f.error
            .as_deref()
            .unwrap()
            .contains("not a valid server address")
    );
    assert_eq!(
        f.submit_address("http://opnterm.example.net"),
        AddressAction::Nothing
    );
    assert!(f.error.as_deref().unwrap().contains("HTTPS"));
    assert!(!f.busy);
}

#[test]
fn lan_http_needs_confirmation_before_any_request() {
    let mut f = AddServerFlow::connect();
    assert_eq!(
        f.submit_address("http://192.168.1.5:8740"),
        AddressAction::ConfirmHttp
    );
    assert_eq!(f.step, ServerStep::ConfirmHttp);
    assert!(!f.busy, "nothing is sent before the user confirms");
    let addr = f.confirm_plain_http().unwrap();
    assert_eq!(addr.base, "http://192.168.1.5:8740");
    assert!(f.plain_http_confirmed());
    f.server_checked(Ok(info(false, false)));
    assert_eq!(f.step, ServerStep::Account);
    // Back and Continue again with the same address: no second warning.
    f.back();
    assert!(matches!(
        f.submit_address("http://192.168.1.5:8740/"),
        AddressAction::Check(_)
    ));
    // A different address asks again.
    f.server_checked(Err(SyncError::Network("x".into())));
    assert_eq!(f.step, ServerStep::Address);
    assert_eq!(
        f.submit_address("http://192.168.1.6"),
        AddressAction::ConfirmHttp
    );
    assert!(!f.plain_http_confirmed());
}

#[test]
fn localhost_http_needs_no_warning() {
    let mut f = AddServerFlow::connect();
    assert!(matches!(
        f.submit_address("http://localhost:8740"),
        AddressAction::Check(_)
    ));
}

#[test]
fn check_errors_are_shown() {
    let mut f = AddServerFlow::connect();
    f.submit_address("opnterm.example.net");
    f.server_checked(Err(SyncError::UnsupportedServer { server_api: 9 }));
    assert_eq!(f.step, ServerStep::Address);
    assert!(
        f.error
            .as_deref()
            .unwrap()
            .contains(opnterm_proto::hub::UPDATE_TO_SYNC)
    );
    assert!(!f.busy);
}

#[test]
fn tab_defaults() {
    let f = at_account("opnterm.example.net", info(false, false));
    assert_eq!(f.tab, AccountTab::SignIn);
    let f = at_account("opnterm.example.net", info(true, false));
    assert_eq!(f.tab, AccountTab::CreateAccount);
    let f = at_account(
        &format!("https://opnterm.example.net/invite/{TOK}"),
        info(false, false),
    );
    assert_eq!(f.tab, AccountTab::CreateAccount);
    assert_eq!(f.step_label(), "STEP 2 OF 2");
}

#[test]
fn sign_in_form_checks() {
    let mut f = at_account("opnterm.example.net", info(false, false));
    assert_eq!(f.submit_sign_in("no pe", PW), None);
    assert_eq!(
        f.error.as_deref(),
        Some("Enter your email address or user name.")
    );
    // A user name signs in like the email.
    assert_eq!(f.submit_sign_in(" Sam.Ops ", PW), Some("sam.ops".into()));
    f.busy = false;
    assert_eq!(f.submit_sign_in("me@example.com", ""), None);
    assert_eq!(
        f.submit_sign_in(" Me@Example.com ", PW),
        Some("me@example.com".into())
    );
    assert!(f.busy);
    f.auth_result(Err(SyncError::Api(ApiError {
        code: ErrorCode::InvalidCredentials,
        message: String::new(),
        retry_after: None,
        key_fp: None,
    })));
    assert_eq!(
        f.error.as_deref(),
        Some("Wrong email, user name or master password.")
    );
    assert_eq!(f.step, ServerStep::Account);
    f.submit_sign_in("me@example.com", PW).unwrap();
    f.auth_result(Ok(AuthNext::Done));
    assert_eq!(f.step, ServerStep::Done);
}

#[test]
fn create_form_checks_password_and_token() {
    let mut f = at_account("opnterm.example.net", info(false, false));
    f.set_tab(AccountTab::CreateAccount);
    assert_eq!(
        f.submit_create("me@example.com", "short", "short", ""),
        None
    );
    assert!(f.error.as_deref().unwrap().contains("at least 12"));
    assert_eq!(
        f.submit_create("me@example.com", PW, "other password!", ""),
        None
    );
    assert!(f.error.as_deref().unwrap().contains("do not match"));
    // Registration closed: an invite is needed.
    assert_eq!(f.submit_create("me@example.com", PW, PW, ""), None);
    assert!(f.error.as_deref().unwrap().contains("invite link"));
    assert_eq!(f.submit_create("me@example.com", PW, PW, "garbage!"), None);
    assert!(
        f.error
            .as_deref()
            .unwrap()
            .contains("not a valid setup or invite")
    );
    let (email, token) = f
        .submit_create(
            "me@example.com",
            PW,
            PW,
            &format!("https://opnterm.example.net/invite/{TOK}"),
        )
        .unwrap();
    assert_eq!(email, "me@example.com");
    assert_eq!(token, Some(JoinToken::Invite(TOK.into())));
}

#[test]
fn bare_token_is_setup_while_the_server_needs_its_admin() {
    let mut f = at_account("opnterm.example.net", info(true, false));
    let (_, token) = f.submit_create("me@example.com", PW, PW, TOK).unwrap();
    assert_eq!(token, Some(JoinToken::Setup(TOK.into())));
}

#[test]
fn token_from_the_pasted_server_link_is_used() {
    let mut f = at_account(
        &format!("http://localhost:8740/setup/{TOK}"),
        info(true, false),
    );
    assert_eq!(f.address.as_ref().unwrap().base, "http://localhost:8740");
    let (_, token) = f.submit_create("me@example.com", PW, PW, "").unwrap();
    assert_eq!(token, Some(JoinToken::Setup(TOK.into())));
}

/// A server from 0.3.1 on: it has its own set-up page.
fn web_info(setup_needed: bool, registration_open: bool) -> InfoResponse {
    InfoResponse {
        browser_terminals: Some(true),
        ..info(setup_needed, registration_open)
    }
}

#[test]
fn a_new_server_makes_its_first_account_on_its_web_page() {
    let mut f = at_account(
        &format!("https://opnterm.example.net/#setup={TOK}"),
        web_info(true, false),
    );
    assert!(f.server_has_web_setup());
    assert!(f.setup_on_web());
    assert!(f.offers_web_page());
    assert_eq!(f.tab, AccountTab::SignIn);
    // The web page gets the pasted setup link's token.
    assert_eq!(
        f.web_page_url().as_deref(),
        Some(format!("https://opnterm.example.net/#setup={TOK}").as_str())
    );
    // Neither form is sent from here.
    assert_eq!(f.submit_sign_in("me@example.com", PW), None);
    f.set_tab(AccountTab::CreateAccount);
    assert_eq!(f.submit_create("me@example.com", PW, PW, ""), None);
    assert!(!f.busy);
    // Without a token: the web page itself.
    let f = at_account("opnterm.example.net", web_info(true, false));
    assert!(f.setup_on_web());
    assert_eq!(
        f.web_page_url().as_deref(),
        Some("https://opnterm.example.net/")
    );
}

#[test]
fn an_older_server_keeps_the_apps_set_up() {
    let f = at_account("opnterm.example.net", info(true, false));
    assert!(!f.server_has_web_setup());
    assert!(!f.setup_on_web());
    assert_eq!(f.tab, AccountTab::CreateAccount);
}

#[test]
fn a_new_server_joins_with_an_invite_but_not_a_setup_link() {
    let f = at_account(
        &format!("https://opnterm.example.net/#invite={TOK}"),
        web_info(false, false),
    );
    assert_eq!(f.tab, AccountTab::CreateAccount);
    // A stale setup link: sign in.
    let mut f = at_account(
        &format!("https://opnterm.example.net/setup/{TOK}"),
        web_info(false, false),
    );
    assert_eq!(f.tab, AccountTab::SignIn);
    assert!(!f.setup_on_web());
    assert_eq!(
        f.web_page_url().as_deref(),
        Some("https://opnterm.example.net/")
    );
    f.set_tab(AccountTab::CreateAccount);
    assert_eq!(f.submit_create("me@example.com", PW, PW, ""), None);
    assert_eq!(f.error.as_deref(), Some(SETUP_ON_WEB));
    let (_, token) = f
        .submit_create(
            "me@example.com",
            PW,
            PW,
            &format!("https://opnterm.example.net/#invite={TOK}"),
        )
        .unwrap();
    assert_eq!(token, Some(JoinToken::Invite(TOK.into())));
}

#[test]
fn the_installers_temporary_password_offers_the_web_page() {
    let mut f = at_account("opnterm.example.net", web_info(false, false));
    assert!(!f.offers_web_page());
    f.submit_sign_in("admin", PW).unwrap();
    f.auth_result(Err(SyncError::AccountSetupOnWeb));
    assert_eq!(f.step, ServerStep::Account);
    assert!(f.offers_web_page());
    assert!(f.error.as_deref().unwrap().contains("temporary password"));
    // Signing in again clears it once the answer is in.
    f.submit_sign_in("admin", PW).unwrap();
    f.auth_result(Ok(AuthNext::Done));
    assert!(!f.offers_web_page());
}

#[test]
fn open_registration_needs_no_token() {
    let mut f = at_account("opnterm.example.net", info(false, true));
    f.set_tab(AccountTab::CreateAccount);
    let (_, token) = f.submit_create("me@example.com", PW, PW, "").unwrap();
    assert_eq!(token, None);
}

#[test]
fn new_account_shows_recovery_key_then_two_factor_setup() {
    let mut f = at_account("opnterm.example.net", info(true, false));
    f.submit_create("me@example.com", PW, PW, TOK).unwrap();
    f.auth_result(Ok(AuthNext::TotpSetup));
    assert_eq!(
        f.step,
        ServerStep::Recovery {
            stored: false,
            then: AuthNext::TotpSetup
        }
    );
    assert!(f.shows_one_time_secret());
    assert!(!f.continue_stored(), "needs I've stored it");
    f.toggle_stored();
    assert!(f.continue_stored());
    assert_eq!(f.step, ServerStep::TotpSetup);
    assert_eq!(f.submit_code("12 34"), None);
    assert!(f.error.as_deref().unwrap().contains("6-digit"));
    assert_eq!(f.submit_code("123 456"), Some("123456".into()));
    f.code_result(Ok(()), false);
    assert_eq!(f.step, ServerStep::RecoveryCodes { stored: false });
    assert!(f.shows_one_time_secret());
    f.toggle_stored();
    assert!(f.continue_stored());
    assert_eq!(f.step, ServerStep::Done);
}

#[test]
fn totp_code_step_with_recovery_code_and_retry() {
    let mut f = at_account("opnterm.example.net", info(false, false));
    f.submit_sign_in("me@example.com", PW).unwrap();
    f.auth_result(Ok(AuthNext::TotpCode));
    assert_eq!(
        f.step,
        ServerStep::TotpCode {
            recovery_code: false
        }
    );
    assert!(!f.shows_one_time_secret());
    let bad = SyncError::Api(ApiError {
        code: ErrorCode::TotpInvalid,
        message: String::new(),
        retry_after: None,
        key_fp: None,
    });
    f.submit_code("111111").unwrap();
    f.code_result(Err(bad.clone()), false);
    assert!(matches!(f.step, ServerStep::TotpCode { .. }));
    f.use_recovery_code(true);
    assert_eq!(f.submit_code("  "), None);
    assert_eq!(f.submit_code(" abcd-efgh "), Some("abcd-efgh".into()));
    // The challenge ran out: start over at the account step.
    f.code_result(Err(bad), true);
    assert_eq!(f.step, ServerStep::Account);
    assert!(f.error.as_deref().unwrap().ends_with("Sign in again."));
    f.submit_sign_in("me@example.com", PW).unwrap();
    f.auth_result(Ok(AuthNext::TotpCode));
    f.submit_code("123456").unwrap();
    f.code_result(Ok(()), false);
    assert_eq!(f.step, ServerStep::Done);
}

#[test]
fn busy_ignores_input() {
    let mut f = at_account("opnterm.example.net", info(false, false));
    f.submit_sign_in("me@example.com", PW).unwrap();
    assert_eq!(f.submit_sign_in("me@example.com", PW), None);
    f.back();
    assert_eq!(f.step, ServerStep::Account);
}

#[test]
fn totp_digits_and_codes_file() {
    assert_eq!(totp_digits("123456"), Some("123456".into()));
    assert_eq!(totp_digits("123-456"), Some("123456".into()));
    assert_eq!(totp_digits("12345"), None);
    assert_eq!(totp_digits("12345a"), None);
    let t = recovery_codes_file_text(
        &["aaaa-bbbb".into(), "cccc-dddd".into()],
        "opnterm.example.net",
        "me@example.com",
    );
    assert!(t.contains("aaaa-bbbb\ncccc-dddd\n"));
    assert!(t.contains("me@example.com on opnterm.example.net"));
}

#[test]
fn qr_code_for_an_otpauth_url() {
    let (w, m) = qr_modules(
        "otpauth://totp/OpnTerm:me%40example.com?secret=JBSWY3DPEHPK3PXP&issuer=OpnTerm",
    )
    .unwrap();
    assert_eq!(m.len(), w * w);
    assert!(w >= 21);
    // The top-left finder pattern: a dark 7x7 ring.
    assert!((0..7).all(|i| m[i] && m[6 * w + i] && m[i * w] && m[i * w + 6]));
    assert!(!m[w + 1]);
}

fn ws(name: &str, kind: WorkspaceKind) -> Workspace {
    Workspace {
        id: WorkspaceId::new(),
        name: name.into(),
        kind,
        defaults: HostSettings::default(),
    }
}

#[test]
fn local_names_and_existing_servers() {
    let list = vec![
        ws("Local", WorkspaceKind::Local),
        ws("Local 2", WorkspaceKind::Local),
        ws(
            "me@example.com",
            WorkspaceKind::Server {
                url: "https://opnterm.example.net".into(),
            },
        ),
    ];
    assert_eq!(next_local_name(&list, "Local"), "Local 3");
    assert_eq!(next_local_name(&[], "Local"), "Local");
    assert!(has_server_workspace(&list, "https://opnterm.example.net"));
    assert!(!has_server_workspace(&list, "https://other.example.net"));
    assert_eq!(server_workspace_name("me@example.com"), "me@example.com");
    assert!(plain_http_warning("nas.local").starts_with("nas.local does not use HTTPS"));
}

#[test]
fn status_labels() {
    assert_eq!(ServerStatus::SignedOut.label(), "signed out");
    assert_eq!(ServerStatus::Offline.label(), "offline");
}

#[test]
fn device_names() {
    assert_eq!(
        device_name("Steves-MacBook-Pro.local"),
        "Steves-MacBook-Pro"
    );
    assert_eq!(device_name(" box \n"), "box");
    assert!(!device_name("").is_empty());
}

#[test]
fn server_version_is_shown_only_when_it_looks_like_one() {
    assert_eq!(server_version_text("0.3.1"), "0.3.1");
    assert_eq!(server_version_text("1.0.0-rc.1+abc"), "1.0.0-rc.1+abc");
    assert_eq!(server_version_text(""), "unknown");
    assert_eq!(server_version_text("1.0 \u{202e}evil"), "unknown");
    assert_eq!(server_version_text(&"9".repeat(33)), "unknown");
    let mut i = info(false, false);
    i.server_version = "<b>hi</b>".into();
    assert!(server_found_text(&i).starts_with("OpnTerm server unknown found"));
}

#[test]
fn plain_http_warning_does_not_overpromise() {
    let w = plain_http_warning("nas.local");
    assert!(w.contains("change what is sent"));
    assert!(w.contains("never sent"));
    assert!(!w.contains("vault keys never leave"));
}

#[test]
fn one_resume_per_account_and_stale_results() {
    let (a, b) = (
        AccountId(uuid::Uuid::new_v4()),
        AccountId(uuid::Uuid::new_v4()),
    );
    let mut t = ResumeTracker::default();
    assert!(t.start(a, 1));
    assert!(t.is_running(a));
    // Locked and unlocked again (generation 2) while the first runs: no
    // second resume with the same refresh token.
    assert!(!t.start(a, 2));
    assert!(t.start(b, 1), "other accounts are independent");
    // The first one ends in generation 2 (unlocked again): applied late.
    assert_eq!(t.finish(a, Some(2)), ResumeVerdict::ApplyLate);
    assert!(!t.is_running(a));
    // Still locked when it ends: stale.
    assert!(t.start(a, 3));
    assert_eq!(t.finish(a, None), ResumeVerdict::Stale);
    // Same unlock: apply.
    assert_eq!(t.finish(b, Some(1)), ResumeVerdict::Apply);
    // Finishing something never started is stale.
    assert_eq!(t.finish(b, Some(1)), ResumeVerdict::Stale);
}
