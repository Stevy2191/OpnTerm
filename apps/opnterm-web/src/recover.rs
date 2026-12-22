// SPDX-License-Identifier: GPL-3.0-or-later
//! "Forgot master password": a new one, set with the recovery key, before
//! sign-in. Everything happens in this tab: the server gets neither the
//! recovery key nor the new password, only what lets it check them.

use crate::app::{Ctx, Screen, client};
use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::join::{MIN_PASSWORD_CHARS, password_problem};
use opnterm_web_core::sync::{
    SharedSession, admin_recovery_notice, request_admin_recovery, reset_with_recovery_key,
};
use zeroize::Zeroizing;

/// After sign-in or unlock: admin recovery is on and this account is not
/// enrolled, so the person is told first ([`AdminRecoveryNoticeDialog`]).
pub(crate) async fn check_admin_notice(ctx: Ctx, shared: SharedSession) {
    if let Ok(Some(n)) = admin_recovery_notice(&client(), &shared).await {
        ctx.admin_notice.set(Some(n));
    }
}

/// "An admin can restore your access": shown once, before this account's
/// key is sealed to the server's recovery key.
#[component]
pub(crate) fn AdminRecoveryNoticeDialog() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let working = RwSignal::new(false);
    let problem: RwSignal<Option<String>> = RwSignal::new(None);
    let agree = move |_| {
        let Some(n) = ctx.admin_notice.get_untracked() else {
            return;
        };
        working.set(true);
        problem.set(None);
        leptos::task::spawn_local(async move {
            let Some(a) = ctx.take_when_free().await else {
                working.set(false);
                return;
            };
            let res = a.enroll_admin_recovery(&n).await;
            ctx.put_back(a);
            working.set(false);
            match res {
                Ok(()) => ctx.admin_notice.set(None),
                Err(e) => problem.set(Some(e.user_message())),
            }
        });
    };
    let sign_out = move |_| {
        ctx.admin_notice.set(None);
        leptos::task::spawn_local(ctx.sign_out());
    };
    view! {
        <Show when=move || ctx.admin_notice.get().is_some() && ctx.screen.get() == Screen::Vault>
            <div class="overlay" role="dialog" aria-modal="true" aria-labelledby="admin-notice-title">
                <section class="card dialog" id="admin-notice">
                    <h2 id="admin-notice-title">"Admins of this server can restore your access"</h2>
                    <p>
                        "An admin turned on admin account recovery. If you lose both your master \
                         password and your recovery key, an admin can give you a one-time code to \
                         set a new password. That also means the server's admins "
                        <strong>"can read your vault"</strong>
                        ", as you can."
                    </p>
                    <p class="muted small">
                        "Your vault's key is sealed to the server's recovery key once you \
                         continue. Its fingerprint, to compare with what your admin sees:"
                    </p>
                    <p class="mono" id="admin-notice-fingerprint">
                        {move || ctx.admin_notice.get().map(|n| n.fingerprint).unwrap_or_default()}
                    </p>
                    {move || problem.get().map(|p| view! { <p class="err">{p}</p> })}
                    <div class="actions">
                        <button type="button" id="admin-notice-ok" disabled=move || working.get() on:click=agree>
                            "I understand"
                        </button>
                        <button type="button" class="secondary" on:click=sign_out>
                            "Sign out"
                        </button>
                    </div>
                </section>
            </div>
        </Show>
    }
}

#[component]
pub(crate) fn ForgotPassword() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let key: NodeRef<leptos::html::Input> = NodeRef::new();
    let new_pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let again_pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let code = RwSignal::new(String::new());
    let asked: RwSignal<Option<String>> = RwSignal::new(None);
    let ask_admin = move |_| {
        let email = ctx.email.get_untracked();
        if email.trim().is_empty() {
            ctx.error.set(Some("Enter your email first.".into()));
            return;
        }
        ctx.error.set(None);
        leptos::task::spawn_local(async move {
            match request_admin_recovery(&client(), &email).await {
                Ok(()) => asked.set(Some(
                    "Asked. If admin recovery is on for your account, the server's admins see \
                     your request. Tell one of them it was you; they give you a one-time code \
                     to type above, where the recovery key goes."
                        .into(),
                )),
                Err(e) => ctx.fail(&e),
            }
        });
    };
    let back = move |_| {
        ctx.error.set(None);
        ctx.screen.set(Screen::SignIn);
    };
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let (Some(k), Some(n), Some(a)) = (key.get(), new_pw.get(), again_pw.get()) else {
            return;
        };
        let new = Zeroizing::new(n.value());
        let again = Zeroizing::new(a.value());
        if let Some(p) = password_problem(&new, &again) {
            ctx.error.set(Some(p));
            return;
        }
        // The recovery key stays in its field until it worked: it is long
        // to type again after a wrong code.
        let recovery = Zeroizing::new(k.value());
        let email = ctx.email.get_untracked();
        let c = code.get_untracked();
        ctx.busy.set(true);
        ctx.error.set(None);
        leptos::task::spawn_local(async move {
            // Let the page show "Resetting" before the key derivation holds it.
            browser::sleep_ms(30).await;
            let res = reset_with_recovery_key(
                &client(),
                &email,
                &recovery,
                &new,
                (!c.trim().is_empty()).then_some(c.as_str()),
            )
            .await;
            drop((recovery, new, again));
            ctx.busy.set(false);
            match res {
                Ok(next) => {
                    for input in [key, new_pw, again_pw] {
                        if let Some(i) = input.get_untracked() {
                            i.set_value("");
                        }
                    }
                    code.set(String::new());
                    // A passkey here kept keys for the old password.
                    if ctx
                        .passkey
                        .get_untracked()
                        .is_some_and(|r| r.email.eq_ignore_ascii_case(email.trim()))
                    {
                        crate::passkey::forget(ctx).await;
                    }
                    ctx.recovery
                        .set_value(Some(Zeroizing::new(next.to_display())));
                    ctx.signin_note.set(Some(
                        "Your master password was reset, and you were signed out everywhere. \
                         Sign in with the new password."
                            .into(),
                    ));
                    ctx.screen.set(Screen::Recovery);
                }
                Err(e) => ctx.fail(&e),
            }
        });
    };
    view! {
        <section class="screen-panel">
            <h1>"Forgot master password"</h1>
            <p class="caption">
                "Set a new master password with the recovery key you saved when you created \
                 your account, or with a one-time code from an admin. It works in this browser: \
                 the server never sees the key or the new password."
            </p>
            <form on:submit=submit>
                <label>
                    "Email"
                    <input
                        type="email"
                        autocomplete="username"
                        required
                        prop:value=move || ctx.email.get()
                        on:input=move |ev| ctx.email.set(event_target_value(&ev))
                    />
                </label>
                <label>
                    "Recovery key or the admin's code"
                    <input
                        type="password"
                        class="mono"
                        autocomplete="off"
                        placeholder="XXXX-XXXX-XXXX-\u{2026}"
                        required
                        node_ref=key
                    />
                </label>
                <label>
                    "New master password"
                    <input type="password" autocomplete="new-password" required node_ref=new_pw />
                </label>
                <label>
                    "New master password again"
                    <input type="password" autocomplete="new-password" required node_ref=again_pw />
                </label>
                <label>
                    "Two-factor code (if two-factor is on)"
                    <input
                        type="text"
                        autocomplete="one-time-code"
                        prop:value=move || code.get()
                        on:input=move |ev| code.set(event_target_value(&ev))
                    />
                </label>
                <p class="caption">
                    {format!(
                        "At least {MIN_PASSWORD_CHARS} characters. A code from your \
                         authenticator app or one of your recovery codes. You get a new \
                         recovery key; the old one stops working."
                    )}
                </p>
                <h2>"No recovery key?"</h2>
                <p class="caption">
                    "If the server's admins turned on admin account recovery (you were told \
                     when you signed in), ask them to restore your access. Otherwise the \
                     password cannot be reset: the server has neither it nor your \
                     vault's key, so it cannot give them back."
                </p>
                <div class="actions">
                    <button type="button" class="secondary" id="ask-admin" on:click=ask_admin>
                        "Ask an admin"
                    </button>
                </div>
                {move || asked.get().map(|t| view! { <p class="ok" id="ask-admin-note">{t}</p> })}
                <div class="screen-foot">
                    <span class="spacer"></span>
                    <button type="button" class="secondary" on:click=back>"Back to sign in"</button>
                    <button type="submit" class="primary" disabled=move || ctx.busy.get()>
                        {move || if ctx.busy.get() { "Resetting\u{2026}" } else { "Reset master password" }}
                    </button>
                </div>
            </form>
        </section>
    }
}
