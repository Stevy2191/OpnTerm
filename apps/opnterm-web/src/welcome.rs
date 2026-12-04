// SPDX-License-Identifier: GPL-3.0-or-later
//! The sign-in animation, and the person's own settings ("Account").
//!
//! After signing in or unlocking, a short animation plays over the vault,
//! which is already there underneath: it never holds up signing in, a click
//! or a key ends it at once, and it does not play when the browser asks for
//! reduced motion. Which one plays is the person's choice, else the admin's
//! default (`opnterm_web_core::anim`).

use crate::app::{Ctx, Screen, client};
use leptos::prelude::*;
use opnterm_web_core::anim::{self, ANIMATIONS, Animation, OFF};
use opnterm_web_core::browser;
use opnterm_web_core::join::password_problem;
use opnterm_web_core::proto::AccountPreferences;
use opnterm_web_core::sync::{SharedSession, account_preferences, set_account_preferences};
use std::time::Duration;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::Closure;
use zeroize::Zeroizing;

fn reduced_motion() -> bool {
    web_sys::window()
        .and_then(|w| {
            w.match_media("(prefers-reduced-motion: reduce)")
                .ok()
                .flatten()
        })
        .is_some_and(|m| m.matches())
}

/// Plays `a` (ending any animation already playing).
fn start(ctx: Ctx, a: Animation) {
    ctx.anim_ticket.update_value(|n| *n = n.wrapping_add(1));
    let mine = ctx.anim_ticket.get_value();
    ctx.anim.set(Some(a));
    set_timeout(
        move || {
            if ctx.anim_ticket.get_value() == mine {
                ctx.anim.set(None);
            }
        },
        Duration::from_millis(a.ms.into()),
    );
}

/// Plays what the person's settings say (as last fetched).
fn play_chosen(ctx: Ctx) {
    let p = ctx.prefs.get_untracked().unwrap_or_default();
    if let Some(a) = anim::resolve(
        p.signin_animation.as_deref(),
        p.server_signin_animation.as_deref(),
        reduced_motion(),
    ) {
        start(ctx, a);
    }
}

/// Signed in: fetch the person's settings (one small request), then play.
/// If they can't be fetched, the server's usual default plays.
pub(crate) fn after_sign_in(ctx: Ctx, shared: SharedSession) {
    crate::app::recheck_server(ctx);
    leptos::task::spawn_local(async move {
        if let Ok(p) = account_preferences(&client(), &shared).await {
            ctx.prefs.set(Some(p));
        }
        if ctx.screen.get_untracked() == Screen::Vault {
            play_chosen(ctx);
            crate::join::offer_two_factor(ctx);
        }
        crate::recover::check_admin_notice(ctx, shared).await;
    });
}

/// Unlocked: the settings are known from signing in.
pub(crate) fn after_unlock(ctx: Ctx) {
    crate::app::recheck_server(ctx);
    play_chosen(ctx);
    if let Some(shared) = ctx.account.with_value(|a| a.as_ref().map(|a| a.shared())) {
        leptos::task::spawn_local(crate::recover::check_admin_notice(ctx, shared));
    }
}

/// Forgets the settings (signed out).
pub(crate) fn forget(ctx: Ctx) {
    ctx.prefs.set(None);
    ctx.anim.set(None);
    ctx.account_open.set(false);
    ctx.admin_open.set(false);
    ctx.admin_notice.set(None);
}

/// A key ends the animation (and still does what it does).
pub(crate) fn watch_keys(ctx: Ctx) {
    let Some(window) = web_sys::window() else {
        return;
    };
    let skip = Closure::<dyn Fn()>::new(move || {
        if ctx.anim.get_untracked().is_some() {
            ctx.anim.set(None);
        }
    });
    let _ = window.add_event_listener_with_callback("keydown", skip.as_ref().unchecked_ref());
    skip.forget();
}

/// The animation over the page while it plays.
#[component]
pub(crate) fn SignInAnimation() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    move || {
        ctx.anim.get().map(|a| {
            view! {
                <div
                    class=format!("signin-anim anim-{}", a.id)
                    data-anim=a.id
                    aria-hidden="true"
                    on:click=move |_| ctx.anim.set(None)
                >
                    <div class="layer one"></div>
                    <div class="layer two"></div>
                </div>
            }
        })
    }
}

/// The signed-in person's own settings: sign-in animation and two-factor.
/// The form open in the account dialog.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    None,
    Password,
    TwoFactorOff,
}

#[component]
pub(crate) fn AccountDialog() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let working = RwSignal::new(false);
    let problem: RwSignal<Option<String>> = RwSignal::new(None);
    let close = move || {
        problem.set(None);
        ctx.account_open.set(false);
    };
    let user = move || {
        ctx.rev.track();
        ctx.account.with_value(|a| a.as_ref().map(|a| a.user()))
    };
    let own = move || {
        ctx.prefs
            .get()
            .and_then(|p| p.signin_animation)
            .unwrap_or_default()
    };
    let server_default = move || {
        ctx.prefs
            .get()
            .and_then(|p| p.server_signin_animation)
            .unwrap_or_else(|| anim::MOLTEN_POUR.id.into())
    };
    let choose = move |ev: leptos::ev::Event| {
        let v = event_target_value(&ev);
        let req = AccountPreferences {
            signin_animation: (!v.is_empty()).then_some(v),
            server_signin_animation: None,
        };
        working.set(true);
        problem.set(None);
        leptos::task::spawn_local(async move {
            let Some(a) = ctx.take_when_free().await else {
                working.set(false);
                return;
            };
            let shared = a.shared();
            ctx.put_back(a);
            let res = set_account_preferences(&client(), &shared, &req).await;
            working.set(false);
            match res {
                Ok(p) => ctx.prefs.set(Some(p)),
                Err(e) => problem.set(Some(format!("Not saved: {}", e.user_message()))),
            }
        });
    };
    let preview = move |_| {
        let p = ctx.prefs.get_untracked().unwrap_or_default();
        let id = p
            .signin_animation
            .or(p.server_signin_animation)
            .unwrap_or_default();
        // Shown even with reduced motion, since it was asked for.
        if let Some(a) = anim::resolve(Some(&id), None, false) {
            close();
            start(ctx, a);
        }
    };
    let set_up_two_factor = move |_| {
        close();
        ctx.two_factor_open.set(true);
    };
    // Which form is open below: none, the new password, or two-factor off.
    let form = RwSignal::new(Form::None);
    let done: RwSignal<Option<&'static str>> = RwSignal::new(None);
    let current_pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let new_pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let again_pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let off_pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let off_code = RwSignal::new(String::new());
    let open_form = move |f: Form| {
        problem.set(None);
        done.set(None);
        off_code.set(String::new());
        form.set(f);
    };
    // Each time it opens: no form open, no old message.
    Effect::new(move || {
        if ctx.account_open.get() {
            open_form(Form::None);
        }
    });
    let take = |r: NodeRef<leptos::html::Input>| {
        r.get_untracked().map(|i| {
            let v = Zeroizing::new(i.value());
            i.set_value("");
            v
        })
    };
    let change_password = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let (Some(current), Some(new), Some(again)) =
            (take(current_pw), take(new_pw), take(again_pw))
        else {
            return;
        };
        if let Some(p) = password_problem(&new, &again) {
            problem.set(Some(p));
            return;
        }
        if *new == *current {
            problem.set(Some(
                "The new password is the same as the current one.".into(),
            ));
            return;
        }
        working.set(true);
        problem.set(None);
        leptos::task::spawn_local(async move {
            let Some(mut a) = ctx.take_when_free().await else {
                working.set(false);
                return;
            };
            // Let the page show "Changing" before the key derivation holds it.
            browser::sleep_ms(30).await;
            let res = a.change_password(&current, &new).await;
            drop((current, new));
            let me = a.user().id;
            ctx.put_back(a);
            working.set(false);
            match res {
                Ok(()) => {
                    // A passkey here kept keys for the old password.
                    let had_passkey = ctx.passkey.get_untracked().is_some_and(|r| r.user == me);
                    if had_passkey {
                        crate::passkey::forget(ctx).await;
                    }
                    form.set(Form::None);
                    done.set(Some(if had_passkey {
                        "Master password changed. Your other devices and browsers are signed \
                         out; sign in there with the new password. Unlock with a passkey was \
                         turned off in this browser: set it up again to use it."
                    } else {
                        "Master password changed. Your other devices and browsers are signed \
                         out; sign in there with the new password."
                    }));
                }
                Err(e) => problem.set(Some(e.user_message())),
            }
        });
    };
    let turn_off_two_factor = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(password) = take(off_pw) else { return };
        let code = off_code.get_untracked();
        working.set(true);
        problem.set(None);
        leptos::task::spawn_local(async move {
            let Some(a) = ctx.take_when_free().await else {
                working.set(false);
                return;
            };
            browser::sleep_ms(30).await;
            let res = a.disable_two_factor(&password, &code).await;
            drop(password);
            ctx.put_back(a);
            working.set(false);
            off_code.set(String::new());
            match res {
                Ok(()) => {
                    form.set(Form::None);
                    done.set(Some("Two-factor sign-in is off."));
                }
                Err(e) => problem.set(Some(e.user_message())),
            }
        });
    };
    view! {
        <Show when=move || ctx.account_open.get()>
            <div class="overlay" role="dialog" aria-modal="true" aria-labelledby="account-title">
                <section class="card dialog account">
                    <h2 id="account-title">"Your account"</h2>
                    <p class="muted">{move || user().map(|u| u.email).unwrap_or_default()}</p>
                    <label>
                        "Sign-in animation"
                        <select
                            id="signin-animation"
                            on:change=choose
                            disabled=move || working.get() || ctx.prefs.get().is_none()
                        >
                            <option value="" selected=move || own().is_empty()>
                                {move || format!("Server default ({})", anim::name_of(&server_default()))}
                            </option>
                            {ANIMATIONS
                                .iter()
                                .map(|a| {
                                    let id = a.id;
                                    view! {
                                        <option value=id selected=move || own() == id>{a.name}</option>
                                    }
                                })
                                .collect_view()}
                            <option value=OFF selected=move || own() == OFF>"Off"</option>
                        </select>
                    </label>
                    <p class="muted small">
                        "Plays after you sign in or unlock, on every browser you use. A click or \
                         a key skips it; it never plays when your system asks for reduced motion."
                    </p>
                    <div class="actions">
                        <button type="button" class="secondary" on:click=preview>"Play it"</button>
                    </div>
                    <h3>"Master password"</h3>
                    <p class="muted small">
                        "Changed here, in this browser: the server never sees the old or the new \
                         password. Your other devices and browsers are signed out."
                    </p>
                    <Show
                        when=move || form.get() == Form::Password
                        fallback=move || view! {
                            <div class="actions">
                                <button type="button" class="secondary" on:click=move |_| open_form(Form::Password)>
                                    "Change master password\u{2026}"
                                </button>
                            </div>
                        }
                    >
                        <form class="account-form" on:submit=change_password>
                            <label>
                                "Current master password"
                                <input type="password" autocomplete="current-password" required node_ref=current_pw />
                            </label>
                            <label>
                                "New master password"
                                <input type="password" autocomplete="new-password" required node_ref=new_pw />
                            </label>
                            <label>
                                "New master password again"
                                <input type="password" autocomplete="new-password" required node_ref=again_pw />
                            </label>
                            <p class="muted small">
                                {format!(
                                    "At least {} characters. Your recovery key still works.",
                                    opnterm_web_core::join::MIN_PASSWORD_CHARS
                                )}
                            </p>
                            <div class="actions">
                                <button type="submit" disabled=move || working.get()>
                                    {move || if working.get() { "Changing\u{2026}" } else { "Change password" }}
                                </button>
                                <button type="button" class="secondary" on:click=move |_| open_form(Form::None)>
                                    "Cancel"
                                </button>
                            </div>
                        </form>
                    </Show>
                    <h3>"Two-factor sign-in"</h3>
                    {move || match user().map(|u| u.totp_enabled) {
                        Some(true) => view! {
                            <p>"On."</p>
                            <Show
                                when=move || form.get() == Form::TwoFactorOff
                                fallback=move || view! {
                                    <div class="actions">
                                        <button type="button" class="secondary" on:click=move |_| open_form(Form::TwoFactorOff)>
                                            "Turn off\u{2026}"
                                        </button>
                                    </div>
                                }
                            >
                                <form class="account-form" on:submit=turn_off_two_factor>
                                    <label>
                                        "Master password"
                                        <input type="password" autocomplete="current-password" required node_ref=off_pw />
                                    </label>
                                    <label>
                                        "Code from the app (or a recovery code)"
                                        <input
                                            type="text"
                                            autocomplete="one-time-code"
                                            required
                                            prop:value=move || off_code.get()
                                            on:input=move |ev| off_code.set(event_target_value(&ev))
                                        />
                                    </label>
                                    <div class="actions">
                                        <button type="submit" class="danger" disabled=move || working.get()>
                                            {move || if working.get() { "Checking\u{2026}" } else { "Turn off two-factor" }}
                                        </button>
                                        <button type="button" class="secondary" on:click=move |_| open_form(Form::None)>
                                            "Cancel"
                                        </button>
                                    </div>
                                </form>
                            </Show>
                        }
                        .into_any(),
                        _ => view! {
                            <p>"Off. Signing in then also needs a code from an authenticator app."</p>
                            <div class="actions">
                                <button type="button" on:click=set_up_two_factor>"Set up two-factor"</button>
                            </div>
                        }
                        .into_any(),
                    }}
                    <Show when=move || problem.get().is_some()>
                        <p class="err" role="alert">{move || problem.get()}</p>
                    </Show>
                    <Show when=move || done.get().is_some()>
                        <p class="ok" role="status">{move || done.get()}</p>
                    </Show>
                    <div class="actions">
                        <span class="spacer"></span>
                        <button type="button" class="secondary" on:click=move |_| close()>"Close"</button>
                    </div>
                </section>
            </div>
        </Show>
    }
}
