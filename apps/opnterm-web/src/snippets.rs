// SPDX-License-Identifier: GPL-3.0-or-later
//! The Commands panel beside the sessions, as in the apps: snippets,
//! scripts and command history behind one search box
//! ([`opnterm_web_core::core::commands_panel`]), and, with more than one
//! terminal, a "Send to" switch (this pane, the shared keyboard's panes, all
//! tabs) for the snippets. When it shows is `crate::commands`'s.
//! Sending asks for `{variables}` first and before reaching more than one
//! tab; each line is typed followed by Enter. The + makes a snippet and
//! each card's menu edits or deletes it, in the snippet dialog.
//!
//! "Send and save output" (#17) sends to each tab and hands what it
//! printed to the browser as a download, named by a pattern remembered
//! per snippet in this browser, or saves it to an SFTP backup destination
//! (#21), the destination also remembered per snippet.

use std::collections::BTreeMap;

use leptos::prelude::*;
use opnterm_web_core::core::commands_panel::{
    PanelTab, TITLE, pinned_first, script_line, script_matches, snippet_line, snippet_matches,
};
use opnterm_web_core::core::destinations::{Destination, Saved};
use opnterm_web_core::core::ids::SnippetId;
use opnterm_web_core::core::model::Snippet;
use opnterm_web_core::core::output_name::{DEFAULT_PATTERN, NameVars, download_name, expand};
use opnterm_web_core::core::run_history::{Again, RunEntry, RunKind, RunTarget, last_runs};
use opnterm_web_core::core::scripts::{Script, sorted};
use opnterm_web_core::core::snippets::{
    SendTarget, by_folder, placeholders, plan_send, render, send_summary, to_wire,
};
use opnterm_web_core::dest::DestFile;

use crate::app::Ctx;
use crate::frame::{Menu, Target};
use crate::modal::{Ask, Dialog};
use crate::terminal::Terms;

/// How long a "Sent to ..." note stays.
const TOAST_MS: u64 = 4000;
/// Where a snippet's file name pattern is kept in this browser.
const PATTERN_KEY: &str = "opnterm.snippet-output.";
/// Where a snippet's backup destination is kept in this browser.
const DEST_KEY: &str = "opnterm.snippet-dest.";
/// What sending to more than one tab asks about.
const SENDS_TO_EACH: &str = "Each tab receives the commands as if you typed them.";
/// The file name a terminal's output has in a destination's `{file}`.
const OUTPUT_FILE: &str = "output.txt";

fn storage() -> Option<web_sys::Storage> {
    web_sys::window()?.local_storage().ok().flatten()
}

fn saved_pattern(id: SnippetId) -> String {
    storage()
        .and_then(|s| s.get_item(&format!("{PATTERN_KEY}{}", id.0)).ok().flatten())
        .filter(|p| !p.trim().is_empty())
        .unwrap_or_else(|| DEFAULT_PATTERN.to_string())
}

fn remember_pattern(id: SnippetId, pattern: &str) {
    if let Some(s) = storage() {
        let _ = s.set_item(&format!("{PATTERN_KEY}{}", id.0), pattern);
    }
}

/// The destination last picked for snippet `id` ("" for a download).
fn saved_dest(id: SnippetId) -> String {
    storage()
        .and_then(|s| s.get_item(&format!("{DEST_KEY}{}", id.0)).ok().flatten())
        .unwrap_or_default()
}

fn remember_dest(id: SnippetId, dest: &str) {
    if let Some(s) = storage() {
        let _ = s.set_item(&format!("{DEST_KEY}{}", id.0), dest);
    }
}

/// `2026-12-08` and `10-40-38`, in this computer's time.
pub(crate) fn date_time() -> (String, String) {
    let d = js_sys::Date::new_0();
    (
        format!(
            "{:04}-{:02}-{:02}",
            d.get_full_year(),
            d.get_month() + 1,
            d.get_date()
        ),
        format!(
            "{:02}-{:02}-{:02}",
            d.get_hours(),
            d.get_minutes(),
            d.get_seconds()
        ),
    )
}

/// What `{host}` and `{folder}` are for terminal tab `id`.
fn name_vars(ctx: Ctx, terms: Terms, id: u32) -> NameVars {
    let (date, time) = date_time();
    let tab = terms.tabs.with_untracked(|t| {
        t.iter()
            .find(|t| t.id == id)
            .map(|t| (t.workspace, t.host, t.title.clone()))
    });
    let mut vars = NameVars {
        host: "terminal".into(),
        folder: Vec::new(),
        date,
        time,
        ..Default::default()
    };
    if let Some((ws, host, title)) = tab {
        vars.host = title;
        let found = ctx
            .with_workspace(ws, |w| {
                let h = w.hosts.iter().find(|h| h.id == host)?;
                let mut folders: Vec<String> =
                    opnterm_web_core::core::inherit::folder_chain(&w.folders, h.folder)
                        .into_iter()
                        .map(|f| f.name.clone())
                        .collect();
                folders.reverse();
                Some((h.name.clone(), folders))
            })
            .flatten();
        if let Some((name, folder)) = found {
            vars.host = name;
            vars.folder = folder;
        }
    }
    vars
}

/// A snippet's run history entry, with each tab's host index in it.
type SnippetRun = (RunEntry, Vec<(u32, usize)>);

/// The run history entries (#108) of a snippet typed into terminal tabs
/// `ids`: one per workspace (an account may hold several), each tab's
/// host running in it at the index given with the tab.
fn snippet_entries(
    ctx: Ctx,
    terms: Terms,
    ids: &[u32],
    name: &str,
    snippet: SnippetId,
    detail: &str,
) -> Vec<SnippetRun> {
    let now = opnterm_web_core::browser::unix_ms();
    let mut out: Vec<SnippetRun> = Vec::new();
    for id in ids {
        let Some((ws, host)) = terms.tabs.with_untracked(|t| {
            t.iter()
                .find(|t| t.id == *id)
                .map(|t| (t.workspace, t.host))
        }) else {
            continue;
        };
        let i = match out.iter().position(|(e, _)| e.workspace == Some(ws)) {
            Some(i) => i,
            None => {
                let mut e = RunEntry::new(RunKind::Snippet, name, Vec::new(), now);
                e.workspace = Some(ws);
                e.device = crate::run_book::DEVICE.into();
                e.detail = detail.into();
                e.again = Some(Again::Snippet { snippet });
                out.push((e, Vec::new()));
                out.len() - 1
            }
        };
        let mut t = RunTarget::new(Some(host), &name_vars(ctx, terms, *id).host);
        t.start(now);
        let (e, places) = &mut out[i];
        e.targets.push(t);
        places.push((*id, e.targets.len() - 1));
    }
    out
}

/// Run again (#108): types snippet `snippet` (`bytes`) into terminal tabs
/// `ids`, recorded as when it was sent from the panel; `wanted` hosts were
/// asked for (those without a connected terminal are counted as skipped).
/// Waits, when a rule holds sending snippet `name` (`text`) to the hosts of
/// tabs `ids`, until it is approved (#110); then `go` runs. Denied,
/// expired or cancelled: `say` tells why and nothing is sent.
#[allow(clippy::too_many_arguments)]
fn when_approved(
    ctx: Ctx,
    terms: Terms,
    ids: &[u32],
    name: &str,
    text: &str,
    snippet: SnippetId,
    say: impl Fn(String) + 'static,
    go: impl FnOnce() + 'static,
) {
    let mut seen = Vec::new();
    let items: Vec<crate::approvals::Item> = ids
        .iter()
        .filter_map(|id| {
            terms.tabs.with_untracked(|t| {
                t.iter()
                    .find(|t| t.id == *id)
                    .map(|t| (t.workspace, t.host))
            })
        })
        .filter(|h| {
            let new = !seen.contains(h);
            seen.push(*h);
            new
        })
        .map(|(ws, host)| {
            crate::approvals::Item::new(
                ws,
                host,
                opnterm_web_core::proto::approvals::ActionKind::Snippet,
                &format!("Run snippet {name}"),
            )
            .text(text)
            .again(Again::Snippet { snippet })
        })
        .collect();
    leptos::task::spawn_local(async move {
        match crate::approvals::gate(ctx, items).await {
            Ok(approved) => {
                crate::approvals::ran(ctx, approved);
                go();
            }
            Err(why) => say(why),
        }
    });
}

pub(crate) fn typed_again(
    ctx: Ctx,
    ids: &[u32],
    name: &str,
    snippet: SnippetId,
    bytes: &[u8],
    wanted: usize,
) {
    let terms = ctx.terms;
    let sent: Vec<u32> = ids
        .iter()
        .copied()
        .filter(|t| terms.send_to(*t, bytes))
        .collect();
    let now = opnterm_web_core::browser::unix_ms();
    let typed = "Typed into the terminal";
    for (mut e, _) in snippet_entries(ctx, terms, &sent, name, snippet, typed) {
        for t in &mut e.targets {
            t.done(now);
        }
        e.finish_if_over(now);
        crate::run_book::log(ctx, e);
    }
    ctx.note.set(Some(send_summary(
        sent.len(),
        wanted.saturating_sub(sent.len()),
    )));
}

/// A snippet picked in the palette: into the shown tab, or every pane that
/// shares its keyboard (after asking). Approvals and the run history as from
/// the panel.
pub(crate) fn send_like_typing(ctx: Ctx, name: String, text: String, snippet: SnippetId) {
    let terms = ctx.terms;
    let plan = terms.bench.with_untracked(|b| {
        plan_send(b, SendTarget::like_typing(b), &|t| {
            terms.has_session(t.0 as u32)
        })
    });
    let ids: Vec<u32> = plan.send_to.iter().map(|t| t.0 as u32).collect();
    let wanted = ids.len() + plan.skipped_disconnected;
    let question = format!("Send \u{201c}{name}\u{201d} to {} tabs?", ids.len());
    let go = move || {
        let (tabs, title, bytes) = (ids.clone(), name.clone(), to_wire(&text));
        when_approved(
            ctx,
            terms,
            &ids,
            &name,
            &text,
            snippet,
            move |why| ctx.note.set(Some(why)),
            move || typed_again(ctx, &tabs, &title, snippet, &bytes, wanted),
        );
    };
    if plan.needs_confirm {
        let q = Ask::new(&question, SENDS_TO_EACH, "Send", false);
        crate::modal::ask_then(q, go);
    } else {
        go();
    }
}

/// One "Send and save output": what is left and what came of it.
#[derive(Default)]
struct Batch {
    left: usize,
    /// The destination's name; `None`: downloads.
    place: Option<String>,
    saved: usize,
    /// Not saved again: the same as the newest copy.
    unchanged: usize,
    no_prompt: usize,
    failed: Vec<String>,
}

/// The output of one tab is saved (`Ok(true)`), the same as the newest
/// copy (`Ok(false)`), or not saved; `cut`: it did not end at a prompt.
fn tally(
    batch: &std::cell::RefCell<Batch>,
    host: &str,
    r: Result<bool, String>,
    cut: bool,
) -> Option<String> {
    let mut b = batch.borrow_mut();
    b.left = b.left.saturating_sub(1);
    match r {
        Ok(saved) => {
            if saved {
                b.saved += 1;
            } else {
                b.unchanged += 1;
            }
            if cut {
                b.no_prompt += 1;
            }
        }
        Err(e) => b.failed.push(format!("{host}: {e}")),
    }
    (b.left == 0).then(|| save_summary(&b))
}

/// A snippet waiting for its file name before it is sent and saved.
#[derive(Clone)]
struct Naming {
    id: SnippetId,
    name: String,
    text: String,
}

#[component]
pub fn SnippetsPanel() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let look = expect_context::<crate::look::Look>();
    let terms = expect_context::<Terms>();
    let target = RwSignal::new(
        SendTarget::ThisTab.with_sharing(0, terms.bench.with_untracked(|b| b.shared_live_count())),
    );
    let show_all = RwSignal::new(false);
    let asking: RwSignal<Option<(Snippet, Vec<String>, bool)>> = RwSignal::new(None);
    let naming: RwSignal<Option<Naming>> = RwSignal::new(None);
    let pattern = RwSignal::new(String::new());
    // The picked destination's id ("": a download).
    let dest = RwSignal::new(String::new());
    let values: RwSignal<BTreeMap<String, String>> = RwSignal::new(BTreeMap::new());
    let toast: RwSignal<Option<(u32, String)>> = RwSignal::new(None);
    let toasts = StoredValue::new(0u32);
    let panel = terms.commands;
    let tab = panel.tab;
    let query = panel.query;
    let searching = move || !query.get().trim().is_empty();

    // The shown tab's workspace, highlighting profile and host; with the
    // page shown, the sidebar's workspace (every snippet in it).
    let context = move || {
        let Some(id) = terms.active.get() else {
            return ctx.workspace_id().map(|ws| (ws, None, None));
        };
        let (ws, host) = terms
            .tabs
            .with(|t| t.iter().find(|t| t.id == id).map(|t| (t.workspace, t.host)))?;
        let profile = terms
            .styling
            .with(|s| s.get(&id).and_then(|s| s.profile.clone()));
        Some((ws, profile, Some(host)))
    };
    // For this tab's device type and host (#103).
    let fits = move |s: &Snippet, profile: &Option<String>, host| {
        (s.profile.is_none() || s.profile == *profile) && s.fits_host(host)
    };
    let on_page = move || terms.active.get().is_none();
    // The workspace's snippets that the search finds.
    let all_snippets = move || -> Vec<Snippet> {
        let Some((ws, _, _)) = context() else {
            return Vec::new();
        };
        ctx.rev.track();
        let q = query.get();
        ctx.with_workspace(ws, |w| {
            let found = w.snippets.iter().filter(|s| snippet_matches(s, &q));
            found.cloned().collect()
        })
        .unwrap_or_default()
    };
    let shown = move || {
        let (profile, host) = context().map(|c| (c.1, c.2)).unwrap_or_default();
        let everything = show_all.get() || on_page();
        all_snippets()
            .into_iter()
            .filter(|s| everything || fits(s, &profile, host))
            .collect::<Vec<_>>()
    };
    // Snippets kept for other device types.
    let hidden = move || {
        if on_page() {
            return 0;
        }
        let (profile, host) = context().map(|c| (c.1, c.2)).unwrap_or_default();
        all_snippets()
            .iter()
            .filter(|s| !fits(s, &profile, host))
            .count()
    };
    // Folders closed in the list (#109), by name in lower case.
    let closed: RwSignal<Vec<String>> = RwSignal::new(Vec::new());
    // The shown snippets by folder: loose ones, then a heading per folder
    // and its snippets unless it is closed.
    let rows = move || {
        let shut = closed.get();
        let mut out = Vec::new();
        let shown = shown();
        let (pinned, rest) = panel
            .pins
            .with(|pins| pinned_first(shown.iter().collect(), pins));
        if !pinned.is_empty() {
            out.push(Row::Pinned);
            out.extend(pinned.into_iter().map(|s| Row::Card(s.clone(), true)));
        }
        let rest: Vec<Snippet> = rest.into_iter().cloned().collect();
        for (folder, list) in by_folder(rest, |s: &Snippet| s.folder.as_str()) {
            let list = list.into_iter().map(|s| Row::Card(s, false));
            match folder {
                None => out.extend(list),
                Some(name) => {
                    let open = searching() || !shut.contains(&name.to_lowercase());
                    out.push(Row::Folder(name, list.len(), open));
                    if open {
                        out.extend(list);
                    }
                }
            }
        }
        out
    };
    // The workspace's scripts that the search finds.
    let scripts = move || -> Vec<Script> {
        let Some((ws, _, _)) = context() else {
            return Vec::new();
        };
        ctx.rev.track();
        let q = query.get();
        ctx.with_workspace(ws, |w| {
            let found = sorted(&w.scripts).into_iter();
            found.filter(|s| script_matches(s, &q)).cloned().collect()
        })
        .unwrap_or_default()
    };
    // What each list's button says: while searching, how many it finds.
    let tab_label = move |t: PanelTab| {
        let (name, found) = match t {
            PanelTab::Snippets => (look.word("snippets"), searching().then(|| shown().len())),
            PanelTab::Scripts => ("Scripts", searching().then(|| scripts().len())),
            PanelTab::History => (
                "History",
                searching().then(|| crate::history::found(ctx, &query.get())),
            ),
        };
        t.label(name, found)
    };
    // The shown terminal's host, when `s` runs on it.
    let runs_here = move |s: &Script| {
        let (ws, _, host) = context()?;
        let host = host?;
        let on_host = s.kind.on_host();
        ctx.with_workspace(ws, |w| {
            w.host(host)
                .is_some_and(|h| crate::runs::runs_on(on_host, h))
        })
        .unwrap_or(false)
        .then_some(host)
    };
    // The runs are read for the scripts' last ones.
    Effect::new(move || {
        if tab.get() == PanelTab::Scripts {
            untrack(|| {
                crate::runs::load(ctx);
                crate::run_book::kick(ctx);
            });
        }
    });
    // Where to send matters with more than one terminal.
    let several = move || {
        terms
            .bench
            .with(|b| b.tabs().filter(|t| t.is_live_terminal()).count() > 1)
    };
    // The panes typing reaches, as the strip and the tab row count them.
    let shared = move || terms.bench.with(|b| b.shared_live_count());
    // "Send to" follows the shared keyboard on and off.
    Effect::new(move |was: Option<usize>| {
        let now = shared();
        let old = target.get_untracked();
        let new = old.with_sharing(was.unwrap_or(now), now);
        if new != old {
            target.set(new);
        }
        now
    });

    let say = move |text: String| {
        let n = toasts.get_value() + 1;
        toasts.set_value(n);
        toast.set(Some((n, text)));
        set_timeout(
            move || {
                if toast.get_untracked().is_some_and(|(m, _)| m == n) {
                    toast.set(None);
                }
            },
            std::time::Duration::from_millis(TOAST_MS),
        );
    };
    // Sends to each target and downloads what it printed (#17), or saves
    // it to `to` (#21).
    let save_from = move |n: Naming, pattern: String, to: Option<Destination>| {
        let plan = terms.bench.with_untracked(|b| {
            plan_send(b, target.get_untracked(), &|t| {
                terms.has_session(t.0 as u32)
            })
        });
        let batch = std::rc::Rc::new(std::cell::RefCell::new(Batch {
            place: to.as_ref().map(|d| d.name.clone()),
            ..Batch::default()
        }));
        let mut started = 0;
        // The run history (#108): each tab's host is done when its output is.
        let ids: Vec<u32> = plan.send_to.iter().map(|t| t.0 as u32).collect();
        let runs = std::rc::Rc::new(std::cell::RefCell::new(snippet_entries(
            ctx,
            terms,
            &ids,
            &n.name,
            n.id,
            "Typed into the terminal, output saved",
        )));
        for t in &plan.send_to {
            let id = t.0 as u32;
            let tab_runs = runs.clone();
            let mut vars = name_vars(ctx, terms, id);
            vars.job = n.name.clone();
            vars.file = OUTPUT_FILE.into();
            let (batch, pattern, to) = (batch.clone(), pattern.clone(), to.clone());
            let done = move |o: opnterm_web_core::capture::Outcome| {
                let cut = o.ending != opnterm_web_core::capture::Ending::Prompt;
                tab_done(ctx, &tab_runs, id, Some((&o.text, cut)));
                let Some(d) = to.clone() else {
                    let r = expand(&pattern, &vars)
                        .map(|p| download_name(&p))
                        .and_then(|f| opnterm_web_core::transfer::save_bytes(&f, o.text.as_bytes()))
                        .map(|()| true);
                    if let Some(note) = tally(&batch, &vars.host, r, cut) {
                        say(note);
                    }
                    return;
                };
                let (batch, vars) = (batch.clone(), vars.clone());
                leptos::task::spawn_local(async move {
                    let host = vars.host.clone();
                    let file = DestFile {
                        vars,
                        bytes: o.text.into_bytes(),
                    };
                    let r = crate::destinations::save_to(ctx, &d, std::slice::from_ref(&file))
                        .await
                        .and_then(|mut v| v.pop().unwrap_or(Err("Nothing was saved.".into())))
                        .map(|s| matches!(s, Saved::Written { .. }));
                    if let Some(note) = tally(&batch, &host, r, cut) {
                        say(note);
                    }
                });
            };
            if terms.start_capture(id, &n.text, done) {
                started += 1;
            } else {
                tab_done(ctx, &runs, id, None);
            }
        }
        if started == 0 {
            say("No connected terminal to send to, or it is still saving.".into());
            return;
        }
        batch.borrow_mut().left += started;
        say(if started == 1 {
            "Saving the output\u{2026}".to_string()
        } else {
            format!("Saving the output of {started} tabs\u{2026}")
        });
    };
    let deliver = move |name: String, text: String, snippet: SnippetId, save: bool| {
        if save {
            let id = snippet;
            pattern.set(saved_pattern(id));
            dest.set(saved_dest(id));
            naming.set(Some(Naming { id, name, text }));
            return;
        }
        let plan = terms.bench.with_untracked(|b| {
            plan_send(b, target.get_untracked(), &|t| {
                terms.has_session(t.0 as u32)
            })
        });
        if plan.send_to.is_empty() {
            say(match target.get_untracked() {
                SendTarget::ThisTab => "This pane is not a connected terminal.".into(),
                _ => "No connected terminal to send to.".into(),
            });
            return;
        }
        let bytes = to_wire(&text);
        let count = plan.send_to.len();
        let needs_confirm = plan.needs_confirm;
        let question = format!("Send \u{201c}{name}\u{201d} to {count} tabs?");
        let ids: Vec<u32> = plan.send_to.iter().map(|t| t.0 as u32).collect();
        let held_text = text.clone();
        let held_name = name.clone();
        let send_now = move || {
            let sent: Vec<u32> = plan
                .send_to
                .iter()
                .map(|t| t.0 as u32)
                .filter(|t| terms.send_to(*t, &bytes))
                .collect();
            // The run history (#108): typed, so no exit code.
            let now = opnterm_web_core::browser::unix_ms();
            let typed = "Typed into the terminal";
            for (mut e, _) in snippet_entries(ctx, terms, &sent, &name, snippet, typed) {
                for t in &mut e.targets {
                    t.done(now);
                }
                e.finish_if_over(now);
                crate::run_book::log(ctx, e);
            }
            say(send_summary(sent.len(), plan.skipped_disconnected));
        };
        let go = move || {
            when_approved(
                ctx, terms, &ids, &held_name, &held_text, snippet, say, send_now,
            )
        };
        if needs_confirm {
            let q = Ask::new(&question, SENDS_TO_EACH, "Send", false);
            crate::modal::ask_then(q, go);
        } else {
            go();
        }
    };
    let send = move |s: Snippet, save: bool| {
        let vars = placeholders(&s.body);
        if vars.is_empty() {
            if let Ok(text) = render(&s.body, &BTreeMap::new()) {
                deliver(s.name, text, s.id, save);
            }
            return;
        }
        values.set(vars.iter().map(|v| (v.clone(), String::new())).collect());
        asking.set(Some((s, vars, save)));
    };
    // "Send and save output..." from a snippet's menu.
    Effect::new(move || {
        let Some(id) = terms.save_snippet.get() else {
            return;
        };
        terms.save_snippet.set(None);
        tab.set(PanelTab::Snippets);
        query.set(String::new());
        if let Some(s) = all_snippets().into_iter().find(|s| s.id == id) {
            send(s, true);
        }
    });
    let segment = move |t: SendTarget, label: &'static str| {
        let text = move || match t {
            SendTarget::Shared => format!("{label} ({})", shared()),
            _ => label.to_string(),
        };
        view! {
            <button
                type="button"
                class="segment"
                class:current=move || target.get() == t
                role="radio"
                aria-checked=move || (target.get() == t).to_string()
                disabled=move || t == SendTarget::Shared && shared() == 0
                on:click=move |_| target.set(t)
            >
                {text}
            </button>
        }
    };

    view! {
        <aside class="snippets" class:over=move || panel.over.get() aria-label=TITLE>
            <div class="snippets-head">
                <span class="section-head">{TITLE}</span>
                <span class="spacer"></span>
                <Show when=move || tab.get() == PanelTab::Snippets>
                    <button
                        type="button"
                        class="icon-btn new-snippet"
                        title="New snippet"
                        aria-label="New snippet"
                        on:click=move |_| {
                            if let Some((ws, _, _)) = context() {
                                ctx.workspace.set(Some(ws));
                            }
                            ctx.open(Dialog::Snippet(None));
                        }
                    >
                        "+"
                    </button>
                </Show>
                <button
                    type="button"
                    class="icon-btn commands-pin"
                    class:on=move || !panel.over.get()
                    title=move || if panel.over.get() {
                        "Keep it beside the terminal"
                    } else {
                        "Let it slide over the terminal instead of taking room from it"
                    }
                    aria-label="Keep beside the terminal"
                    aria-pressed=move || (!panel.over.get()).to_string()
                    on:click=move |_| panel.toggle_over()
                >
                    <span class="mask-ico i-pin" aria-hidden="true"></span>
                </button>
                <button
                    type="button"
                    class="icon-btn commands-close"
                    title="Close the panel"
                    aria-label="Close the panel"
                    on:click=move |_| terms.show_commands(false)
                >
                    "\u{bb}"
                </button>
            </div>
            <div class="segments panel-tabs" role="tablist" aria-label=TITLE>
                {PanelTab::ALL
                    .into_iter()
                    .map(|t| {
                        let id = match t {
                            PanelTab::Snippets => "panel-snippets",
                            PanelTab::Scripts => "panel-scripts",
                            PanelTab::History => "panel-history",
                        };
                        view! {
                            <button
                                type="button"
                                class="segment"
                                id=id
                                role="tab"
                                class:current=move || tab.get() == t
                                aria-selected=move || (tab.get() == t).to_string()
                                on:click=move |_| tab.set(t)
                            >
                                {move || tab_label(t)}
                            </button>
                        }
                    })
                    .collect_view()}
            </div>
            <input
                type="search"
                class="commands-search"
                placeholder=move || tab.get().search_hint()
                aria-label=move || tab.get().search_hint()
                autocomplete="off"
                spellcheck="false"
                prop:value=move || query.get()
                on:input=move |ev| query.set(event_target_value(&ev))
            />
            <Show when=move || tab.get() == PanelTab::History>
                <crate::history::HistoryPanel />
            </Show>
            <Show when=move || tab.get() == PanelTab::Scripts>
                <ul class="cards">
                    <For
                        each=move || {
                            let runs = crate::runs::all_runs();
                            let now = opnterm_web_core::browser::unix_ms();
                            scripts()
                                .into_iter()
                                .map(|s| {
                                    let line = script_line(&s, &last_runs(&runs, s.id), |t| {
                                        opnterm_web_core::approvals::ago_text(now, t)
                                    });
                                    let here = runs_here(&s);
                                    (s, line, here)
                                })
                                .collect::<Vec<_>>()
                        }
                        key=|(s, line, here)| (s.id, s.name.clone(), line.clone(), *here)
                        children=move |(s, line, here)| {
                            let id = s.id;
                            let label = if here.is_some() { "Run here\u{2026}" } else { "Run\u{2026}" };
                            view! {
                                <li class="snippet script" title=s.description.clone()>
                                    <div class="snippet-text">
                                        <span class="name">{s.name.clone()}</span>
                                        <span class="script-line">{line}</span>
                                    </div>
                                    <button
                                        type="button"
                                        class="secondary snippet-send"
                                        on:click=move |_| {
                                            if let Some((ws, _, _)) = context() {
                                                ctx.workspace.set(Some(ws));
                                            }
                                            crate::runs::open_on(ctx, id, here.into_iter().collect());
                                        }
                                    >
                                        {label}
                                    </button>
                                </li>
                            }
                        }
                    />
                </ul>
                <Show when=move || scripts().is_empty()>
                    <p class="muted small">
                        {move || if searching() {
                            "No script matches."
                        } else {
                            "No scripts yet. Add yours on the Scripts page."
                        }}
                    </p>
                </Show>
                <button
                    type="button"
                    class="link open-scripts"
                    id="snippets-open-scripts"
                    on:click=move |_| {
                        if let Some((ws, _, _)) = context() {
                            ctx.workspace.set(Some(ws));
                        }
                        crate::scripts::open(ctx);
                    }
                >
                    "Open Scripts page"
                </button>
            </Show>
            <div
                class="snippets-main"
                style:display=move || if tab.get() == PanelTab::Snippets { "contents" } else { "none" }
            >
            {move || {
                asking
                    .get()
                    .map(|(s, vars, save)| {
                        let name = s.name.clone();
                        let body = s.body.clone();
                        let id = s.id;
                        view! {
                            <form
                                class="vars"
                                on:submit=move |ev| {
                                    ev.prevent_default();
                                    if let Ok(text) = render(&body, &values.get_untracked()) {
                                        asking.set(None);
                                        deliver(name.clone(), text, id, save);
                                    }
                                }
                            >
                                <strong>{s.name.clone()}</strong>
                                {vars
                                    .into_iter()
                                    .map(|v| {
                                        let (k1, k2) = (v.clone(), v.clone());
                                        view! {
                                            <label>
                                                {v}
                                                <input
                                                    prop:value=move || {
                                                        values.with(|m| m.get(&k1).cloned().unwrap_or_default())
                                                    }
                                                    on:input=move |ev| {
                                                        let val = event_target_value(&ev);
                                                        values.update(|m| {
                                                            m.insert(k2.clone(), val);
                                                        });
                                                    }
                                                />
                                            </label>
                                        }
                                    })
                                    .collect_view()}
                                <div class="actions">
                                    <button type="submit">{move || look.word("send")}</button>
                                    <button type="button" class="secondary" on:click=move |_| asking.set(None)>
                                        "Cancel"
                                    </button>
                                </div>
                            </form>
                        }
                    })
            }}
            {move || {
                naming
                    .get()
                    .map(|n| {
                        let title = n.name.clone();
                        let job = n.name.clone();
                        let picked = move || {
                            let id = dest.get();
                            (!id.is_empty()).then(|| crate::destinations::find(ctx, &id)).flatten()
                        };
                        let example = move || {
                            let id = terms.active.get().unwrap_or_default();
                            let mut vars = name_vars(ctx, terms, id);
                            vars.job = job.clone();
                            vars.file = OUTPUT_FILE.into();
                            match picked() {
                                Some(d) => match expand(&d.pattern, &vars) {
                                    Ok(p) => format!(
                                        "Saved to {} as {}. {}.",
                                        d.name,
                                        p.join("/"),
                                        d.keep.label()
                                    ),
                                    Err(e) => e,
                                },
                                None => match expand(&pattern.get(), &vars) {
                                    Ok(p) => format!("For example: {}", download_name(&p)),
                                    Err(e) => e,
                                },
                            }
                        };
                        let options = move || {
                            let ws = context().map(|c| c.0);
                            ws.and_then(|ws| {
                                ctx.with_workspace(ws, crate::destinations::choices)
                            })
                            .unwrap_or_default()
                        };
                        view! {
                            <form
                                class="vars save-output"
                                on:submit=move |ev| {
                                    ev.prevent_default();
                                    let p = pattern.get_untracked().trim().to_string();
                                    let to = dest.get_untracked();
                                    let d = (!to.is_empty())
                                        .then(|| crate::destinations::find(ctx, &to))
                                        .flatten();
                                    match &d {
                                        // The example line shows what is wrong.
                                        None if expand(&p, &name_vars(ctx, terms, 0)).is_err() => return,
                                        None => remember_pattern(n.id, &p),
                                        Some(d) if !crate::destinations::page_saves(d) => return,
                                        Some(_) => {}
                                    }
                                    remember_dest(n.id, &to);
                                    naming.set(None);
                                    let ids: Vec<u32> = terms.bench.with_untracked(|b| {
                                        plan_send(b, target.get_untracked(), &|t| terms.has_session(t.0 as u32))
                                    })
                                    .send_to
                                    .iter()
                                    .map(|t| t.0 as u32)
                                    .collect();
                                    let held = n.clone();
                                    when_approved(ctx, terms, &ids, &n.name, &n.text, n.id, say, move || {
                                        save_from(held, p, d)
                                    });
                                }
                            >
                                <strong>{format!("Save the output of {title}")}</strong>
                                <label>
                                    "Save to"
                                    <select
                                        id="save-output-dest"
                                        prop:value=move || dest.get()
                                        on:change=move |ev| dest.set(event_target_value(&ev))
                                    >
                                        <option value="" selected=move || dest.get().is_empty()>"A download"</option>
                                        {move || {
                                            options()
                                                .into_iter()
                                                .map(|(id, label, ok)| {
                                                    let selected = id == dest.get_untracked();
                                                    view! {
                                                        <option value=id selected=selected disabled=!ok>{label}</option>
                                                    }
                                                })
                                                .collect_view()
                                        }}
                                    </select>
                                </label>
                                <Show when=move || dest.get().is_empty()>
                                    <label>
                                        "File name"
                                        <input
                                            id="save-output-pattern"
                                            prop:value=move || pattern.get()
                                            on:input=move |ev| pattern.set(event_target_value(&ev))
                                        />
                                    </label>
                                    <p class="caption">
                                        "{host}, {folder}, {date} and {time}. Saved as a download."
                                    </p>
                                </Show>
                                <p class="caption">{example}</p>
                                <div class="actions">
                                    <button type="submit">"Send and save"</button>
                                    <button type="button" class="secondary" on:click=move |_| naming.set(None)>
                                        "Cancel"
                                    </button>
                                </div>
                            </form>
                        }
                    })
            }}
            <ul class="cards">
                <For
                    each=rows
                    key=Row::key
                    children=move |row| {
                        let (s, pinned) = match row {
                            Row::Folder(name, count, open) => {
                                let key = name.to_lowercase();
                                return view! {
                                    <li class="snippet-folder">
                                        <button
                                            type="button"
                                            class="link"
                                            aria-expanded=open.to_string()
                                            on:click=move |_| {
                                                closed.update(|c| {
                                                    if let Some(i) = c.iter().position(|k| *k == key) {
                                                        c.remove(i);
                                                    } else {
                                                        c.push(key.clone());
                                                    }
                                                })
                                            }
                                        >
                                            {if open { "\u{25be} " } else { "\u{25b8} " }}
                                            {name}
                                            <span class="count">{count}</span>
                                        </button>
                                    </li>
                                }
                                .into_any();
                            }
                            Row::Pinned => {
                                return view! { <li class="snippet-folder pinned">"Pinned"</li> }.into_any();
                            }
                            Row::Card(s, pinned) => (s, pinned),
                        };
                        // One line; the whole text on hover when there is more.
                        let body = s.body.trim();
                        let tip = (body.lines().count() > 1).then(|| body.to_string());
                        let one = s.clone();
                        let saves = s.save_output;
                        let target = Target::Snippet(s.workspace, s.id);
                        let menu_at = move |x: f64, y: f64| {
                            ctx.workspace.set(Some(s.workspace));
                            ctx.menu.set(Some(Menu { target, x, y, up: false }));
                        };
                        view! {
                            <li
                                class="snippet"
                                on:contextmenu=move |ev: web_sys::MouseEvent| {
                                    ev.prevent_default();
                                    menu_at(f64::from(ev.client_x()), f64::from(ev.client_y()));
                                }
                            >
                                <div class="snippet-text" title=tip>
                                    <span class="name">
                                        {pinned.then(|| view! {
                                            <span class="snippet-star" title="Pinned">"\u{2605}"</span>
                                        })}
                                        {s.name.clone()}
                                    </span>
                                    <span class="snippet-line">{snippet_line(&s)}</span>
                                </div>
                                <button
                                    type="button"
                                    class="icon-btn snippet-menu"
                                    title="Pin, edit or delete"
                                    aria-label="Snippet menu"
                                    aria-haspopup="menu"
                                    on:click=move |ev: web_sys::MouseEvent| {
                                        ev.stop_propagation();
                                        menu_at(f64::from(ev.client_x()), f64::from(ev.client_y()));
                                    }
                                >
                                    "\u{22ef}"
                                </button>
                                <button
                                    type="button"
                                    class="secondary snippet-send"
                                    on:click=move |_| send(one.clone(), saves)
                                >
                                    {move || if saves { "Save output".to_string() } else { look.word("send").to_string() }}
                                </button>
                            </li>
                        }
                        .into_any()
                    }
                />
            </ul>
            <Show when=move || shown().is_empty()>
                <p class="muted small">
                    {move || {
                        if context().is_none() {
                            "Open a session to send snippets."
                        } else if searching() {
                            "No snippet matches."
                        } else {
                            "No snippets yet. Click + to save a command you send often."
                        }
                    }}
                </p>
            </Show>
            <Show when=move || { hidden() > 0 || show_all.get() }>
                <button type="button" class="link show-all" on:click=move |_| show_all.update(|a| *a = !*a)>
                    {move || {
                        if show_all.get() {
                            "Show only this device\u{2019}s".to_string()
                        } else {
                            format!("Show all ({} for other devices or hosts)", hidden())
                        }
                    }}
                </button>
            </Show>
            <Show when=several>
                <div class="send-foot">
                    <span class="caption">"Send to"</span>
                    <div
                        class="segments send-to"
                        role="radiogroup"
                        aria-label="Send to"
                        title="This pane, the panes of the shared keyboard, or every terminal tab"
                    >
                        {segment(SendTarget::ThisTab, "This pane")}
                        {segment(SendTarget::Shared, "Shared")}
                        {segment(SendTarget::All, "All")}
                    </div>
                </div>
            </Show>
            </div>
            <Show when=move || toast.get().is_some()>
                <p class="note snippets-toast" role="status">{move || toast.get().map(|t| t.1)}</p>
            </Show>
        </aside>
    }
}

/// A line of the snippet list: a folder's heading (name, how many, open)
/// the pinned ones' heading, or a snippet.
#[derive(Clone)]
enum Row {
    Pinned,
    Folder(String, usize, bool),
    /// With whether it is pinned.
    Card(Snippet, bool),
}

impl Row {
    fn key(&self) -> (Option<SnippetId>, String, String, bool, String) {
        match self {
            Row::Pinned => (None, String::new(), String::new(), true, String::new()),
            Row::Folder(name, count, open) => {
                (None, name.clone(), count.to_string(), *open, String::new())
            }
            Row::Card(s, pinned) => (
                Some(s.id),
                s.name.clone(),
                s.body.clone(),
                s.save_output,
                format!("{pinned} {}", s.folder),
            ),
        }
    }
}

/// The note when a "Send and save output" is done.
fn save_summary(b: &Batch) -> String {
    let mut note = match (b.saved, &b.place) {
        (0, _) => String::new(),
        (1, None) => "Saved the output as a download.".to_string(),
        (n, None) => format!("Saved {n} outputs as downloads."),
        (1, Some(d)) => format!("Saved the output to {d}."),
        (n, Some(d)) => format!("Saved {n} outputs to {d}."),
    };
    match b.unchanged {
        0 => {}
        1 => note.push_str(" 1 was the same as the last copy, so not saved again."),
        n => note.push_str(&format!(
            " {n} were the same as the last copy, so not saved again."
        )),
    }
    if b.no_prompt > 0 {
        note.push_str(&format!(
            " {} did not show the prompt again, so may be cut short.",
            b.no_prompt
        ));
    }
    if !b.failed.is_empty() {
        note.push_str(&format!(" Could not save: {}.", b.failed.join("; ")));
    }
    note.trim().to_string()
}

/// Tab `id`'s part of a saved snippet run ended (#108): with its output
/// and whether it may be cut short, or (`None`) not started. The entry is
/// kept once every tab is over.
fn tab_done(
    ctx: Ctx,
    runs: &std::rc::Rc<std::cell::RefCell<Vec<SnippetRun>>>,
    id: u32,
    output: Option<(&str, bool)>,
) {
    let now = opnterm_web_core::browser::unix_ms();
    let mut finished = None;
    {
        let mut runs = runs.borrow_mut();
        for (e, places) in runs.iter_mut() {
            let Some((_, i)) = places.iter().find(|(t, _)| *t == id) else {
                continue;
            };
            let t = &mut e.targets[*i];
            match output {
                Some((text, cut)) => {
                    t.append(text);
                    if cut {
                        t.error = Some(
                            "The prompt did not come back: the output may be cut short.".into(),
                        );
                    }
                    t.done(now);
                }
                None => t.fail(
                    "It is still saving the last output, or has disconnected.",
                    now,
                ),
            }
            e.finish_if_over(now);
            if e.ended_ms.is_some() {
                finished = Some(e.clone());
            }
        }
    }
    if let Some(e) = finished {
        crate::run_book::log(ctx, e);
    }
}
