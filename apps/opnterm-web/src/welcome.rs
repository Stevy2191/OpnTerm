// SPDX-License-Identifier: GPL-3.0-or-later
//! Sign-in, and the person's own settings ("Account").
//!
//! Signing in and unlocking end with the torn edge running over the page
//! (`static/tear.js`) on every skin, unless the animation is Off
//! ([`keep_animation_choice`]).

use crate::app::{Ctx, Screen, client};
use leptos::prelude::*;
use opnterm_web_core::anim::{self, CHOICES, MATCH_SKIN};
use opnterm_web_core::browser;
use opnterm_web_core::join::password_problem;
use opnterm_web_core::proto::AccountPreferences;
use opnterm_web_core::sync::{
    SharedSession, account_preferences, set_account_preferences, set_username,
};
use zeroize::Zeroizing;

/// Signed in: fetch the person's settings (one small request).
pub(crate) fn after_sign_in(ctx: Ctx, shared: SharedSession) {
    crate::app::recheck_server(ctx);
    pin_sessions_key(shared.clone());
    leptos::task::spawn_local(async move {
        if let Ok(p) = account_preferences(&client(), &shared).await {
            ctx.prefs.set(Some(p));
        }
        if ctx.screen.get_untracked() == Screen::Vault {
            crate::join::offer_two_factor(ctx);
        }
        crate::recover::check_admin_notice(ctx, shared).await;
    });
}

/// Resumed after a reload, still locked (#77): the account's settings first.
pub(crate) async fn after_resume(ctx: Ctx, shared: SharedSession) {
    crate::app::recheck_server(ctx);
    pin_sessions_key(shared.clone());
    if let Ok(p) = account_preferences(&client(), &shared).await {
        ctx.prefs.set(Some(p));
    }
}

/// Unlocked.
pub(crate) fn after_unlock(ctx: Ctx) {
    crate::app::recheck_server(ctx);
    if let Some(shared) = ctx.account.with_value(|a| a.as_ref().map(|a| a.shared())) {
        pin_sessions_key(shared.clone());
        leptos::task::spawn_local(crate::recover::check_admin_notice(ctx, shared));
    }
}

/// Pins the server's sessions key in this browser the first time it is
/// seen, as the apps do at sign-in, so hosts set to run on the server do
/// not fall back until someone opens Settings › Workspace (#75). A key that
/// changed is not pinned: Settings asks about it.
fn pin_sessions_key(shared: SharedSession) {
    leptos::task::spawn_local(async move {
        let _ = opnterm_web_core::account::check_sessions_key(&client(), &shared).await;
    });
}

/// Forgets the settings (signed out).
pub(crate) fn forget(ctx: Ctx) {
    ctx.prefs.set(None);
    ctx.admin_notice.set(None);
}

/// The signed-in person's own settings (Settings, Workspaces):
/// who they are, master password and two-factor, passkeys, signing out.
/// The form open in the Account section.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Form {
    None,
    Username,
    Password,
    TwoFactorOff,
}

#[component]
pub(crate) fn AccountSection() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let working = RwSignal::new(false);
    let problem: RwSignal<Option<String>> = RwSignal::new(None);
    let user = move || {
        ctx.rev.track();
        ctx.account.with_value(|a| a.as_ref().map(|a| a.user()))
    };
    let set_up_two_factor = move |_| ctx.two_factor_open.set(true);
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
    let take = |r: NodeRef<leptos::html::Input>| {
        r.get_untracked().map(|i| {
            let v = Zeroizing::new(i.value());
            i.set_value("");
            v
        })
    };
    let new_name = RwSignal::new(String::new());
    let open_username = move |_| {
        new_name.set(user().and_then(|u| u.username).unwrap_or_default());
        open_form(Form::Username);
    };
    let change_username = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let name = new_name.get_untracked();
        working.set(true);
        problem.set(None);
        leptos::task::spawn_local(async move {
            let Some(a) = ctx.take_when_free().await else {
                working.set(false);
                return;
            };
            let shared = a.shared();
            ctx.put_back(a);
            let res = set_username(&client(), &shared, &name).await;
            working.set(false);
            match res {
                Ok(_) => {
                    form.set(Form::None);
                    done.set(Some(
                        "User name changed. Sign in with it or with your email.",
                    ));
                    ctx.rev.update(|r| *r += 1);
                }
                Err(e) => problem.set(Some(e.user_message())),
            }
        });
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
                    // So did passkey unlock (the server removed its part).
                    let had_device = ctx
                        .device_unlock
                        .get_untracked()
                        .is_some_and(|r| r.user == me);
                    if had_device {
                        crate::passkey::forget_device(ctx).await;
                    }
                    let had_passkey = had_passkey || had_device;
                    // The server turned unlock with the account off too.
                    if ctx.account_unlock.get_untracked() == Some(true) {
                        ctx.account_unlock.set(Some(false));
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
    use crate::settings::row;
    view! {
        {row(
            "Email",
            None,
            view! { <span class="account-email">{move || user().map(|u| u.email).unwrap_or_default()}</span> },
        )}
        <Show when=move || user().is_some_and(|u| u.username.is_some())>
            {row(
                "User name",
                Some("Signs in like the email.".to_string()),
                view! {
                    <span class="account-username mono">
                        {move || user().and_then(|u| u.username).unwrap_or_default()}
                    </span>
                    <button
                        type="button"
                        class="secondary"
                        id="change-username"
                        disabled=move || form.get() == Form::Username
                        on:click=open_username
                    >
                        "Change\u{2026}"
                    </button>
                },
            )}
        </Show>
        <Show when=move || form.get() == Form::Username>
            <form class="setting-more account-form" id="username-form" on:submit=change_username>
                <label>
                    "New user name"
                    <input
                        type="text"
                        autocomplete="username"
                        autocapitalize="none"
                        spellcheck="false"
                        required
                        maxlength=opnterm_web_core::proto::USERNAME_MAX
                        prop:value=move || new_name.get()
                        on:input=move |ev| new_name.set(event_target_value(&ev))
                    />
                </label>
                <p class="caption">
                    "Letters, digits, dots, dashes and underscores, starting with a letter or a digit."
                </p>
                <div class="actions">
                    <button type="submit" class="primary" disabled=move || working.get()>
                        {move || if working.get() { "Saving\u{2026}" } else { "Save" }}
                    </button>
                    <button type="button" class="secondary" on:click=move |_| open_form(Form::None)>
                        "Cancel"
                    </button>
                </div>
            </form>
        </Show>
        {crate::settings::group("Security")}
        {row(
            "Master password",
            Some(
                "Changed here, in this browser: the server never sees the old or the new \
                 password. Your other devices and browsers are signed out."
                    .to_string(),
            ),
            view! {
                <button
                    type="button"
                    class="secondary"
                    id="change-password"
                    disabled=move || form.get() == Form::Password
                    on:click=move |_| open_form(Form::Password)
                >
                    "Change\u{2026}"
                </button>
            },
        )}
        <Show when=move || form.get() == Form::Password>
            <form class="setting-more account-form" on:submit=change_password>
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
                <p class="caption">
                    {format!(
                        "At least {} characters. Your recovery key still works.",
                        opnterm_web_core::join::MIN_PASSWORD_CHARS
                    )}
                </p>
                <div class="actions">
                    <button type="submit" class="primary" disabled=move || working.get()>
                        {move || if working.get() { "Changing\u{2026}" } else { "Change password" }}
                    </button>
                    <button type="button" class="secondary" on:click=move |_| open_form(Form::None)>
                        "Cancel"
                    </button>
                </div>
            </form>
        </Show>
        {move || match user().map(|u| u.totp_enabled) {
            Some(true) => view! {
                {row(
                    "Two-factor sign-in",
                    Some("On: signing in also needs a code from your authenticator app.".to_string()),
                    view! {
                        <button
                            type="button"
                            class="secondary"
                            disabled=move || form.get() == Form::TwoFactorOff
                            on:click=move |_| open_form(Form::TwoFactorOff)
                        >
                            "Turn off\u{2026}"
                        </button>
                    },
                )}
                <Show when=move || form.get() == Form::TwoFactorOff>
                    <form class="setting-more account-form" on:submit=turn_off_two_factor>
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
                            <button type="submit" class="danger-solid" disabled=move || working.get()>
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
            _ => row(
                "Two-factor sign-in",
                Some("Off. Turned on, signing in also needs a code from an authenticator app.".to_string()),
                view! {
                    <button type="button" class="secondary" on:click=set_up_two_factor>"Set up\u{2026}"</button>
                },
            )
            .into_any(),
        }}
        {crate::settings::group("Phone")}
        <LinkPhone />
        {crate::settings::group("Passkeys")}
        <crate::passkey::SignInPasskeys />
        <crate::passkey::PasskeySetting />
        <Show when=move || problem.get().is_some()>
            <p class="err" role="alert">{move || problem.get()}</p>
        </Show>
        <Show when=move || done.get().is_some()>
            <p class="ok" role="status">{move || done.get()}</p>
        </Show>
        {crate::settings::group("This browser")}
        {row(
            "Sign out",
            Some(
                "Signs you out in this browser. Your vault stays on the server, and your \
                 other devices stay signed in."
                    .to_string(),
            ),
            view! {
                <button
                    type="button"
                    class="secondary danger-text sign-out"
                    on:click=move |_| leptos::task::spawn_local(ctx.sign_out())
                >
                    "Sign out"
                </button>
            },
        )}
        <p class="caption settings-note">
            "Your vault is encrypted in this browser with keys from your master password. The \
             server never gets that password. It can read the workspaces you handed to it, to \
             connect to your hosts for you."
        </p>
    }
}

/// This browser's copy of "Off", known before anyone signs in.
const ANIMATION_OFF: &str = "opnterm.signin-animation-off";

/// Tells the page (`data-signin-anim`, read by `static/tear.js`) whether the
/// animation is Off: from this browser's copy at first, then from the
/// account's settings, or the server's default when they chose none.
pub(crate) fn keep_animation_choice(ctx: Ctx) {
    Effect::new(move |_| {
        let Some(window) = web_sys::window() else {
            return;
        };
        let storage = window.local_storage().ok().flatten();
        let off = match ctx.prefs.get() {
            Some(p) => {
                let id = p.signin_animation.or(p.server_signin_animation);
                let off = id.is_some_and(|id| anim::normalize(&id) == anim::OFF);
                if let Some(s) = &storage {
                    let _ = if off {
                        s.set_item(ANIMATION_OFF, "1")
                    } else {
                        s.remove_item(ANIMATION_OFF)
                    };
                }
                off
            }
            None => storage
                .and_then(|s| s.get_item(ANIMATION_OFF).ok().flatten())
                .is_some(),
        };
        if let Some(root) = window.document().and_then(|d| d.document_element()) {
            let _ = if off {
                root.set_attribute("data-signin-anim", anim::OFF)
            } else {
                root.remove_attribute("data-signin-anim")
            };
        }
    });
}

/// The person's own sign-in animation (Settings, Appearance): kept on the
/// server, for the desktop app too.
#[component]
pub(crate) fn SigninAnimationSetting() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let working = RwSignal::new(false);
    let problem: RwSignal<Option<String>> = RwSignal::new(None);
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
            .unwrap_or_else(|| MATCH_SKIN.into())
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
    use crate::settings::row;
    view! {
        {row(
            "Sign-in animation",
            Some(
                "Here, the torn edge runs over the page once you are in. The desktop app plays \
                 Real Blood on the Cursed skin."
                    .to_string(),
            ),
            view! {
                <div class="with-button">
                    <select
                        id="signin-animation"
                        aria-label="Sign-in animation"
                        on:change=choose
                        disabled=move || working.get() || ctx.prefs.get().is_none()
                    >
                        <option value="" selected=move || own().is_empty()>
                            {move || format!("Server default ({})", anim::name_of(&server_default()))}
                        </option>
                        {move || {
                            // A saved value this page no longer offers (a
                            // removed animation) is Match skin; one it offers
                            // only for a skin (Real blood) is listed as saved.
                            // No choice of their own ("" = Server default)
                            // selects nothing here: `normalize("")` would be
                            // Match skin and win over the Server default.
                            let raw = own();
                            let cur = if raw.is_empty() {
                                String::new()
                            } else {
                                anim::normalize(&raw).to_string()
                            };
                            let mut opts: Vec<(String, String)> = CHOICES
                                .iter()
                                .map(|&(id, name)| (id.to_string(), name.to_string()))
                                .collect();
                            if !cur.is_empty() && !opts.iter().any(|(id, _)| *id == cur) {
                                opts.push((cur.clone(), anim::name_of(&cur).to_string()));
                            }
                            opts.into_iter()
                                .map(|(id, name)| {
                                    let sel = !cur.is_empty() && id == cur;
                                    view! { <option value=id selected=sel>{name}</option> }
                                })
                                .collect_view()
                        }}
                    </select>
                </div>
            },
        )}
        <Show when=move || problem.get().is_some()>
            <p class="err" role="alert">{move || problem.get()}</p>
        </Show>
    }
}

/// "Link a phone": a QR code with this server's address and the account's
/// sign-in name, for the Android app's Link a server (no password or token
/// is in it).
#[component]
fn LinkPhone() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let shown = RwSignal::new(false);
    let img = move || {
        let server = web_sys::window()?.location().origin().ok()?;
        let login = ctx.account.with_value(|a| {
            a.as_ref().map(|a| {
                let u = a.user();
                u.username.clone().unwrap_or(u.email.clone())
            })
        })?;
        let link = opnterm_web_core::core::pair::pair_link(&server, &login);
        let svg = opnterm_web_core::join::qr_svg(&link)?;
        Some(format!(
            "data:image/svg+xml;charset=utf-8,{}",
            String::from(js_sys::encode_uri_component(&svg))
        ))
    };
    view! {
        {crate::settings::row(
            "Link a phone",
            Some("In the Android app: Servers, Link a server, Scan QR code (or scan with the camera).".to_string()),
            view! {
                <button type="button" class="secondary" id="link-phone" on:click=move |_| shown.update(|s| *s = !*s)>
                    {move || if shown.get() { "Hide code" } else { "Show code" }}
                </button>
            },
        )}
        <Show when=move || shown.get()>
            <div class="setting-more">
                {move || img().map(|src| view! { <img class="qr" id="link-phone-qr" src=src alt="QR code to link a phone" /> })}
            </div>
        </Show>
    }
}
