// SPDX-License-Identifier: GPL-3.0-or-later
//! The page's menu: on a wide window the bar on the left, with the name of
//! each place (or only its icon, when made narrow), on a phone tiles at the
//! top of the drawer. Hosts opens the host drawer; every other item opens
//! its page with one click. Locking and signing out are in the account
//! menu, at the right end of the title bar.

use leptos::prelude::*;

use crate::app::{Ctx, Pane};
use crate::frame::{Menu, Target, below, close_drawer, show_page, shown_workspace};
use crate::look::Look;

/// A place the menu leads to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Item {
    Hosts,
    Dashboard,
    Scripts,
    Runs,
    Discovery,
    Credentials,
    Server,
    Settings,
}

impl Item {
    /// The bar's groups, a line between them; Settings sits at the bottom.
    const GROUPS: [&'static [Item]; 3] = [
        &[Item::Hosts, Item::Dashboard],
        &[
            Item::Scripts,
            Item::Runs,
            Item::Discovery,
            Item::Credentials,
        ],
        &[Item::Server],
    ];

    /// The phone's tiles: the drawer they are in lists the hosts.
    const TILES: [Item; 7] = [
        Item::Dashboard,
        Item::Scripts,
        Item::Runs,
        Item::Discovery,
        Item::Credentials,
        Item::Server,
        Item::Settings,
    ];

    fn key(self) -> &'static str {
        match self {
            Item::Hosts => "hosts",
            Item::Dashboard => "dashboard",
            Item::Scripts => "scripts",
            Item::Runs => "runs",
            Item::Discovery => "discovery",
            Item::Credentials => "credentials",
            Item::Server => "server",
            Item::Settings => "settings",
        }
    }

    /// Its name; Settings has the skin's word.
    fn label(self, look: Look) -> String {
        match self {
            Item::Hosts => "Hosts".into(),
            Item::Dashboard => "Dashboard".into(),
            Item::Scripts => "Scripts".into(),
            Item::Runs => "Runs".into(),
            Item::Discovery => "Discovery".into(),
            Item::Credentials => "Credentials".into(),
            Item::Server => "Server".into(),
            Item::Settings => look.word("settings").to_string(),
        }
    }

    /// What it is for, and its shortcut: the tooltip.
    fn tip(self) -> &'static str {
        match self {
            Item::Hosts => "Your hosts and folders (Ctrl+Shift+B)",
            Item::Dashboard => "Hosts, checks and alerts (Ctrl+Shift+0)",
            Item::Scripts => "Your script library: import, edit, export",
            Item::Runs => "Run a script on hosts; the runs and their output",
            Item::Discovery => "Network scans and inventory",
            Item::Credentials => "Saved logins and keys",
            Item::Server => "Running sessions, tunnels and scheduled snippets on the server",
            Item::Settings => "Settings (Ctrl+Shift+,)",
        }
    }

    /// Pressed, for a screen reader: Hosts for as long as its drawer is open.
    fn pressed(self, ctx: Ctx) -> bool {
        match self {
            Item::Hosts => ctx.side_open.get(),
            _ => self.current(ctx),
        }
    }

    fn open(self, ctx: Ctx) {
        match self {
            Item::Hosts => {
                ctx.side_open.update(|o| *o = !*o);
                return;
            }
            Item::Dashboard => show_page(ctx, Pane::Dashboard),
            Item::Scripts => show_page(ctx, Pane::Scripts),
            Item::Runs => crate::runs::open(ctx, None),
            Item::Discovery => match shown_workspace(ctx) {
                Some(ws) if ctx.disc.open.get_untracked().is_none() => {
                    crate::discovery::open(ctx, ws, None)
                }
                _ => show_page(ctx, Pane::Discovery),
            },
            Item::Credentials => crate::credentials::open(ctx),
            Item::Server => crate::server_page::open(ctx),
            Item::Settings => ctx.settings_home(),
        }
        close_drawer(ctx);
    }

    /// The page shown is this item's; Hosts, while its drawer lies over the
    /// page (pinned beside it, the page's item is the one marked).
    fn current(self, ctx: Ctx) -> bool {
        let phone = ctx.terms.phone.get();
        let over = ctx.side_open.get() && !ctx.side_pinned.get() && !phone;
        let pane = match self {
            Item::Hosts => return over,
            _ if over => return false,
            _ if ctx.terms.active.get().is_some() => return false,
            _ => ctx.pane.get(),
        };
        match self {
            Item::Hosts => false,
            Item::Dashboard => matches!(pane, Pane::Empty | Pane::Dashboard),
            Item::Scripts => pane == Pane::Scripts,
            Item::Runs => pane == Pane::Runs,
            Item::Discovery => pane == Pane::Discovery,
            Item::Credentials => pane == Pane::Credentials,
            Item::Server => pane == Pane::Server,
            Item::Settings => pane == Pane::Settings,
        }
    }
}

fn stored(key: &str) -> Option<String> {
    web_sys::window()?
        .local_storage()
        .ok()??
        .get_item(key)
        .ok()?
}

fn store(key: &str, on: bool) {
    if let Some(s) = web_sys::window().and_then(|w| w.local_storage().ok().flatten()) {
        let _ = s.set_item(key, if on { "1" } else { "0" });
    }
}

/// Where this browser keeps whether the menu shows names, and whether the
/// host drawer is pinned.
const NAMES_KEY: &str = "opnterm.menu-names";
const PINNED_KEY: &str = "opnterm.hosts-pinned";
/// A window narrower than this starts with icons only.
const NAMES_FROM: f64 = 1000.0;

/// Whether the menu starts with names: as left, else when there is room.
pub(crate) fn names_at_start() -> bool {
    match stored(NAMES_KEY) {
        Some(v) => v == "1",
        None => web_sys::window()
            .and_then(|w| w.inner_width().ok()?.as_f64())
            .is_none_or(|w| w >= NAMES_FROM),
    }
}

pub(crate) fn pinned_at_start() -> bool {
    stored(PINNED_KEY).as_deref() == Some("1")
}

/// The drawer's pin button: keeps the drawer open beside the page, or lets
/// it close by itself again. It stays open for now either way.
pub(crate) fn toggle_pin(ctx: Ctx) {
    ctx.side_pinned.update(|p| *p = !*p);
    store(PINNED_KEY, ctx.side_pinned.get_untracked());
    ctx.side_open.set(true);
}

fn toggle_names(ctx: Ctx) {
    ctx.menu_names.update(|n| *n = !*n);
    store(NAMES_KEY, ctx.menu_names.get_untracked());
}

/// The menu bar of a wide window.
#[component]
pub(crate) fn Rail() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let look = expect_context::<Look>();
    let button = move |item: Item| {
        view! {
            <button
                type="button"
                class="rail-btn"
                class:current=move || item.current(ctx)
                data-nav=item.key()
                title=item.tip()
                aria-label=move || item.label(look)
                aria-pressed=move || item.pressed(ctx).to_string()
                on:click=move |_| item.open(ctx)
            >
                <span class=format!("mask-ico i-rail-{}", item.key()) aria-hidden="true"></span>
                <span class="rail-label">{move || item.label(look)}</span>
            </button>
        }
        .into_any()
    };
    let narrow_tip = move || {
        if ctx.menu_names.get() {
            "Show icons only"
        } else {
            "Show names"
        }
    };
    view! {
        <nav class="rail" class:named=move || ctx.menu_names.get() aria-label="Main">
            {Item::GROUPS
                .into_iter()
                .map(|g| {
                    view! {
                        <div class="rail-group">
                            {g
                                .iter()
                                .map(|i| match i {
                                    Item::Server => {
                                        view! { <crate::server_page::ServerButton menu=true /> }
                                            .into_any()
                                    }
                                    i => button(*i),
                                })
                                .collect_view()}
                        </div>
                    }
                })
                .collect_view()}
            <span class="spacer"></span>
            {button(Item::Settings)}
            <button
                type="button"
                class="rail-btn rail-names"
                title=narrow_tip
                aria-label=narrow_tip
                aria-expanded=move || ctx.menu_names.get().to_string()
                on:click=move |_| toggle_names(ctx)
            >
                <span class="mask-ico i-rail-collapse" aria-hidden="true"></span>
                <span class="rail-label">"Collapse"</span>
            </button>
        </nav>
    }
}

/// The phone's menu: a tile for each page, at the top of the drawer.
#[component]
pub(crate) fn Tiles() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let look = expect_context::<Look>();
    view! {
        <nav class="nav-tiles" aria-label="Main">
            {Item::TILES
                .into_iter()
                .map(|item| {
                    let shown = move || item != Item::Server || crate::server_page::shown(ctx);
                    view! {
                        <Show when=shown>
                            <button
                                type="button"
                                class="nav-tile"
                                class:current=move || item.current(ctx)
                                data-nav=item.key()
                                on:click=move |_| item.open(ctx)
                            >
                                <span
                                    class=format!("mask-ico i-rail-{}", item.key())
                                    aria-hidden="true"
                                ></span>
                                <span class="nav-tile-name">{move || item.label(look)}</span>
                            </button>
                        </Show>
                    }
                })
                .collect_view()}
        </nav>
    }
}

/// Who is signed in, for the account menu.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Me {
    /// The user name, else the email.
    pub(crate) name: String,
    pub(crate) admin: bool,
}

/// The account button: the person's initial. Its menu says who is signed
/// in and has Security, an admin's pages, Lock and Sign out.
#[component]
pub(crate) fn AccountButton() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    // A sync has the account for a moment now and then: the last known
    // person stays shown meanwhile.
    Effect::new(move |_| {
        ctx.rev.track();
        let me = ctx.account.with_value(|a| {
            a.as_ref().map(|a| {
                let u = a.user();
                Me {
                    name: u.username.clone().unwrap_or_else(|| u.email.clone()),
                    admin: u.is_admin,
                }
            })
        });
        if me.is_some() {
            ctx.me.set(me);
        }
    });
    let initial = move || {
        ctx.me
            .with(|m| m.as_ref().and_then(|m| m.name.chars().next()))
            .map(|c| c.to_uppercase().to_string())
            .unwrap_or_default()
    };
    let title = move || {
        ctx.me.with(|m| match m {
            Some(m) => format!("Account: {}", m.name),
            None => "Account".to_string(),
        })
    };
    view! {
        <button
            type="button"
            class="account-btn"
            title=title
            aria-label=title
            aria-haspopup="menu"
            on:click=move |ev: web_sys::MouseEvent| {
                ev.stop_propagation();
                let (x, y) = below(&ev);
                ctx.menu.set(Some(Menu { target: Target::Account, x, y, up: false }));
            }
        >
            {initial}
        </button>
    }
}
