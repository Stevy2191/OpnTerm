// SPDX-License-Identifier: GPL-3.0-or-later
//! Creating an account in this tab: the first admin's (with the setup token
//! the server printed), an invited person's, or anyone's while the server
//! is open for registration. The vault and its keys are made here, as the
//! apps make them; the server gets only what the apps send it (the auth
//! key, the salt, the sealed vault header).
//!
//! Also two-factor set-up, when the server requires it before the first
//! session, and the QR code for the authenticator app.

use crate::account::{DEVICE_NAME, SignInStep, WebAccount};
use opnterm_proto::TotpSetupResponse;
use opnterm_sync::{
    JoinToken, PendingSignIn, ServerAddress, ServerClient, SignInOutcome, SyncError, Transport,
};
use zeroize::Zeroizing;

/// The shortest master password: the apps' rule
/// (`opnterm_state::unlock::MIN_PASSWORD_CHARS`).
pub const MIN_PASSWORD_CHARS: usize = 12;

/// What is wrong with a new master password and its confirmation, in the
/// user's words; `None` when it will do.
pub fn password_problem(password: &str, confirm: &str) -> Option<String> {
    if password.chars().count() < MIN_PASSWORD_CHARS {
        return Some(format!("Use at least {MIN_PASSWORD_CHARS} characters."));
    }
    if password != confirm {
        return Some("The two passwords do not match.".into());
    }
    None
}

/// The setup or invite token in a link to this page
/// (`https://server/#setup=<token>`, `.../#invite=<token>`, or the older
/// `/setup/<token>` and `/invite/<token>` forms).
pub fn token_in_link(href: &str) -> Option<JoinToken> {
    ServerAddress::parse(href).ok()?.token
}

/// A token typed or pasted into the token field: a link or the bare token.
/// A bare token is the setup token while the server has no account yet,
/// otherwise an invite.
pub fn token_in_field(text: &str, setup_needed: bool) -> Result<Option<JoinToken>, SyncError> {
    opnterm_sync::parse_join_token(text, setup_needed)
}

/// A new account.
pub struct Created<T> {
    /// The recovery key, to show once: it is the only way back in if the
    /// master password is lost.
    pub recovery: Zeroizing<String>,
    /// Signed in, or two-factor to set up first (the server requires it).
    pub next: SignInStep<T>,
}

/// Creates the account: one Argon2 run in this tab, then `register`.
pub async fn create_account<T: Transport>(
    client: &ServerClient<T>,
    account_client: impl FnOnce() -> ServerClient<T>,
    email: &str,
    password: &str,
    token: Option<JoinToken>,
    server_url: &str,
) -> Result<Created<T>, SyncError> {
    let out = opnterm_sync::create_account(client, email, password, DEVICE_NAME, token).await?;
    Ok(created(out, account_client, server_url))
}

fn created<T: Transport>(
    out: opnterm_sync::CreateOutcome,
    account_client: impl FnOnce() -> ServerClient<T>,
    server_url: &str,
) -> Created<T> {
    let recovery = Zeroizing::new(out.recovery.to_display());
    let next = match out.next {
        SignInOutcome::SignedIn(s) => {
            SignInStep::Done(Box::new(WebAccount::new(account_client(), s, server_url)))
        }
        SignInOutcome::TotpSetupRequired(p) => SignInStep::NeedsTwoFactorSetup(p),
        // `create_account` refuses these itself; kept for completeness.
        SignInOutcome::TotpRequired(p) => SignInStep::NeedsCode(p),
        SignInOutcome::AccountSetupRequired(p) => SignInStep::NeedsMasterPassword(p),
    };
    Created { recovery, next }
}

/// The first sign-in of an account the installer made: the vault is made
/// in this tab with the chosen master password (one Argon2 run) and the
/// temporary password stops working. Like a new account, it has a
/// recovery key to show once.
pub async fn finish_account_setup<T: Transport>(
    client: &ServerClient<T>,
    account_client: impl FnOnce() -> ServerClient<T>,
    pending: opnterm_sync::PendingAccountSetup,
    password: &str,
    server_url: &str,
) -> Result<Created<T>, SyncError> {
    let out = opnterm_sync::complete_account_setup(client, pending, password, DEVICE_NAME).await?;
    Ok(created(out, account_client, server_url))
}

/// Starts the two-factor set-up the server requires before the first
/// session: the secret and the `otpauth://` link for the QR code.
pub async fn start_required_two_factor<T: Transport>(
    client: &ServerClient<T>,
    pending: &PendingSignIn,
) -> Result<TotpSetupResponse, SyncError> {
    opnterm_sync::start_totp_setup(client, pending).await
}

/// Finishes it with a code from the authenticator app: signed in, with the
/// one-time recovery codes (show them once). A refused code gives the
/// pending sign-in back (try again); `None` means start over.
pub async fn finish_required_two_factor<T: Transport>(
    client: ServerClient<T>,
    pending: PendingSignIn,
    code: &str,
    server_url: &str,
) -> Result<(Box<WebAccount<T>>, Vec<String>), (SyncError, Option<PendingSignIn>)> {
    let (s, codes) = opnterm_sync::confirm_totp_setup(&client, pending, code).await?;
    Ok((Box::new(WebAccount::new(client, s, server_url)), codes))
}

/// `text` as a QR code in SVG, black on white with a quiet zone, for an
/// `<img>` (`None` if it is too long for one).
pub fn qr_svg(text: &str) -> Option<String> {
    let code = qrcode::QrCode::new(text.as_bytes()).ok()?;
    let width = code.width();
    let colors = code.to_colors();
    let quiet = 4;
    let size = width + 2 * quiet;
    let mut path = String::new();
    for (i, c) in colors.iter().enumerate() {
        if *c == qrcode::Color::Dark {
            let (x, y) = (i % width + quiet, i / width + quiet);
            path.push_str(&format!("M{x} {y}h1v1h-1z"));
        }
    }
    Some(format!(
        "<svg xmlns='http://www.w3.org/2000/svg' viewBox='0 0 {size} {size}' \
         shape-rendering='crispEdges'><rect width='{size}' height='{size}' fill='white'/>\
         <path d='{path}' fill='black'/></svg>"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    const TOK: &str = "AbCdEfGhIjKlMnOpQrStUvWxYz012345-_abcdefg";

    #[test]
    fn password_rules_match_the_apps() {
        assert!(password_problem("short", "short").is_some());
        assert_eq!(
            password_problem("long enough pw", "long enough px").as_deref(),
            Some("The two passwords do not match.")
        );
        assert_eq!(password_problem("long enough pw", "long enough pw"), None);
        // Counted in characters, not bytes.
        assert!(password_problem("ääääääääääa", "ääääääääääa").is_some());
    }

    #[test]
    fn tokens_from_links() {
        assert_eq!(
            token_in_link(&format!("https://t.example.net/app/#setup={TOK}")),
            Some(JoinToken::Setup(TOK.into()))
        );
        assert_eq!(
            token_in_link(&format!("https://t.example.net/#invite={TOK}")),
            Some(JoinToken::Invite(TOK.into()))
        );
        assert_eq!(token_in_link("https://t.example.net/app/"), None);
        assert_eq!(
            token_in_field(TOK, true),
            Ok(Some(JoinToken::Setup(TOK.into())))
        );
        assert_eq!(
            token_in_field(TOK, false),
            Ok(Some(JoinToken::Invite(TOK.into())))
        );
    }

    #[test]
    fn qr_code_is_an_svg() {
        let svg = qr_svg("otpauth://totp/OpnTerm:me@example.net?secret=ABC").unwrap();
        assert!(svg.starts_with("<svg") && svg.ends_with("</svg>"));
        assert!(svg.contains("h1v1h-1z"));
        // No double quotes, so it fits in a data: URL attribute.
        assert!(!svg.contains('"'));
        assert!(qr_svg(&"x".repeat(5000)).is_none());
    }
}
