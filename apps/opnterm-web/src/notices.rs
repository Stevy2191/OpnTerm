// SPDX-License-Identifier: GPL-3.0-or-later
//! Notifications (#111) on the web page: the account's notices from the
//! server (host alerts, scheduled snippet failures, sign-ins and other
//! security changes), behind a bell with the unread count, and the user's
//! own push choices (Settings > Notifications).
//!
//! The list is read after unlocking, after each sync and every minute
//! while the vault is open; it lives in the page, and only when the list
//! was last looked at is kept in the browser, so the count survives a
//! reload. A server that predates notifications answers 404: then the
//! bell stays hidden until the page reloads.

use std::cell::RefCell;
use std::time::Duration;

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::core::ids::HostId;
use opnterm_web_core::proto::ErrorCode;
use opnterm_web_core::proto::notify::{CHOOSABLE, Kind, Notice, UserSettings, link};
use opnterm_web_core::sync::notify::{self, Inbox};
use uuid::Uuid;

use crate::app::{Ctx, Pane, Screen, Sel, client};
use opnterm_web_core::settings_page::SettingsPage;

#[derive(Default)]
struct State {
    /// The account the inbox is of.
    user: Option<Uuid>,
    busy: bool,
    unsupported: bool,
}

thread_local! {
    static INBOX: ArcRwSignal<Inbox> = ArcRwSignal::new(Inbox::default());
    /// The server keeps notices (it answered once).
    static SUPPORTED: ArcRwSignal<bool> = ArcRwSignal::new(false);
    static STATE: RefCell<State> = RefCell::default();
}

fn inbox() -> ArcRwSignal<Inbox> {
    INBOX.with(Clone::clone)
}

fn supported() -> ArcRwSignal<bool> {
    SUPPORTED.with(Clone::clone)
}

fn read_key(user: Uuid) -> String {
    format!("notices-read:{user}")
}

/// Signing out or another account: the inbox goes.
pub(crate) fn forget() {
    inbox().set(Inbox::default());
    supported().set(false);
    STATE.with(|s| *s.borrow_mut() = State::default());
}

/// Reads the notices newer than those the page has.
pub(crate) fn kick(ctx: Ctx) {
    let Some((user, shared)) = ctx.account.with_value(|a| {
        a.as_ref()
            .filter(|a| !a.is_locked())
            .map(|a| (a.user().id, a.shared()))
    }) else {
        return;
    };
    let first = STATE.with(|s| {
        let mut s = s.borrow_mut();
        if s.user.is_some_and(|u| u != user) {
            *s = State::default();
            inbox().set(Inbox::default());
            supported().set(false);
        }
        if s.unsupported || s.busy {
            return None;
        }
        s.busy = true;
        let first = s.user.is_none();
        s.user = Some(user);
        Some(first)
    });
    let Some(first) = first else { return };
    leptos::task::spawn_local(async move {
        if first && let Some(at) = browser::load(&read_key(user)).await {
            let at = at.trim().parse::<i64>().unwrap_or(0);
            inbox().update(|i| i.read_at = i.read_at.max(at));
        }
        let after = inbox().with_untracked(Inbox::after);
        let r = notify::notices(&client(), &shared, after).await;
        let mine = STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.busy = false;
            if matches!(&r, Err(e) if e.code() == Some(ErrorCode::NotFound)) {
                s.unsupported = true;
            }
            s.user == Some(user)
        });
        if !mine {
            return;
        }
        if let Ok(new) = r {
            inbox().update(|i| {
                i.take(new);
            });
            supported().set(true);
        }
    });
}

/// Reads them every minute while the vault is open.
pub(crate) fn start(ctx: Ctx) {
    set_interval(
        move || {
            if ctx.screen.get_untracked() == Screen::Vault {
                kick(ctx);
            }
        },
        Duration::from_secs(60),
    );
}

/// The list was looked at: nothing is unread, here and after a reload.
fn mark_read(ctx: Ctx) {
    inbox().update(|i| i.mark_read());
    let at = inbox().with_untracked(|i| i.read_at);
    if let Some(user) = ctx.account.with_value(|a| a.as_ref().map(|a| a.user().id)) {
        leptos::task::spawn_local(async move {
            browser::save(&read_key(user), &at.to_string()).await;
        });
    }
}

/// The host's workspace and name in the vault.
fn host(ctx: Ctx, id: Uuid) -> Option<(opnterm_web_core::core::ids::WorkspaceId, String)> {
    let id = HostId(id);
    ctx.with_vault(|v| {
        v.workspaces
            .iter()
            .find_map(|w| w.host(id).map(|h| (w.id(), h.name.clone())))
    })
    .flatten()
}

fn shown_title(ctx: Ctx, n: &Notice) -> String {
    let name = n.host_id.and_then(|h| host(ctx, h)).map(|(_, n)| n);
    notify::title(n, name.as_deref())
}

/// Opens what a notice is about.
fn follow(ctx: Ctx, n: &Notice) {
    let Some(l) = n.link.as_deref() else { return };
    if let Some(id) = l
        .strip_prefix("opnterm://host/")
        .and_then(|h| Uuid::parse_str(h).ok())
    {
        if let Some((ws, _)) = host(ctx, id) {
            ctx.workspace.set(Some(ws));
            ctx.selected.set(Some(Sel::Host(HostId(id))));
            crate::frame::show_page(ctx, Pane::Metrics(HostId(id)));
        }
    } else if l == link::RUNS {
        crate::runs::open(ctx, None);
    } else if l == link::ACCOUNT {
        ctx.settings(SettingsPage::Workspaces);
    } else if l == link::APPROVALS {
        crate::server_page::open(ctx);
    }
}

fn ago(ms: i64) -> String {
    let s = ((browser::unix_ms() - ms) / 1000).max(0);
    match s {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", s / 60),
        3600..86_400 => format!("{} h ago", s / 3600),
        _ => browser::local_time(ms),
    }
}

fn bell_icon() -> impl IntoView {
    view! {
        <svg viewBox="0 0 24 24" width="16" height="16" aria-hidden="true" fill="none"
            stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round">
            <path d="M6 8a6 6 0 0 1 12 0c0 7 3 9 3 9H3s3-2 3-9"></path>
            <path d="M10.3 21a1.94 1.94 0 0 0 3.4 0"></path>
        </svg>
    }
}

/// The bell in the sidebar's title: the unread count, and the list.
#[component]
pub(crate) fn Bell() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let (inbox, supported) = (RwSignal::from(inbox()), RwSignal::from(supported()));
    let unread = Memo::new(move |_| inbox.with(Inbox::unread));
    let label = move || match unread.get() {
        0 => "Notifications".to_string(),
        1 => "Notifications: 1 new".to_string(),
        n => format!("Notifications: {n} new"),
    };
    view! {
        <Show when=move || supported.get()>
            <button
                type="button"
                class="icon-btn bell"
                id="notices-bell"
                title=label
                aria-label=label
                on:click=move |_| crate::frame::show_page(ctx, Pane::Notices)
            >
                {bell_icon()}
                <Show when=move || { unread.get() > 0 }>
                    <span class="bell-count">{move || unread.get().min(99)}</span>
                </Show>
            </button>
        </Show>
    }
}

/// The notifications page: newest first.
#[component]
pub(crate) fn NoticesPage() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let inbox = RwSignal::from(inbox());
    kick(ctx);
    // Looking at the list reads it (also when new ones come in meanwhile).
    Effect::new(move |_| {
        inbox.track();
        if inbox.with_untracked(Inbox::unread) > 0 {
            mark_read(ctx);
        }
    });
    let rows = move || {
        let notices = inbox.with(|i| i.notices.clone());
        if notices.is_empty() {
            return view! {
                <p class="caption">
                    "No notifications. Host alerts from the server\u{2019}s monitoring, failed \
                     scheduled snippets and sign-ins to your account show here."
                </p>
            }
            .into_any();
        }
        notices
            .into_iter()
            .map(|n| {
                let title = shown_title(ctx, &n);
                let has_link = n.link.as_deref().is_some_and(|l| l != link::NOTICES);
                let when = ago(n.at);
                let full = browser::local_time(n.at);
                let kind = n.kind.label();
                let data_kind = format!("{:?}", n.kind);
                view! {
                    <li class="notice-row" data-kind=data_kind>
                        <button
                            type="button"
                            class="notice"
                            disabled=!has_link
                            on:click=move |_| follow(ctx, &n)
                        >
                            <span class="notice-title">{title}</span>
                            <span class="notice-meta">
                                {kind}
                                " \u{b7} "
                                <time title=full>{when}</time>
                            </span>
                        </button>
                    </li>
                }
            })
            .collect_view()
            .into_any()
    };
    view! {
        <div class="page-body notices-page">
            <div class="notices-head">
                <h1>"Notifications"</h1>
                <span class="spacer"></span>
                <button
                    type="button"
                    class="ghost"
                    on:click=move |_| ctx.settings_row(SettingsPage::General, "general.notifications")
                >
                    "Settings\u{2026}"
                </button>
            </div>
            <ul class="notice-list" id="notice-list">{rows}</ul>
        </div>
    }
}

/// A new long random topic.
fn new_topic() -> String {
    const ABC: &[u8] = b"abcdefghijklmnopqrstuvwxyz0123456789";
    let bytes: Vec<u8> = Uuid::new_v4()
        .as_bytes()
        .iter()
        .chain(Uuid::new_v4().as_bytes())
        .copied()
        .take(24)
        .collect();
    let tail: String = bytes
        .iter()
        .map(|b| ABC[*b as usize % ABC.len()] as char)
        .collect();
    format!("opnterm-{tail}")
}

/// Settings > Notifications: the user's topic, kinds and privacy.
#[component]
pub(crate) fn NotificationsSection() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let settings: RwSignal<Option<UserSettings>> = RwSignal::new(None);
    let problem: RwSignal<Option<String>> = RwSignal::new(None);
    let tested: RwSignal<Option<(bool, String)>> = RwSignal::new(None);
    let working = RwSignal::new(false);
    let shared = move || ctx.account.with_value(|a| a.as_ref().map(|a| a.shared()));
    if let Some(sh) = shared() {
        leptos::task::spawn_local(async move {
            match notify::settings(&client(), &sh).await {
                Ok(s) => settings.set(Some(s)),
                Err(e) if e.code() == Some(ErrorCode::NotFound) => problem.set(Some(
                    "This server is older than notifications. Update it to use them.".into(),
                )),
                Err(e) => problem.set(Some(e.user_message())),
            }
        });
    }
    let save = move |change: Box<dyn FnOnce(&mut UserSettings)>| {
        let Some(mut s) = settings.get_untracked() else {
            return;
        };
        change(&mut s);
        let Some(sh) = shared() else { return };
        working.set(true);
        problem.set(None);
        leptos::task::spawn_local(async move {
            match notify::save_settings(&client(), &sh, &s).await {
                Ok(s) => settings.set(Some(s)),
                Err(e) => {
                    problem.set(Some(e.user_message()));
                    // Show the saved state again.
                    settings.update(|_| {});
                }
            }
            working.set(false);
        });
    };
    let test = move |_| {
        let Some(sh) = shared() else { return };
        working.set(true);
        tested.set(None);
        leptos::task::spawn_local(async move {
            let r = notify::test(&client(), &sh).await;
            working.set(false);
            tested.set(Some(match r {
                Ok(t) if t.pushed => (true, "Sent. It should arrive in a moment.".into()),
                Ok(t) => (false, t.error.unwrap_or_else(|| "It was not sent.".into())),
                Err(e) => (false, e.user_message()),
            }));
            kick(ctx);
        });
    };
    let loaded = move || settings.with(Option::is_some) && !working.get();
    let push_text = move || {
        settings.with(|s| match s {
            Some(s) if s.push_on => format!(
                "Push with ntfy is on, through {}.",
                s.server_url.clone().unwrap_or_default()
            ),
            Some(_) => "An admin has not turned on push with ntfy on this server. \
                        Notifications still show here (the bell)."
                .to_string(),
            None => String::new(),
        })
    };
    let subscribe = move || {
        settings.with(|s| {
            s.as_ref().filter(|s| s.push_on).map(|s| {
                let url = format!(
                    "{}/{}",
                    s.server_url
                        .clone()
                        .unwrap_or_default()
                        .trim_end_matches('/'),
                    s.topic
                );
                let mut t = format!(
                    "In the ntfy app (phone or desktop), subscribe to {url}. Anyone who \
                     knows the topic can read it, so keep it long and random."
                );
                if s.protected {
                    t.push_str(
                        " This ntfy server needs a sign-in: ask your admin for an account on it.",
                    );
                }
                t
            })
        })
    };
    let kind_row = move |k: Kind| {
        let id = format!("notify-kind-{}", format!("{k:?}").to_lowercase());
        view! {
            <label class="check">
                <input
                    type="checkbox"
                    id=id
                    prop:checked=move || settings.with(|s| s.as_ref().is_some_and(|s| s.kinds.contains(&k)))
                    disabled=move || !loaded()
                    on:change=move |ev| {
                        let on = event_target_checked(&ev);
                        save(Box::new(move |s| {
                            s.kinds.retain(|x| *x != k);
                            if on {
                                s.kinds.push(k);
                            }
                        }));
                    }
                />
                {k.label()}
            </label>
        }
    };
    view! {
        <div class="notify-settings">
            <Show when=move || problem.get().is_some()>
                <p class="banner err" role="alert">{move || problem.get()}</p>
            </Show>
            <p class="caption" id="push-state">{push_text}</p>
            {crate::settings::row(
                "Topic",
                Some(
                    "Where this server sends your notifications on ntfy. A notification says \
                     only a short title and the host, never output or passwords."
                        .into(),
                ),
                view! {
                    <div class="topic">
                        <code id="notify-topic">
                            {move || settings.with(|s| s.as_ref().map(|s| s.topic.clone()))}
                        </code>
                        <button
                            type="button"
                            class="ghost"
                            disabled=move || !loaded()
                            on:click=move |_| {
                                if let Some(t) = settings.with_untracked(|s| s.as_ref().map(|s| s.topic.clone())) {
                                    leptos::task::spawn_local(async move {
                                        let _ = browser::copy(&t).await;
                                    });
                                }
                            }
                        >
                            "Copy"
                        </button>
                        <button
                            type="button"
                            class="ghost"
                            id="notify-new-topic"
                            disabled=move || !loaded()
                            on:click=move |_| {
                                let t = new_topic();
                                save(Box::new(move |s| s.topic = t));
                            }
                        >
                            "Make a new topic"
                        </button>
                    </div>
                },
            )}
            {move || subscribe().map(|t| view! { <p class="caption" id="notify-subscribe">{t}</p> })}
            {crate::settings::group("Notify me about")}
            <div class="notify-kinds">
                {CHOOSABLE.iter().map(|k| kind_row(*k)).collect_view()}
            </div>
            {crate::settings::row(
                "Only say that something needs attention",
                Some(
                    "For a public ntfy server: pushes say only \u{201c}Something needs your \
                     attention in OpnTerm\u{201d}. The list here still has the details."
                        .into(),
                ),
                view! {
                    <input
                        type="checkbox"
                        role="switch"
                        class="switch"
                        id="notify-private"
                        aria-label="Only say that something needs attention"
                        prop:checked=move || settings.with(|s| s.as_ref().is_some_and(|s| s.private))
                        disabled=move || !loaded()
                        on:change=move |ev| {
                            let on = event_target_checked(&ev);
                            save(Box::new(move |s| s.private = on));
                        }
                    />
                },
            )}
            <div class="row-actions">
                <button
                    type="button"
                    id="notify-test"
                    disabled=move || !loaded()
                    on:click=test
                >
                    "Send test notification"
                </button>
                {move || {
                    tested.get().map(|(ok, t)| {
                        view! {
                            <span class=if ok { "ok" } else { "error" } id="notify-test-result" role="status">
                                {t}
                            </span>
                        }
                    })
                }}
            </div>
        </div>
    }
}
