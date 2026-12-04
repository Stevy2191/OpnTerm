// SPDX-License-Identifier: GPL-3.0-or-later
//! "Forgot master password": a new one, set with the recovery key, before
//! sign-in. Everything happens in this tab: the server gets neither the
//! recovery key nor the new password, only what lets it check them.

use crate::app::{Ctx, Screen, client};
use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::join::{MIN_PASSWORD_CHARS, password_problem};
use opnterm_web_core::sync::reset_with_recovery_key;
use zeroize::Zeroizing;

#[component]
pub(crate) fn ForgotPassword() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let key: NodeRef<leptos::html::Input> = NodeRef::new();
    let new_pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let again_pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let code = RwSignal::new(String::new());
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
        <section class="card narrow">
            <h1>"Forgot master password"</h1>
            <p>
                "Set a new master password with the recovery key you saved when you created \
                 your account. It works in this browser: the server never sees the key or the \
                 new password."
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
                    "Recovery key"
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
                <p class="muted small">
                    {format!(
                        "At least {MIN_PASSWORD_CHARS} characters. A code from your \
                         authenticator app or one of your recovery codes. You get a new \
                         recovery key; the old one stops working."
                    )}
                </p>
                <div class="actions">
                    <button type="submit" disabled=move || ctx.busy.get()>
                        {move || if ctx.busy.get() { "Resetting\u{2026}" } else { "Reset master password" }}
                    </button>
                    <button type="button" class="secondary" on:click=back>"Back to sign in"</button>
                </div>
            </form>
            <p class="muted small">
                "Without the recovery key the password cannot be reset: the server cannot \
                 read your vault, so it cannot give it back."
            </p>
        </section>
    }
}
