// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings, as a page (page 5): a search box and a menu in three groups
//! (This device, Synced, Server \u{b7} admin) with About below, then the
//! picked page: a header with its tag and intro, and rows with the label
//! and its explanation on the left and the control on the right, under
//! small headings. The structure and the search index are
//! `opnterm_web_core::settings_page` (shared with the desktop and the
//! phone). On a phone the menu is a list and a page is pushed with a back
//! arrow. Sections hold their own forms (the master password, Host
//! defaults) and save as before.

use crate::app::{Ctx, Pane};
use crate::look::{self, LOCK_MINUTES, Look, SIZES};
use crate::modal::Dialog;
use crate::text::unsynced_note;
use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::settings_page::{
    self, CLIENT, DEVICE_ONLY_NOTE, NO_MATCH, SEARCH_PLACEHOLDER, SettingsPage,
};
use wasm_bindgen::JsCast;

/// Changes a section of Settings has not saved yet (the workspace's
/// defaults). Leaving the section (Done, Esc, another section) saves them
/// first, so nothing is dropped without a word (#80).
#[derive(Clone, Copy)]
pub(crate) struct Unsaved(StoredValue<Option<Box<dyn Fn() -> bool>>, LocalStorage>);

impl Unsaved {
    fn new() -> Self {
        Self(StoredValue::new_local(None))
    }

    /// The section's saver: saves its changes, if any, and is true when it
    /// may be left; false when they can't be saved (it shows why).
    pub(crate) fn register(self, save: impl Fn() -> bool + 'static) {
        self.0.set_value(Some(Box::new(save)));
    }

    pub(crate) fn clear(self) {
        let _ = self.0.try_set_value(None);
    }

    /// Saves what is unsaved; true when the section may be left.
    fn save(self) -> bool {
        self.0.with_value(|s| s.as_ref().is_none_or(|s| s()))
    }
}

impl Ctx {
    /// Opens Settings on `at` (a deep link: on a phone the page, not the
    /// list).
    pub(crate) fn settings(&self, at: SettingsPage) {
        self.settings_to(at, None);
    }

    /// Opens Settings on `at`, scrolled to a row by its search key.
    pub(crate) fn settings_row(&self, at: SettingsPage, row: &str) {
        self.settings_to(at, Some(row.to_string()));
    }

    fn settings_to(&self, at: SettingsPage, row: Option<String>) {
        self.settings_row.set(row);
        self.settings_at.set(at);
        self.settings_list.set(false);
        crate::frame::show_page(*self, Pane::Settings);
    }

    /// The gear menu's Settings\u{2026} and Ctrl+Shift+comma: the page as
    /// it was; on a phone, the list.
    pub(crate) fn settings_home(&self) {
        self.settings_row.set(None);
        self.settings_list.set(self.terms.phone.get_untracked());
        crate::frame::show_page(*self, Pane::Settings);
    }
}

/// A setting: its label and explanation on the left, the control on the
/// right.
pub(crate) fn row(
    label: &'static str,
    note: Option<String>,
    control: impl IntoView,
) -> impl IntoView {
    view! {
        <div class="setting-row">
            <div class="setting-text">
                <span class="setting-label">{label}</span>
                {note.map(|n| view! { <span class="caption">{n}</span> })}
            </div>
            <div class="setting-control">{control}</div>
        </div>
    }
}

/// A small heading over a group of rows.
pub(crate) fn group(title: &'static str) -> impl IntoView {
    view! { <h3 class="settings-sub">{title}</h3> }
}

/// An on/off setting: a switch.
pub(crate) fn toggle(
    id: &'static str,
    label: &'static str,
    on: impl Fn() -> bool + Send + Sync + 'static,
    set: impl Fn(bool) + 'static,
) -> impl IntoView {
    view! {
        <input
            type="checkbox"
            role="switch"
            class="switch"
            id=id
            aria-label=label
            prop:checked=on
            on:change=move |ev| set(event_target_checked(&ev))
        />
    }
}

/// Scrolls to a row of the shown page (a search hit) and flashes it. The row
/// is found by `data-row`, by its id (Host defaults' rows) or by its label.
fn scroll_to_row(key: &str) {
    let Some(doc) = web_sys::window().and_then(|w| w.document()) else {
        return;
    };
    let by_text = |selector: &str, want: &str| -> Option<web_sys::Element> {
        let list = doc.query_selector_all(selector).ok()?;
        (0..list.length()).find_map(|i| {
            let e = list.item(i)?.dyn_into::<web_sys::Element>().ok()?;
            let t = e.text_content()?.trim().to_lowercase();
            // "Keep this look on this computer" is "in this browser" here.
            let same = t == want
                || (want.starts_with("keep this look") && t.starts_with("keep this look"));
            same.then_some(e)
        })
    };
    let found = doc
        .query_selector(&format!("[data-row=\"{key}\"]"))
        .ok()
        .flatten()
        .or_else(|| {
            if let Some(rest) = key.strip_prefix("host-defaults.") {
                return by_text_id(&doc, &format!("row-{rest}"));
            }
            let label = opnterm_web_core::core::settings_nav::rows_for(CLIENT)
                .into_iter()
                .find(|h| h.row_key == key)?
                .label
                .to_lowercase();
            by_text(
                ".settings-body .setting-label, .settings-body .he-name, .settings-body .settings-sub, \
                 .settings-body .caption-head, .settings-body h3",
                &label,
            )
        });
    let Some(el) = found else { return };
    let el = el
        .closest(".setting-row, .he-row, .field-group")
        .ok()
        .flatten()
        .unwrap_or(el);
    el.scroll_into_view();
    let _ = el.set_attribute("data-flash", "");
    leptos::task::spawn_local(async move {
        browser::sleep_ms(1_600).await;
        let _ = el.remove_attribute("data-flash");
    });
}

/// The `.he-row` whose id, lowercased, is `want`.
fn by_text_id(doc: &web_sys::Document, want: &str) -> Option<web_sys::Element> {
    let list = doc.query_selector_all(".he-row").ok()?;
    (0..list.length()).find_map(|i| {
        let e = list.item(i)?.dyn_into::<web_sys::Element>().ok()?;
        (e.id().to_lowercase() == want).then_some(e)
    })
}

/// The Settings page.
#[component]
pub(crate) fn SettingsPageView() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let look = expect_context::<Look>();
    let terms = ctx.terms;
    crate::admin::provide(ctx);
    let unsaved = Unsaved::new();
    provide_context(unsaved);
    let is_admin = move || {
        ctx.rev.track();
        ctx.account
            .with_value(|a| a.as_ref().is_some_and(|a| a.user().is_admin))
    };
    let has_server = move || {
        ctx.rev.track();
        ctx.account.with_value(|a| a.is_some())
    };
    // One who stops being an admin, or a deep link to a page that is not
    // there, lands on General.
    let shown = Memo::new(move |_| {
        settings_page::resolve_page(ctx.settings_at.get(), is_admin(), has_server(), CLIENT)
    });
    let query = RwSignal::new(String::new());
    let hits = Memo::new(move |_| settings_page::search(&query.get(), is_admin(), has_server()));
    let searching = move || !query.with(|q| q.trim().is_empty());
    // Leaving Host defaults (by the menu, a hit or the back arrow) saves it
    // first (#80); a change that can't be saved stays where it is.
    let go = move |page: SettingsPage, row: Option<String>| {
        if (shown.get_untracked() != page || row.is_some()) && !unsaved.save() {
            return;
        }
        query.set(String::new());
        ctx.settings_row.set(row);
        ctx.settings_at.set(page);
        ctx.settings_list.set(false);
    };
    let back = move |_| {
        if unsaved.save() {
            ctx.settings_list.set(true);
        }
    };
    let phone = move || terms.phone.get();
    // The list shows on a phone until a page is picked; always on a wider
    // screen.
    let list_shown = move || !phone() || ctx.settings_list.get() || searching();
    let page_shown = move || !phone() || (!ctx.settings_list.get() && !searching());
    // A search hit's row: scrolled to once its page is drawn.
    Effect::new(move |_| {
        shown.track();
        let Some(row) = ctx.settings_row.get() else {
            return;
        };
        leptos::task::spawn_local(async move {
            browser::sleep_ms(80).await;
            scroll_to_row(&row);
            let _ = ctx.settings_row.try_set(None);
        });
    });
    let item = move |p: SettingsPage| {
        view! {
            <button
                type="button"
                class="settings-item"
                data-page=p.key()
                class:current=move || shown.get() == p
                aria-current=move || (shown.get() == p).then_some("page")
                on:click=move |_| go(p, None)
            >
                {p.label()}
            </button>
        }
    };
    let menu = move || {
        let groups = settings_page::nav(is_admin(), has_server())
            .into_iter()
            .map(|(g, pages)| {
                let admin = g == settings_page::SettingsGroup::ServerAdmin;
                view! {
                    <span class="settings-group">{g.label(CLIENT)}</span>
                    <span class="settings-group-note">{g.help()}</span>
                    {pages.into_iter().map(item).collect_view()}
                    {admin.then(|| view! {
                        <Show when=crate::admin::admin_without_two_factor>
                            <div
                                class="settings-nav-warn"
                                role="note"
                                title="Anyone with your master password could change this server."
                            >
                                "Your admin account has no two-factor sign-in."
                                <button
                                    type="button"
                                    class="link"
                                    on:click=move |_| ctx.two_factor_open.set(true)
                                >
                                    "Set up two-factor"
                                </button>
                            </div>
                        </Show>
                    })}
                }
            })
            .collect_view();
        view! {
            {groups}
            <span class="settings-rule"></span>
            {item(SettingsPage::About)}
        }
    };
    let results = move || {
        let list = hits.get();
        if list.is_empty() {
            return view! { <p class="muted settings-nomatch" role="status">{NO_MATCH}</p> }
                .into_any();
        }
        view! {
            <ul class="settings-hits" aria-label="Search results">
                {list
                    .into_iter()
                    .map(|h| {
                        let (page, row) = (h.page, h.row_key.clone());
                        view! {
                            <li>
                                <button
                                    type="button"
                                    class="settings-hit"
                                    data-row-key=h.row_key
                                    on:click=move |_| go(page, Some(row.clone()))
                                >
                                    <span class="hit-label">{h.label}</span>
                                    <span class="caption">
                                        {match h.note {
                                            Some(n) => format!("{} \u{b7} {n}", page.label()),
                                            None => page.label().to_string(),
                                        }}
                                    </span>
                                </button>
                            </li>
                        }
                    })
                    .collect_view()}
            </ul>
        }
        .into_any()
    };
    let body = move || match shown.get() {
        SettingsPage::General => view! { <General /> }.into_any(),
        SettingsPage::Appearance => view! { <Appearance /> }.into_any(),
        SettingsPage::Terminal => view! { <Terminal /> }.into_any(),
        SettingsPage::Dashboard => view! { <Dashboard /> }.into_any(),
        SettingsPage::Workspaces => view! { <Workspaces /> }.into_any(),
        SettingsPage::HostDefaults => view! { <crate::editors::HostDefaults /> }.into_any(),
        SettingsPage::Backups => view! { <crate::destinations::DestinationsSection /> }.into_any(),
        SettingsPage::Security => view! { <Security /> }.into_any(),
        SettingsPage::UsersInvites
        | SettingsPage::Features
        | SettingsPage::ServerSessions
        | SettingsPage::ServerUpdates => {
            view! { <crate::admin::ServerSection which=shown.get() /> }.into_any()
        }
        SettingsPage::About => view! { <crate::app_about::About /> }.into_any(),
        // The phone's and the desktop's own pages: never shown here.
        _ => view! { <General /> }.into_any(),
    };
    view! {
        <div
            class="page-body settings-page"
            class:phone=phone
            class:page-open=page_shown
        >
            <aside class="settings-nav" aria-label="Settings" class:hidden=move || !list_shown()>
                <h1 class="settings-title">{move || look.word("settings")}</h1>
                <input
                    type="search"
                    id="settings-search"
                    class="settings-search"
                    placeholder=SEARCH_PLACEHOLDER
                    aria-label=SEARCH_PLACEHOLDER
                    autocomplete="off"
                    prop:value=move || query.get()
                    on:input=move |ev| query.set(event_target_value(&ev))
                    on:keydown=move |ev: web_sys::KeyboardEvent| {
                        if ev.key() == "Enter" {
                            ev.prevent_default();
                            if let Some(h) = hits.get_untracked().first() {
                                go(h.page, Some(h.row_key.clone()));
                            }
                        } else if ev.key() == "Escape" && searching() {
                            ev.prevent_default();
                            ev.stop_propagation();
                            query.set(String::new());
                        }
                    }
                />
                {move || if searching() { results().into_any() } else { menu().into_any() }}
            </aside>
            <div class="settings-body" class:hidden=move || !page_shown()>
                <button type="button" class="ghost settings-back" aria-label="Back to Settings" on:click=back>
                    "\u{2190} Settings"
                </button>
                <div class="settings-head">
                    <h2 class="settings-heading">{move || shown.get().label()}</h2>
                    {move || shown.get().tag().map(|t| view! {
                        <span class="settings-tag"><span class="dot"></span>{t}</span>
                    })}
                </div>
                <p class="caption settings-intro">{move || shown.get().intro()}</p>
                {body}
            </div>
        </div>
    }
}

/// A "This device only" or "Synced to all devices" note in a row's text.
fn note_with(tag: &str, text: &str) -> String {
    format!("{tag}. {text}")
}

/// What a page sets that is kept on the account rather than the browser:
/// said on the row, since its page is tagged for the browser.
const SYNCED_NOTE: &str = "Synced to all devices";

#[component]
fn General() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let look = expect_context::<Look>();
    view! {
        {group("Updates")}
        <div data-row="general.check-now">
        {row(
            "Check now",
            Some(
                "This page is served by your OpnTerm server and updates with it. Reloading gets \
                 the version the server has now."
                    .to_string(),
            ),
            view! {
                <button
                    type="button"
                    class="secondary"
                    id="check-now"
                    on:click=move |_| {
                        if let Some(w) = web_sys::window() {
                            let _ = w.location().reload();
                        }
                    }
                >
                    "Reload"
                </button>
            },
        )}
        </div>
        {group("Wording")}
        {row(
            "Plain wording",
            Some("Use OpnTerm\u{2019}s standard English labels instead of the skin\u{2019}s.".to_string()),
            toggle("plain-wording", "Plain wording", move || look.plain.get(), move |on| look.set_plain(on)),
        )}
        {group("Your data")}
        {row(
            "Back up and restore",
            Some(
                "One encrypted file with this account\u{2019}s workspaces, made and read in this \
                 browser."
                    .to_string(),
            ),
            view! {
                <span class="setting-buttons">
                    <button type="button" class="secondary back-up" on:click=move |_| ctx.open(Dialog::Backup)>
                        "Back up\u{2026}"
                    </button>
                    <button type="button" class="secondary restore" on:click=move |_| ctx.open(Dialog::Restore)>
                        "Restore\u{2026}"
                    </button>
                </span>
            },
        )}
        {group("Signing in")}
        <div data-row="general.sign-in-animation">
            <crate::welcome::SigninAnimationSetting />
        </div>
        {group("Notifications")}
        <div data-row="general.notifications">
            <p class="caption settings-note">{SYNCED_NOTE}" (kept on your account)."</p>
            <crate::notices::NotificationsSection />
        </div>
    }
}

/// Security (Synced): the browser's own lock timing, with its row marked.
#[component]
fn Security() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let minutes = RwSignal::new(look::lock_minutes());
    let pick = move |ev: leptos::ev::Event| {
        let Ok(m) = event_target_value(&ev).parse::<u32>() else {
            return;
        };
        look::set_lock_minutes(m);
        minutes.set(m);
        ctx.autolock
            .update_value(|l| l.idle_ms = f64::from(m) * 60_000.0);
    };
    view! {
        {group("Locking")}
        {row(
            "Lock after inactivity",
            Some(note_with(
                DEVICE_ONLY_NOTE,
                "In this browser. The page also locks 5 minutes after it goes to the background.",
            )),
            view! {
                <select id="lock-after" aria-label="Lock after inactivity" on:change=pick>
                    {LOCK_MINUTES
                        .iter()
                        .map(|&m| view! {
                            <option value=m.to_string() selected=move || minutes.get() == m>
                                {look::minutes_label(m)}
                            </option>
                        })
                        .collect_view()}
                </select>
            },
        )}
    }
}

/// Workspaces (Synced): the account and its sign-in, sync, then the shown
/// workspace's name, sessions key and conflicts.
#[component]
fn Workspaces() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let unsynced = move || {
        ctx.with_vault(|v| unsynced_note(v.pending))
            .flatten()
            .unwrap_or_else(|| "Everything is synced.".into())
    };
    view! {
        <div data-row="workspaces.account">
            <crate::welcome::AccountSection />
        </div>
        {group("Sync")}
        {move || row(
            "Sync",
            Some(unsynced()),
            view! {
                <button
                    type="button"
                    class="secondary sync-now"
                    on:click=move |_| leptos::task::spawn_local(ctx.sync())
                >
                    "Sync now"
                </button>
            },
        )}
        {group("Workspace")}
        <div data-row="workspaces.list">
            <crate::editors::WorkspaceSection />
        </div>
    }
}

/// "Default (13 pt)", "14 pt": as the app's size choices.
fn size_options(default: u32) -> Vec<(String, String)> {
    let mut v = vec![(String::new(), format!("Default ({default} pt)"))];
    v.extend(SIZES.iter().map(|s| (s.to_string(), format!("{s} pt"))));
    v
}

fn size_select(
    id: &'static str,
    label: &'static str,
    default: u32,
    value: RwSignal<Option<u32>>,
    set: impl Fn(Option<u32>) + 'static,
) -> impl IntoView {
    view! {
        <select
            id=id
            aria-label=label
            on:change=move |ev| set(event_target_value(&ev).parse().ok())
        >
            {size_options(default)
                .into_iter()
                .map(|(v, l)| {
                    let want = v.parse::<u32>().ok();
                    view! { <option value=v selected=move || value.get() == want>{l}</option> }
                })
                .collect_view()}
        </select>
    }
}

/// A choice of every skin and theme ("Match system"'s pair, terminal
/// themes), with `none` first when given.
fn theme_select(
    id: &'static str,
    label: &'static str,
    none: Option<&'static str>,
    value: impl Fn() -> Option<String> + Send + Sync + Clone + 'static,
    set: impl Fn(Option<String>) + 'static,
) -> impl IntoView {
    let look = expect_context::<Look>();
    view! {
        <select
            id=id
            aria-label=label
            on:change=move |ev| {
                let v = event_target_value(&ev);
                set((!v.is_empty()).then_some(v));
            }
        >
            {move || {
                look.changed.track();
                let first = none.map(|n| {
                    let value = value.clone();
                    view! { <option value="" selected=move || value().is_none()>{n}</option> }
                });
                let rest = opnterm_web_core::look::every_choice()
                    .into_iter()
                    .map(|(k, name)| {
                        let value = value.clone();
                        let key = k.clone();
                        view! {
                            <option value=k selected=move || value().as_deref() == Some(key.as_str())>
                                {name}
                            </option>
                        }
                    })
                    .collect_view();
                view! { {first} {rest} }
            }}
        </select>
    }
}

#[component]
fn Appearance() -> impl IntoView {
    let look = expect_context::<Look>();
    let skins = move || {
        look.changed.track();
        opnterm_web_core::look::choices()
            .into_iter()
            .map(|(key, name)| {
                let k = key.clone();
                let on = move || look.key.get() == k;
                view! {
                    <button
                        type="button"
                        class="segment skin-choice"
                        data-skin=key.clone()
                        class:current=on.clone()
                        role="radio"
                        aria-checked=move || on().to_string()
                        on:click=move |_| look.set(key.clone())
                    >
                        {name}
                    </button>
                }
            })
            .collect_view()
    };
    let themes = opnterm_web_core::look::theme_choices()
        .into_iter()
        .map(|(key, name)| {
            let k = key.clone();
            let on = move || look.key.get() == k;
            let strip = opnterm_web_core::look::preview(&key)
                .into_iter()
                .enumerate()
                .map(|(i, c)| {
                    view! { <span class="theme-swatch" class:wide=i < 3 style:background=c></span> }
                })
                .collect_view();
            view! {
                <button
                    type="button"
                    class="theme-chip"
                    data-skin=key.clone()
                    class:current=on.clone()
                    role="radio"
                    aria-checked=move || on().to_string()
                    on:click=move |_| look.set(key.clone())
                >
                    <span class="theme-name">{name}</span>
                    <span class="theme-strip" aria-hidden="true">{strip}</span>
                </button>
            }
        })
        .collect_view();
    let accents = opnterm_web_core::core::look::ACCENT_SWATCHES
        .iter()
        .map(|&(name, hex)| {
            let on = move || look.accent.get().as_deref() == Some(hex);
            view! {
                <button
                    type="button"
                    class="swatch accent-swatch"
                    class:on=on
                    style:background=hex
                    title=name
                    aria-label=name
                    aria-pressed=move || on().to_string()
                    on:click=move |_| look.set_accent(Some(hex.to_string()))
                ></button>
            }
        })
        .collect_view();
    let accent_hex = move |ev: leptos::ev::Event| {
        if let Some(a) = opnterm_web_core::core::look::clean_accent(&event_target_value(&ev)) {
            look.set_accent(Some(a));
        }
    };
    view! {
        {group("Look")}
        {row(
            "Skin",
            Some("Skins have their own layout and status bar.".to_string()),
            view! { <div class="segments skins" role="radiogroup" aria-label="Skin">{skins}</div> },
        )}
        {row(
            "Colour theme",
            Some("Well-known palettes on the default layout: the interface and the terminal\u{2019}s colours.".to_string()),
            view! { <div class="theme-chips" role="radiogroup" aria-label="Colour theme">{themes}</div> },
        )}
        {move || (look.key.get() == opnterm_web_core::look::SYSTEM).then(|| view! {
            {row(
                "In light mode",
                None,
                theme_select(
                    "system-light",
                    "In light mode",
                    None,
                    move || Some(look.light.get()),
                    move |v| look.set_pair(false, v.unwrap_or_else(|| "default-light".into())),
                ),
            )}
            {row(
                "In dark mode",
                None,
                theme_select(
                    "system-dark",
                    "In dark mode",
                    None,
                    move || Some(look.dark.get()),
                    move |v| look.set_pair(true, v.unwrap_or_else(|| "default-dark".into())),
                ),
            )}
        })}
        {row(
            "Accent colour",
            Some("Buttons, selection, switches, active tabs and the status bar\u{2019}s highlights, on top of any skin or theme.".to_string()),
            view! {
                <div class="accent-picker">
                    <button
                        type="button"
                        class="segment accent-default"
                        class:current=move || look.accent.get().is_none()
                        on:click=move |_| look.set_accent(None)
                    >
                        "Theme default"
                    </button>
                    <div class="swatches" role="group" aria-label="Accent colour">{accents}</div>
                    <input
                        id="accent-hex"
                        class="mono"
                        aria-label="Accent colour (hex)"
                        placeholder="#3d7fe0"
                        maxlength="7"
                        prop:value=move || look.accent.get().unwrap_or_default()
                        on:input=accent_hex
                    />
                </div>
            },
        )}
        {row(
            "Keep this look in this browser",
            Some("Off: the skin or theme, the accent colour and the terminal theme follow your account, so every device signed in to it looks the same. On: changes here stay in this browser.".to_string()),
            toggle("own-look", "Keep this look in this browser", move || look.own.get(), move |on| look.set_own(on)),
        )}
        {move || row(
            "Interface size",
            None,
            size_select("ui-size", "Interface size", look.skin_ui_size(), look.ui_size, move |v| {
                look.set_ui_size(v)
            }),
        )}
        {group("Terminal colours and font")}
        {row(
            "Terminal theme",
            Some("The terminal\u{2019}s colours, apart from the interface\u{2019}s. A host can have its own (its About tab).".to_string()),
            theme_select(
                "terminal-theme",
                "Terminal theme",
                Some("Same as the interface"),
                move || look.terminal.get(),
                move |v| look.set_terminal(v),
            ),
        )}
        {row(
            "Terminal size",
            Some("In this browser, for every terminal.".to_string()),
            size_select("terminal-size", "Terminal size", look::TERM_DEFAULT, look.term_size, move |v| {
                look.set_term_size(v)
            }),
        )}
        {row(
            "Terminal font",
            Some("The skin\u{2019}s font unless you pick one.".to_string()),
            view! {
                <select
                    id="terminal-font"
                    aria-label="Terminal font"
                    on:change=move |ev| {
                        let v = event_target_value(&ev);
                        look.set_term(|t| t.font = (!v.is_empty()).then_some(v));
                    }
                >
                    <option value="" selected=move || look.term.get().font.is_none()>
                        "The skin\u{2019}s font"
                    </option>
                    {look::TERM_FONTS
                        .iter()
                        .map(|&(v, l)| view! {
                            <option value=v selected=move || look.term.get().font.as_deref() == Some(v)>{l}</option>
                        })
                        .collect_view()}
                </select>
            },
        )}
    }
}

#[component]
fn Terminal() -> impl IntoView {
    let look = expect_context::<Look>();
    let ctx = expect_context::<Ctx>();
    view! {
        {row(
            "Scrollback",
            Some("Lines each terminal keeps.".to_string()),
            view! {
                <select
                    id="terminal-scrollback"
                    aria-label="Scrollback"
                    on:change=move |ev| {
                        if let Ok(n) = event_target_value(&ev).parse::<u32>() {
                            look.set_term(|t| t.scrollback = n);
                        }
                    }
                >
                    {look::SCROLLBACKS
                        .iter()
                        .map(|&n| {
                            let label = if n == look::SCROLLBACK_DEFAULT {
                                format!("{n} lines (default)")
                            } else {
                                format!("{n} lines")
                            };
                            view! {
                                <option value=n.to_string() selected=move || look.term.get().scrollback == n>{label}</option>
                            }
                        })
                        .collect_view()}
                </select>
            },
        )}
        {row(
            "Cursor",
            None,
            view! {
                <div class="segments" role="radiogroup" aria-label="Cursor">
                    {look::CURSORS
                        .iter()
                        .map(|&(v, l)| {
                            let on = move || look.term.get().cursor == v;
                            view! {
                                <button
                                    type="button"
                                    class="segment"
                                    id=format!("cursor-{v}")
                                    class:current=on
                                    role="radio"
                                    aria-checked=move || on().to_string()
                                    on:click=move |_| look.set_term(|t| t.cursor = v)
                                >
                                    {l}
                                </button>
                            }
                        })
                        .collect_view()}
                </div>
            },
        )}
        {row(
            "Blinking cursor",
            None,
            toggle(
                "cursor-blink",
                "Blinking cursor",
                move || look.term.get().blink,
                move |on| look.set_term(|t| t.blink = on),
            ),
        )}
        {row(
            "Keep command history",
            Some(
                "Commands typed in a saved host\u{2019}s terminals, for its History list. Kept in \
                 this browser, encrypted with your vault, never synced. Nothing typed at a \
                 password prompt is kept. Turning this off clears it."
                    .to_string(),
            ),
            toggle(
                "keep-history",
                "Keep command history",
                move || look.term.get().history,
                move |on| {
                    look.set_term(|t| t.history = on);
                    crate::history::set_enabled(ctx, on);
                },
            ),
        )}
        {row(
            "Clear all history",
            Some("Forgets every host\u{2019}s command history in this browser.".to_string()),
            view! {
                <button
                    type="button"
                    class="secondary"
                    id="clear-history"
                    on:click=move |_| {
                        let q = crate::modal::Ask::new(
                            "Clear all command history?",
                            "Every host\u{2019}s History list in this browser is emptied.",
                            "Clear",
                            true,
                        );
                        crate::modal::ask_then(q, move || crate::history::clear_all(ctx));
                    }
                >
                    "Clear\u{2026}"
                </button>
            },
        )}
        {row(
            "Paste images",
            Some(
                "Pasting or dropping an image on an SSH terminal copies it to the host and types \
                 its path, for tools such as Claude Code. Week-old images there are deleted."
                    .to_string(),
            ),
            toggle(
                "paste-images",
                "Paste images",
                move || look.term.get().paste_images,
                move |on| look.set_term(|t| t.paste_images = on),
            ),
        )}
        <Show when=move || look.term.get().paste_images>
            {row(
                "Folder on the host",
                None,
                view! {
                    <input
                        type="text"
                        id="paste-folder"
                        aria-label="Folder on the host"
                        placeholder=opnterm_web_core::core::paste::DEFAULT_FOLDER
                        prop:value=move || look.term.get().paste_folder
                        on:change=move |ev| {
                            let v = event_target_value(&ev);
                            look.set_term(|t| t.paste_folder = v.trim().to_string());
                        }
                    />
                },
            )}
        </Show>
        {row(
            opnterm_web_core::sync::server_tabs::CLOSE_SETTING_TITLE,
            Some(
                "For a host that runs on the server: closing its tab, or this page, ends the \
                 session there, keeps it running to attach to again (it counts toward your \
                 sessions on the server), or asks (closing the page then keeps it). A session \
                 that runs tmux keeps running. Right-click a tab to choose for that tab."
                    .to_string(),
            ),
            view! {
                <div class="segments" role="radiogroup" aria-label="When I close a server tab">
                    {opnterm_web_core::sync::server_tabs::CloseServerTab::ALL
                        .into_iter()
                        .map(|c| {
                            let on = move || look.term.get().close_server_tab == c;
                            view! {
                                <button
                                    type="button"
                                    class="segment"
                                    id=format!("close-server-tab-{}", c.key())
                                    class:current=on
                                    role="radio"
                                    aria-checked=move || on().to_string()
                                    on:click=move |_| look.set_term(|t| t.close_server_tab = c)
                                >
                                    {c.label()}
                                </button>
                            }
                        })
                        .collect_view()}
                </div>
            },
        )}
    }
}

#[component]
fn Dashboard() -> impl IntoView {
    let look = expect_context::<Look>();
    view! {
        {row(
            "Host stats in the status bar",
            Some(
                "SSH terminals show the host\u{2019}s CPU, memory and root disk (/), read every 3 \
                 seconds while the terminal is in front. Hosts without a Unix shell show none."
                    .to_string(),
            ),
            toggle(
                "host-stats",
                "Host stats in the status bar",
                move || look.term.get().host_stats,
                move |on| look.set_term(|t| t.host_stats = on),
            ),
        )}
    }
}
