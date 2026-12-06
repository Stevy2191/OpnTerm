// SPDX-License-Identifier: GPL-3.0-or-later
//! Passkeys on the page, two kinds:
//!
//! - **Unlock passkeys** (phase W7), in this browser: a passkey with PRF
//!   unlocks the vault and signs in after a reload. The keys and their
//!   sealing are `opnterm_web_core::passkey`.
//! - **Sign-in passkeys** (#70), from any passkey manager, Bitwarden
//!   included: the server checks the passkey and signs in; the vault stays
//!   locked until the master password opens it. Added and removed in
//!   Settings, Account.
//!
//! WebAuthn is `static/passkey.js`.

use crate::app::{Ctx, Screen, client};
use leptos::prelude::*;
use opnterm_web_core::account::{SignInStep, start_sign_in_with_keys};
use opnterm_web_core::browser;
use opnterm_web_core::passkey::{PRF_SALT_LEN, PasskeyRecord, STORE_KEY, keys_for};
use opnterm_web_core::sync::SyncError;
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
}

/// A sign-in passkey the server does not know (removed, or never added).
const UNKNOWN_PASSKEY: &str = "That passkey is not one this server knows. Sign in with your \
     master password, then add the passkey in Settings, Account.";

/// Setting up failed for want of PRF, after the passkey manager had
/// already saved the passkey.
const NO_PRF_SAVED: &str = "Your passkey manager made a passkey, but it can't unlock OpnTerm: \
     it doesn't offer the PRF feature that turns a passkey into a key (Bitwarden doesn't, for \
     example). The passkey it saved under \u{201c}OpnTerm\u{201d} is no use here: delete it \
     there. Try again with your browser's or device's own passkeys (Google Password Manager, \
     iCloud Keychain, Windows Hello) or a security key. If the passkey manager offers no other \
     choice, turn off its passkey prompts in its settings for now. Your master password keeps \
     working.";

/// Before setting up: which passkeys work.
const WHICH_PASSKEYS: &str = "It needs a passkey with the PRF feature: your browser's or \
     device's own passkeys (Google Password Manager, iCloud Keychain, Windows Hello) or a \
     recent security key. Some passkey managers, such as Bitwarden, don't offer it yet: when \
     one offers to save the passkey, choose your browser or device instead.";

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

/// Reads the passkey set up in this browser, if any.
pub async fn load(ctx: Ctx) {
    let rec = browser::load(STORE_KEY)
        .await
        .and_then(|j| PasskeyRecord::from_json(&j));
    ctx.passkey.set(rec);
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
    let res = ctx
        .account
        .try_update_value(|a| a.as_mut().map(|a| a.unlock_with_keys(&keys)))
        .flatten();
    drop(keys);
    ctx.busy.set(false);
    match res {
        Some(Ok(())) => ctx.unlocked(),
        Some(Err(SyncError::PasswordChangedElsewhere)) => {
            forget(ctx).await;
            ctx.error.set(Some(STALE.into()));
        }
        Some(Err(e)) => ctx.fail(&e),
        None => ctx
            .error
            .set(Some("The page is busy. Try again in a moment.".into())),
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
    use opnterm_web_core::sync::passkey::{PasskeyAssertion, passkey_sign_in_start};
    ctx.busy.set(true);
    ctx.error.set(None);
    let c = client();
    let res = async {
        let opts = passkey_sign_in_start(&c)
            .await
            .map_err(|e| e.user_message())?;
        let out = JsFuture::from(js_sign_in_get(
            &js_sys::Uint8Array::from(opts.challenge.as_bytes()),
            &opts.rp_id,
            opts.timeout_ms,
        ))
        .await
        .map_err(why)?;
        let answer = PasskeyAssertion {
            credential_id: field(&out, "id")?,
            client_data_json: field(&out, "clientDataJSON")?,
            authenticator_data: field(&out, "authenticatorData")?,
            signature: field(&out, "signature")?,
        };
        opnterm_web_core::account::passkey_sign_in(&c, client, answer, &browser::origin())
            .await
            .map_err(|e| match e.code() {
                Some(opnterm_web_core::proto::ErrorCode::InvalidCredentials) => {
                    UNKNOWN_PASSKEY.to_string()
                }
                _ => e.user_message(),
            })
    }
    .await;
    ctx.busy.set(false);
    match res {
        Ok(a) => ctx.passkey_signed_in(a).await,
        Err(e) => ctx.error.set(Some(e)),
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
                        "From any passkey manager, once added in Settings, Account. Then your \
                         master password unlocks the vault. Or sign in with it:"
                    </p>
                </div>
            }
            .into_any(),
        })
    }
}

/// "Unlock with a passkey" on the locked screen, for the account it is for.
#[component]
pub fn UnlockWithPasskey() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    move || {
        let rec = ctx.passkey.get()?;
        let mine = ctx
            .account
            .with_value(|a| a.as_ref().map(|a| a.user().id))
            .is_none_or(|id| id == rec.user);
        mine.then(|| {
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
    }
}

/// Setting the passkey up or turning it off: a row in Settings, General.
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
    let label = "Unlock with a passkey";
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

/// Sign-in passkeys (#70) in Settings, Account: the list, adding one (with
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
        <ul class="passkey-list">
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
    }
}
