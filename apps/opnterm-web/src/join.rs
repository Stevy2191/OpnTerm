// SPDX-License-Identifier: GPL-3.0-or-later
//! Creating an account on this page: the server's first set-up ("Create the
//! admin account", with the setup token the installer printed), an invite
//! link, or open registration. Then the recovery key (shown once), and
//! two-factor: required by the server before the first session, or offered
//! afterwards from a dialog.
//!
//! The vault and its keys are made in this tab (`opnterm_web_core::join`);
//! the master password never leaves it.

use crate::app::{Account, Ctx, Screen, client};
use crate::text::ServerState;
use leptos::prelude::*;
use opnterm_web_core::account::SignInStep;
use opnterm_web_core::browser;
use opnterm_web_core::core::ids::WorkspaceId;
use opnterm_web_core::edit::Change;
use opnterm_web_core::join::{
    create_account, finish_account_setup, finish_required_two_factor, password_problem, qr_svg,
    start_required_two_factor, token_in_field, token_in_link,
};
use opnterm_web_core::sync::JoinToken;
use std::time::Duration;
use zeroize::Zeroizing;

/// What creating an account left for the next screens.
pub(crate) type Created = SignInStep<opnterm_web_core::FetchTransport>;

/// Takes a setup or invite token from the page's address and removes it
/// from the address bar and the history, so it is not kept or shared.
pub(crate) fn token_from_address() -> Option<JoinToken> {
    let window = web_sys::window()?;
    let href = window.location().href().ok()?;
    let token = token_in_link(&href)?;
    if let Ok(history) = window.history() {
        let path = window
            .location()
            .pathname()
            .unwrap_or_else(|_| "/app/".into());
        let _ = history.replace_state_with_url(&wasm_bindgen::JsValue::NULL, "", Some(&path));
    }
    Some(token)
}

/// What the create screen is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    /// The server has no account yet: this one becomes its admin.
    Admin,
    /// An invite link was opened.
    Invited,
    /// The server is open for registration.
    Open,
}

/// The account a sign-in or creation gave, into the vault. A new account
/// gets its first workspace (named after the email, as the apps name it),
/// so hosts can be added at once.
pub(crate) async fn enter(ctx: Ctx, mut a: Account) {
    if ctx.new_account.get_value() {
        ctx.new_account.set_value(false);
        if a.view().workspaces.is_empty() {
            // A workspace name has at most 64 characters.
            let name: String = a
                .user()
                .email
                .chars()
                .take(opnterm_web_core::core::workspace_names::MAX_WORKSPACE_NAME)
                .collect();
            if let Err(e) = a.change(
                Change::NewWorkspace(WorkspaceId::new(), name),
                browser::unix_ms(),
            ) {
                ctx.error
                    .set(Some(format!("The first workspace was not made: {e}.")));
            }
        }
    }
    ctx.signed_in(a).await;
}

#[component]
pub(crate) fn CreateAccount() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let info = move || match ctx.server.get() {
        ServerState::Ready(i) => Some(i),
        _ => None,
    };
    let setup_needed = move || info().is_some_and(|i| i.setup_needed);
    let purpose = move || {
        if setup_needed() {
            Purpose::Admin
        } else if ctx.join.with(|j| matches!(j, Some(JoinToken::Invite(_)))) {
            Purpose::Invited
        } else {
            Purpose::Open
        }
    };
    // The token came with the link: no need to type it.
    let token_given = move || {
        matches!(
            (purpose(), ctx.join.get()),
            (Purpose::Admin, Some(JoinToken::Setup(_)))
                | (Purpose::Invited, Some(JoinToken::Invite(_)))
        )
    };
    let needs_token_field =
        move || !token_given() && (setup_needed() || !info().is_some_and(|i| i.registration_open));
    let email = RwSignal::new(String::new());
    let token_text = RwSignal::new(String::new());
    let pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let again: NodeRef<leptos::html::Input> = NodeRef::new();
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let (Some(pw_in), Some(again_in)) = (pw.get(), again.get()) else {
            return;
        };
        let password = Zeroizing::new(pw_in.value());
        let confirm = Zeroizing::new(again_in.value());
        if let Some(p) = password_problem(&password, &confirm) {
            ctx.error.set(Some(p));
            return;
        }
        drop(confirm);
        let token = if token_given() {
            ctx.join.get_untracked()
        } else {
            match token_in_field(&token_text.get_untracked(), setup_needed()) {
                Ok(t) => t,
                Err(e) => {
                    ctx.fail(&e);
                    return;
                }
            }
        };
        if token.is_none() && needs_token_field() {
            ctx.error.set(Some(if setup_needed() {
                "Paste the setup link the server printed when it started.".into()
            } else {
                "This server needs an invite link. Ask its admin for one.".into()
            }));
            return;
        }
        pw_in.set_value("");
        again_in.set_value("");
        let email = email.get_untracked();
        ctx.busy.set(true);
        ctx.error.set(None);
        leptos::task::spawn_local(async move {
            // Let the page show "Creating" before the key derivation holds it.
            browser::sleep_ms(30).await;
            let res = create_account(
                &client(),
                client,
                &email,
                &password,
                token,
                &browser::origin(),
            )
            .await;
            drop(password);
            ctx.busy.set(false);
            match res {
                Ok(c) => {
                    ctx.join.set(None);
                    ctx.new_account.set_value(true);
                    ctx.email.set(email);
                    ctx.recovery.set_value(Some(c.recovery));
                    ctx.created.set_value(Some(c.next));
                    ctx.screen.set(Screen::Recovery);
                }
                Err(e) => ctx.fail(&e),
            }
        });
    };
    let title = move || match purpose() {
        Purpose::Admin => "Create the admin account",
        Purpose::Invited => "Create your account",
        Purpose::Open => "Create an account",
    };
    let intro = move || match purpose() {
        Purpose::Admin => {
            "This server has no accounts yet. The account you create now becomes its admin."
        }
        Purpose::Invited => "You were invited to this OpnTerm server.",
        Purpose::Open => "This server is open for new accounts.",
    };
    view! {
        <section class="screen-panel">
            <h1>{title}</h1>
            <p class="caption">{intro}</p>
            <form on:submit=submit>
                <label>
                    "Email"
                    <input
                        type="email"
                        autocomplete="username"
                        required
                        prop:value=move || email.get()
                        on:input=move |ev| email.set(event_target_value(&ev))
                    />
                </label>
                <label>
                    "Master password"
                    <input type="password" autocomplete="new-password" required node_ref=pw />
                </label>
                <label>
                    "Master password again"
                    <input type="password" autocomplete="new-password" required node_ref=again />
                </label>
                <Show when=needs_token_field>
                    <label>
                        {move || if setup_needed() { "Setup link" } else { "Invite link" }}
                        <input
                            type="text"
                            autocomplete="off"
                            spellcheck="false"
                            prop:value=move || token_text.get()
                            on:input=move |ev| token_text.set(event_target_value(&ev))
                        />
                    </label>
                    <p class="muted small">
                        {move || if setup_needed() {
                            "The installer printed it, and the server's log has it \
                             (a line starting \u{201c}setup link:\u{201d})."
                        } else {
                            "Ask this server's admin for an invite link."
                        }}
                    </p>
                </Show>
                <Show when=token_given>
                    <p class="muted small">
                        {move || if purpose() == Purpose::Admin {
                            "The setup link you opened is used for this account."
                        } else {
                            "The invite link you opened is used for this account."
                        }}
                    </p>
                </Show>
                <p class="caption">
                    {format!(
                        "Use at least {} characters. Your master password is used in this \
                         browser only and cannot be reset: if you forget it, only the recovery \
                         key shown next gets you back in.",
                        opnterm_web_core::join::MIN_PASSWORD_CHARS,
                    )}
                </p>
                <div class="screen-foot">
                    <span class="spacer"></span>
                    <Show when=move || !setup_needed()>
                        <button
                            type="button"
                            class="secondary"
                            on:click=move |_| {
                                ctx.error.set(None);
                                ctx.screen.set(Screen::SignIn);
                            }
                        >
                            "Back to sign in"
                        </button>
                    </Show>
                    <button type="submit" class="primary" disabled=move || ctx.busy.get()>
                        {move || if ctx.busy.get() { "Creating\u{2026}" } else { "Create account" }}
                    </button>
                </div>
            </form>
        </section>
    }
}

/// The first sign-in of the admin account the installer made, after its
/// temporary password: the master password is chosen here and the vault
/// made in this tab. The recovery key comes next, then two-factor (when the
/// server requires it) and the vault.
#[component]
pub(crate) fn ChooseMasterPassword() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let again: NodeRef<leptos::html::Input> = NodeRef::new();
    let start_over = move || {
        ctx.account_setup.set_value(None);
        ctx.screen.set(Screen::SignIn);
    };
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let (Some(pw_in), Some(again_in)) = (pw.get(), again.get()) else {
            return;
        };
        let password = Zeroizing::new(pw_in.value());
        let confirm = Zeroizing::new(again_in.value());
        if let Some(p) = password_problem(&password, &confirm) {
            ctx.error.set(Some(p));
            return;
        }
        drop(confirm);
        let Some(pending) = ctx.account_setup.try_update_value(Option::take).flatten() else {
            start_over();
            return;
        };
        pw_in.set_value("");
        again_in.set_value("");
        ctx.busy.set(true);
        ctx.error.set(None);
        leptos::task::spawn_local(async move {
            browser::sleep_ms(30).await;
            let res =
                finish_account_setup(&client(), client, pending, &password, &browser::origin())
                    .await;
            drop(password);
            ctx.busy.set(false);
            match res {
                Ok(c) => {
                    ctx.new_account.set_value(true);
                    ctx.recovery.set_value(Some(c.recovery));
                    ctx.created.set_value(Some(c.next));
                    ctx.screen.set(Screen::Recovery);
                }
                // The set-up is used up whatever the answer: sign in again
                // with the temporary password.
                Err(e) => {
                    ctx.fail(&e);
                    ctx.screen.set(Screen::SignIn);
                }
            }
        });
    };
    view! {
        <section class="screen-panel" id="choose-master-password">
            <h1>"Choose your master password"</h1>
            <p class="caption">
                "The temporary password from the installer worked. Now choose the master                  password you will sign in and unlock with; the temporary one stops working."
            </p>
            <form on:submit=submit>
                <label>
                    "Master password"
                    <input type="password" autocomplete="new-password" required node_ref=pw />
                </label>
                <label>
                    "Master password again"
                    <input type="password" autocomplete="new-password" required node_ref=again />
                </label>
                <p class="caption">
                    {format!(
                        "Use at least {} characters. It is used in this browser only and cannot                          be reset: if you forget it, only the recovery key shown next gets you                          back in.",
                        opnterm_web_core::join::MIN_PASSWORD_CHARS,
                    )}
                </p>
                <div class="screen-foot">
                    <span class="spacer"></span>
                    <button
                        type="button"
                        class="secondary"
                        on:click=move |_| {
                            ctx.error.set(None);
                            start_over();
                        }
                    >
                        "Back to sign in"
                    </button>
                    <button type="submit" class="primary" disabled=move || ctx.busy.get()>
                        {move || if ctx.busy.get() { "Setting up\u{2026}" } else { "Set master password" }}
                    </button>
                </div>
            </form>
        </section>
    }
}

/// The recovery key, shown once, before anything else happens.
#[component]
pub(crate) fn RecoveryKey() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let key = ctx
        .recovery
        .with_value(|k| k.as_ref().map(|k| k.to_string()))
        .unwrap_or_default();
    let saved = RwSignal::new(false);
    let note: RwSignal<Option<String>> = RwSignal::new(None);
    let copy_key = key.clone();
    let copy = move |_| {
        let text = copy_key.clone();
        leptos::task::spawn_local(async move {
            note.set(Some(match browser::copy(&text).await {
                Ok(()) => "Copied. Paste it somewhere safe, then clear your clipboard.".into(),
                Err(e) => e,
            }));
        });
    };
    let go_on = move |_| {
        ctx.recovery.set_value(None);
        match ctx.created.try_update_value(Option::take).flatten() {
            Some(SignInStep::Done(a)) => {
                ctx.offer_two_factor.set_value(true);
                leptos::task::spawn_local(enter(ctx, a));
            }
            Some(SignInStep::NeedsTwoFactorSetup(p)) => {
                ctx.pending.set_value(Some(p));
                ctx.screen.set(Screen::TwoFactorSetup);
            }
            Some(SignInStep::NeedsCode(p)) => {
                ctx.pending.set_value(Some(p));
                ctx.screen.set(Screen::Code);
            }
            // A new vault never needs another set-up.
            Some(SignInStep::NeedsMasterPassword(_)) | None => ctx.screen.set(Screen::SignIn),
        }
    };
    // After "Forgot master password" (no new account waiting): the new key.
    let after_reset = ctx.created.with_value(Option::is_none);
    view! {
        <section class="screen-panel">
            <h1>{if after_reset { "Save your new recovery key" } else { "Save your recovery key" }}</h1>
            <p>
                "If you forget your master password, this key is the only way back into your \
                 account. Nobody else can reset it, unless this server's admins turn on admin \
                 account recovery (you would be told). It is shown only now."
            </p>
            {after_reset.then(|| view! {
                <p>"Your old recovery key no longer works."</p>
            })}
            <p class="mono recovery-key" id="recovery-key">{key}</p>
            <div class="actions">
                <button type="button" class="secondary" on:click=copy>"Copy"</button>
            </div>
            <Show when=move || note.get().is_some()>
                <p class="note small" role="status">{move || note.get()}</p>
            </Show>
            <label class="check">
                <input
                    type="checkbox"
                    prop:checked=move || saved.get()
                    on:change=move |ev| saved.set(event_target_checked(&ev))
                />
                "I saved my recovery key somewhere safe"
            </label>
            <div class="screen-foot">
                <span class="spacer"></span>
                <button type="button" class="primary" disabled=move || !saved.get() on:click=go_on>
                    "Continue"
                </button>
            </div>
        </section>
    }
}

/// The QR code and secret for the authenticator app.
#[component]
fn AuthenticatorCode(otpauth_url: String, secret: String) -> impl IntoView {
    let img = qr_svg(&otpauth_url).map(|svg| {
        format!(
            "data:image/svg+xml;charset=utf-8,{}",
            String::from(js_sys::encode_uri_component(&svg))
        )
    });
    view! {
        <p>
            "Scan this code with your authenticator app (for example 2FAS, Aegis, Google \
             Authenticator or 1Password), or type in the key below."
        </p>
        {img.map(|src| view! { <img class="qr" src=src alt="QR code for the authenticator app" /> })}
        <p class="mono" id="totp-secret">{secret}</p>
    }
}

/// The one-time recovery codes after two-factor is set up.
#[component]
fn RecoveryCodes(codes: Vec<String>, done: Callback<()>) -> impl IntoView {
    let saved = RwSignal::new(false);
    let text = codes.join("\n");
    let note: RwSignal<Option<String>> = RwSignal::new(None);
    let copy = move |_| {
        let text = text.clone();
        leptos::task::spawn_local(async move {
            note.set(Some(match browser::copy(&text).await {
                Ok(()) => "Copied.".into(),
                Err(e) => e,
            }));
        });
    };
    view! {
        <h2>"Two-factor is on"</h2>
        <p>
            "Keep these recovery codes somewhere safe. Each one signs you in once if you lose \
             your authenticator. They are shown only now."
        </p>
        <ul class="mono codes" id="recovery-codes">
            {codes.into_iter().map(|c| view! { <li>{c}</li> }).collect_view()}
        </ul>
        <div class="actions">
            <button type="button" class="secondary" on:click=copy>"Copy"</button>
        </div>
        <Show when=move || note.get().is_some()>
            <p class="note small" role="status">{move || note.get()}</p>
        </Show>
        <label class="check">
            <input
                type="checkbox"
                prop:checked=move || saved.get()
                on:change=move |ev| saved.set(event_target_checked(&ev))
            />
            "I saved my recovery codes"
        </label>
        <div class="actions">
            <button type="button" disabled=move || !saved.get() on:click=move |_| done.run(())>
                "Continue"
            </button>
        </div>
    }
}

/// Two-factor the server requires before the first session (at sign-in or
/// right after creating the account).
#[component]
pub(crate) fn RequiredTwoFactor() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let setup: RwSignal<Option<(String, String)>> = RwSignal::new(None);
    let codes: RwSignal<Option<Vec<String>>> = RwSignal::new(None);
    let account: StoredValue<Option<Account>, LocalStorage> = StoredValue::new_local(None);
    let code = RwSignal::new(String::new());
    let start_over = move || {
        ctx.pending.set_value(None);
        ctx.screen.set(Screen::SignIn);
    };
    // Ask the server for the secret once.
    leptos::task::spawn_local(async move {
        let Some(p) = ctx.pending.try_update_value(Option::take).flatten() else {
            start_over();
            return;
        };
        let res = start_required_two_factor(&client(), &p).await;
        ctx.pending.set_value(Some(p));
        match res {
            Ok(s) => setup.set(Some((s.otpauth_url, s.secret_base32))),
            Err(e) => ctx.fail(&e),
        }
    });
    let submit = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(p) = ctx.pending.try_update_value(Option::take).flatten() else {
            start_over();
            return;
        };
        let c = code.get_untracked();
        ctx.busy.set(true);
        ctx.error.set(None);
        leptos::task::spawn_local(async move {
            let res = finish_required_two_factor(client(), p, &c, &browser::origin()).await;
            ctx.busy.set(false);
            match res {
                Ok((a, list)) => {
                    account.set_value(Some(a));
                    codes.set(Some(list));
                }
                Err((e, Some(p))) => {
                    ctx.pending.set_value(Some(p));
                    code.set(String::new());
                    ctx.fail(&e);
                }
                Err((e, None)) => {
                    ctx.fail(&e);
                    start_over();
                }
            }
        });
    };
    let done = Callback::new(move |()| {
        if let Some(a) = account.try_update_value(Option::take).flatten() {
            leptos::task::spawn_local(enter(ctx, a));
        }
    });
    view! {
        <section class="screen-panel">
            {move || match codes.get() {
                Some(list) => view! { <RecoveryCodes codes=list done=done /> }.into_any(),
                None => view! {
                    <h1>"Set up two-factor sign-in"</h1>
                    <p class="caption">"This server requires a code from an authenticator app when you sign in."</p>
                    {move || setup.get().map(|(url, secret)| view! {
                        <AuthenticatorCode otpauth_url=url secret=secret />
                    })}
                    <form on:submit=submit>
                        <label>
                            "Code from the app"
                            <input
                                type="text"
                                inputmode="numeric"
                                autocomplete="one-time-code"
                                required
                                prop:value=move || code.get()
                                on:input=move |ev| code.set(event_target_value(&ev))
                            />
                        </label>
                        <div class="screen-foot">
                            <span class="spacer"></span>
                            <button type="button" class="secondary" on:click=move |_| start_over()>
                                "Cancel"
                            </button>
                            <button
                                type="submit"
                                class="primary"
                                disabled=move || ctx.busy.get() || setup.get().is_none()
                            >
                                "Turn on two-factor"
                            </button>
                        </div>
                    </form>
                }
                .into_any(),
            }}
        </section>
    }
}

/// Where the optional two-factor dialog is.
#[derive(Clone, PartialEq)]
enum Step {
    Password,
    Code(String, String),
    Codes(Vec<String>),
}

/// Two-factor for a signed-in account: offered after set-up, and opened
/// from the admin area's reminder.
#[component]
pub(crate) fn TwoFactorDialog() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let step = RwSignal::new(Step::Password);
    let working = RwSignal::new(false);
    let problem: RwSignal<Option<String>> = RwSignal::new(None);
    let code = RwSignal::new(String::new());
    let pw: NodeRef<leptos::html::Input> = NodeRef::new();
    let close = move || {
        problem.set(None);
        code.set(String::new());
        step.set(Step::Password);
        ctx.two_factor_open.set(false);
    };
    let start = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(input) = pw.get() else { return };
        let password = Zeroizing::new(input.value());
        input.set_value("");
        working.set(true);
        problem.set(None);
        leptos::task::spawn_local(async move {
            let Some(a) = ctx.take_when_free().await else {
                working.set(false);
                return;
            };
            // Let the page show "Checking" before the key derivation holds it.
            browser::sleep_ms(30).await;
            let res = a.start_two_factor(&password).await;
            drop(password);
            ctx.put_back(a);
            working.set(false);
            match res {
                Ok(s) => step.set(Step::Code(s.otpauth_url, s.secret_base32)),
                Err(e) => problem.set(Some(e.user_message())),
            }
        });
    };
    let confirm = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let c = code.get_untracked();
        working.set(true);
        problem.set(None);
        leptos::task::spawn_local(async move {
            let Some(a) = ctx.take_when_free().await else {
                working.set(false);
                return;
            };
            let res = a.confirm_two_factor(&c).await;
            ctx.put_back(a);
            working.set(false);
            match res {
                Ok(list) => step.set(Step::Codes(list)),
                Err(e) => problem.set(Some(e.user_message())),
            }
        });
    };
    let done = Callback::new(move |()| close());
    // Each time it opens, from the start (Esc closes it without `close`).
    Effect::new(move |_| {
        if ctx.two_factor_open.get() {
            problem.set(None);
            code.set(String::new());
            step.set(Step::Password);
        }
    });
    view! {
        <Show when=move || ctx.two_factor_open.get()>
            <div class="overlay over-dialogs" role="dialog" aria-modal="true" aria-labelledby="two-factor-title">
                <section class="card dialog">
                    {move || match step.get() {
                        Step::Password => view! {
                            <h2 id="two-factor-title">"Set up two-factor sign-in"</h2>
                            <p>
                                "Recommended, especially for an admin: signing in then also \
                                 needs a code from an authenticator app."
                            </p>
                            <form on:submit=start>
                                <label>
                                    "Master password"
                                    <input
                                        type="password"
                                        autocomplete="current-password"
                                        required
                                        node_ref=pw
                                    />
                                </label>
                                <div class="actions">
                                    <button type="submit" disabled=move || working.get()>
                                        {move || if working.get() { "Checking\u{2026}" } else { "Continue" }}
                                    </button>
                                    <span class="spacer"></span>
                                    <button type="button" class="secondary" on:click=move |_| close()>
                                        "Not now"
                                    </button>
                                </div>
                            </form>
                        }
                        .into_any(),
                        Step::Code(url, secret) => view! {
                            <h2 id="two-factor-title">"Set up two-factor sign-in"</h2>
                            <AuthenticatorCode otpauth_url=url secret=secret />
                            <form on:submit=confirm>
                                <label>
                                    "Code from the app"
                                    <input
                                        type="text"
                                        inputmode="numeric"
                                        autocomplete="one-time-code"
                                        required
                                        prop:value=move || code.get()
                                        on:input=move |ev| code.set(event_target_value(&ev))
                                    />
                                </label>
                                <div class="actions">
                                    <button type="submit" disabled=move || working.get()>
                                        "Turn on two-factor"
                                    </button>
                                    <span class="spacer"></span>
                                    <button type="button" class="secondary" on:click=move |_| close()>
                                        "Cancel"
                                    </button>
                                </div>
                            </form>
                        }
                        .into_any(),
                        Step::Codes(list) => view! { <RecoveryCodes codes=list done=done /> }.into_any(),
                    }}
                    <Show when=move || problem.get().is_some()>
                        <p class="err" role="alert">{move || problem.get()}</p>
                    </Show>
                </section>
            </div>
        </Show>
    }
}

/// Shows the create screen when the server has no account yet or a link
/// brought a token, once the server has answered.
pub(crate) fn watch_server(ctx: Ctx) {
    Effect::new(move |_| {
        let ServerState::Ready(info) = ctx.server.get() else {
            return;
        };
        if ctx.screen.get_untracked() == Screen::SignIn
            && (info.setup_needed || ctx.join.get_untracked().is_some())
        {
            ctx.screen.set(Screen::Create);
        }
    });
}

/// After set-up, once the sign-in animation is over: the dialog that
/// offers two-factor (unless the account has it already, as when the
/// server required it).
pub(crate) fn offer_two_factor(ctx: Ctx) {
    if !ctx.offer_two_factor.get_value() {
        return;
    }
    ctx.offer_two_factor.set_value(false);
    let wait = ctx.anim.get_untracked().map_or(0, |a| a.ms) + 300;
    set_timeout(
        move || {
            let on = ctx
                .account
                .with_value(|a| a.as_ref().is_some_and(|a| a.user().totp_enabled));
            if ctx.screen.get_untracked() == Screen::Vault && !on {
                ctx.two_factor_open.set(true);
            }
        },
        Duration::from_millis(wait.into()),
    );
}

/// Whether the sign-in screen offers to create an account.
pub(crate) fn can_create(ctx: Ctx) -> bool {
    ctx.join.with(Option::is_some)
        || matches!(ctx.server.get(), ServerState::Ready(i) if i.registration_open || i.setup_needed)
}
