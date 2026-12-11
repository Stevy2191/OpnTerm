// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings, as the app's: a menu on the left (General, Appearance,
//! Account and security, Workspace, Backup destinations, and the server's sections for an
//! admin), rows with the label and its explanation on the left and the
//! control on the right, grouped under small headings, and Done in the
//! footer. Each thing is in one place. The panel is not a form: sections
//! hold their own (the master password, the workspace's defaults).

use crate::admin::{SERVER, Server};
use crate::app::Ctx;
use crate::look::{self, LOCK_MINUTES, Look, SIZES};
use crate::modal::Dialog;
use crate::text::unsynced_note;
use leptos::prelude::*;

/// What Settings shows.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum Section {
    General,
    Appearance,
    Account,
    Workspace,
    Destinations,
    Notifications,
    Server(Server),
}

const MINE: [(Section, &str); 6] = [
    (Section::General, "General"),
    (Section::Appearance, "Appearance"),
    (Section::Account, "Account and security"),
    (Section::Workspace, "Workspace"),
    (Section::Destinations, "Backup destinations"),
    (Section::Notifications, "Notifications"),
];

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
    /// Opens Settings on `at`.
    pub(crate) fn settings(&self, at: Section) {
        self.settings_at.set(at);
        self.open(Dialog::Settings);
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

/// The Settings dialog.
#[component]
pub(crate) fn SettingsDialog() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let look = expect_context::<Look>();
    crate::admin::provide(ctx);
    let panel: NodeRef<leptos::html::Div> = NodeRef::new();
    Effect::new(move |_| {
        if let Some(p) = panel.get() {
            let _ = p.focus();
        }
    });
    let unsaved = Unsaved::new();
    provide_context(unsaved);
    let close = move || {
        if unsaved.save() {
            ctx.close(Dialog::Settings);
        }
    };
    let is_admin = move || {
        ctx.rev.track();
        ctx.account
            .with_value(|a| a.as_ref().is_some_and(|a| a.user().is_admin))
    };
    // One who stops being an admin sees General.
    let shown = Memo::new(move |_| match ctx.settings_at.get() {
        Section::Server(_) if !is_admin() => Section::General,
        s => s,
    });
    let item = move |s: Section, label: &'static str| {
        view! {
            <button
                type="button"
                class="settings-item"
                class:current=move || shown.get() == s
                aria-current=move || (shown.get() == s).then_some("page")
                on:click=move |_| {
                    if shown.get_untracked() != s && unsaved.save() {
                        ctx.settings_at.set(s);
                    }
                }
            >
                {label}
            </button>
        }
    };
    let heading = move || match shown.get() {
        Section::Server(w) => SERVER.iter().find(|(s, _)| *s == w).map_or("", |(_, l)| *l),
        s => MINE.iter().find(|(m, _)| *m == s).map_or("", |(_, l)| *l),
    };
    view! {
        <div class="overlay modal-backdrop" on:mousedown=move |ev: web_sys::MouseEvent| {
            if ev.target() == ev.current_target() {
                ev.prevent_default();
            }
        }>
            <div
                class="modal settings"
                role="dialog"
                aria-modal="true"
                aria-labelledby="settings-title"
                tabindex="-1"
                node_ref=panel
                on:keydown=move |ev: web_sys::KeyboardEvent| {
                    if ev.key() == "Escape" && !ev.default_prevented() {
                        ev.prevent_default();
                        ev.stop_propagation();
                        close();
                    }
                }
            >
                <div class="modal-head">
                    <span class="modal-title" id="settings-title">{move || look.word("settings")}</span>
                </div>
                <div class="settings-main">
                    <nav class="settings-nav" aria-label="Settings">
                        {MINE.iter().map(|&(s, l)| item(s, l)).collect_view()}
                        <Show when=is_admin>
                            <span class="settings-group">"Server"</span>
                            <span class="settings-group-note">"For everyone on this server"</span>
                            {SERVER.iter().map(|&(s, l)| item(Section::Server(s), l)).collect_view()}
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
                        </Show>
                    </nav>
                    <div class="settings-body">
                        <h2 class="settings-heading">{heading}</h2>
                        {move || match shown.get() {
                            Section::General => view! { <General /> }.into_any(),
                            Section::Appearance => view! { <Appearance /> }.into_any(),
                            Section::Account => view! { <crate::welcome::AccountSection /> }.into_any(),
                            Section::Workspace => view! { <crate::editors::WorkspaceSection /> }.into_any(),
                            Section::Destinations => view! { <crate::destinations::DestinationsSection /> }.into_any(),
                            Section::Notifications => view! { <crate::notices::NotificationsSection /> }.into_any(),
                            Section::Server(w) => view! { <crate::admin::ServerSection which=w /> }.into_any(),
                        }}
                    </div>
                </div>
                <div class="modal-foot">
                    <span class="spacer"></span>
                    <button type="button" class="primary" on:click=move |_| close()>"Done"</button>
                </div>
            </div>
        </div>
    }
}

#[component]
fn General() -> impl IntoView {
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
    let unsynced = move || {
        ctx.with_vault(|v| unsynced_note(v.pending))
            .flatten()
            .unwrap_or_else(|| "Everything is synced.".into())
    };
    // This page's version, and the server's when it is known.
    let about = move || {
        let web = format!("OpnTerm Web {}", opnterm_web_core::VERSION);
        match ctx.server.get() {
            crate::text::ServerState::Ready(info) => {
                format!(
                    "{web} \u{b7} server {}",
                    info.server_version.trim_start_matches('v')
                )
            }
            _ => web,
        }
    };
    view! {
        {group("This browser")}
        {row(
            "Lock after inactivity",
            Some(
                "In this browser. The page also locks 5 minutes after it goes to the background."
                    .to_string(),
            ),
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
        {group("Your data")}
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
        {move || row(
            "About",
            None,
            view! { <span class="setting-value about">{about()}</span> },
        )}
        {row(
            "Colour themes",
            Some("Their published palettes, used under their licences.".to_string()),
            view! {
                <ul class="theme-credits">
                    {opnterm_web_core::look::theme_credits()
                        .into_iter()
                        .map(|c| view! { <li class="caption">{c}</li> })
                        .collect_view()}
                </ul>
            },
        )}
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
    let ctx = expect_context::<Ctx>();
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
        {row(
            "Plain wording",
            Some("Use OpnTerm\u{2019}s standard English labels instead of the skin\u{2019}s.".to_string()),
            toggle("plain-wording", "Plain wording", move || look.plain.get(), move |on| look.set_plain(on)),
        )}
        {move || row(
            "Interface size",
            None,
            size_select("ui-size", "Interface size", look.skin_ui_size(), look.ui_size, move |v| {
                look.set_ui_size(v)
            }),
        )}
        {group("Terminals")}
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
        {group("Signing in")}
        <crate::welcome::SigninAnimationSetting />
    }
}
