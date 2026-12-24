// SPDX-License-Identifier: GPL-3.0-or-later
//! Passkeys on the page, two kinds:
//!
//! - **Unlock passkeys** (phase W7), in this browser: a passkey with PRF
//!   unlocks the vault and signs in after a reload. The keys and their
//!   sealing are `opnterm_web_core::passkey`.
//! - **Sign-in passkeys** (#70), from any passkey manager, Bitwarden
//!   included: the server checks the passkey and signs in; the vault stays
//!   locked until the master password opens it. Added and removed in
//!   Settings, Account and security.
//! - **Passkey unlock** (#91) for sign-in passkeys: once set up in this
//!   browser, a passkey sign-in (or the passkey on the lock screen) opens
//!   the vault too. The sealing is `opnterm_web_core::device_unlock`.
//! - **Unlock with the account** (opt-in, when an admin allows it): any
//!   passkey sign-in, on any browser, opens the vault; the server keeps
//!   what opens it. The sealing is `opnterm_web_core::sync::passkey`.
//!
//! WebAuthn is `static/passkey.js`.

use crate::app::{Ctx, Screen, client};
use leptos::prelude::*;
use opnterm_web_core::account::{SignInStep, start_sign_in_with_keys};
use opnterm_web_core::browser;
use opnterm_web_core::device_unlock::{self as device, DeviceUnlockRecord};
use opnterm_web_core::passkey::{PRF_SALT_LEN, PasskeyRecord, STORE_KEY, keys_for};
use opnterm_web_core::proto::PasskeyLoginOptions;
use opnterm_web_core::sync::SyncError;
use opnterm_web_core::sync::passkey::PasskeyAssertion;
use opnterm_web_core::vault::ServerKeys;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(js_namespace = opntermPasskey, js_name = available)]
    fn js_available() -> bool;
    #[wasm_bindgen(js_namespace = opntermPasskey, js_name = create)]
    fn js_create(
        user: &js_sys::Uint8Array,
        name: &str,
        salt: &js_sys::Uint8Array,
    ) -> js_sys::Promise;
    #[wasm_bindgen(js_namespace = opntermPasskey, js_name = get)]
    fn js_get(id: &js_sys::Uint8Array, salt: &js_sys::Uint8Array) -> js_sys::Promise;
    #[wasm_bindgen(js_namespace = opntermPasskey, js_name = prfSupport)]
    fn js_prf_support() -> js_sys::Promise;
    #[wasm_bindgen(js_namespace = opntermPasskey, js_name = signInCreate)]
    #[allow(clippy::too_many_arguments)]
    fn js_sign_in_create(
        challenge: &js_sys::Uint8Array,
        rp_id: &str,
        rp_name: &str,
        user_id: &js_sys::Uint8Array,
        user_name: &str,
        display_name: &str,
        exclude: &js_sys::Array,
        timeout: u32,
    ) -> js_sys::Promise;
    #[wasm_bindgen(js_namespace = opntermPasskey, js_name = signInGet)]
    fn js_sign_in_get(challenge: &js_sys::Uint8Array, rp_id: &str, timeout: u32)
    -> js_sys::Promise;
    #[wasm_bindgen(js_namespace = opntermPasskey, js_name = deviceSeal)]
    fn js_device_seal(bytes: &js_sys::Uint8Array) -> js_sys::Promise;
    #[wasm_bindgen(js_namespace = opntermPasskey, js_name = deviceOpen)]
    fn js_device_open(bytes: &js_sys::Uint8Array) -> js_sys::Promise;
    #[wasm_bindgen(js_namespace = opntermPasskey, js_name = deviceForget)]
    fn js_device_forget() -> js_sys::Promise;
}

/// This browser's passkey unlock no longer works (the server's part or
/// this browser's key is gone).
const DEVICE_GONE: &str = "Passkey unlock no longer works in this browser (the master password \
     was changed, the passkey was removed, an admin turned it off, or this site's data was \
     cleared), so it has been turned off. Use your master password; you can set it up again \
     in Settings, Account and security.";

/// Unlock with the account was turned off (here, elsewhere, or by an
/// admin).
const ACCOUNT_GONE: &str = "Unlock with your account is off now (it was turned off, the master \
     password was changed, or an admin turned it off). Use your master password.";

/// Which way a passkey gave the keys.
#[derive(Clone, Copy, PartialEq)]
enum Via {
    Prf,
    Device,
    Account,
}

/// A sign-in passkey the server does not know (removed, or never added).
const UNKNOWN_PASSKEY: &str = "That passkey is not one this server knows. Sign in with your \
     master password, then add the passkey in Settings, Account and security.";

/// Setting up failed for want of PRF, after the passkey manager had
/// already saved the passkey.
const NO_PRF_SAVED: &str = "Your passkey manager made a passkey, but it can't unlock OpnTerm: \
     it doesn't offer the PRF feature that turns a passkey into a key (Bitwarden doesn't, for \
     example). The passkey it saved under \u{201c}OpnTerm\u{201d} is no use here: delete it \
     there. Try again with your browser's or device's own passkeys (Google Password Manager, \
     iCloud Keychain, Windows Hello) or a security key. If the passkey manager offers no other \
     choice, use \u{201c}Unlock with a sign-in passkey\u{201d} in Settings, Account and \
     security instead: \
     it works with any passkey manager. Your master password keeps working.";

/// Before setting up: which passkeys work.
const WHICH_PASSKEYS: &str = "It needs a passkey with the PRF feature: your browser's or \
     device's own passkeys (Google Password Manager, iCloud Keychain, Windows Hello) or a \
     recent security key. Some passkey managers, such as Bitwarden, don't offer it yet: when \
     one offers to save the passkey, choose your browser or device instead. With Bitwarden, \
     use \u{201c}Unlock with a sign-in passkey\u{201d} in Settings, Account and security.";

const STALE: &str = "Your master password was changed on another device, so the passkey set up \
                     in this browser no longer works and has been turned off. Use the new \
                     password; you can set the passkey up again.";

/// A WebAuthn failure in plain words.
fn why(e: JsValue) -> String {
    match e.as_string().as_deref() {
        Some("NotAllowedError") => "The passkey was cancelled or did not answer in time.".into(),
        Some("noprf") => "This passkey cannot unlock OpnTerm: it does not offer the PRF \
                          feature that turns it into a key. Use your master password, then \
                          set up a passkey with your browser's or device's own passkeys or a \
                          security key."
            .into(),
        Some("noprf-saved") => NO_PRF_SAVED.into(),
        Some("SecurityError") => "Passkeys need the page on https:// (or on localhost).".into(),
        Some("InvalidStateError") => "That passkey is already in use here.".into(),
        Some(other) => format!("The passkey did not work ({other})."),
        None => "The passkey did not work.".into(),
    }
}

fn random(n: usize) -> Vec<u8> {
    let mut b = vec![0u8; n];
    getrandom::fill(&mut b).expect("the browser's random numbers");
    b
}

/// The PRF output of `rec`'s passkey.
async fn ask(rec: &PasskeyRecord) -> Result<Vec<u8>, String> {
    let p = js_get(
        &js_sys::Uint8Array::from(rec.credential.as_bytes()),
        &js_sys::Uint8Array::from(rec.prf_salt.as_bytes()),
    );
    let out = JsFuture::from(p).await.map_err(why)?;
    Ok(js_sys::Uint8Array::new(&out).to_vec())
}

/// Reads the passkeys set up in this browser, if any.
pub async fn load(ctx: Ctx) {
    let rec = browser::load(STORE_KEY)
        .await
        .and_then(|j| PasskeyRecord::from_json(&j));
    ctx.passkey.set(rec);
    let dev = browser::load(device::STORE_KEY)
        .await
        .and_then(|j| DeviceUnlockRecord::from_json(&j));
    ctx.device_unlock.set(dev);
}

/// Forgets this browser's passkey unlock (#91): the record and this
/// browser's own key. The server's part is removed by the caller.
pub async fn forget_device(ctx: Ctx) {
    browser::remove(device::STORE_KEY).await;
    let _ = JsFuture::from(js_device_forget()).await;
    ctx.device_unlock.set(None);
}

/// A sign-in passkey's answer to `opts` (the passkey manager offers the
/// passkeys it has for this site).
async fn answer(opts: &PasskeyLoginOptions) -> Result<PasskeyAssertion, String> {
    let out = JsFuture::from(js_sign_in_get(
        &js_sys::Uint8Array::from(opts.challenge.as_bytes()),
        &opts.rp_id,
        opts.timeout_ms,
    ))
    .await
    .map_err(why)?;
    Ok(PasskeyAssertion {
        credential_id: field(&out, "id")?,
        client_data_json: field(&out, "clientDataJSON")?,
        authenticator_data: field(&out, "authenticatorData")?,
        signature: field(&out, "signature")?,
    })
}

/// The keys, from the server's part and this browser's own key. `None`:
/// they can't be had here any more.
async fn device_keys(rec: &DeviceUnlockRecord, part: &[u8]) -> Option<ServerKeys> {
    let inner = JsFuture::from(js_device_open(&js_sys::Uint8Array::from(
        rec.sealed.as_bytes(),
    )))
    .await
    .ok()?;
    rec.keys(part, &js_sys::Uint8Array::new(&inner).to_vec())
        .ok()
}

/// Unlocks with keys a passkey gave: unlocked, or the error shown.
/// `stale`: what to forget when the master password changed since.
async fn unlock_with(ctx: Ctx, keys: ServerKeys, via: Via) {
    let res = ctx
        .account
        .try_update_value(|a| a.as_mut().map(|a| a.unlock_with_keys(&keys)))
        .flatten();
    drop(keys);
    ctx.busy.set(false);
    match res {
        Some(Ok(())) => ctx.unlocked(),
        Some(Err(SyncError::PasswordChangedElsewhere)) => match via {
            Via::Device => {
                forget_device(ctx).await;
                ctx.error.set(Some(DEVICE_GONE.into()));
            }
            Via::Prf => {
                forget(ctx).await;
                ctx.error.set(Some(STALE.into()));
            }
            Via::Account => {
                ctx.account_unlock.set(Some(false));
                ctx.error.set(Some(ACCOUNT_GONE.into()));
            }
        },
        Some(Err(e)) => ctx.fail(&e),
        None => ctx
            .error
            .set(Some("The page is busy. Try again in a moment.".into())),
    }
}

/// Forgets the passkey's kept keys (signing out, turning it off, a stale
/// record).
pub async fn forget(ctx: Ctx) {
    browser::remove(STORE_KEY).await;
    ctx.passkey.set(None);
}

/// Signs in with the passkey: no password, no Argon2; two-factor as usual.
async fn sign_in(ctx: Ctx, rec: PasskeyRecord) {
    ctx.busy.set(true);
    ctx.error.set(None);
    let prf = match ask(&rec).await {
        Ok(p) => p,
        Err(e) => {
            ctx.busy.set(false);
            ctx.error.set(Some(e));
            return;
        }
    };
    let keys = match rec.keys(&prf) {
        Ok(k) => k,
        Err(e) => {
            ctx.busy.set(false);
            ctx.error.set(Some(e.user_message().into()));
            return;
        }
    };
    let res = start_sign_in_with_keys(&client(), client, &rec, keys, &browser::origin()).await;
    ctx.busy.set(false);
    match res {
        Ok(SignInStep::Done(a)) => ctx.signed_in(a).await,
        Ok(SignInStep::NeedsCode(p)) => {
            ctx.pending.set_value(Some(p));
            ctx.screen.set(Screen::Code);
        }
        Ok(SignInStep::NeedsTwoFactorSetup(p)) => {
            ctx.pending.set_value(Some(p));
            ctx.screen.set(Screen::TwoFactorSetup);
        }
        // Passkeys are added from a vault, so an account waiting for its
        // master password has none; kept for completeness.
        Ok(SignInStep::NeedsMasterPassword(p)) => {
            ctx.account_setup.set_value(Some(p));
            ctx.screen.set(Screen::ChooseMasterPassword);
        }
        Err(SyncError::PasswordChangedElsewhere) => {
            forget(ctx).await;
            ctx.error.set(Some(STALE.into()));
        }
        Err(e) => ctx.fail(&e),
    }
}

/// Unlocks with the passkey.
async fn unlock(ctx: Ctx, rec: PasskeyRecord) {
    ctx.busy.set(true);
    ctx.error.set(None);
    let keys = match ask(&rec).await {
        Ok(prf) => rec.keys(&prf).map_err(|e| e.user_message().to_string()),
        Err(e) => Err(e),
    };
    let keys = match keys {
        Ok(k) => k,
        Err(e) => {
            ctx.busy.set(false);
            ctx.error.set(Some(e));
            return;
        }
    };
    unlock_with(ctx, keys, Via::Prf).await;
}

/// Unlocks with the sign-in passkey this browser's passkey unlock was set
/// up with (#91), on the lock screen.
async fn unlock_device(ctx: Ctx, rec: DeviceUnlockRecord) {
    ctx.busy.set(true);
    ctx.error.set(None);
    let Some(a) = ctx.take_when_free().await else {
        ctx.busy.set(false);
        return;
    };
    let res = async {
        let opts = a
            .device_unlock_start()
            .await
            .map_err(|e| (e.user_message(), false))?;
        let got = answer(&opts).await.map_err(|e| (e, false))?;
        a.device_unlock_open(rec.id, got)
            .await
            .map_err(|e| match e.code() {
                Some(opnterm_web_core::proto::ErrorCode::NotFound) => {
                    (DEVICE_GONE.to_string(), true)
                }
                _ => (e.user_message(), false),
            })
    }
    .await;
    ctx.put_back(a);
    let keys = match res {
        Ok(part) => device_keys(&rec, &part)
            .await
            .ok_or((DEVICE_GONE.to_string(), true)),
        Err(e) => Err(e),
    };
    match keys {
        Ok(k) => unlock_with(ctx, k, Via::Device).await,
        Err((e, gone)) => {
            ctx.busy.set(false);
            if gone {
                forget_device(ctx).await;
            }
            ctx.error.set(Some(e));
        }
    }
}

/// A field of the object `passkey.js` gave back.
fn field(o: &JsValue, k: &str) -> Result<Vec<u8>, String> {
    js_sys::Reflect::get(o, &k.into())
        .ok()
        .filter(|v| v.is_object())
        .map(|v| js_sys::Uint8Array::new(&v).to_vec())
        .ok_or_else(|| "The passkey's answer was not readable.".to_string())
}

/// Signs in with any sign-in passkey (#70): the passkey manager offers the
/// ones it has for this site. Ends signed in and locked.
async fn sign_in_any(ctx: Ctx) {
    use opnterm_web_core::sync::passkey::passkey_sign_in_start;
    ctx.busy.set(true);
    ctx.error.set(None);
    let c = client();
    // This browser's passkey unlock, if any: the server's part comes back
    // when this passkey set it up.
    let dev = ctx.device_unlock.get_untracked();
    let res = async {
        let opts = passkey_sign_in_start(&c)
            .await
            .map_err(|e| e.user_message())?;
        let got = answer(&opts).await?;
        opnterm_web_core::account::passkey_sign_in(
            &c,
            client,
            got,
            dev.as_ref().map(|r| r.id),
            &browser::origin(),
        )
        .await
        .map_err(|e| match e.code() {
            Some(opnterm_web_core::proto::ErrorCode::InvalidCredentials) => {
                UNKNOWN_PASSKEY.to_string()
            }
            _ => e.user_message(),
        })
    }
    .await;
    let (a, part, account) = match res {
        Ok(r) => r,
        Err(e) => {
            ctx.busy.set(false);
            ctx.error.set(Some(e));
            return;
        }
    };
    // The keys, when this browser's passkey unlock is the account's, still
    // for its master password, and opens here.
    let keys = match (dev, part) {
        (Some(rec), Some(part)) if rec.user == a.user().id => if rec.matches(a.header()) {
            device_keys(&rec, &part).await
        } else {
            None
        }
        .ok_or(()),
        _ => Err(()),
    };
    let gone = matches!(keys, Err(()))
        && ctx
            .device_unlock
            .get_untracked()
            .is_some_and(|r| r.user == a.user().id && !r.matches(a.header()));
    // Else unlock with the account, when it is on for it.
    let me = a.user().id;
    let by_account = account
        .as_ref()
        .and_then(|s| opnterm_web_core::sync::passkey::account_unlock_keys(s, &me).ok());
    ctx.account_unlock.set(Some(account.is_some()));
    ctx.passkey_signed_in(a).await;
    match (keys, by_account) {
        (Ok(k), _) => unlock_with(ctx, k, Via::Device).await,
        (Err(()), Some(k)) => {
            if gone {
                forget_device(ctx).await;
            }
            unlock_with(ctx, k, Via::Account).await
        }
        (Err(()), None) => {
            ctx.busy.set(false);
            if gone {
                forget_device(ctx).await;
                ctx.error.set(Some(DEVICE_GONE.into()));
            }
        }
    }
}

/// Whether this server lets accounts turn on unlock with the account.
fn server_allows_account_unlock(ctx: Ctx) -> bool {
    match ctx.server.get_untracked() {
        crate::text::ServerState::Ready(info) => info.account_unlock == Some(true),
        _ => false,
    }
}

/// Asks the server whether unlock with the account is on for the account
/// (the lock screen's button, Settings' row). Call it once the server's
/// info is here.
async fn load_account_unlock(ctx: Ctx) {
    if !server_allows_account_unlock(ctx) {
        ctx.account_unlock.set(Some(false));
        return;
    }
    // A request that fails is tried again: the lock screen asks only once.
    for wait in [1_000, 3_000, 0] {
        let Some(a) = ctx.take_when_free().await else {
            return;
        };
        let res = a.account_unlock_status().await;
        ctx.put_back(a);
        if let Ok(s) = res {
            ctx.account_unlock.set(Some(s.on));
            return;
        }
        browser::sleep_ms(wait).await;
    }
}

/// Unlocks with the account, on the lock screen: any of its sign-in
/// passkeys answers.
async fn unlock_account(ctx: Ctx) {
    ctx.busy.set(true);
    ctx.error.set(None);
    let Some(a) = ctx.take_when_free().await else {
        ctx.busy.set(false);
        return;
    };
    let res = async {
        let opts = a
            .device_unlock_start()
            .await
            .map_err(|e| (e.user_message(), false))?;
        let got = answer(&opts).await.map_err(|e| (e, false))?;
        a.account_unlock_open(got)
            .await
            .map_err(|e| match e.code() {
                Some(opnterm_web_core::proto::ErrorCode::NotFound) => {
                    (ACCOUNT_GONE.to_string(), true)
                }
                _ => (e.user_message(), false),
            })
    }
    .await;
    ctx.put_back(a);
    match res {
        Ok(k) => unlock_with(ctx, k, Via::Account).await,
        Err((e, gone)) => {
            ctx.busy.set(false);
            if gone {
                ctx.account_unlock.set(Some(false));
            }
            ctx.error.set(Some(e));
        }
    }
}

/// The passkey buttons on the sign-in screen: this browser's unlock
/// passkey when one is set up, and a sign-in passkey from any passkey
/// manager.
#[component]
pub fn SignInWithPasskey() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let any = move || {
        view! {
            <button
                type="button"
                id="passkey-sign-in"
                disabled=move || ctx.busy.get()
                on:click=move |_| leptos::task::spawn_local(sign_in_any(ctx))
            >
                "Sign in with a passkey"
            </button>
        }
    };
    move || {
        if !js_available() {
            return None;
        }
        Some(match ctx.passkey.get() {
            Some(rec) => {
                let email = rec.email.clone();
                view! {
                    <div class="passkey-signin">
                        <button
                            type="button"
                            disabled=move || ctx.busy.get()
                            on:click=move |_| leptos::task::spawn_local(sign_in(ctx, rec.clone()))
                        >
                            "Sign in with this browser\u{2019}s passkey"
                        </button>
                        <p class="muted small">{format!("As {email}.")}</p>
                        <button
                            type="button"
                            class="link"
                            id="passkey-sign-in"
                            disabled=move || ctx.busy.get()
                            on:click=move |_| leptos::task::spawn_local(sign_in_any(ctx))
                        >
                            "Sign in with another passkey"
                        </button>
                        <p class="muted small">"Or use your master password:"</p>
                    </div>
                }
                .into_any()
            }
            None => view! {
                <div class="passkey-any">
                    {any()}
                    <p class="muted small">
                        {move || if ctx.device_unlock.with(|d| d.is_some()) {
                            "It unlocks the vault in this browser too. Or use your master \
                             password:"
                        } else {
                            "From any passkey manager, once added in Settings, Account and \
                             security. Then your master password unlocks the vault. Or sign in with it:"
                        }}
                    </p>
                </div>
            }
            .into_any(),
        })
    }
}

/// "Unlock with a passkey" on the locked screen, for the account it is
/// for: this browser's unlock passkey, and the sign-in passkey of this
/// browser's passkey unlock (#91).
#[component]
pub fn UnlockWithPasskey() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let me = move || {
        ctx.rev.track();
        ctx.account.with_value(|a| a.as_ref().map(|a| a.user().id))
    };
    let prf = move || {
        let rec = ctx.passkey.get()?;
        me().is_none_or(|id| id == rec.user).then(|| {
            view! {
                <button
                    type="button"
                    class="passkey-unlock"
                    disabled=move || ctx.busy.get()
                    on:click=move |_| leptos::task::spawn_local(unlock(ctx, rec.clone()))
                >
                    "Unlock with a passkey"
                </button>
            }
        })
    };
    let dev = move || {
        let rec = ctx.device_unlock.get()?;
        if !js_available() || me().is_some_and(|id| id != rec.user) {
            return None;
        }
        // The PRF passkey's button comes first when there is one.
        let label = if ctx.passkey.with(|p| p.is_some()) {
            "Unlock with your sign-in passkey"
        } else {
            "Unlock with a passkey"
        };
        Some(view! {
            <button
                type="button"
                class="passkey-unlock device-unlock"
                disabled=move || ctx.busy.get()
                on:click=move |_| leptos::task::spawn_local(unlock_device(ctx, rec.clone()))
            >
                {label}
            </button>
        })
    };
    // Unlock with the account: asked once the lock screen shows and the
    // server's info is here (after a refresh the session can come first).
    let asked = StoredValue::new(false);
    Effect::new(move |_| {
        let ready = ctx
            .server
            .with(|s| matches!(s, crate::text::ServerState::Ready(_)));
        if ready
            && !asked.get_value()
            && ctx.account_unlock.get_untracked().is_none()
            && js_available()
        {
            asked.set_value(true);
            leptos::task::spawn_local(load_account_unlock(ctx));
        }
    });
    let account = move || {
        if ctx.account_unlock.get() != Some(true) || !js_available() {
            return None;
        }
        // This browser's own passkey buttons come first.
        if ctx.passkey.with(|p| p.is_some()) || dev().is_some() {
            return None;
        }
        Some(view! {
            <button
                type="button"
                class="passkey-unlock account-unlock"
                disabled=move || ctx.busy.get()
                on:click=move |_| leptos::task::spawn_local(unlock_account(ctx))
            >
                "Unlock with a passkey"
            </button>
        })
    };
    // No passkey opens this vault yet: say where to turn it on, or a person
    // with a sign-in passkey wonders where its button is.
    let hint = move || {
        let off = ctx.account_unlock.get() == Some(false);
        if !off || !js_available() || prf().is_some() || dev().is_some() {
            return None;
        }
        let offered = ctx.server.with(|s| match s {
            crate::text::ServerState::Ready(i) => {
                i.account_unlock == Some(true) || i.device_unlock == Some(true)
            }
            _ => false,
        });
        offered.then(|| {
            view! {
                <p class="caption passkey-hint">
                    "Want to unlock with a passkey? Unlock with your master password once, then \
                     turn it on in Settings, Account and security."
                </p>
            }
        })
    };
    view! { {prf} {dev} {account} {hint} }
}

/// Setting the passkey up or turning it off: a row in Settings, Account
/// and security, under Passkeys.
#[component]
pub fn PasskeySetting() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let working = RwSignal::new(false);
    let problem: RwSignal<Option<String>> = RwSignal::new(None);
    // The set-up form, under the row.
    let open = RwSignal::new(false);
    // What the browser says about PRF.
    let prf_support: RwSignal<Option<bool>> = RwSignal::new(None);
    if js_available() {
        leptos::task::spawn_local(async move {
            let v = JsFuture::from(js_prf_support())
                .await
                .ok()
                .and_then(|v| v.as_bool());
            let _ = prf_support.try_set(v);
        });
    }
    let set_up = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(input) = pw.get() else { return };
        let password = zeroize::Zeroizing::new(input.value());
        input.set_value("");
        working.set(true);
        problem.set(None);
        leptos::task::spawn_local(async move {
            // The account may be busy syncing: wait for it.
            let Some(a) = ctx.take_when_free().await else {
                working.set(false);
                return;
            };
            let (user, email, header) = (a.user().id, a.user().email, a.header().clone());
            ctx.put_back(a);
            // Let the page show "Waiting" before the key derivation holds it.
            browser::sleep_ms(30).await;
            let keys = match keys_for(&password, &header) {
                Ok(k) => k,
                Err(e) => {
                    working.set(false);
                    problem.set(Some(e.user_message()));
                    return;
                }
            };
            drop(password);
            let salt = random(PRF_SALT_LEN);
            let made = JsFuture::from(js_create(
                &js_sys::Uint8Array::from(user.as_bytes().as_slice()),
                &email,
                &js_sys::Uint8Array::from(salt.as_slice()),
            ))
            .await
            .map_err(why)
            .and_then(|o| {
                let get = |k: &str| {
                    js_sys::Reflect::get(&o, &k.into())
                        .map(|v| js_sys::Uint8Array::new(&v).to_vec())
                        .map_err(|_| "The passkey's answer was not readable.".to_string())
                };
                Ok((get("id")?, get("prf")?))
            });
            let rec = made.and_then(|(id, prf)| {
                PasskeyRecord::new(
                    user,
                    &email,
                    id,
                    salt,
                    &prf,
                    &header,
                    &keys,
                    browser::unix_ms(),
                )
                .map_err(|e| e.user_message())
            });
            drop(keys);
            working.set(false);
            match rec {
                Ok(rec) => {
                    browser::save(STORE_KEY, &rec.to_json()).await;
                    ctx.passkey.set(Some(rec));
                    let _ = open.try_set(false);
                }
                Err(e) => {
                    let _ = problem.try_set(Some(e));
                }
            }
        });
    };
    let turn_off = move |_| {
        leptos::task::spawn_local(async move {
            forget(ctx).await;
        });
    };
    // The record, if it is this account's (unknown while a sync has the
    // account: assumed so, and checked again when it is back).
    let on_here = move || {
        ctx.rev.track();
        let me = ctx.account.with_value(|a| a.as_ref().map(|a| a.user().id));
        ctx.passkey
            .get()
            .filter(|r| me.is_none_or(|id| id == r.user))
    };
    let label = "Unlock with this device\u{2019}s passkey";
    view! {
        {move || match on_here() {
            Some(rec) => crate::settings::row(
                label,
                Some(format!(
                    "On in this browser since {}. The passkey unlocks OpnTerm here and signs \
                     you in after the page reloads; two-factor sign-in still applies. Turning \
                     it off removes the keys this browser keeps; the passkey itself stays in \
                     your passkey manager under \u{201c}OpnTerm\u{201d}.",
                    browser::local_time(rec.created_ms),
                )),
                view! {
                    <button type="button" class="secondary danger-text passkey-off" on:click=turn_off>
                        "Turn off"
                    </button>
                },
            )
            .into_any(),
            None if !js_available() => crate::settings::row(
                label,
                Some(
                    "This browser cannot use passkeys here. They need a current browser and \
                     the page on https:// (or on localhost)."
                        .to_string(),
                ),
                (),
            )
            .into_any(),
            None => view! {
                {crate::settings::row(
                    label,
                    Some(
                        "Use a passkey (your fingerprint, face or PIN on this device, or a \
                         security key) instead of typing your master password in this browser: \
                         to unlock, and to sign in after the page reloads."
                            .to_string(),
                    ),
                    view! {
                        <button
                            type="button"
                            class="secondary passkey-set-up"
                            disabled=move || open.get()
                            on:click=move |_| {
                                problem.set(None);
                                open.set(true);
                            }
                        >
                            "Set up\u{2026}"
                        </button>
                    },
                )}
                <Show when=move || open.get()>
                    <div class="setting-more passkey">
                        <p class="caption">
                            "This browser keeps your keys encrypted so that only the passkey \
                             can open them; the server gets nothing new. Signing out removes \
                             them. Your master password keeps working, here and on your other \
                             devices. Two-factor sign-in still applies. Only set this up on a \
                             device you trust: anyone who can use the passkey can open your \
                             vault here."
                        </p>
                        <p class="caption">{WHICH_PASSKEYS}</p>
                        <Show when=move || prf_support.get() == Some(false)>
                            <p class="banner warn" role="note">
                                "This browser says it can't give passkeys the PRF feature, so \
                                 setting one up will most likely fail. A current Chrome, Edge \
                                 or Safari can."
                            </p>
                        </Show>
                        <form on:submit=set_up>
                            <label>
                                "Master password (to confirm)"
                                <input type="password" autocomplete="current-password" required node_ref=pw />
                            </label>
                            <div class="actions">
                                <button type="submit" class="primary" disabled=move || working.get()>
                                    {move || if working.get() { "Waiting for the passkey\u{2026}" } else { "Set up a passkey" }}
                                </button>
                                <button type="button" class="secondary" on:click=move |_| open.set(false)>
                                    "Cancel"
                                </button>
                            </div>
                        </form>
                    </div>
                </Show>
            }
            .into_any(),
        }}
        <Show when=move || problem.get().is_some()>
            <p class="err" role="alert">{move || problem.get()}</p>
        </Show>
    }
}

/// Sign-in passkeys (#70) in Settings, Account and security: the list, adding one (with
/// the master password) and removing one.
#[component]
pub fn SignInPasskeys() -> impl IntoView {
    use opnterm_web_core::proto::PasskeyInfo;
    let ctx = expect_context::<Ctx>();
    let list: RwSignal<Option<Vec<PasskeyInfo>>> = RwSignal::new(None);
    let working = RwSignal::new(false);
    let problem: RwSignal<Option<String>> = RwSignal::new(None);
    let done: RwSignal<Option<String>> = RwSignal::new(None);
    let open = RwSignal::new(false);
    let name = RwSignal::new(String::new());
    let pw: NodeRef<leptos::html::Input> = NodeRef::new();
    // The list, once.
    leptos::task::spawn_local(async move {
        let Some(a) = ctx.take_when_free().await else {
            return;
        };
        let shared = a.shared();
        ctx.put_back(a);
        let res = opnterm_web_core::sync::passkey::passkeys(&client(), &shared).await;
        match res {
            Ok(l) => {
                let _ = list.try_set(Some(l));
            }
            Err(e) => {
                let _ = problem.try_set(Some(e.user_message()));
            }
        }
    });
    let add = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(input) = pw.get() else { return };
        let password = zeroize::Zeroizing::new(input.value());
        input.set_value("");
        let label = name.get_untracked();
        working.set(true);
        problem.set(None);
        done.set(None);
        leptos::task::spawn_local(async move {
            let Some(a) = ctx.take_when_free().await else {
                working.set(false);
                return;
            };
            // Let the page show "Waiting" before the key derivation holds it.
            browser::sleep_ms(30).await;
            let res = async {
                let opts = a
                    .add_passkey_start(&password)
                    .await
                    .map_err(|e| e.user_message())?;
                let exclude = js_sys::Array::new();
                for id in &opts.exclude {
                    exclude.push(&js_sys::Uint8Array::from(id.as_bytes()));
                }
                let out = JsFuture::from(js_sign_in_create(
                    &js_sys::Uint8Array::from(opts.challenge.as_bytes()),
                    &opts.rp_id,
                    &opts.rp_name,
                    &js_sys::Uint8Array::from(opts.user_id.as_bytes()),
                    &opts.user_name,
                    &opts.user_display_name,
                    &exclude,
                    opts.timeout_ms,
                ))
                .await
                .map_err(|e| match e.as_string().as_deref() {
                    Some("InvalidStateError") => {
                        "This passkey manager already has a sign-in passkey for this account."
                            .to_string()
                    }
                    _ => why(e),
                })?;
                let made = opnterm_web_core::sync::passkey::NewPasskey {
                    client_data_json: field(&out, "clientDataJSON")?,
                    attestation_object: field(&out, "attestationObject")?,
                };
                a.add_passkey(&password, &label, made)
                    .await
                    .map_err(|e| e.user_message())
            }
            .await;
            drop(password);
            ctx.put_back(a);
            working.set(false);
            match res {
                Ok(l) => {
                    list.set(Some(l));
                    open.set(false);
                    name.set(String::new());
                    done.set(Some(
                        "Passkey added. Use \u{201c}Sign in with a passkey\u{201d} on the sign-in \
                         screen; your master password still unlocks the vault."
                            .into(),
                    ));
                }
                Err(e) => problem.set(Some(e)),
            }
        });
    };
    let remove = move |id: uuid::Uuid| {
        working.set(true);
        problem.set(None);
        done.set(None);
        leptos::task::spawn_local(async move {
            let Some(a) = ctx.take_when_free().await else {
                working.set(false);
                return;
            };
            let res = a.remove_passkey(id).await;
            ctx.put_back(a);
            working.set(false);
            match res {
                Ok(l) => {
                    list.set(Some(l));
                    done.set(Some(
                        "Passkey removed from this server. Delete it in your passkey manager \
                         too."
                            .into(),
                    ));
                }
                Err(e) => problem.set(Some(e.user_message())),
            }
        });
    };
    let note = if js_available() {
        "Sign in from any passkey manager (Bitwarden, your phone, a security key) instead of \
         typing your email and master password. It counts as two-factor. Your master password \
         still unlocks the vault and stays a way in."
    } else {
        "Sign in from any passkey manager instead of typing your email and master password. \
         This browser can\u{2019}t use passkeys here: they need a current browser and the page \
         on https:// (or on localhost)."
    };
    view! {
        {crate::settings::row(
            "Sign-in passkeys",
            Some(note.to_string()),
            view! {
                <button
                    type="button"
                    class="secondary"
                    id="add-sign-in-passkey"
                    disabled=move || open.get() || !js_available()
                    on:click=move |_| {
                        problem.set(None);
                        done.set(None);
                        open.set(true);
                    }
                >
                    "Add\u{2026}"
                </button>
            },
        )}
        <ul class="passkey-list" class:empty=move || list.with(|l| l.as_ref().is_none_or(|l| l.is_empty()))>
            {move || {
                list.get()
                    .unwrap_or_default()
                    .into_iter()
                    .map(|p| {
                        let id = p.id;
                        let used = match p.last_used_at {
                            Some(t) => format!("last used {}", browser::local_time(t * 1000)),
                            None => "not used yet".to_string(),
                        };
                        let added = browser::local_time(p.created_at * 1000);
                        view! {
                            <li class="setting-row">
                                <div class="setting-text">
                                    <span class="setting-label">{p.name}</span>
                                    <span class="caption">{format!("Added {added}, {used}.")}</span>
                                </div>
                                <div class="setting-control">
                                    <button
                                        type="button"
                                        class="secondary danger-text"
                                        disabled=move || working.get()
                                        on:click=move |_| remove(id)
                                    >
                                        "Remove"
                                    </button>
                                </div>
                            </li>
                        }
                    })
                    .collect_view()
            }}
        </ul>
        <Show when=move || open.get()>
            <form class="setting-more account-form" id="sign-in-passkey-form" on:submit=add>
                <label>
                    "Name"
                    <input
                        type="text"
                        placeholder="Bitwarden, Phone\u{2026}"
                        maxlength=opnterm_web_core::proto::PASSKEY_NAME_MAX
                        prop:value=move || name.get()
                        on:input=move |ev| name.set(event_target_value(&ev))
                    />
                </label>
                <label>
                    "Master password (to confirm)"
                    <input type="password" autocomplete="current-password" required node_ref=pw />
                </label>
                <p class="caption">
                    "Your passkey manager saves it under \u{201c}OpnTerm\u{201d} with \
                     \u{201c}(sign-in)\u{201d} after your email. Signing in with it asks for \
                     your fingerprint, face or PIN."
                </p>
                <div class="actions">
                    <button type="submit" class="primary" disabled=move || working.get()>
                        {move || if working.get() { "Waiting for the passkey\u{2026}" } else { "Add passkey" }}
                    </button>
                    <button type="button" class="secondary" on:click=move |_| open.set(false)>
                        "Cancel"
                    </button>
                </div>
            </form>
        </Show>
        <Show when=move || problem.get().is_some()>
            <p class="err" role="alert">{move || problem.get()}</p>
        </Show>
        <Show when=move || done.get().is_some()>
            <p class="ok" role="status">{move || done.get()}</p>
        </Show>
        <DeviceUnlockSetting has_passkeys=Signal::derive(move || {
            list.with(|l| l.as_ref().is_some_and(|l| !l.is_empty()))
        }) />
        <AccountUnlockSetting has_passkeys=Signal::derive(move || {
            list.with(|l| l.as_ref().is_some_and(|l| !l.is_empty()))
        }) />
    }
}

/// Unlock with the account, under the sign-in passkeys in Settings,
/// Account and security: only when an admin allows it; turned on with the
/// master password, once.
#[component]
fn AccountUnlockSetting(has_passkeys: Signal<bool>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let working = RwSignal::new(false);
    let problem: RwSignal<Option<String>> = RwSignal::new(None);
    let open = RwSignal::new(false);
    if server_allows_account_unlock(ctx) {
        leptos::task::spawn_local(load_account_unlock(ctx));
    }
    let set_up = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(input) = pw.get() else { return };
        let password = zeroize::Zeroizing::new(input.value());
        input.set_value("");
        working.set(true);
        problem.set(None);
        leptos::task::spawn_local(async move {
            let Some(a) = ctx.take_when_free().await else {
                working.set(false);
                return;
            };
            let header = a.header().clone();
            // Let the page show "Turning on" before the key derivation holds it.
            browser::sleep_ms(30).await;
            let res = async {
                let keys = keys_for(&password, &header).map_err(|e| e.user_message())?;
                let part = zeroize::Zeroizing::new(random(32));
                a.account_unlock_enroll(&keys, &part)
                    .await
                    .map_err(|e| e.user_message())
            }
            .await;
            drop(password);
            ctx.put_back(a);
            working.set(false);
            match res {
                Ok(_) => {
                    ctx.account_unlock.set(Some(true));
                    let _ = open.try_set(false);
                }
                Err(e) => {
                    let _ = problem.try_set(Some(e));
                }
            }
        });
    };
    let turn_off = move |_| {
        working.set(true);
        problem.set(None);
        leptos::task::spawn_local(async move {
            if let Some(a) = ctx.take_when_free().await {
                let res = a.account_unlock_remove().await;
                ctx.put_back(a);
                match res {
                    Ok(()) => ctx.account_unlock.set(Some(false)),
                    Err(e) => {
                        let _ = problem.try_set(Some(e.user_message()));
                    }
                }
            }
            working.set(false);
        });
    };
    let label = "Unlock with my account";
    move || {
        if !server_allows_account_unlock(ctx) {
            return None;
        }
        Some(view! {
            {match ctx.account_unlock.get() {
                Some(true) => crate::settings::row(
                    label,
                    Some(
                        "On. Signing in with any of your passkeys, on any browser, opens your \
                         vault, and the lock screen asks for a passkey. The server keeps what \
                         opens your vault."
                            .to_string(),
                    ),
                    view! {
                        <button
                            type="button"
                            class="secondary danger-text account-unlock-off"
                            disabled=move || working.get()
                            on:click=turn_off
                        >
                            "Turn off"
                        </button>
                    },
                )
                .into_any(),
                _ => crate::settings::row(
                    label,
                    Some(
                        "Signing in with a passkey, on any browser, also opens your vault: no \
                         master password after that, as on most websites."
                            .to_string(),
                    ),
                    view! {
                        <button
                            type="button"
                            class="secondary account-unlock-set-up"
                            disabled=move || open.get() || !has_passkeys.get() || ctx.account_unlock.get().is_none()
                            title=move || (!has_passkeys.get()).then_some("Add a sign-in passkey first")
                            on:click=move |_| {
                                problem.set(None);
                                open.set(true);
                            }
                        >
                            "Turn on\u{2026}"
                        </button>
                    },
                )
                .into_any(),
            }}
            <Show when=move || open.get() && ctx.account_unlock.get() != Some(true)>
                <form class="setting-more account-form" id="account-unlock-form" on:submit=set_up>
                    <p class="caption">
                        "Your vault stays encrypted, but the server keeps what opens it, sealed \
                         under its own key. Whoever runs this server, or steals its database \
                         together with that key, could read your hosts, passwords and keys. \
                         Without this, nobody but you can. Changing your master password turns \
                         it off."
                    </p>
                    <label>
                        "Master password (to confirm)"
                        <input type="password" autocomplete="current-password" required node_ref=pw />
                    </label>
                    <div class="actions">
                        <button type="submit" class="primary" disabled=move || working.get()>
                            {move || if working.get() { "Turning on\u{2026}" } else { "Turn on" }}
                        </button>
                        <button type="button" class="secondary" on:click=move |_| open.set(false)>
                            "Cancel"
                        </button>
                    </div>
                </form>
            </Show>
            <Show when=move || problem.get().is_some()>
                <p class="err" role="alert">{move || problem.get()}</p>
            </Show>
        })
    }
}

/// Whether this server allows passkey unlock (#91): `None` when it
/// predates it.
fn server_allows_device_unlock(ctx: Ctx) -> Option<bool> {
    match ctx.server.get() {
        crate::text::ServerState::Ready(info) => info.device_unlock,
        _ => None,
    }
}

/// Passkey unlock in this browser (#91), under the sign-in passkeys in
/// Settings, Account and security: turned on with the master password and one of them.
#[component]
fn DeviceUnlockSetting(has_passkeys: Signal<bool>) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let working = RwSignal::new(false);
    let problem: RwSignal<Option<String>> = RwSignal::new(None);
    let open = RwSignal::new(false);
    let on_here = move || {
        ctx.rev.track();
        let me = ctx.account.with_value(|a| a.as_ref().map(|a| a.user().id));
        ctx.device_unlock
            .get()
            .filter(|r| me.is_none_or(|id| id == r.user))
    };
    let set_up = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(input) = pw.get() else { return };
        let password = zeroize::Zeroizing::new(input.value());
        input.set_value("");
        working.set(true);
        problem.set(None);
        leptos::task::spawn_local(async move {
            let Some(a) = ctx.take_when_free().await else {
                working.set(false);
                return;
            };
            let (user, email, header) = (a.user().id, a.user().email, a.header().clone());
            // Let the page show "Waiting" before the key derivation holds it.
            browser::sleep_ms(30).await;
            let res = async {
                let keys = keys_for(&password, &header).map_err(|e| e.user_message())?;
                let opts = a
                    .device_unlock_start()
                    .await
                    .map_err(|e| e.user_message())?;
                let got = answer(&opts).await?;
                let (id, part) = a
                    .device_unlock_enroll(&keys, got)
                    .await
                    .map_err(|e| e.user_message())?;
                let inner = device::seal(&part, &user, &keys).map_err(|e| e.user_message())?;
                drop(keys);
                let sealed =
                    JsFuture::from(js_device_seal(&js_sys::Uint8Array::from(inner.as_slice())))
                        .await
                        .map(|v| js_sys::Uint8Array::new(&v).to_vec());
                match sealed {
                    Ok(sealed) => Ok(DeviceUnlockRecord::new(
                        user,
                        &email,
                        id,
                        &header,
                        sealed,
                        browser::unix_ms(),
                    )),
                    Err(_) => {
                        let _ = a.device_unlock_remove(id).await;
                        Err("This browser could not keep its key (private browsing?).".to_string())
                    }
                }
            }
            .await;
            drop(password);
            ctx.put_back(a);
            working.set(false);
            match res {
                Ok(rec) => {
                    browser::save(device::STORE_KEY, &rec.to_json()).await;
                    ctx.device_unlock.set(Some(rec));
                    let _ = open.try_set(false);
                }
                Err(e) => {
                    let _ = problem.try_set(Some(e));
                }
            }
        });
    };
    let turn_off = move |_| {
        let Some(rec) = ctx.device_unlock.get_untracked() else {
            return;
        };
        working.set(true);
        leptos::task::spawn_local(async move {
            if let Some(a) = ctx.take_when_free().await {
                let _ = a.device_unlock_remove(rec.id).await;
                ctx.put_back(a);
            }
            forget_device(ctx).await;
            working.set(false);
        });
    };
    let label = "Unlock with a sign-in passkey";
    move || {
        if !js_available() || server_allows_device_unlock(ctx).is_none() {
            return None;
        }
        Some(match on_here() {
            Some(rec) => crate::settings::row(
                label,
                Some(format!(
                    "On in this browser since {}. Signing in with the passkey you chose, or \
                     using it on the lock screen, opens the vault here without the master \
                     password. Turning it off, or signing out, removes it.",
                    browser::local_time(rec.created_ms),
                )),
                view! {
                    <button
                        type="button"
                        class="secondary danger-text device-unlock-off"
                        disabled=move || working.get()
                        on:click=turn_off
                    >
                        "Turn off"
                    </button>
                },
            )
            .into_any(),
            None if server_allows_device_unlock(ctx) == Some(false) => crate::settings::row(
                label,
                Some("An admin turned this off on this server.".to_string()),
                (),
            )
            .into_any(),
            None => view! {
                {crate::settings::row(
                    label,
                    Some(
                        "For passkey managers such as Bitwarden: a sign-in passkey opens the \
                         vault in this browser too, so you don't type the master password \
                         after signing in or on the lock screen."
                            .to_string(),
                    ),
                    view! {
                        <button
                            type="button"
                            class="secondary device-unlock-set-up"
                            disabled=move || open.get() || !has_passkeys.get()
                            title=move || (!has_passkeys.get()).then_some("Add a sign-in passkey first")
                            on:click=move |_| {
                                problem.set(None);
                                open.set(true);
                            }
                        >
                            "Turn on\u{2026}"
                        </button>
                    },
                )}
                <Show when=move || open.get()>
                    <form class="setting-more account-form" id="device-unlock-form" on:submit=set_up>
                        <p class="caption">
                            "Your vault keys are sealed twice: under a key this browser keeps \
                             and can't export, and under a part the server keeps and hands out \
                             only when the passkey you pick next answers. Neither opens \
                             anything alone. Only turn this on in a browser you trust: anyone \
                             who can use your passkey here can open your vault."
                        </p>
                        <label>
                            "Master password (to confirm)"
                            <input type="password" autocomplete="current-password" required node_ref=pw />
                        </label>
                        <div class="actions">
                            <button type="submit" class="primary" disabled=move || working.get()>
                                {move || if working.get() { "Waiting for the passkey\u{2026}" } else { "Turn on" }}
                            </button>
                            <button type="button" class="secondary" on:click=move |_| open.set(false)>
                                "Cancel"
                            </button>
                        </div>
                    </form>
                </Show>
            }
            .into_any(),
        })
    }
}
