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
use opnterm_web_core::proto::AccountPreferences;
use opnterm_web_core::sync::{SharedSession, account_preferences, set_account_preferences};
use std::time::Duration;
use wasm_bindgen::JsCast;
use wasm_bindgen::prelude::Closure;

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
    });
}

/// Unlocked: the settings are known from signing in.
pub(crate) fn after_unlock(ctx: Ctx) {
    crate::app::recheck_server(ctx);
    play_chosen(ctx);
}

/// Forgets the settings (signed out).
pub(crate) fn forget(ctx: Ctx) {
    ctx.prefs.set(None);
    ctx.anim.set(None);
    ctx.account_open.set(false);
    ctx.admin_open.set(false);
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
                    <h3>"Two-factor sign-in"</h3>
                    {move || match user().map(|u| u.totp_enabled) {
                        Some(true) => view! { <p>"On."</p> }.into_any(),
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
                    <div class="actions">
                        <span class="spacer"></span>
                        <button type="button" class="secondary" on:click=move |_| close()>"Close"</button>
                    </div>
                </section>
            </div>
        </Show>
    }
}
