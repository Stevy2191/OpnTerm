// SPDX-License-Identifier: GPL-3.0-or-later
//! The server's sections of Settings (admins only): what the app's admin
//! settings did, on the server's own web page. Users (disable, reset two-factor, server
//! sessions), invite links, sign-in rules and the default sign-in animation,
//! server features, backups, the connection logs, tunnels, and the server's
//! version with an opt-in update notice.
//!
//! The server checks every request: these screens only show what an admin
//! may change. Backup settings and a new backup key need the admin's master
//! password, which is checked in this tab (only the auth key it gives is
//! sent).

use crate::app::{Ctx, client};
use crate::modal::{Ask, ask_then};
use leptos::prelude::*;
use opnterm_web_core::anim::{self, CHOICES};
use opnterm_web_core::browser;
use opnterm_web_core::proto::history::{DAYS_DEFAULT, DAYS_MAX, DAYS_MIN};
use opnterm_web_core::proto::hub::NOT_MOVED;
use opnterm_web_core::proto::level2::{Tunnel, TunnelList, TunnelState};
use opnterm_web_core::proto::server_sessions::{Limits, LogEntry, Policy};
use opnterm_web_core::proto::{
    AdminSettings, AdminUser, BackupSchedule, BackupSettings, BackupStatus, BackupTarget,
    CreateInviteResponse, DEFAULT_SIGNIN_ANIMATION, REMEMBER_DAYS_DEFAULT, REMEMBER_DAYS_MAX,
    RelayLogEntry, RelayProtocol, RollbackPoint, SftpTarget, UpdateStatus,
};
use opnterm_web_core::settings_page::SettingsPage;
use opnterm_web_core::sync::{self, SharedSession, SyncError};
use std::future::Future;

/// What every part of the area shares.
#[derive(Clone, Copy)]
struct Admin {
    ctx: Ctx,
    settings: RwSignal<Option<AdminSettings>>,
    working: RwSignal<bool>,
    problem: RwSignal<Option<String>>,
    note: RwSignal<Option<String>>,
}

impl Admin {
    fn shared(&self) -> Option<SharedSession> {
        self.ctx
            .account
            .with_value(|a| a.as_ref().map(|a| a.shared()))
    }

    /// The session, once nothing else holds the account (the Recovery part
    /// does while it loads, and a sync does), so a change made meanwhile is
    /// kept and not dropped. `None` when signed out or still busy after a while.
    async fn shared_when_free(&self) -> Option<SharedSession> {
        for _ in 0..150 {
            if let Some(s) = self.shared() {
                return Some(s);
            }
            if self.ctx.screen.get_untracked() == crate::app::Screen::SignIn {
                return None;
            }
            browser::sleep_ms(100).await;
        }
        None
    }

    /// Runs `work` against the server, then `done` with its answer; a
    /// failure shows at the top of the area.
    fn act<T, Fut>(
        self,
        work: impl FnOnce(SharedSession) -> Fut + 'static,
        done: impl FnOnce(T) + 'static,
    ) where
        T: 'static,
        Fut: Future<Output = Result<T, SyncError>> + 'static,
    {
        self.act_or(work, done, || {});
    }

    /// As `act`, and `failed` runs when it fails.
    fn act_or<T, Fut>(
        self,
        work: impl FnOnce(SharedSession) -> Fut + 'static,
        done: impl FnOnce(T) + 'static,
        failed: impl FnOnce() + 'static,
    ) where
        T: 'static,
        Fut: Future<Output = Result<T, SyncError>> + 'static,
    {
        self.working.set(true);
        self.problem.set(None);
        self.note.set(None);
        leptos::task::spawn_local(async move {
            let Some(shared) = self.shared_when_free().await else {
                self.working.set(false);
                // Show the saved state again, not the unsaved edit.
                failed();
                return;
            };
            let res = work(shared).await;
            self.working.set(false);
            match res {
                Ok(v) => done(v),
                Err(e) => {
                    self.problem.set(Some(e.user_message()));
                    failed();
                }
            }
        });
    }

    /// Saves the settings with `change` made to them.
    fn save(self, change: impl FnOnce(&mut AdminSettings)) {
        let Some(mut s) = self.settings.get_untracked() else {
            return;
        };
        change(&mut s);
        let settings = self.settings;
        self.act_or(
            move |sh| async move { sync::admin_set_settings(&client(), &sh, &s).await },
            move |s: AdminSettings| {
                // The page's own Connect and Files follow at once.
                if let Some(on) = s.web_client {
                    self.ctx.server.update(|st| {
                        if let crate::text::ServerState::Ready(info) = st {
                            info.browser_terminals = Some(on);
                        }
                    });
                }
                settings.set(Some(s));
            },
            // A checkbox already shows the change: show the saved state.
            move || settings.update(|_| {}),
        );
    }

    fn me(&self) -> Option<opnterm_web_core::proto::UserInfo> {
        self.ctx.rev.track();
        self.ctx
            .account
            .with_value(|a| a.as_ref().map(|a| a.user()))
    }
}

fn when(secs: i64) -> String {
    browser::local_time(secs * 1000)
}

fn size(bytes: u64) -> String {
    match bytes {
        0..1024 => format!("{bytes} B"),
        1024..1_048_576 => format!("{:.1} KB", bytes as f64 / 1024.0),
        1_048_576..1_073_741_824 => format!("{:.1} MB", bytes as f64 / 1_048_576.0),
        _ => format!("{:.2} GB", bytes as f64 / 1_073_741_824.0),
    }
}

/// The web page's link for an invite (the token after `#`, so it never
/// reaches the server's logs), from the app's link the server gives.
fn web_invite_link(r: &CreateInviteResponse) -> String {
    let base = r
        .url
        .strip_suffix(&format!("/invite/{}", r.token))
        .map(str::to_string)
        .unwrap_or_else(browser::origin);
    format!("{base}/#invite={}", r.token)
}

/// Shares what the server sections need (Settings opens with this); for
/// an admin, fetches the server's settings.
pub(crate) fn provide(ctx: Ctx) {
    let ad = Admin {
        ctx,
        settings: RwSignal::new(None),
        working: RwSignal::new(false),
        problem: RwSignal::new(None),
        note: RwSignal::new(None),
    };
    provide_context(ad);
    // A sync may hold the account right now (the first one after unlocking).
    ad.working.set(true);
    leptos::task::spawn_local(async move {
        let admin = ad
            .shared_when_free()
            .await
            .is_some_and(|s| s.user().is_admin);
        if !admin {
            ad.working.set(false);
            return;
        }
        let settings = ad.settings;
        ad.act(
            |sh| async move { sync::admin_settings(&client(), &sh).await },
            move |s| settings.set(Some(s)),
        );
    });
}

/// One of the server's four Settings pages (admins only): the admin
/// area's tables and forms. That they apply to everyone is the page's tag;
/// the admin's own missing two-factor is said once, in Settings' menu.
#[component]
pub(crate) fn ServerSection(which: SettingsPage) -> impl IntoView {
    let ad = expect_context::<Admin>();
    ad.problem.set(None);
    ad.note.set(None);
    view! {
        <div class="admin" data-busy=move || ad.working.get().to_string()>
            <Show when=move || ad.problem.get().is_some()>
                <p class="banner err" role="alert">{move || ad.problem.get()}</p>
            </Show>
            <Show when=move || ad.note.get().is_some()>
                <p class="banner ok" role="status">{move || ad.note.get()}</p>
            </Show>
            {match which {
                SettingsPage::UsersInvites => view! {
                    <Users />
                    <h3 class="settings-sub" data-row="users.invites">"Invites"</h3>
                    <Invites />
                    <h3 class="settings-sub">"Sign-in and security"</h3>
                    <SignInRules />
                    <h3 class="settings-sub" data-row="users.recovery">"Recovery"</h3>
                    <Recovery />
                }
                .into_any(),
                SettingsPage::Features => view! {
                    <Features />
                    <h3 class="settings-sub" data-row="features.push">"Push notifications"</h3>
                    <Push />
                }
                .into_any(),
                SettingsPage::ServerSessions => view! {
                    <div class="admin-part"><RunHistory /></div>
                    <h3 class="settings-sub" data-row="sessions.activity">"Activity"</h3>
                    <Logs />
                    <h3 class="settings-sub">"Tunnels"</h3>
                    <Tunnels />
                    <crate::approvals_view::RuleLog />
                }
                .into_any(),
                _ => view! {
                    <ServerInfo />
                    <h3 class="settings-sub" data-row="server.backups">"Server backups"</h3>
                    <Backups />
                }
                .into_any(),
            }}
        </div>
    }
}

/// Whether the server has a sessions key (what unlock with the account
/// needs).
fn has_sessions_key(ctx: Ctx) -> bool {
    match ctx.server.get() {
        crate::text::ServerState::Ready(info) => info.sessions_key.is_some(),
        _ => false,
    }
}

/// Whether the signed-in admin has no two-factor sign-in (said once, in
/// Settings' menu).
pub(crate) fn admin_without_two_factor() -> bool {
    expect_context::<Admin>()
        .me()
        .is_some_and(|u| u.is_admin && !u.totp_enabled)
}

/// A switch, as every setting's row: the label and its explanation on the
/// left, the switch on the right.
fn switch(
    id: &'static str,
    label: &'static str,
    help: String,
    on: impl Fn() -> bool + Send + Sync + 'static,
    enabled: impl Fn() -> bool + Send + Sync + 'static,
    set: impl Fn(bool) + 'static,
) -> impl IntoView {
    crate::settings::row(
        label,
        Some(help),
        view! {
            <input
                type="checkbox"
                role="switch"
                class="switch"
                id=id
                aria-label=label
                prop:checked=on
                disabled=move || !enabled()
                on:change=move |ev| set(event_target_checked(&ev))
            />
        },
    )
}

// ----- Push notifications (#111) -----

#[component]
fn Push() -> impl IntoView {
    use opnterm_web_core::proto::notify::{DEFAULT_URL, NtfyAuth, PushSettings};
    let ad = expect_context::<Admin>();
    let saved: RwSignal<Option<PushSettings>> = RwSignal::new(None);
    let on = RwSignal::new(false);
    let url = RwSignal::new(DEFAULT_URL.to_string());
    // "none", "token" or "password".
    let how = RwSignal::new("none".to_string());
    let user = RwSignal::new(String::new());
    let secret = RwSignal::new(String::new());
    let tested: RwSignal<Option<(bool, String)>> = RwSignal::new(None);
    let show = move |p: PushSettings| {
        on.set(p.on);
        url.set(p.url.clone());
        match &p.auth {
            NtfyAuth::None => how.set("none".into()),
            NtfyAuth::Token => how.set("token".into()),
            NtfyAuth::Password { user: u } => {
                how.set("password".into());
                user.set(u.clone());
            }
        }
        secret.set(String::new());
        saved.set(Some(p));
    };
    ad.act(
        |sh| async move { sync::notify::push_settings(&client(), &sh).await },
        show,
    );
    let save = move |_| {
        let auth = match how.get_untracked().as_str() {
            "token" => NtfyAuth::Token,
            "password" => NtfyAuth::Password {
                user: user.get_untracked().trim().to_string(),
            },
            _ => NtfyAuth::None,
        };
        let typed = secret.get_untracked();
        let p = PushSettings {
            on: on.get_untracked(),
            url: url.get_untracked().trim().to_string(),
            auth,
            has_secret: false,
            secret: (!typed.is_empty()).then_some(typed),
        };
        ad.act(
            move |sh| async move { sync::notify::save_push_settings(&client(), &sh, &p).await },
            move |p| {
                show(p);
                ad.note.set(Some("Saved.".into()));
            },
        );
    };
    let test = move |_| {
        tested.set(None);
        ad.act(
            |sh| async move { sync::notify::test(&client(), &sh).await },
            move |t| {
                tested.set(Some(if t.pushed {
                    (
                        true,
                        "Sent to your own topic (Settings > Notifications).".into(),
                    )
                } else {
                    (false, t.error.unwrap_or_else(|| "It was not sent.".into()))
                }))
            },
        );
    };
    let loaded = move || saved.with(Option::is_some) && !ad.working.get();
    let has_secret = move || saved.with(|s| s.as_ref().is_some_and(|s| s.has_secret));
    view! {
        <div class="admin-part push-admin">
            <p class="caption">
                "Sends each person\u{2019}s notifications (host alerts, failed scheduled snippets, \
                 sign-ins) to their phone through ntfy, without Google or Apple. The server sends \
                 only a short title and the host, never output or passwords. Topics are open to \
                 anyone who knows them: each person gets a long random one, or use an ntfy server \
                 that needs a sign-in."
            </p>
            {crate::settings::row(
                "Push with ntfy",
                None,
                view! {
                    <input
                        type="checkbox"
                        role="switch"
                        class="switch"
                        id="push-on"
                        aria-label="Push with ntfy"
                        prop:checked=move || on.get()
                        disabled=move || !loaded()
                        on:change=move |ev| on.set(event_target_checked(&ev))
                    />
                },
            )}
            {crate::settings::row(
                "ntfy server",
                Some("https://ntfy.sh, or your own.".into()),
                view! {
                    <input
                        type="url"
                        id="push-url"
                        aria-label="ntfy server"
                        prop:value=move || url.get()
                        disabled=move || !loaded()
                        on:input=move |ev| url.set(event_target_value(&ev))
                    />
                },
            )}
            {crate::settings::row(
                "Sign-in to the ntfy server",
                None,
                view! {
                    <select
                        id="push-auth"
                        aria-label="Sign-in to the ntfy server"
                        disabled=move || !loaded()
                        on:change=move |ev| how.set(event_target_value(&ev))
                    >
                        <option value="none" selected=move || how.get() == "none">"None"</option>
                        <option value="token" selected=move || how.get() == "token">"Access token"</option>
                        <option value="password" selected=move || how.get() == "password">"User and password"</option>
                    </select>
                },
            )}
            <Show when=move || how.get() == "password">
                {crate::settings::row(
                    "User",
                    None,
                    view! {
                        <input
                            type="text"
                            id="push-user"
                            aria-label="ntfy user"
                            autocomplete="off"
                            prop:value=move || user.get()
                            on:input=move |ev| user.set(event_target_value(&ev))
                        />
                    },
                )}
            </Show>
            <Show when=move || how.get() != "none">
                {crate::settings::row(
                    "Token or password",
                    Some("Kept encrypted on the server. Leave it empty to keep the saved one.".into()),
                    view! {
                        <input
                            type="password"
                            id="push-secret"
                            aria-label="Token or password"
                            autocomplete="new-password"
                            placeholder=move || if has_secret() { "saved" } else { "" }
                            prop:value=move || secret.get()
                            on:input=move |ev| secret.set(event_target_value(&ev))
                        />
                    },
                )}
            </Show>
            <div class="row-actions">
                <button type="button" class="primary" id="push-save" disabled=move || !loaded() on:click=save>
                    "Save"
                </button>
                <button type="button" id="push-test" disabled=move || !loaded() on:click=test>
                    "Send test"
                </button>
                {move || {
                    tested.get().map(|(ok, t)| {
                        view! {
                            <span class=if ok { "ok" } else { "error" } id="push-test-result" role="status">
                                {t}
                            </span>
                        }
                    })
                }}
            </div>
        </div>
    }
}

// ----- Users -----

#[component]
fn Users() -> impl IntoView {
    let ad = expect_context::<Admin>();
    let users: RwSignal<Option<Vec<AdminUser>>> = RwSignal::new(None);
    let reload = move || {
        ad.act(
            |sh| async move { sync::admin_users(&client(), &sh).await },
            move |r| users.set(Some(r.users)),
        )
    };
    reload();
    let me = move || ad.me().map(|u| u.id);
    let sessions_on = move || {
        ad.settings
            .get()
            .and_then(|s| s.server_sessions)
            .is_some_and(|p| p.on)
    };
    let require_2fa = move || ad.settings.get().is_some_and(|s| s.require_2fa);
    // None: a server that predates network discovery.
    let discovery = move || ad.settings.get().and_then(|s| s.discovery);
    let row = move |u: AdminUser| {
        let mine = me() == Some(u.id);
        let id = u.id;
        let email = u.email.clone();
        let disable = {
            let email = email.clone();
            move |_| {
                let to = !u.disabled;
                let go = move || {
                    ad.act(
                        move |sh| async move { sync::admin_set_disabled(&client(), &sh, id, to).await },
                        move |()| reload(),
                    )
                };
                if to {
                    ask_then(
                        Ask::new(
                            &format!("Disable {email}?"),
                            "The account is signed out everywhere and can't sign in until you \
                             enable it again.",
                            "Disable",
                            true,
                        ),
                        go,
                    );
                } else {
                    go();
                }
            }
        };
        let reset = {
            let email = email.clone();
            move |_| {
                let again = if require_2fa() {
                    ", then sets it up again (this server requires it)"
                } else {
                    ""
                };
                let q = Ask::new(
                    &format!("Reset two-factor for {email}?"),
                    &format!(
                        "Their authenticator and recovery codes stop working and they are signed \
                         out everywhere. They sign in with their master password alone{again}."
                    ),
                    "Reset",
                    true,
                );
                let email = email.clone();
                ask_then(q, move || {
                    ad.act(
                        move |sh| async move { sync::admin_reset_two_factor(&client(), &sh, id).await },
                        move |()| {
                            ad.note.set(Some(format!(
                                "Two-factor reset for {email}; signed out everywhere."
                            )));
                            reload();
                        },
                    )
                });
            }
        };
        let allow_discovery = move |ev: leptos::ev::Event| {
            let to = event_target_checked(&ev);
            ad.act(
                move |sh| async move {
                    sync::discovery::admin_set_allowed(&client(), &sh, id, to).await
                },
                move |()| reload(),
            );
        };
        let allow = move |ev: leptos::ev::Event| {
            let to = event_target_checked(&ev);
            ad.act(
                move |sh| async move {
                    sync::admin_set_server_sessions(&client(), &sh, id, to).await
                },
                move |()| reload(),
            );
        };
        view! {
            <tr class="user" class:off=u.disabled data-email=email.clone()>
                <td>
                    {email.clone()}
                    {mine.then(|| view! { <span class="muted small">" (you)"</span> })}
                </td>
                <td>{if u.is_admin { "Admin" } else { "User" }}</td>
                <td class="totp">
                    {if u.totp_enabled { "On" } else { "Off" }}
                    {match u.passkeys.unwrap_or(0) {
                        0 => None,
                        1 => Some(view! { <span class="muted small passkeys">" \u{b7} 1 passkey"</span> }.into_any()),
                        n => Some(view! { <span class="muted small passkeys">{format!(" \u{b7} {n} passkeys")}</span> }.into_any()),
                    }}
                </td>
                <td>
                    {move || if sessions_on() {
                        view! {
                            <input
                                type="checkbox"
                                class="allow-sessions"
                                aria-label="Allow server sessions"
                                prop:checked=u.server_sessions
                                disabled=move || ad.working.get()
                                on:change=allow
                            />
                        }
                        .into_any()
                    } else {
                        view! { <span class="muted small">"Off"</span> }.into_any()
                    }}
                </td>
                <Show when=move || discovery().is_some()>
                    <td>
                        {move || match discovery() {
                            Some(d) if !d.enabled => {
                                view! { <span class="muted small">"Off"</span> }.into_any()
                            }
                            _ if u.is_admin => {
                                view! { <span class="muted small" title="Admins may always scan">"Always"</span> }
                                    .into_any()
                            }
                            _ => view! {
                                <input
                                    type="checkbox"
                                    class="allow-discovery"
                                    aria-label="Allow discovery"
                                    prop:checked=u.discovery
                                    disabled=move || ad.working.get()
                                    on:change=allow_discovery
                                />
                            }
                            .into_any(),
                        }}
                    </td>
                </Show>
                <td class="state">
                    {if u.disabled { "Disabled" } else { "Active" }}
                    {(!u.moved).then(|| view! { <div class="muted small">{NOT_MOVED}</div> })}
                </td>
                <td class="actions-cell">
                    {(!mine).then(|| view! {
                        <button
                            type="button"
                            class=if u.disabled { "secondary" } else { "danger" }
                            disabled=move || ad.working.get()
                            on:click=disable.clone()
                        >
                            {if u.disabled { "Enable" } else { "Disable" }}
                        </button>
                        {u.totp_enabled.then(|| view! {
                            <button
                                type="button"
                                class="secondary"
                                disabled=move || ad.working.get()
                                on:click=reset.clone()
                            >
                                "Reset two-factor"
                            </button>
                        })}
                    })}
                </td>
            </tr>
        }
    };
    view! {
        <div class="admin-part">
            <p class="muted small">
                "Disabling an account signs it out everywhere and ends its sessions on the server. \
                 Resetting two-factor is for someone who lost their authenticator and recovery codes."
            </p>
            <div class="table-wrap">
                <table class="ftable users">
                    <thead>
                        <tr>
                            <th>"Email"</th>
                            <th>"Role"</th>
                            <th>"Two-factor"</th>
                            <th title="May use server sessions">"Server sessions"</th>
                            <Show when=move || discovery().is_some()>
                                <th title="May use network discovery">"Discovery"</th>
                            </Show>
                            <th>"State"</th>
                            <th></th>
                        </tr>
                    </thead>
                    <tbody>
                        {move || users.get().unwrap_or_default().into_iter().map(row).collect_view()}
                    </tbody>
                </table>
            </div>
        </div>
    }
}

// ----- Invites -----

#[component]
fn Invites() -> impl IntoView {
    let ad = expect_context::<Admin>();
    let made: RwSignal<Option<CreateInviteResponse>> = RwSignal::new(None);
    let create = move |_| {
        ad.act(
            |sh| async move { sync::admin_create_invite(&client(), &sh).await },
            move |r| made.set(Some(r)),
        )
    };
    let copy = move |text: String| {
        leptos::task::spawn_local(async move {
            match browser::copy(&text).await {
                Ok(()) => ad.note.set(Some("Link copied.".into())),
                Err(e) => ad.problem.set(Some(e)),
            }
        });
    };
    let registration = move || ad.settings.get().is_some_and(|s| s.registration_open);
    view! {
        <div class="admin-part">
            <p class="muted small">
                "A link for one new account. It works once and for 7 days."
                {move || registration().then_some(
                    " Anyone can create an account on this server now (Sign-in), so a link is \
                     only needed to skip that.",
                )}
            </p>
            <div class="actions">
                <button type="button" id="create-invite" disabled=move || ad.working.get() on:click=create>
                    "Create invite link"
                </button>
            </div>
            {move || made.get().map(|r| {
                let web = web_invite_link(&r);
                let app = r.url.clone();
                let (w, a) = (web.clone(), app.clone());
                view! {
                    <div class="invite">
                        <label>
                            "For this web page"
                            <input id="invite-web" readonly prop:value=web />
                        </label>
                        <div class="actions">
                            <button type="button" class="secondary" on:click=move |_| copy(w.clone())>
                                "Copy"
                            </button>
                        </div>
                        <label>
                            "For the OpnTerm app"
                            <input id="invite-app" readonly prop:value=app />
                        </label>
                        <div class="actions">
                            <button type="button" class="secondary" on:click=move |_| copy(a.clone())>
                                "Copy"
                            </button>
                        </div>
                        <p class="muted small">{format!("Works until {}.", when(r.expires_at))}</p>
                    </div>
                }
            })}
        </div>
    }
}

// ----- Sign-in rules -----

#[component]
fn SignInRules() -> impl IntoView {
    let ad = expect_context::<Admin>();
    let loaded = move || ad.settings.get().is_some() && !ad.working.get();
    let current = move || {
        ad.settings
            .get()
            .and_then(|s| s.signin_animation)
            .unwrap_or_else(|| DEFAULT_SIGNIN_ANIMATION.into())
    };
    let pick = move |ev: leptos::ev::Event| {
        let v = event_target_value(&ev);
        ad.save(move |s| s.signin_animation = Some(v));
    };
    view! {
        <div class="admin-part">
            {switch(
                "registration-open",
                "Allow new users to register",
                "When off, people can only join with an invite link from an admin.".into(),
                move || ad.settings.get().is_some_and(|s| s.registration_open),
                loaded,
                move |on| ad.save(move |s| s.registration_open = on),
            )}
            {switch(
                "require-2fa",
                "Require two-factor for everyone",
                "Users without it set it up at their next sign-in; nobody can turn it off while \
                 this is on."
                    .into(),
                move || ad.settings.get().is_some_and(|s| s.require_2fa),
                loaded,
                move |on| ad.save(move |s| s.require_2fa = on),
            )}
            // None: a server that predates it (#91).
            <Show when=move || ad.settings.get().is_some_and(|s| s.device_unlock.is_some())>
                {switch(
                    "device-unlock",
                    "Sign-in passkeys can unlock the vault",
                    "Each person can turn it on for a browser (Workspaces): then a passkey from any \
                     passkey manager opens the vault there, without the master password. The \
                     server keeps half of the key and never sees the vault keys. Off: removed \
                     from every browser."
                        .into(),
                    move || ad.settings.get().is_some_and(|s| s.device_unlock.unwrap_or(true)),
                    loaded,
                    move |on| ad.save(move |s| s.device_unlock = Some(on)),
                )}
            </Show>
            // None: a server that predates it.
            <Show when=move || ad.settings.get().is_some_and(|s| s.account_unlock.is_some())>
                {switch(
                    "account-unlock",
                    "Accounts can unlock with any passkey sign-in",
                    if has_sessions_key(ad.ctx) {
                        "Lets each person turn on (Workspaces) that signing in with a \
                         passkey, on any browser, also opens their vault, as most web apps do. \
                         This server then keeps what opens those vaults, sealed under its \
                         sessions key: whoever has the server's database and that key can read \
                         them. Off: removed from every account."
                            .into()
                    } else {
                        "Needs OPNTERM_SESSIONS_KEY in the server's .env (re-run install.sh to \
                         add it)."
                            .into()
                    },
                    move || ad.settings.get().is_some_and(|s| s.account_unlock.unwrap_or(false)),
                    move || loaded() && has_sessions_key(ad.ctx),
                    move |on| ad.save(move |s| s.account_unlock = Some(on)),
                )}
            </Show>
            {crate::settings::row(
                "\u{201c}Remember me\u{201d} lasts at most",
                Some(format!(
                    "Days. With \u{201c}Remember me\u{201d} ticked at sign-in, a browser stays \
                     signed in after it is closed, without the password or two-factor code; the \
                     master password still unlocks the vault. 0 turns it off, \
                     {REMEMBER_DAYS_MAX} is the most. Lowering it shortens browsers already \
                     remembered."
                )),
                view! {
                    <input
                        type="text"
                        inputmode="numeric"
                        id="remember-days"
                        class="days"
                        aria-label="Remember me lasts at most (days)"
                        disabled=move || !loaded()
                        prop:value=move || {
                            ad.settings
                                .get()
                                .and_then(|s| s.remember_days)
                                .unwrap_or(REMEMBER_DAYS_DEFAULT)
                                .to_string()
                        }
                        on:change=move |ev| {
                            match event_target_value(&ev).trim().parse::<u32>() {
                                Ok(d) => {
                                    let d = d.min(REMEMBER_DAYS_MAX);
                                    ad.save(move |s| s.remember_days = Some(d));
                                }
                                // Show the saved value again.
                                Err(_) => ad.settings.update(|_| {}),
                            }
                        }
                    />
                },
            )}
            {crate::settings::row(
                "Default sign-in animation",
                Some(
                    "The web page plays none for now; this is for the desktop app. It plays Real \
                     Blood on the Cursed skin (Match skin)."
                        .to_string(),
                ),
                view! {
                    <select
                        id="default-animation"
                        aria-label="Default sign-in animation"
                        disabled=move || !loaded()
                        on:change=pick
                    >
                        {move || {
                            // A stored value this page no longer offers (a
                            // removed animation) is Match skin.
                            let cur = anim::normalize(&current()).to_string();
                            let opts: Vec<(String, String)> = CHOICES
                                .iter()
                                .map(|(id, name)| (id.to_string(), name.to_string()))
                                .collect();
                            let opts = if opts.iter().any(|(id, _)| *id == cur) {
                                opts
                            } else {
                                // Real blood, saved by an older page.
                                let mut o = opts;
                                o.push((cur.clone(), anim::name_of(&cur).to_string()));
                                o
                            };
                            opts.into_iter()
                                .map(|(id, name)| {
                                    let sel = id == cur;
                                    view! { <option value=id selected=sel>{name}</option> }
                                })
                                .collect_view()
                        }}
                    </select>
                },
            )}
        </div>
    }
}

/// "Keep run history for": how long the server keeps everyone's runs (#108).
#[component]
fn RunHistory() -> impl IntoView {
    let ad = expect_context::<Admin>();
    let loaded = move || ad.settings.get().is_some() && !ad.working.get();
    view! {
        // None: a server that predates run history (#108).
        <Show when=move || ad.settings.get().is_some_and(|s| s.history_days.is_some())>
            {crate::settings::row(
                "Keep run history for",
                Some(format!(
                    "Days. How long this server keeps everyone\u{2019}s run history (end-to-end \
                     encrypted), {DAYS_MIN} to {DAYS_MAX}. Lowering it deletes older runs at \
                     once."
                )),
                view! {
                    <input
                        type="text"
                        inputmode="numeric"
                        id="history-days"
                        class="days"
                        aria-label="Keep run history for (days)"
                        disabled=move || !loaded()
                        prop:value=move || {
                            ad.settings
                                .get()
                                .and_then(|s| s.history_days)
                                .unwrap_or(DAYS_DEFAULT)
                                .to_string()
                        }
                        on:change=move |ev| {
                            match event_target_value(&ev).trim().parse::<u32>() {
                                Ok(d) => {
                                    let d = d.clamp(DAYS_MIN, DAYS_MAX);
                                    ad.save(move |s| s.history_days = Some(d));
                                }
                                // Show the saved value again.
                                Err(_) => ad.settings.update(|_| {}),
                            }
                        }
                    />
                },
            )}
        </Show>
    }
}

/// A number in the server's session limits (#116), saved when changed;
/// the values in force until then (the environment's, or saved before).
fn limit_row(
    ad: Admin,
    id: &'static str,
    title: &'static str,
    about: String,
    get: fn(&Limits) -> u32,
    set: fn(&mut Limits, u32),
) -> impl IntoView {
    let loaded = move || ad.settings.get().is_some() && !ad.working.get();
    crate::settings::row(
        title,
        Some(about),
        view! {
            <input
                type="text"
                inputmode="numeric"
                id=id
                class="days"
                aria-label=title
                disabled=move || !loaded()
                prop:value=move || {
                    ad.settings
                        .get()
                        .and_then(|s| s.session_limits)
                        .map(|l| get(&l).to_string())
                        .unwrap_or_default()
                }
                on:change=move |ev| {
                    match event_target_value(&ev).trim().parse::<u32>() {
                        Ok(v) if v > 0 => {
                            ad.save(move |s| {
                                if let Some(l) = &mut s.session_limits {
                                    set(l, v);
                                }
                            });
                        }
                        // Show the saved value again.
                        _ => ad.settings.update(|_| {}),
                    }
                }
            />
        },
    )
}

// ----- Features -----

#[component]
fn Features() -> impl IntoView {
    let ad = expect_context::<Admin>();
    let loaded = move || ad.settings.get().is_some() && !ad.working.get();
    let sessions_on = move || {
        ad.settings
            .get()
            .and_then(|s| s.server_sessions)
            .is_some_and(|p| p.on)
    };
    let discovery = move || {
        ad.settings
            .get()
            .and_then(|s| s.discovery)
            .unwrap_or_default()
    };
    let ctx = expect_context::<Ctx>();
    let capture = move || match ctx.disc.status.get() {
        Some(Ok(s)) if s.capture => {
            "Listening for devices passively: ARP and DHCP capture is on (set by the installer)."
        }
        Some(Ok(s)) if s.listening => {
            "Listening for Bonjour announcements. ARP and DHCP capture is off: answer yes to \
             \u{201c}Listen for devices passively\u{201d} when you run the installer again to turn it on."
        }
        _ => {
            "Passive listening is off: it needs host networking, chosen when you run the installer. \
             ARP and DHCP capture also needs the installer\u{2019}s \u{201c}Listen for devices \
             passively\u{201d}."
        }
    };
    view! {
        <div class="admin-part">
            {switch(
                "browser-terminals",
                "Browser terminals",
                "Lets people open SSH and Telnet sessions and files on this page. Encryption \
                 still happens in their browser, but the server connects to their hosts for \
                 them and logs which ones (Activity). When off, the page still shows and edits hosts."
                    .into(),
                move || ad.settings.get().is_some_and(|s| s.web_client.unwrap_or(false)),
                loaded,
                move |on| ad.save(move |s| s.web_client = Some(on)),
            )}
            {switch(
                "sessions-on",
                "Server sessions",
                "For the server workspaces of users you allow (Users), the server runs sessions, \
                 tunnels, checks and scheduled snippets, also with the app closed. Someone who \
                 takes over the running server can use those workspaces\u{2019} credentials."
                    .into(),
                sessions_on,
                loaded,
                move |on| ad.save(move |s| s.server_sessions = Some(Policy { on })),
            )}
            // None: a server that predates the setting.
            <Show when=move || {
                ad.settings.get().is_some_and(|s| s.server_sessions_new_accounts.is_some())
            }>
                {switch(
                    "sessions-new-accounts",
                    "New accounts may use server sessions",
                    "People who join from now on are allowed server sessions (Users shows and \
                     changes who is)."
                        .into(),
                    move || {
                        ad.settings
                            .get()
                            .is_some_and(|s| s.server_sessions_new_accounts.unwrap_or(false))
                    },
                    move || loaded() && sessions_on(),
                    move |on| ad.save(move |s| s.server_sessions_new_accounts = Some(on)),
                )}
            </Show>
            // None: a server that predates editable limits (#116).
            <Show when=move || ad.settings.get().is_some_and(|s| s.session_limits.is_some())>
                {limit_row(
                    ad,
                    "limit-per-account",
                    "Server sessions per account",
                    "Each person may have this many sessions running on the server at once \
                     (1 to 1000); a closed tab kept running counts. Each sees their own count."
                        .into(),
                    |l| l.max_per_user,
                    |l, v| l.max_per_user = v.min(Limits::MAX_PER_USER),
                )}
                {limit_row(
                    ad,
                    "limit-total",
                    "Server sessions in all",
                    "Sessions running on the whole server (1 to 10000).".into(),
                    |l| l.max_total,
                    |l, v| l.max_total = v.min(Limits::MAX_TOTAL),
                )}
                {limit_row(
                    ad,
                    "limit-idle",
                    "A detached terminal ends after",
                    "Hours with nobody attached or typing (1 to 8760).".into(),
                    |l| l.idle_hours,
                    |l, v| l.idle_hours = v.min(Limits::MAX_HOURS),
                )}
                {limit_row(
                    ad,
                    "limit-idle-tmux",
                    "A detached terminal running tmux ends after",
                    "Hours, for terminals opened with Start in tmux (1 to 8760).".into(),
                    |l| l.idle_tmux_hours,
                    |l, v| l.idle_tmux_hours = v.min(Limits::MAX_HOURS),
                )}
            </Show>
            // None: a server that predates the switch (#83).
            <Show when=move || ad.settings.get().is_some_and(|s| s.monitoring.is_some())>
                {switch(
                    "monitoring",
                    "Monitoring",
                    "The server checks, every minute, the hosts of server workspaces with \
                     Collect metrics on, for the Dashboard and Metrics. Needs Server sessions. \
                     Off: no host is checked; tunnels and scheduled snippets still work."
                        .into(),
                    move || sessions_on() && ad.settings.get().is_some_and(|s| s.monitoring.unwrap_or(true)),
                    move || loaded() && sessions_on(),
                    move |on| ad.save(move |s| s.monitoring = Some(on)),
                )}
            </Show>
            <Show when=move || ad.settings.get().is_some_and(|s| s.discovery.is_some())>
                {switch(
                    "discovery-enabled",
                    "Network discovery",
                    "Lets admins, and users you allow (Users), have this server scan its networks \
                     and keep an inventory of what it found (Scan network\u{2026} in a \
                     workspace\u{2019}s menu). Each scan is logged."
                        .into(),
                    move || discovery().enabled,
                    loaded,
                    move |on| ad.save(move |s| s.discovery.get_or_insert_with(Default::default).enabled = on),
                )}
                {switch(
                    "discovery-shared",
                    "Shared inventory",
                    "Everyone allowed to use discovery sees one inventory of this server\u{2019}s \
                     networks. Off: each person sees their own scans, and admins see everyone\u{2019}s."
                        .into(),
                    move || discovery().shared_inventory,
                    move || loaded() && discovery().enabled,
                    move |on| ad.save(move |s| {
                        s.discovery.get_or_insert_with(Default::default).shared_inventory = on
                    }),
                )}
                {switch(
                    "discovery-scheduled",
                    "Scheduled scans",
                    "Lets people have the server scan a network on its own, every 15 minutes to \
                     every day. Off stops every schedule."
                        .into(),
                    move || discovery().scheduled_scans,
                    move || loaded() && discovery().enabled,
                    move |on| ad.save(move |s| {
                        s.discovery.get_or_insert_with(Default::default).scheduled_scans = on
                    }),
                )}
                <p class="muted small" id="discovery-capture">{capture}</p>
            </Show>
        </div>
    }
}

// ----- Backups -----

const WEEKDAYS: [&str; 7] = [
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
    "Sunday",
];

/// The form's fields, filled from the server's settings.
#[derive(Clone, Copy)]
struct BackupForm {
    every: RwSignal<String>,
    weekday: RwSignal<u8>,
    hour: RwSignal<u8>,
    keep: RwSignal<String>,
    sftp: RwSignal<bool>,
    host: RwSignal<String>,
    port: RwSignal<String>,
    username: RwSignal<String>,
    directory: RwSignal<String>,
    host_key: RwSignal<String>,
}

impl BackupForm {
    fn new() -> Self {
        BackupForm {
            every: RwSignal::new("off".into()),
            weekday: RwSignal::new(0),
            hour: RwSignal::new(3),
            keep: RwSignal::new("14".into()),
            sftp: RwSignal::new(false),
            host: RwSignal::new(String::new()),
            port: RwSignal::new("22".into()),
            username: RwSignal::new(String::new()),
            directory: RwSignal::new(String::new()),
            host_key: RwSignal::new(String::new()),
        }
    }

    fn fill(&self, s: &BackupSettings) {
        match s.schedule {
            BackupSchedule::Off => self.every.set("off".into()),
            BackupSchedule::Daily { hour } => {
                self.every.set("daily".into());
                self.hour.set(hour);
            }
            BackupSchedule::Weekly { weekday, hour } => {
                self.every.set("weekly".into());
                self.weekday.set(weekday);
                self.hour.set(hour);
            }
        }
        self.keep.set(s.keep.to_string());
        match &s.target {
            BackupTarget::Local => self.sftp.set(false),
            BackupTarget::Sftp(t) => {
                self.sftp.set(true);
                self.host.set(t.host.clone());
                self.port.set(t.port.to_string());
                self.username.set(t.username.clone());
                self.directory.set(t.directory.clone());
                self.host_key.set(t.host_key.clone());
            }
        }
    }

    fn port(&self) -> Result<u16, String> {
        self.port
            .get_untracked()
            .trim()
            .parse()
            .ok()
            .filter(|p| *p > 0)
            .ok_or_else(|| "The port is a number from 1 to 65535.".into())
    }

    fn read(&self) -> Result<BackupSettings, String> {
        let (hour, weekday) = (self.hour.get_untracked(), self.weekday.get_untracked());
        let schedule = match self.every.get_untracked().as_str() {
            "daily" => BackupSchedule::Daily { hour },
            "weekly" => BackupSchedule::Weekly { weekday, hour },
            _ => BackupSchedule::Off,
        };
        let keep: u32 = self
            .keep
            .get_untracked()
            .trim()
            .parse()
            .ok()
            .filter(|k| (1..=365).contains(k))
            .ok_or("Keep from 1 to 365 backups.")?;
        let target = if self.sftp.get_untracked() {
            let t = SftpTarget {
                host: self.host.get_untracked().trim().into(),
                port: self.port()?,
                username: self.username.get_untracked().trim().into(),
                directory: self.directory.get_untracked().trim().into(),
                host_key: self.host_key.get_untracked().trim().into(),
            };
            if t.host.is_empty() || t.username.is_empty() || t.directory.is_empty() {
                return Err("Fill in the SFTP server, user and folder.".into());
            }
            if t.host_key.is_empty() {
                return Err("Look up the SFTP server's host key first.".into());
            }
            BackupTarget::Sftp(t)
        } else {
            BackupTarget::Local
        };
        Ok(BackupSettings {
            schedule,
            keep,
            target,
        })
    }
}

fn text_field(label: &'static str, id: &'static str, value: RwSignal<String>) -> impl IntoView {
    view! {
        <label>
            {label}
            <input id=id prop:value=move || value.get() on:input=move |ev| value.set(event_target_value(&ev)) />
        </label>
    }
}

#[component]
fn Backups() -> impl IntoView {
    let ad = expect_context::<Admin>();
    let status: RwSignal<Option<BackupStatus>> = RwSignal::new(None);
    let form = BackupForm::new();
    let password = RwSignal::new(String::new());
    let new_key: RwSignal<Option<(String, String)>> = RwSignal::new(None);
    let shown = move |s: BackupStatus| {
        if let Some(set) = &s.settings {
            form.fill(set);
        }
        status.set(Some(s));
    };
    let reload = move || {
        ad.act(
            |sh| async move { sync::admin_backup_status(&client(), &sh).await },
            shown,
        )
    };
    reload();
    let header = move || {
        ad.ctx
            .account
            .with_value(|a| a.as_ref().map(|a| a.header().clone()))
    };
    let save = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let settings = match form.read() {
            Ok(s) => s,
            Err(e) => return ad.problem.set(Some(e)),
        };
        let pw = password.get_untracked();
        if pw.is_empty() {
            return ad.problem.set(Some(
                "Enter your master password to save backup settings.".into(),
            ));
        }
        let Some(h) = header() else { return };
        ad.act(
            move |sh| async move { sync::admin_set_backup(&client(), &sh, &h, &pw, settings).await },
            move |s| {
                password.set(String::new());
                ad.note.set(Some("Backup settings saved.".into()));
                shown(s);
            },
        );
    };
    let make_key = move |_| {
        let pw = password.get_untracked();
        if pw.is_empty() {
            return ad.problem.set(Some(
                "Enter your master password to make a backup key.".into(),
            ));
        }
        let Some(h) = header() else { return };
        let go = move || {
            ad.act(
                move |sh| async move { sync::admin_new_backup_key(&client(), &sh, &h, &pw).await },
                move |k| {
                    password.set(String::new());
                    new_key.set(Some((k.key, k.key_id)));
                    reload();
                },
            )
        };
        if status.get_untracked().is_some_and(|s| s.key_id.is_some()) {
            ask_then(
                Ask::new(
                    "Make a new backup key?",
                    "New backups use it; older backups still need the key they were made with.",
                    "Make a new key",
                    false,
                ),
                go,
            );
        } else {
            go();
        }
    };
    let run = move |_| {
        ad.act(
            |sh| async move { sync::admin_backup_run(&client(), &sh).await },
            move |s| {
                ad.note.set(Some("Backup started.".into()));
                shown(s);
            },
        )
    };
    let probe = move |_| {
        let host = form.host.get_untracked().trim().to_string();
        let port = match form.port() {
            Ok(p) => p,
            Err(e) => return ad.problem.set(Some(e)),
        };
        if host.is_empty() {
            return ad.problem.set(Some("Enter the SFTP server first.".into()));
        }
        ad.act(
            move |sh| async move { sync::admin_backup_probe(&client(), &sh, &host, port).await },
            move |r| {
                ad.note.set(Some(format!(
                    "The server answered with an {} key. Check it matches the SFTP server's \
                     before saving.",
                    r.key_type
                )));
                form.host_key.set(r.host_key);
            },
        )
    };
    let copy = move |text: String| {
        leptos::task::spawn_local(async move {
            match browser::copy(&text).await {
                Ok(()) => ad.note.set(Some("Copied.".into())),
                Err(e) => ad.problem.set(Some(e)),
            }
        });
    };
    let st = move || status.get();
    view! {
        <div class="admin-part backups">
            {move || st().map(|s| {
                let key = match (&s.key_id, s.key_created_at) {
                    (Some(id), Some(at)) => format!("Backup key {id}, made {}.", when(at)),
                    (Some(id), None) => format!("Backup key {id}."),
                    _ => "No backup key yet. Backups need one.".into(),
                };
                let last = s.last_run.as_ref().map(|r| {
                    let what = if r.ok {
                        format!(
                            "Last backup {}: {}{}",
                            when(r.finished_at),
                            r.file.clone().unwrap_or_default(),
                            r.size.map(|b| format!(" ({})", size(b))).unwrap_or_default()
                        )
                    } else {
                        format!("Last backup failed {}: {}", when(r.finished_at), r.message)
                    };
                    view! { <p class:err=!r.ok id="backup-last">{what}</p> }
                });
                let next = s.next_run_at.map(|t| format!("Next backup {}.", when(t)));
                view! {
                    <p id="backup-key">{key}</p>
                    {last}
                    {s.running.then(|| view! { <p class="muted">"A backup is running\u{2026}"</p> })}
                    {next.map(|n| view! { <p class="muted small">{n}</p> })}
                }
            })}
            {move || new_key.get().map(|(k, id)| {
                let c = k.clone();
                view! {
                    <div class="banner warn new-key">
                        <p>
                            {format!("Backup key {id}. ")}
                            "Keep it somewhere safe now: the server can't show it again, and a \
                             backup can't be restored without it."
                        </p>
                        <p class="recovery-key" id="backup-key-text">{k}</p>
                        <div class="actions">
                            <button type="button" class="secondary" on:click=move |_| copy(c.clone())>"Copy"</button>
                            <button type="button" class="secondary" on:click=move |_| new_key.set(None)>"Done"</button>
                        </div>
                    </div>
                }
            })}
            <div class="actions">
                // Without a backup key there is nothing to run (the line
                // above says so): no greyed-out button.
                <button
                    type="button"
                    id="backup-now"
                    style:display=move || {
                        if st().is_some_and(|s| s.key_id.is_none()) { "none" } else { "" }
                    }
                    disabled=move || {
                        ad.working.get()
                            || st().is_none_or(|s| s.running || s.key_id.is_none() || s.settings.is_none())
                    }
                    on:click=run
                >
                    "Back up now"
                </button>
                <button type="button" class="secondary" disabled=move || ad.working.get() on:click=move |_| reload()>
                    "Refresh"
                </button>
            </div>
            <form class="backup-form" on:submit=save>
                <h3 class="settings-sub">"Where and when"</h3>
                <div class="row-fields">
                    <label>
                        "Back up"
                        <select id="backup-every" on:change=move |ev| form.every.set(event_target_value(&ev))>
                            <option value="off" selected=move || form.every.get() == "off">"Only when I say"</option>
                            <option value="daily" selected=move || form.every.get() == "daily">"Every day"</option>
                            <option value="weekly" selected=move || form.every.get() == "weekly">"Every week"</option>
                        </select>
                    </label>
                    <Show when=move || form.every.get() == "weekly">
                        <label>
                            "On"
                            <select on:change=move |ev| form.weekday.set(event_target_value(&ev).parse().unwrap_or(0))>
                                {WEEKDAYS.iter().enumerate().map(|(i, d)| {
                                    let i = i as u8;
                                    view! { <option value=i.to_string() selected=move || form.weekday.get() == i>{*d}</option> }
                                }).collect_view()}
                            </select>
                        </label>
                    </Show>
                    <Show when=move || form.every.get() != "off">
                        <label>
                            "At (UTC)"
                            <select on:change=move |ev| form.hour.set(event_target_value(&ev).parse().unwrap_or(0))>
                                {(0u8..24).map(|h| view! {
                                    <option value=h.to_string() selected=move || form.hour.get() == h>{format!("{h:02}:00")}</option>
                                }).collect_view()}
                            </select>
                        </label>
                    </Show>
                    {text_field("Keep this many", "backup-keep", form.keep)}
                </div>
                <label>
                    "Keep them"
                    <select id="backup-target" on:change=move |ev| form.sftp.set(event_target_value(&ev) == "sftp")>
                        <option value="local" selected=move || !form.sftp.get()>"In the server's backup folder"</option>
                        <option value="sftp" selected=move || form.sftp.get()>"On an SFTP server"</option>
                    </select>
                </label>
                {move || (!form.sftp.get()).then(|| {
                    let ok = st().is_none_or(|s| s.local_available);
                    view! {
                        <p class="muted small" class:err=!ok>
                            {if ok {
                                "OPNTERM_BACKUP_DIR on the server's host (it may be a mounted SMB or NFS share)."
                            } else {
                                "The server's backup folder is missing or not writable: set OPNTERM_BACKUP_DIR."
                            }}
                        </p>
                    }
                })}
                <Show when=move || form.sftp.get()>
                    <div class="row-fields">
                        {text_field("SFTP server", "sftp-host", form.host)}
                        {text_field("Port", "sftp-port", form.port)}
                        {text_field("User", "sftp-user", form.username)}
                    </div>
                    {text_field("Folder (must exist)", "sftp-dir", form.directory)}
                    <label>
                        "Host key"
                        <input id="sftp-host-key" readonly prop:value=move || form.host_key.get() placeholder="SHA256:\u{2026}" />
                    </label>
                    <div class="actions">
                        <button type="button" class="secondary" disabled=move || ad.working.get() on:click=probe>
                            "Look up host key"
                        </button>
                    </div>
                    {move || st().map(|s| {
                        let k = s.sftp_public_key.clone();
                        let c = k.clone();
                        view! {
                            <label>
                                "This server's key, for the SFTP account's authorized_keys"
                                <input readonly prop:value=k />
                            </label>
                            <div class="actions">
                                <button type="button" class="secondary" on:click=move |_| copy(c.clone())>"Copy"</button>
                            </div>
                        }
                    })}
                </Show>
                <label>
                    "Your master password"
                    <input
                        type="password"
                        id="backup-password"
                        autocomplete="current-password"
                        prop:value=move || password.get()
                        on:input=move |ev| password.set(event_target_value(&ev))
                    />
                </label>
                <p class="muted small">
                    "Needed to save these settings or make a backup key, so a stolen sign-in can't \
                     send backups elsewhere. It is checked in this tab and never sent."
                </p>
                <div class="actions">
                    <button type="submit" id="backup-save" disabled=move || ad.working.get()>"Save"</button>
                    <button type="button" class="secondary" id="backup-new-key" disabled=move || ad.working.get() on:click=make_key>
                        {move || if st().is_some_and(|s| s.key_id.is_some()) { "New backup key" } else { "Make backup key" }}
                    </button>
                </div>
            </form>
            {move || {
                let files = st().map(|s| s.backups).unwrap_or_default();
                (!files.is_empty()).then(|| view! {
                    <h3 class="settings-sub">"Backups kept"</h3>
                    <table class="ftable">
                        <thead><tr><th>"File"</th><th>"Made"</th><th class="num">"Size"</th></tr></thead>
                        <tbody>
                            {files.into_iter().map(|f| view! {
                                <tr><td>{f.name}</td><td class="small">{when(f.created_at)}</td><td class="num">{size(f.size)}</td></tr>
                            }).collect_view()}
                        </tbody>
                    </table>
                })
            }}
        </div>
    }
}

// ----- Logs -----

fn protocol(p: RelayProtocol) -> &'static str {
    match p {
        RelayProtocol::Ssh => "SSH",
        RelayProtocol::Telnet => "Telnet",
        RelayProtocol::Unknown => "?",
    }
}

#[component]
fn Logs() -> impl IntoView {
    let ad = expect_context::<Admin>();
    let relay: RwSignal<Option<Vec<RelayLogEntry>>> = RwSignal::new(None);
    let sessions: RwSignal<Option<Vec<LogEntry>>> = RwSignal::new(None);
    // None: a server without network discovery (older), or it is off.
    let scans: RwSignal<Option<Vec<opnterm_web_core::proto::discovery::LogEntry>>> =
        RwSignal::new(None);
    let reload = move || {
        ad.act(
            |sh| async move {
                let c = client();
                let r = sync::admin_relay_log(&c, &sh).await?;
                let s = sync::admin_server_sessions_log(&c, &sh).await?;
                let d = sync::discovery::admin_log(&c, &sh)
                    .await
                    .ok()
                    .map(|l| l.entries);
                Ok((r.entries, s.entries, d))
            },
            move |(r, s, d)| {
                relay.set(Some(r));
                sessions.set(Some(s));
                scans.set(d);
            },
        )
    };
    reload();
    let relay_row = |e: RelayLogEntry| {
        let to = if e.address.is_empty() {
            format!("{}:{}", e.host, e.port)
        } else if e.address == e.host {
            format!("{}:{}", e.address, e.port)
        } else {
            format!("{} ({}:{})", e.host, e.address, e.port)
        };
        view! {
            <tr>
                <td class="small">{when(e.started_at)}</td>
                <td>{e.email}</td>
                <td>{to}</td>
                <td>{protocol(e.protocol)}</td>
                <td class="small">{e.client_ip}</td>
                <td class="num">{format!("{} / {}", size(e.bytes_up), size(e.bytes_down))}</td>
                <td>{e.outcome}</td>
            </tr>
        }
    };
    let session_row = |e: LogEntry| {
        let to = match (e.address, e.port) {
            (Some(a), Some(p)) => format!("{a}:{p}"),
            (Some(a), None) => a,
            _ => String::new(),
        };
        view! {
            <tr>
                <td class="small">{when(e.at)}</td>
                <td>{e.email}</td>
                <td>{e.event}</td>
                <td>{to}</td>
                <td class="small">{e.detail.unwrap_or_default()}</td>
            </tr>
        }
    };
    view! {
        <div class="admin-part">
            <div class="actions">
                <button type="button" class="secondary" disabled=move || ad.working.get() on:click=move |_| reload()>
                    "Refresh"
                </button>
            </div>
            <h3 class="settings-sub">"Browser terminals"</h3>
            <p class="muted small">"Connections this page made through the server, newest first."</p>
            <div class="table-wrap">
                <table class="ftable relay-log">
                    <thead><tr>
                        <th>"Started"</th><th>"Account"</th><th>"Host"</th><th>"Kind"</th>
                        <th>"From"</th><th class="num">"Sent / received"</th><th>"Outcome"</th>
                    </tr></thead>
                    <tbody>{move || relay.get().unwrap_or_default().into_iter().map(relay_row).collect_view()}</tbody>
                </table>
            </div>
            {move || relay.get().is_some_and(|r| r.is_empty()).then(|| view! { <p class="muted small">"None yet."</p> })}
            <h3 class="settings-sub">"Server sessions"</h3>
            <div class="table-wrap">
                <table class="ftable sessions-log">
                    <thead><tr>
                        <th>"When"</th><th>"Account"</th><th>"What"</th><th>"Host"</th><th>"Detail"</th>
                    </tr></thead>
                    <tbody>{move || sessions.get().unwrap_or_default().into_iter().map(session_row).collect_view()}</tbody>
                </table>
            </div>
            {move || sessions.get().is_some_and(|r| r.is_empty()).then(|| view! { <p class="muted small">"None yet."</p> })}
            {move || scans.get().map(|list| {
                let empty = list.is_empty();
                view! {
                    <h3 class="settings-sub">"Network discovery"</h3>
                    <p class="muted small">"Who scanned which addresses, and how many devices were found, newest first."</p>
                    <div class="table-wrap">
                        <table class="ftable discovery-log">
                            <thead><tr>
                                <th>"Started"</th><th>"Account"</th><th>"Addresses"</th><th class="num">"Found"</th><th>"Outcome"</th>
                            </tr></thead>
                            <tbody>
                                {list.into_iter().map(|e| view! {
                                    <tr>
                                        <td class="small">{browser::local_time(e.started_ms)}</td>
                                        <td>{e.email}</td>
                                        <td class="mono">{e.targets}</td>
                                        <td class="num">{e.found}</td>
                                        <td>{if e.scheduled { format!("{} (scheduled)", e.outcome) } else { e.outcome }}</td>
                                    </tr>
                                }).collect_view()}
                            </tbody>
                        </table>
                    </div>
                    {empty.then(|| view! { <p class="muted small">"None yet."</p> })}
                }
            })}
        </div>
    }
}

// ----- Tunnels -----

#[component]
fn Tunnels() -> impl IntoView {
    let ad = expect_context::<Admin>();
    let list: RwSignal<Option<TunnelList>> = RwSignal::new(None);
    let reload = move || {
        ad.act(
            |sh| async move { sync::hub_work::admin_tunnels(&client(), &sh).await },
            move |l| list.set(Some(l)),
        )
    };
    reload();
    let row = move |t: Tunnel, can_publish: bool| {
        let id = t.id;
        let to = !t.published;
        let publish = move |_| {
            ad.act(
                move |sh| async move {
                    sync::hub_work::admin_publish_tunnel(&client(), &sh, id, to).await
                },
                move |l| list.set(Some(l)),
            )
        };
        let state = match t.state {
            TunnelState::Starting => "Starting".to_string(),
            TunnelState::Listening => format!("Listening, {} connected", t.connections),
            TunnelState::Failed => format!("Failed: {}", t.error.unwrap_or_default()),
        };
        view! {
            <tr>
                <td>{t.email.unwrap_or_default()}</td>
                <td>{format!("{}:{}", t.to_host, t.to_port)}</td>
                <td class="num">{t.port}</td>
                <td>{if t.published { "Published" } else { "Docker network" }}</td>
                <td class="small">{state}</td>
                <td>
                    <button
                        type="button"
                        class="secondary"
                        disabled=move || ad.working.get() || (!t.published && !can_publish)
                        on:click=publish
                    >
                        {if t.published { "Unpublish" } else { "Publish" }}
                    </button>
                </td>
            </tr>
        }
    };
    view! {
        <div class="admin-part">
            <p class="muted small">
                {move || match list.get().and_then(|l| l.published_ports) {
                    Some((a, b)) => format!(
                        "Tunnels only reach containers on the server's Docker network until \
                         published. Published tunnels use ports {a}\u{2013}{b}, which must be \
                         mapped to the server's host."
                    ),
                    None => "Tunnels only reach containers on the server's Docker network. \
                             Publishing is off. On the server's host, run \
                             `opnterm-server publish PORT` to publish a port."
                        .into(),
                }}
            </p>
            <div class="table-wrap">
                <table class="ftable">
                    <thead><tr>
                        <th>"Account"</th><th>"To"</th><th class="num">"Port"</th><th>"Reachable on"</th><th>"State"</th><th></th>
                    </tr></thead>
                    <tbody>
                        {move || list.get().map(|l| {
                            let can = l.published_ports.is_some();
                            l.tunnels.into_iter().map(|t| row(t, can)).collect_view()
                        })}
                    </tbody>
                </table>
            </div>
            {move || list.get().is_some_and(|l| l.tunnels.is_empty()).then(|| view! { <p class="muted small">"No tunnels."</p> })}
        </div>
    }
}

// ----- Server -----

/// Work on the account (taken from the page while it runs); gives the
/// account back and a note to show.
type AccountWork = Box<
    dyn FnOnce(
        crate::app::Account,
    ) -> std::pin::Pin<
        Box<dyn Future<Output = (crate::app::Account, Result<Option<String>, SyncError>)>>,
    >,
>;

/// Admin account recovery: off by default. Its key work (the admin's
/// identity, passing the key on, opening an escrow) happens in this tab;
/// the server only stores what is sealed.
#[component]
fn Recovery() -> impl IntoView {
    use opnterm_web_core::proto::{AdminRecoveryStatus, RecoveryRequestRow};
    let ad = expect_context::<Admin>();
    let ctx = ad.ctx;
    let status: RwSignal<Option<AdminRecoveryStatus>> = RwSignal::new(None);
    // The one-time code just made: (email, code), shown once.
    let handed: RwSignal<Option<(String, String)>> = RwSignal::new(None);
    let pw: NodeRef<leptos::html::Input> = NodeRef::new();
    // Runs `work` with the account (its vault is needed), then reloads.
    let with_account = move |work: AccountWork| {
        ad.working.set(true);
        ad.problem.set(None);
        ad.note.set(None);
        leptos::task::spawn_local(async move {
            let Some(a) = ctx.take_when_free().await else {
                ad.working.set(false);
                return;
            };
            // Let the page show it is working before a key derivation.
            browser::sleep_ms(30).await;
            let (a, res) = work(a).await;
            let reload = a.admin_recovery_prepare().await;
            ctx.put_back(a);
            ad.working.set(false);
            match res {
                Ok(note) => ad.note.set(note),
                Err(e) => ad.problem.set(Some(e.user_message())),
            }
            match reload {
                Ok(s) => status.set(Some(s)),
                Err(e) => ad.problem.set(Some(e.user_message())),
            }
        });
    };
    with_account(Box::new(|a| Box::pin(async move { (a, Ok(None)) })));
    let take_pw = move || {
        pw.get().map(|i| {
            let v = zeroize::Zeroizing::new(i.value());
            i.set_value("");
            v
        })
    };
    let enable = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(p) = take_pw() else { return };
        let q = Ask::text(
            "Turn on admin account recovery?\n\nAdmins of this server will be able to restore \
             anyone's access, and so to read their vault. Everyone is told at their next \
             sign-in or unlock before their vault takes part.",
            "Turn on",
            true,
        );
        ask_then(q, move || {
            with_account(Box::new(move |a| {
                Box::pin(async move {
                    let r = a.admin_recovery_enable(&p).await;
                    (a, r.map(|()| Some("Admin recovery is on.".to_string())))
                })
            }))
        });
    };
    let disable = move |ev: leptos::ev::SubmitEvent| {
        ev.prevent_default();
        let Some(p) = take_pw() else { return };
        let q = Ask::text(
            "Turn off admin account recovery?\n\nThe recovery key and every account's sealed \
             copy are deleted, and open requests end. Turning it on again makes a new key.",
            "Turn off",
            true,
        );
        ask_then(q, move || {
            with_account(Box::new(move |a| {
                Box::pin(async move {
                    let r = a.admin_recovery_disable(&p).await;
                    (a, r.map(|()| Some("Admin recovery is off.".to_string())))
                })
            }))
        });
    };
    let approve = move |row: RecoveryRequestRow| {
        let q = Ask::text(
            &format!(
                "Restore access for {}?\n\nOnly if you checked, in person or on a call you \
                 trust, that they asked. You get a one-time code to give them; with it they set \
                 a new master password. It works once, for 24 hours.",
                row.email
            ),
            "Restore access",
            false,
        );
        ask_then(q, move || {
            with_account(Box::new(move |a| {
                Box::pin(async move {
                    let r = a.admin_recovery_approve(&row).await;
                    let r = r.map(|code| {
                        handed.set(Some((row.email.clone(), code.to_display())));
                        None
                    });
                    (a, r)
                })
            }))
        });
    };
    let deny = move |id: uuid::Uuid| {
        ad.act(
            move |sh| async move { sync::admin_recovery_deny(&client(), &sh, id).await },
            move |()| {
                with_account(Box::new(|a| Box::pin(async move { (a, Ok(None)) })));
            },
        );
    };
    view! {
        <div class="admin-part" id="admin-recovery">
            {move || handed.get().map(|(email, code)| {
                let copy_code = code.clone();
                view! {
                    <div class="banner warn" id="recovery-code">
                        <p>{format!("The one-time code for {email}. Give it to them yourself; it is shown only now:")}</p>
                        <p class="mono">{code}</p>
                        <div class="actions">
                            <button type="button" on:click=move |_| {
                                let c = copy_code.clone();
                                leptos::task::spawn_local(async move {
                                    let _ = browser::copy(&c).await;
                                });
                            }>"Copy"</button>
                            <button type="button" class="secondary" on:click=move |_| handed.set(None)>
                                "Done"
                            </button>
                        </div>
                    </div>
                }
            })}
            {move || status.get().map(|s| {
                if !s.on {
                    view! {
                        <p id="recovery-state">
                            "Off. Someone who loses both their master password and their recovery \
                             key loses their vault: nobody can open it."
                        </p>
                        <p class="muted small">
                            "On: the admins of this server can restore such an account with a \
                             one-time code, and so can read any enrolled vault. Each person is \
                             told at their next sign-in or unlock, before their vault takes part. \
                             Admins approve each request after checking it is really them."
                        </p>
                        <form class="account-form" on:submit=enable>
                            <label>
                                "Your master password"
                                <input type="password" autocomplete="current-password" required node_ref=pw />
                            </label>
                            <div class="actions">
                                <button type="submit" id="recovery-enable" disabled=move || ad.working.get()>
                                    "Turn on admin recovery"
                                </button>
                            </div>
                        </form>
                    }
                    .into_any()
                } else {
                    let fp = s
                        .public_key
                        .as_ref()
                        .and_then(|k| <[u8; 32]>::try_from(k.as_bytes()).ok())
                        .map(|k| opnterm_web_core::vault::admin_recovery::fingerprint(&k))
                        .unwrap_or_default();
                    let rows = s.requests.clone();
                    view! {
                        <p id="recovery-state">
                            {format!(
                                "On. {} of {} accounts take part; the others are told and take \
                                 part at their next sign-in or unlock.",
                                s.enrolled, s.accounts
                            )}
                        </p>
                        <p class="muted small">"The recovery key's fingerprint (people see it too):"</p>
                        <p class="mono" id="recovery-fingerprint">{fp}</p>
                        {s.grant.is_none().then(|| view! {
                            <p class="banner warn">
                                "You do not hold the recovery key yet. An admin who holds it passes \
                                 it on when they open this tab."
                            </p>
                        })}
                        <h2>"Requests"</h2>
                        {if rows.is_empty() {
                            view! { <p class="muted" id="recovery-requests">"No requests."</p> }.into_any()
                        } else {
                            let can = s.grant.is_some();
                            view! {
                                <table class="ftable" id="recovery-requests">
                                    <thead><tr><th>"Account"</th><th>"Asked"</th><th>"State"</th><th></th></tr></thead>
                                    <tbody>
                                        {rows.into_iter().map(|r| {
                                            let state = match r.state.as_str() {
                                                "approved" => format!(
                                                    "Code given, usable until {}",
                                                    r.expires_at.map(when).unwrap_or_default()
                                                ),
                                                "pending" => "Waiting".into(),
                                                "denied" => "Denied".into(),
                                                "used" => "Used: password reset".into(),
                                                "expired" => "Code expired".into(),
                                                other => other.to_string(),
                                            };
                                            let pending = r.state == "pending";
                                            let open = matches!(r.state.as_str(), "pending" | "approved");
                                            let id = r.id;
                                            let row = r.clone();
                                            view! {
                                                <tr>
                                                    <td>{r.email.clone()}</td>
                                                    <td>{when(r.created_at)}</td>
                                                    <td>{state}</td>
                                                    <td>
                                                        {(pending && can).then(|| {
                                                            let row = row.clone();
                                                            view! {
                                                                <button type="button" class="approve" on:click=move |_| approve(row.clone())>
                                                                    "Approve\u{2026}"
                                                                </button>
                                                            }
                                                        })}
                                                        {open.then(|| view! {
                                                            <button type="button" class="secondary" on:click=move |_| deny(id)>
                                                                "Deny"
                                                            </button>
                                                        })}
                                                    </td>
                                                </tr>
                                            }
                                        }).collect_view()}
                                    </tbody>
                                </table>
                            }.into_any()
                        }}
                        <h2>"Turn off"</h2>
                        <form class="account-form" on:submit=disable>
                            <label>
                                "Your master password"
                                <input type="password" autocomplete="current-password" required node_ref=pw />
                            </label>
                            <div class="actions">
                                <button type="submit" class="secondary" id="recovery-disable" disabled=move || ad.working.get()>
                                    "Turn off admin recovery"
                                </button>
                            </div>
                        </form>
                    }
                    .into_any()
                }
            })}
        </div>
    }
}

/// How often the version beside the OpnTerm name asks again (the server
/// asks GitHub at most once an hour anyway).
const UPDATE_EVERY_MS: u32 = 60 * 60_000;

/// The server's version beside the OpnTerm name. For an admin whose server
/// checks for updates, `v0.4.4 \u{2192} v0.4.5` when a newer one is out:
/// a button to Settings, Server & updates (View release, Update now).
#[component]
pub(crate) fn VersionBadge() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let is_admin = move || {
        ctx.rev.track();
        ctx.account
            .with_value(|a| a.as_ref().is_some_and(|a| a.user().is_admin))
    };
    // An admin's page asks the server now and every hour while it is open.
    let alive = StoredValue::new(true);
    on_cleanup(move || alive.set_value(false));
    leptos::task::spawn_local(async move {
        while alive.get_value() {
            let shared = ctx
                .account
                .with_value(|a| a.as_ref().filter(|a| a.user().is_admin).map(|a| a.shared()));
            if let Some(sh) = shared
                && let Ok(s) = sync::admin_update_status(&client(), &sh, false).await
            {
                let _ = ctx.update.try_set(Some(s));
            }
            browser::sleep_ms(UPDATE_EVERY_MS).await;
        }
    });
    let current = move || match ctx.server.get() {
        crate::text::ServerState::Ready(info) => Some(info.server_version),
        _ => ctx.update.get().map(|s| s.current),
    };
    let newer = move || {
        ctx.update
            .get()
            .filter(|s| is_admin() && s.check && s.newer)
            .and_then(|s| s.latest)
    };
    move || {
        let cur = current()?;
        Some(match newer() {
            Some(latest) => {
                let text = crate::text::version_badge(&cur, Some(&latest));
                view! {
                    <button
                        type="button"
                        class="version-badge newer"
                        id="version-badge"
                        title="A newer OpnTerm server is out: open Server & updates"
                        on:click=move |_| ctx.settings(SettingsPage::ServerUpdates)
                    >
                        {text}
                    </button>
                }
                .into_any()
            }
            None => view! {
                <span class="version-badge" id="version-badge" title="OpnTerm server version">
                    {crate::text::version_badge(&cur, None)}
                </span>
            }
            .into_any(),
        })
    }
}

#[component]
fn ServerInfo() -> impl IntoView {
    let ad = expect_context::<Admin>();
    let status: RwSignal<Option<UpdateStatus>> = RwSignal::new(None);
    // The version beside the OpnTerm name follows what this page finds.
    Effect::new(move || {
        if let Some(s) = status.get() {
            ad.ctx.update.set(Some(s));
        }
    });
    let load = move |refresh: bool| {
        ad.act(
            move |sh| async move { sync::admin_update_status(&client(), &sh, refresh).await },
            move |s| status.set(Some(s)),
        )
    };
    load(false);
    // Look again once the check is turned on or off.
    Effect::new(move |seen: Option<Option<bool>>| {
        let on = ad.settings.get().and_then(|s| s.update_check);
        if seen.is_some_and(|before| before != on) {
            load(false);
        }
        on
    });
    // While an update runs: ask the server for its version every few
    // seconds (it restarts on the way); once the new one answers, reload
    // the page, so it runs the new release's own code.
    let alive = StoredValue::new(true);
    on_cleanup(move || alive.set_value(false));
    let watching = StoredValue::new(false);
    let watch = move |target: String| {
        if watching.get_value() {
            return;
        }
        watching.set_value(true);
        leptos::task::spawn_local(async move {
            let started = browser::now_ms();
            while alive.get_value() && browser::now_ms() - started < 15.0 * 60_000.0 {
                browser::sleep_ms(3_000).await;
                if let Ok(info) = sync::check_server(&client()).await
                    && info.server_version.trim_start_matches('v') == target
                {
                    if let Some(w) = web_sys::window() {
                        let _ = w.location().reload();
                    }
                    return;
                }
                // Not back yet, or still the old one: the updater may have
                // written why it stopped.
                if let Some(sh) = ad.shared()
                    && let Ok(s) = sync::admin_update_status(&client(), &sh, false).await
                {
                    let failed = s
                        .update
                        .as_ref()
                        .is_some_and(|u| matches!(u.state.as_str(), "failed" | "rolled_back"));
                    let _ = status.try_set(Some(s));
                    if failed {
                        break;
                    }
                }
            }
            watching.set_value(false);
        });
    };
    let update = move |version: String| {
        let q = Ask::text(
            &format!(
                "Update the server to {version} now?\n\nThe server stops for a minute while the \
                 host's updater makes a backup (in the server's backups folder), pulls the new \
                 release and starts it. Open sessions on the server end."
            ),
            "Update",
            false,
        );
        ask_then(q, move || {
            let v = version.clone();
            ad.act(
                move |sh| async move { sync::admin_update_run(&client(), &sh, &v).await },
                move |()| {
                    load(false);
                    watch(version);
                },
            )
        });
    };
    let go_back = move |p: RollbackPoint| {
        let q = Ask::text(
            &crate::text::go_back_question(&p.version, &when(p.at)),
            "Go back",
            true,
        );
        ask_then(q, move || {
            let v = p.version.clone();
            ad.act(
                move |sh| async move { sync::admin_update_rollback(&client(), &sh, &v).await },
                move |()| {
                    load(false);
                    watch(p.version);
                },
            )
        });
    };
    // An update already under way when the page opens: watch it too.
    Effect::new(move || {
        if let Some(u) = status.get().and_then(|s| s.update)
            && crate::text::update_busy(&u.state)
        {
            watch(u.version);
        }
    });
    let loaded = move || ad.settings.get().is_some() && !ad.working.get();
    view! {
        <div class="admin-part">
            <p id="server-version">
                {move || status.get().map(|s| format!("OpnTerm server {}", s.current))}
            </p>
            <div class="check-page-admin" id="check-page-admin">
                <p>
                    "Check the page this server serves, from your own computer (with the \
                     OpnTerm source, or just its deploy/check-web.sh):"
                </p>
                <p class="mono">{crate::text::check_page_command(&browser::origin())}</p>
                <p class="muted small">
                    "It compares every file of this page with the release's signed list. \
                     Worth doing after an update, or if this server could have been changed \
                     by someone else: a changed page could take the master password. "
                    <a href=crate::text::CHECK_PAGE_URL target="_blank" rel="noopener noreferrer">
                        "How the check works"
                    </a>
                </p>
            </div>
            {switch(
                "update-check",
                "Tell me when a newer server is out",
                "The server then asks GitHub for the newest release, at most once an hour and \
                 only while an admin has the web page open (or presses Check now); the version \
                 beside the OpnTerm name then shows when one is out. Off: the server never asks."
                    .into(),
                move || ad.settings.get().and_then(|s| s.update_check).unwrap_or(false),
                loaded,
                move |on| ad.save(move |s| s.update_check = Some(on)),
            )}
            {move || status.get().and_then(|s| s.update).map(|u| {
                let at = when(u.at);
                match u.state.as_str() {
                    "going_back" => view! {
                        <div class="banner warn" id="update-run">
                            {format!(
                                "Going back to {}\u{2026} (asked {at}). The host puts the \
                                 version and the data from before the update back and restarts \
                                 the server; this page reloads when it is back.",
                                u.version
                            )}
                        </div>
                    }
                    .into_any(),
                    "rolled_back" => view! {
                        <p class="muted" id="update-run">
                            {format!(
                                "Went back to {} ({at}), with the data from before the update. \
                                 The data from after it is kept on the host.",
                                u.version
                            )}
                        </p>
                    }
                    .into_any(),
                    "requested" | "running" => view! {
                        <div class="banner warn" id="update-run">
                            {format!(
                                "Updating to {}\u{2026} (asked {at}). The host's updater makes a \
                                 backup, pulls the release and restarts the server; this page \
                                 reloads when it is back.",
                                u.version
                            )}
                        </div>
                    }
                    .into_any(),
                    "failed" => view! {
                        <p class="err" id="update-run">
                            {format!(
                                "Moving to {} did not work ({at}): {}. See \"opnterm-server status\" on \
                                 the host.",
                                u.version,
                                u.message.unwrap_or_else(|| "no reason given".into())
                            )}
                        </p>
                    }
                    .into_any(),
                    _ => view! {
                        <p class="muted" id="update-run">
                            {format!(
                                "Updated to {} ({at}). A backup from before it is in the \
                                 server's backups folder.",
                                u.version
                            )}
                        </p>
                    }
                    .into_any(),
                }
            })}
            {move || status.get().and_then(|s| Some((s.rollback?, s.update))).map(|(p, u)| {
                let busy = u.is_some_and(|u| crate::text::update_busy(&u.state));
                let label = format!("Go back to {}\u{2026}", p.version);
                view! {
                    <div class="actions" id="update-back">
                        <button
                            type="button"
                            class="secondary"
                            id="go-back"
                            disabled=move || busy || ad.working.get()
                            on:click=move |_| go_back(p.clone())
                        >
                            {label}
                        </button>
                        <span class="muted small">
                            "If the update broke something: undoes it, with everything changed \
                             since."
                        </span>
                    </div>
                }
            })}
            {move || status.get().filter(|s| s.check).map(|s| {
                let busy = s.update.as_ref().is_some_and(|u| crate::text::update_busy(&u.state));
                let found = if let Some(p) = s.problem {
                    view! { <p class="err" id="update-status">{format!("Could not check: {p}.")}</p> }.into_any()
                } else if s.newer {
                    let latest = s.latest.unwrap_or_default().trim_start_matches('v').to_string();
                    let action = if s.can_update {
                        let v = latest.clone();
                        view! {
                            <button
                                type="button"
                                id="update-now"
                                disabled=move || busy || ad.working.get()
                                on:click=move |_| update(v.clone())
                            >
                                {format!("Update to {latest}")}
                            </button>
                        }
                        .into_any()
                    } else {
                        view! {
                            <span class="small">
                                " To update, run \"opnterm-server upgrade\" on the server's host \
                                 (re-running the installer once also adds the updater for this button)."
                            </span>
                        }
                        .into_any()
                    };
                    view! {
                        <div class="banner warn" id="update-status">
                            {format!("OpnTerm server {latest} is out. ")}
                            {s.url.map(|u| view! {
                                <a href=u target="_blank" rel="noopener noreferrer">"What's new"</a>
                            })}
                            " "
                            {action}
                        </div>
                    }
                    .into_any()
                } else {
                    let checked = s.checked_at.map(|t| format!(" (checked {})", when(t))).unwrap_or_default();
                    view! { <p class="muted" id="update-status">{format!("This is the newest release{checked}.")}</p> }.into_any()
                };
                view! {
                    {found}
                    <div class="actions">
                        <button
                            type="button"
                            class="secondary"
                            id="check-now"
                            disabled=move || ad.working.get()
                            on:click=move |_| load(true)
                        >
                            "Check now"
                        </button>
                    </div>
                }
            })}
        </div>
    }
}
