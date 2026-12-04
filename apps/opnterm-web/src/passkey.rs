// SPDX-License-Identifier: GPL-3.0-or-later
//! Unlocking and signing in with a passkey, in this browser (phase W7).
//! The keys and their sealing are `opnterm_web_core::passkey`; WebAuthn is
//! `static/passkey.js`. This is the page: the setup dialog, and the
//! passkey buttons on the sign-in and locked screens.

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
}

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

/// "Sign in with a passkey" on the sign-in screen, when one is set up.
#[component]
pub fn SignInWithPasskey() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    move || {
        let rec = ctx.passkey.get()?;
        let email = rec.email.clone();
        Some(view! {
            <div class="passkey-signin">
                <button
                    type="button"
                    disabled=move || ctx.busy.get()
                    on:click=move |_| leptos::task::spawn_local(sign_in(ctx, rec.clone()))
                >
                    "Sign in with a passkey"
                </button>
                <p class="muted small">{format!("As {email}. Or use your master password:")}</p>
            </div>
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

/// Setting the passkey up or turning it off (from the header).
#[component]
pub fn PasskeyDialog() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let working = RwSignal::new(false);
    let problem: RwSignal<Option<String>> = RwSignal::new(None);
    // What the browser says about PRF, asked each time the dialog opens.
    let prf_support: RwSignal<Option<bool>> = RwSignal::new(None);
    Effect::new(move |_| {
        if ctx.passkey_open.get() && js_available() {
            leptos::task::spawn_local(async move {
                let v = JsFuture::from(js_prf_support())
                    .await
                    .ok()
                    .and_then(|v| v.as_bool());
                let _ = prf_support.try_set(v);
            });
        }
    });
    let close = move || {
        problem.set(None);
        ctx.passkey_open.set(false);
    };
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
                }
                Err(e) => problem.set(Some(e)),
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
    view! {
        <Show when=move || ctx.passkey_open.get()>
            <div class="overlay" role="dialog" aria-modal="true" aria-labelledby="passkey-title">
                <section class="card dialog passkey">
                    <h2 id="passkey-title">"Unlock with a passkey"</h2>
                    {move || match on_here() {
                        Some(rec) => view! {
                            <p>
                                {format!(
                                    "On in this browser since {}. The passkey unlocks OpnTerm \
                                     here and signs you in after the page reloads; two-factor \
                                     sign-in still applies.",
                                    browser::local_time(rec.created_ms),
                                )}
                            </p>
                            <p class="muted small">
                                "Turning it off removes the keys this browser keeps. The \
                                 passkey itself stays in your passkey manager under \u{201c}OpnTerm\u{201d}; \
                                 you can delete it there."
                            </p>
                            <div class="actions">
                                <button type="button" class="danger" on:click=turn_off>"Turn off"</button>
                                <span class="spacer"></span>
                                <button type="button" class="secondary" on:click=move |_| close()>"Close"</button>
                            </div>
                        }
                        .into_any(),
                        None if !js_available() => view! {
                            <p>
                                "This browser cannot use passkeys here. They need a current \
                                 browser and the page on https:// (or on localhost)."
                            </p>
                            <div class="actions">
                                <span class="spacer"></span>
                                <button type="button" class="secondary" on:click=move |_| close()>"Close"</button>
                            </div>
                        }
                        .into_any(),
                        None => view! {
                            <p>
                                "Use a passkey (your fingerprint, face or PIN on this device, or a \
                                 security key) instead of typing your master password in this \
                                 browser: to unlock, and to sign in after the page reloads. \
                                 Two-factor sign-in still applies."
                            </p>
                            <p class="muted small">
                                "This browser keeps your keys encrypted so that only the passkey \
                                 can open them; the server gets nothing new. Signing out removes \
                                 them. Your master password keeps working, here and on your \
                                 other devices. Only set this up on a device you trust: \
                                 anyone who can use the passkey can open your vault here."
                            </p>
                            <p class="muted small">{WHICH_PASSKEYS}</p>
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
                                    <button type="submit" disabled=move || working.get()>
                                        {move || if working.get() { "Waiting for the passkey\u{2026}" } else { "Set up a passkey" }}
                                    </button>
                                    <span class="spacer"></span>
                                    <button type="button" class="secondary" on:click=move |_| close()>"Cancel"</button>
                                </div>
                            </form>
                        }
                        .into_any(),
                    }}
                    <Show when=move || problem.get().is_some()>
                        <p class="err" role="alert">{move || problem.get()}</p>
                    </Show>
                </section>
            </div>
        </Show>
    }
}
