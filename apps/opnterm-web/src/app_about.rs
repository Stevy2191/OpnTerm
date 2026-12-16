// SPDX-License-Identifier: GPL-3.0-or-later
//! Settings, About (page 5): the logo, the version line, the three cards
//! (Star on GitHub, Report a problem, Suggest a feature), Details (version
//! with Copy, the server, links) and the colour themes' licences. Links
//! open in a new tab. Report a problem carries the version, the browser
//! family and "Web", and nothing else (`settings_page::issue_url`).

use crate::app::Ctx;
use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::settings_page::{self as sp, IssueKind};

/// This browser's user agent, for the browser family only.
fn user_agent() -> String {
    web_sys::window()
        .and_then(|w| w.navigator().user_agent().ok())
        .unwrap_or_default()
}

/// A link that opens in a new tab.
fn link(href: String, class: &'static str, label: &'static str) -> impl IntoView {
    view! {
        <a class=class href=href target="_blank" rel="noopener">{label}</a>
    }
}

fn card(
    id: &'static str,
    title: &'static str,
    text: &'static str,
    href: String,
    button: &'static str,
) -> impl IntoView {
    view! {
        <section class="about-card" id=id data-row=format!("about.{id}")>
            <h3>{title}</h3>
            <p class="caption">{text}</p>
            {link(href, "button-link", button)}
        </section>
    }
}

#[component]
pub(crate) fn About() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let ua = user_agent();
    let version = opnterm_web_core::VERSION;
    let platform = sp::platform_label(&ua);
    let server = move || match ctx.server.get() {
        crate::text::ServerState::Ready(info) => {
            Some(info.server_version.trim_start_matches('v').to_string())
        }
        _ => None,
    };
    let copied = RwSignal::new(false);
    let copy = {
        let line = format!("OpnTerm Web {version} \u{b7} {platform}");
        move |_| {
            let line = line.clone();
            leptos::task::spawn_local(async move {
                if browser::copy(&line).await.is_ok() {
                    let _ = copied.try_set(true);
                    browser::sleep_ms(1_500).await;
                    let _ = copied.try_set(false);
                }
            });
        }
    };
    view! {
        <div class="about-head" data-row="about.version">
            <img class="about-logo" src="icons/opnterm-icon.svg" alt="" width="64" height="64" />
            <div>
                <div class="about-name">"OpnTerm"</div>
                <div class="caption" id="about-version-line">
                    {format!("Web {version} \u{b7} {platform}")}
                </div>
            </div>
        </div>
        <div class="about-cards">
            {card("star", sp::STAR_TITLE, sp::STAR_TEXT, sp::star_url(), sp::STAR_BUTTON)}
            {card(
                "report",
                sp::REPORT_TITLE,
                sp::REPORT_TEXT,
                sp::issue_url(IssueKind::Bug, &ua),
                sp::REPORT_BUTTON,
            )}
            {card(
                "feature",
                sp::FEATURE_TITLE,
                sp::FEATURE_TEXT,
                sp::issue_url(IssueKind::Feature, &ua),
                sp::FEATURE_BUTTON,
            )}
        </div>
        <h3 class="settings-sub">"Details"</h3>
        {crate::settings::row(
            "Version",
            Some(format!("OpnTerm Web {version}")),
            view! {
                <button type="button" class="secondary" id="copy-version" on:click=copy>
                    {move || if copied.get() { "Copied" } else { "Copy" }}
                </button>
            },
        )}
        {move || server().map(|v| crate::settings::row(
            "Server",
            None,
            view! { <span class="setting-value">{format!("OpnTerm server {v}")}</span> },
        ))}
        <div data-row="about.links">
            {crate::settings::row(
                "Links",
                None,
                view! {
                    <span class="about-links">
                        {sp::source_links()
                            .into_iter()
                            .map(|(label, url)| view! {
                                <a href=url target="_blank" rel="noopener">{label}</a>
                            })
                            .collect_view()}
                    </span>
                },
            )}
        </div>
        <div data-row="about.colour-themes">
            {crate::settings::row(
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
        </div>
        <p class="caption settings-note">{sp::FOOTNOTE}</p>
    }
}
