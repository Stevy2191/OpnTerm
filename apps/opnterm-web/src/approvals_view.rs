// SPDX-License-Identifier: GPL-3.0-or-later
//! Approvals (#110) on the Server page: requests waiting for this person,
//! their own and the recent ones, and the rules with their editor; the
//! "Waiting for approval" bar of an action of this page.

use std::collections::HashSet;

use leptos::prelude::*;
use opnterm_web_core::approvals::{
    EMPTY_TEXT, RECENT, UNREADABLE_TEXT, WAITS, ago_text, blank_rule, expires_text, key_text,
    moved, rule_summary,
};
use opnterm_web_core::browser;
use opnterm_web_core::core::approvals::Details;
use opnterm_web_core::proto::approvals::{
    ActionKind, Approvers, MAX_COUNT, Person, Request, Rule, RuleList, Scope, check_rule,
};
use opnterm_web_core::sync::approvals as sa;
use uuid::Uuid;

use crate::app::{Ctx, client};
use crate::approvals::{
    cancel_mine, cancel_wait, inbox, me, opened, rules, rules_changed, supported, title_of, vote,
    waits,
};
use crate::modal::{Ask, ask_then};

fn is_admin(ctx: Ctx) -> bool {
    ctx.account
        .with_value(|a| a.as_ref().is_some_and(|a| a.user().is_admin))
}

fn shared(ctx: Ctx) -> Option<opnterm_web_core::sync::SharedSession> {
    ctx.account.with_value(|a| a.as_ref().map(|a| a.shared()))
}

/// The Approvals part of the Server page.
#[component]
pub(crate) fn ApprovalsSection() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    crate::approvals::kick(ctx);
    let supported = RwSignal::from(supported());
    view! {
        <Show when=move || supported.get()>
            <Requests />
            <Rules />
            <Keys />
        </Show>
    }
}

#[component]
fn Requests() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let inbox = RwSignal::from(inbox());
    let opened = RwSignal::from(opened());
    // Requests whose full text is shown, and those a vote is going for.
    let expanded: RwSignal<HashSet<Uuid>> = RwSignal::new(HashSet::new());
    let voting: RwSignal<HashSet<Uuid>> = RwSignal::new(HashSet::new());
    let note: RwSignal<Option<(String, bool)>> = RwSignal::new(None);
    let all = move || inbox.with(|i| i.requests.clone());
    let user = move || me(ctx).unwrap_or_default();
    let waiting = move || {
        all()
            .into_iter()
            .filter(|r| r.can_vote && !r.state.over())
            .collect::<Vec<_>>()
    };
    let mine = move || {
        let u = user();
        all()
            .into_iter()
            // One that waits for this person's vote too shows once, above.
            .filter(|r| r.asked_by == u && !r.state.over() && !r.can_vote)
            .collect::<Vec<_>>()
    };
    let recent = move || {
        all()
            .into_iter()
            .filter(|r| r.state.over())
            .take(RECENT)
            .collect::<Vec<_>>()
    };
    let heading = move || match waiting().len() {
        0 => "Approvals".to_string(),
        n => format!("Approvals ({n})"),
    };
    let card = move |r: Request, votable: bool| {
        let id = r.id;
        let d: Option<Details> = opened.with(|o| o.get(&id).cloned().flatten());
        let unreadable = opened.with(|o| matches!(o.get(&id), Some(None)));
        let title = title_of(ctx, &r);
        let now = browser::unix_ms();
        let yes = r.votes.iter().filter(|v| v.yes).count();
        let meta = format!(
            "{} \u{b7} asked by {} from {} \u{b7} {} \u{b7} rule {}",
            r.kind.short(),
            r.asked_email,
            r.asked_from,
            ago_text(now, r.asked_at),
            r.rule_name
        );
        let state = if r.state.over() {
            r.state.label().to_string()
        } else {
            format!(
                "{} \u{b7} {yes} of {} approval{} \u{b7} expires {}",
                r.state.label(),
                r.count,
                if r.count == 1 { "" } else { "s" },
                expires_text(now, r.expires_at)
            )
        };
        let votes = r
            .votes
            .iter()
            .map(|v| {
                let what = if v.yes { "Approved" } else { "Denied" };
                let reason = v
                    .reason
                    .as_deref()
                    .filter(|r| !r.is_empty())
                    .map(|r| format!(": {r}"))
                    .unwrap_or_default();
                view! { <li>{format!("{what} by {} ({}){reason}", v.email, v.from)}</li> }
            })
            .collect_view();
        let text = d.as_ref().and_then(|d| d.text.clone());
        let commands = text.map(|t| {
            view! {
                <button
                    type="button"
                    class="ghost small approval-show"
                    on:click=move |_| expanded.update(|e| {
                        if !e.remove(&id) {
                            e.insert(id);
                        }
                    })
                >
                    {move || if expanded.with(|e| e.contains(&id)) { "Hide the commands" } else { "Show the commands" }}
                </button>
                <Show when=move || expanded.with(|e| e.contains(&id))>
                    <pre class="approval-text">{t.clone()}</pre>
                </Show>
            }
        });
        let mine_open = r.asked_by == user() && !r.state.over();
        let reason = RwSignal::new(String::new());
        let send = move |yes: bool| {
            voting.update(|v| {
                v.insert(id);
            });
            note.set(None);
            let why = reason.get_untracked();
            leptos::task::spawn_local(async move {
                let r = vote(ctx, id, yes, why).await;
                voting.update(|v| {
                    v.remove(&id);
                });
                match r {
                    Ok(()) => note.set(Some((
                        if yes { "Approved." } else { "Denied." }.to_string(),
                        false,
                    ))),
                    Err(e) => note.set(Some((e, true))),
                }
            });
        };
        let busy = move || voting.with(|v| v.contains(&id));
        view! {
            <li class="approval" data-state=format!("{:?}", r.state).to_lowercase() data-id=id.to_string()>
                <div class="approval-title">{title}</div>
                <div class="approval-meta">{meta}</div>
                <div class="approval-meta">{state}</div>
                <ul class="approval-votes">{votes}</ul>
                {unreadable.then(|| view! { <p class="muted small approval-unreadable">{UNREADABLE_TEXT}</p> })}
                {commands}
                {votable.then(|| view! {
                    <div class="approval-vote">
                        <input
                            type="text"
                            class="approval-reason"
                            placeholder="Reason (optional)"
                            maxlength="300"
                            prop:value=move || reason.get()
                            on:input=move |ev| reason.set(event_target_value(&ev))
                        />
                        <button
                            type="button"
                            class="approval-approve"
                            disabled=move || busy() || unreadable
                            on:click=move |_| send(true)
                        >
                            "Approve"
                        </button>
                        <button
                            type="button"
                            class="secondary approval-deny"
                            disabled=busy
                            on:click=move |_| send(false)
                        >
                            "Deny"
                        </button>
                    </div>
                })}
                {mine_open.then(|| view! {
                    <div class="approval-vote">
                        <button
                            type="button"
                            class="secondary approval-cancel"
                            on:click=move |_| cancel_mine(ctx, id)
                        >
                            "Cancel"
                        </button>
                    </div>
                })}
            </li>
        }
        .into_any()
    };
    view! {
        <section class="approvals" id="approvals">
            <h2>{heading}</h2>
            {move || (waiting().is_empty() && mine().is_empty())
                .then(|| view! { <p class="muted" id="approvals-empty">{EMPTY_TEXT}</p> })}
            {move || {
                let w = waiting();
                (!w.is_empty()).then(|| view! {
                    <h3 class="settings-sub">"Waiting for you"</h3>
                    <ul class="approval-list" id="approvals-waiting">
                        {w.into_iter().map(|r| card(r, true)).collect_view()}
                    </ul>
                })
            }}
            {move || {
                let m = mine();
                (!m.is_empty()).then(|| view! {
                    <h3 class="settings-sub">"Mine"</h3>
                    <ul class="approval-list" id="approvals-mine">
                        {m.into_iter().map(|r| card(r, false)).collect_view()}
                    </ul>
                })
            }}
            {move || {
                let list = recent();
                (!list.is_empty()).then(|| {
                    let now = browser::unix_ms();
                    view! {
                        <h3 class="settings-sub">"Recent"</h3>
                        <ul class="approval-recent" id="approvals-recent">
                            {list.into_iter().map(|r| {
                                let line = format!(
                                    "{} \u{b7} {} \u{b7} asked by {} {}",
                                    r.state.label(),
                                    title_of(ctx, &r),
                                    r.asked_email,
                                    ago_text(now, r.asked_at)
                                );
                                view! { <li class="small" data-state=format!("{:?}", r.state).to_lowercase()>{line}</li> }
                            }).collect_view()}
                        </ul>
                    }
                })
            }}
            {move || note.get().map(|(t, bad)| view! {
                <p class=if bad { "error" } else { "muted small" } role="status">{t}</p>
            })}
        </section>
    }
}

/// A rule being added or changed.
#[derive(Clone, Debug, PartialEq)]
struct Draft {
    rule: Rule,
    new: bool,
    error: Option<String>,
    saving: bool,
}

#[component]
fn Rules() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let rules = RwSignal::from(rules());
    let draft: RwSignal<Option<Draft>> = RwSignal::new(None);
    let people: RwSignal<Option<Vec<Person>>> = RwSignal::new(None);
    let note: RwSignal<Option<String>> = RwSignal::new(None);
    let admin = is_admin(ctx);
    let user = move || me(ctx).unwrap_or_default();
    let name_of = move |id: Uuid| {
        people
            .with_untracked(|p| {
                p.as_ref()
                    .and_then(|p| p.iter().find(|x| x.id == id).map(|x| x.email.clone()))
            })
            .unwrap_or_else(|| "a chosen person".into())
    };
    let load_people = move || {
        if !admin || people.with_untracked(Option::is_some) {
            return;
        }
        let Some(sh) = shared(ctx) else { return };
        leptos::task::spawn_local(async move {
            if let Ok(p) = sa::people(&client(), &sh).await {
                people.set(Some(p.people));
            }
        });
    };
    load_people();
    let list_of = move |server: bool| {
        rules.with(|r| {
            r.as_ref()
                .map(|r| {
                    r.rules
                        .iter()
                        .filter(|x| x.is_server() == server)
                        .cloned()
                        .collect::<Vec<_>>()
                })
                .unwrap_or_default()
        })
    };
    let fail = move |e: String| note.set(Some(e));
    let save_rule = move |rule: Rule, then: Box<dyn FnOnce(Result<Rule, String>)>| {
        let Some(sh) = shared(ctx) else { return };
        leptos::task::spawn_local(async move {
            let r = sa::save_rule(&client(), &sh, &rule)
                .await
                .map_err(|e| e.user_message());
            if let Ok(saved) = &r {
                let mut list: RuleList = rules.get_untracked().unwrap_or_default();
                match list.rules.iter_mut().find(|x| x.id == saved.id) {
                    Some(x) => *x = saved.clone(),
                    None => list.rules.push(saved.clone()),
                }
                rules_changed(ctx, list);
            }
            then(r);
        });
    };
    let toggle_on = move |mut rule: Rule| {
        rule.on = !rule.on;
        save_rule(
            rule,
            Box::new(move |r| {
                if let Err(e) = r {
                    fail(e);
                }
            }),
        );
    };
    let delete = move |rule: Rule| {
        let q = Ask::new(
            &format!("Delete the rule \u{201c}{}\u{201d}?", rule.name),
            "Actions it holds run without approval from now on. Requests waiting under it \
             stay as they are.",
            "Delete",
            true,
        );
        let id = rule.id;
        ask_then(q, move || {
            let Some(sh) = shared(ctx) else { return };
            leptos::task::spawn_local(async move {
                match sa::delete_rule(&client(), &sh, id).await {
                    Ok(()) => {
                        let mut list = rules.get_untracked().unwrap_or_default();
                        list.rules.retain(|x| x.id != id);
                        rules_changed(ctx, list);
                    }
                    Err(e) => fail(e.user_message()),
                }
            });
        });
    };
    let reorder = move |server: bool, i: usize, step: i32| {
        let ids: Vec<Uuid> = list_of(server).iter().map(|r| r.id).collect();
        let Some(new) = moved(&ids, i, step) else {
            return;
        };
        let Some(sh) = shared(ctx) else { return };
        // Shown in the new order at once.
        let mut list = rules.get_untracked().unwrap_or_default();
        let (mut mine, rest): (Vec<Rule>, Vec<Rule>) =
            list.rules.drain(..).partition(|r| r.is_server() == server);
        mine.sort_by_key(|r| new.iter().position(|x| *x == r.id));
        list.rules = if server {
            mine.into_iter().chain(rest).collect()
        } else {
            rest.into_iter().chain(mine).collect()
        };
        rules_changed(ctx, list);
        leptos::task::spawn_local(async move {
            if let Err(e) = sa::order_rules(&client(), &sh, new).await {
                fail(e.user_message());
            }
        });
    };
    let rule_row = move |rule: Rule, i: usize, n: usize, editable: bool| {
        let summary = rule_summary(&rule, name_of);
        let (r1, r2, r3) = (rule.clone(), rule.clone(), rule.clone());
        let server = rule.is_server();
        let on = rule.on;
        view! {
            <li class="rule-row" data-id=rule.id.to_string()>
                <div class="rule-line">
                    <strong class="rule-name">{rule.name.clone()}</strong>
                    {(!on).then(|| view! { <span class="muted small">" (off)"</span> })}
                </div>
                <div class="muted small rule-summary">{summary}</div>
                {editable.then(|| view! {
                    <div class="rule-actions">
                        <label class="check">
                            <input
                                type="checkbox"
                                class="rule-on"
                                prop:checked=on
                                on:change=move |_| toggle_on(r1.clone())
                            />
                            "On"
                        </label>
                        <button type="button" class="ghost small" disabled={i == 0} on:click=move |_| reorder(server, i, -1)>"Up"</button>
                        <button type="button" class="ghost small" disabled={i + 1 >= n} on:click=move |_| reorder(server, i, 1)>"Down"</button>
                        <button
                            type="button"
                            class="ghost small rule-edit"
                            on:click=move |_| {
                                load_people();
                                draft.set(Some(Draft { rule: r2.clone(), new: false, error: None, saving: false }));
                            }
                        >
                            "Edit"
                        </button>
                        <button type="button" class="ghost small rule-delete" on:click=move |_| delete(r3.clone())>"Delete"</button>
                    </div>
                })}
            </li>
        }
        .into_any()
    };
    let part = move |server: bool| {
        let editable = !server || admin;
        let label = if server { "Server rules" } else { "Your rules" };
        let empty = if server {
            "No server rules."
        } else {
            "No rules of your own."
        };
        let add = if server {
            "Add a server rule"
        } else {
            "Add a rule"
        };
        let id = if server { "rules-server" } else { "rules-mine" };
        view! {
            <h3 class="settings-sub">{label}</h3>
            {move || {
                let list = list_of(server);
                let n = list.len();
                if n == 0 {
                    view! { <p class="muted small">{empty}</p> }.into_any()
                } else {
                    view! {
                        <ul class="rule-list" id=id>
                            {list.into_iter().enumerate().map(|(i, r)| rule_row(r, i, n, editable)).collect_view()}
                        </ul>
                    }
                    .into_any()
                }
            }}
            {editable.then(|| view! {
                <button
                    type="button"
                    class="secondary rule-add"
                    id=format!("{id}-add")
                    on:click=move |_| {
                        load_people();
                        let owner = (!server).then(user);
                        draft.set(Some(Draft { rule: blank_rule(owner), new: true, error: None, saving: false }));
                    }
                >
                    {add}
                </button>
            })}
        }
    };
    view! {
        <section class="approval-rules" id="approval-rules">
            <h2>"Rules"</h2>
            <p class="muted small">
                "A rule holds actions until someone approves them. OpnTerm\u{2019}s apps check the \
                 rules before running anything; the server checks them for what it runs itself. \
                 They guard against mistakes, not against someone using another SSH client."
            </p>
            {move || note.get().map(|t| view! { <p class="error" role="alert">{t}</p> })}
            {part(true)}
            {part(false)}
            {move || draft.get().is_some().then(|| view! {
                <RuleEditor draft=draft people=people save=save_rule />
            })}
        </section>
    }
}

#[component]
fn RuleEditor(
    draft: RwSignal<Option<Draft>>,
    people: RwSignal<Option<Vec<Person>>>,
    save: impl Fn(Rule, Box<dyn FnOnce(Result<Rule, String>)>) + Copy + 'static,
) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let get = move || draft.with(|d| d.as_ref().map(|d| d.rule.clone()));
    let edit = move |f: Box<dyn FnOnce(&mut Rule)>| {
        draft.update(|d| {
            if let Some(d) = d {
                f(&mut d.rule);
                d.error = None;
            }
        })
    };
    let rule = move || get().unwrap_or_else(|| blank_rule(None));
    let server = move || rule().is_server();
    let personal_owner = move || rule().owner;
    let heading = move || {
        draft.with(|d| match d {
            Some(d) if d.new && d.rule.is_server() => "New server rule",
            Some(d) if d.new => "New rule",
            _ => "Change the rule",
        })
    };
    let kind_box = move |k: ActionKind| {
        let id = format!("rule-kind-{}", format!("{k:?}").to_lowercase());
        view! {
            <label class="check">
                <input
                    type="checkbox"
                    id=id
                    prop:checked=move || rule().kinds.contains(&k)
                    on:change=move |_| edit(Box::new(move |r| {
                        if let Some(i) = r.kinds.iter().position(|x| *x == k) {
                            r.kinds.remove(i);
                        } else {
                            r.kinds.push(k);
                        }
                    }))
                />
                {k.label()}
            </label>
        }
    };
    // The current workspace's folders, for a personal rule.
    let folders = move || {
        ctx.workspace_id()
            .and_then(|ws| {
                ctx.with_workspace(ws, |w| {
                    w.folders
                        .iter()
                        .map(|f| (f.id.0, f.name.clone()))
                        .collect::<Vec<_>>()
                })
            })
            .unwrap_or_default()
    };
    let scope_key = move || match rule().scope {
        Scope::All => "all",
        Scope::Tag { .. } => "tag",
        Scope::Folder { .. } => "folder",
        Scope::Workspace { .. } => "workspace",
        Scope::Other => "other",
    };
    let set_scope = move |key: String| {
        let first_folder = folders().first().map(|(id, _)| *id);
        let ws = ctx.workspace_id();
        edit(Box::new(move |r| {
            r.scope = match key.as_str() {
                "tag" => Scope::Tag { tag: String::new() },
                "folder" => match first_folder {
                    Some(f) => Scope::Folder { folder: f },
                    None => Scope::All,
                },
                "workspace" => match ws {
                    Some(w) => Scope::Workspace { workspace: w.0 },
                    None => Scope::All,
                },
                _ => Scope::All,
            }
        }));
    };
    let pick_list = move || people.get().unwrap_or_default();
    let person_box = move |p: Person, which: &'static str| {
        let id = p.id;
        let label = if p.admin {
            format!("{} (admin)", p.email)
        } else {
            p.email.clone()
        };
        let checked = move || {
            let r = rule();
            match which {
                "applies" => r.applies_to.contains(&id),
                _ => r.approvers.people.contains(&id),
            }
        };
        view! {
            <label class="check">
                <input
                    type="checkbox"
                    prop:checked=checked
                    on:change=move |_| edit(Box::new(move |r| {
                        let v = if which == "applies" { &mut r.applies_to } else { &mut r.approvers.people };
                        if let Some(i) = v.iter().position(|x| *x == id) {
                            v.remove(i);
                        } else {
                            v.push(id);
                        }
                    }))
                />
                {label}
            </label>
        }
    };
    let do_save = move |_| {
        let Some(mut r) = get() else { return };
        r.name = r.name.trim().to_string();
        if let Scope::Tag { tag } = &mut r.scope {
            *tag = tag.trim().to_string();
        }
        if let Err(e) = check_rule(&r) {
            draft.update(|d| {
                if let Some(d) = d {
                    d.error = Some(e.to_string());
                }
            });
            return;
        }
        draft.update(|d| {
            if let Some(d) = d {
                d.saving = true;
            }
        });
        save(
            r,
            Box::new(move |res| match res {
                Ok(_) => draft.set(None),
                Err(e) => draft.update(|d| {
                    if let Some(d) = d {
                        d.saving = false;
                        d.error = Some(e);
                    }
                }),
            }),
        );
    };
    let saving = move || draft.with(|d| d.as_ref().is_some_and(|d| d.saving));
    view! {
        <form class="rule-editor" id="rule-editor" on:submit=move |ev| ev.prevent_default()>
            <h3 class="settings-sub">{heading}</h3>
            <label>
                "Name"
                <input
                    type="text"
                    id="rule-name"
                    maxlength="80"
                    prop:value=move || rule().name
                    on:input=move |ev| {
                        let v = event_target_value(&ev);
                        edit(Box::new(move |r| r.name = v));
                    }
                />
            </label>
            <h4>"What it holds"</h4>
            <div class="rule-kinds">{ActionKind::ALL.into_iter().map(kind_box).collect_view()}</div>
            <label class="check">
                <input
                    type="checkbox"
                    id="rule-risky"
                    prop:checked=move || rule().risky_only
                    on:change=move |_| edit(Box::new(|r| r.risky_only = !r.risky_only))
                />
                "Only risky actions (stop, restart, remove, disable)"
            </label>
            <h4>"On which hosts"</h4>
            <select id="rule-scope" prop:value=scope_key on:change=move |ev| set_scope(event_target_value(&ev))>
                <option value="all" selected=move || scope_key() == "all">"All hosts"</option>
                <option value="tag" selected=move || scope_key() == "tag">"With a tag"</option>
                {move || (!server()).then(|| view! {
                    <option value="folder" selected=move || scope_key() == "folder">"In a folder"</option>
                    <option value="workspace" selected=move || scope_key() == "workspace">"In this workspace"</option>
                })}
            </select>
            {move || match rule().scope {
                Scope::Tag { tag } => view! {
                    <input
                        type="text"
                        id="rule-tag"
                        placeholder="Tag"
                        maxlength="64"
                        prop:value=tag
                        on:input=move |ev| {
                            let v = event_target_value(&ev);
                            edit(Box::new(move |r| r.scope = Scope::Tag { tag: v }));
                        }
                    />
                }
                .into_any(),
                Scope::Folder { folder } => view! {
                    <select
                        id="rule-folder"
                        on:change=move |ev| {
                            if let Ok(f) = Uuid::parse_str(&event_target_value(&ev)) {
                                edit(Box::new(move |r| r.scope = Scope::Folder { folder: f }));
                            }
                        }
                    >
                        {folders().into_iter().map(|(id, name)| view! {
                            <option value=id.to_string() selected={id == folder}>{name}</option>
                        }).collect_view()}
                    </select>
                }
                .into_any(),
                _ => ().into_any(),
            }}
            {move || server().then(|| view! {
                <h4>"Who it applies to"</h4>
                <label class="check">
                    <input
                        type="checkbox"
                        id="rule-everyone"
                        prop:checked=move || rule().applies_to.is_empty()
                        on:change=move |_| edit(Box::new(|r| r.applies_to.clear()))
                    />
                    "Everyone"
                </label>
                <div class="rule-people">
                    {move || pick_list().into_iter().map(|p| person_box(p, "applies")).collect_view()}
                </div>
            })}
            <h4>"Who may approve"</h4>
            <label class="check">
                <input
                    type="checkbox"
                    id="rule-admins"
                    prop:checked=move || rule().approvers.admins
                    on:change=move |_| edit(Box::new(|r| r.approvers.admins = !r.approvers.admins))
                />
                "The admins"
            </label>
            {move || match personal_owner() {
                Some(owner) => view! {
                    <label class="check">
                        <input
                            type="checkbox"
                            id="rule-me"
                            prop:checked=move || rule().approvers.people.contains(&owner)
                            on:change=move |_| edit(Box::new(move |r| {
                                if r.approvers.people.contains(&owner) {
                                    r.approvers.people.clear();
                                } else {
                                    r.approvers = Approvers { admins: r.approvers.admins, people: vec![owner] };
                                    r.self_ok = true;
                                    r.other_device = true;
                                }
                            }))
                        />
                        "Me, from another device"
                    </label>
                }
                .into_any(),
                None => view! {
                    <div class="rule-people">
                        {move || pick_list().into_iter().map(|p| person_box(p, "approvers")).collect_view()}
                    </div>
                }
                .into_any(),
            }}
            <label>
                "Approvals needed"
                <input
                    type="number"
                    id="rule-count"
                    min="1"
                    max=MAX_COUNT.to_string()
                    prop:value=move || rule().count.to_string()
                    on:change=move |ev| {
                        if let Ok(n) = event_target_value(&ev).trim().parse::<u8>() {
                            edit(Box::new(move |r| r.count = n));
                        }
                    }
                />
            </label>
            <label class="check">
                <input
                    type="checkbox"
                    id="rule-self"
                    prop:checked=move || rule().self_ok
                    on:change=move |_| edit(Box::new(|r| r.self_ok = !r.self_ok))
                />
                "The person who asked may approve"
            </label>
            <label class="check">
                <input
                    type="checkbox"
                    id="rule-other-device"
                    prop:checked=move || rule().other_device
                    on:change=move |_| edit(Box::new(|r| r.other_device = !r.other_device))
                />
                "Only from another device than the one that asked"
            </label>
            <label>
                "A request waits"
                <select
                    id="rule-wait"
                    on:change=move |ev| {
                        if let Ok(s) = event_target_value(&ev).parse::<i64>() {
                            edit(Box::new(move |r| r.wait_secs = s));
                        }
                    }
                >
                    {WAITS.into_iter().map(|(secs, l)| view! {
                        <option value=secs.to_string() selected=move || rule().wait_secs == secs>{l}</option>
                    }).collect_view()}
                </select>
            </label>
            {move || draft.with(|d| d.as_ref().and_then(|d| d.error.clone())).map(|e| view! {
                <p class="error" role="alert" id="rule-error">{e}</p>
            })}
            <div class="row-actions">
                <button type="button" id="rule-save" disabled=saving on:click=do_save>"Save"</button>
                <button type="button" class="secondary" id="rule-cancel" on:click=move |_| draft.set(None)>"Cancel"</button>
            </div>
        </form>
    }
    .into_any()
}

/// The "Waiting for approval" bar of this page's held actions.
#[component]
pub(crate) fn WaitingBar() -> impl IntoView {
    let waits = RwSignal::from(waits());
    view! {
        <Show when=move || waits.with(|w| !w.is_empty())>
            <div class="approval-wait" id="approval-wait" role="status">
                {move || waits.get().into_iter().map(|w| {
                    let id = w.id;
                    view! {
                        <div class="approval-wait-row">
                            <span>{format!("Waiting for approval: {}", w.title)}</span>
                            <button type="button" class="toast-action" on:click=move |_| cancel_wait(id)>
                                "Cancel"
                            </button>
                        </div>
                    }
                }).collect_view()}
            </div>
        </Show>
    }
}

/// The keys requests are sealed to: this person's own, to compare with
/// others, and the approvers' keys as the server shows them, pinned here.
#[component]
fn Keys() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let mine = RwSignal::from(crate::approvals::my_fingerprint());
    let pins = RwSignal::from(crate::approvals::pins());
    let rules = RwSignal::from(rules());
    let people: RwSignal<Option<Vec<Person>>> = RwSignal::new(None);
    // Read again whenever the rules change.
    Effect::new(move |_| {
        rules.track();
        leptos::task::spawn_local(async move {
            let list = crate::approvals::approver_people(ctx).await;
            let _ = people.try_set(Some(list));
        });
    });
    let trust = move |id: Uuid, email: String, key: [u8; 32], fp: String| {
        let q = Ask::new(
            &format!("Trust the new key of {email}?"),
            &format!(
                "Only if {email} confirms their key is now {fp}. Requests from this browser \
                 are then sealed to it."
            ),
            "Trust the new key",
            true,
        );
        ask_then(q, move || crate::approvals::trust(ctx, id, &email, &key));
    };
    view! {
        <section class="approval-keys">
            <h3 class="settings-sub">"Keys"</h3>
            <p class="muted small">
                "Requests are sealed to these keys. Compare each fingerprint with its owner (in \
                 person or by phone); a key that changes without reason may mean the server was \
                 tampered with."
            </p>
            <div class="key-row" id="my-key">
                <strong>"Your approval key"</strong>
                <div class="mono key-fp">{move || mine.get().unwrap_or_else(|| "\u{2026}".into())}</div>
                <div class="muted small">"Others compare this with what their OpnTerm shows for you."</div>
            </div>
            <ul class="key-list">
                {move || {
                    let known = pins.get();
                    people
                        .get()
                        .unwrap_or_default()
                        .into_iter()
                        .zip(known.view(&people.get().unwrap_or_default()))
                        .map(|(p, k)| {
                            let (text, warn, button) = key_text(&k.state, &k.email, &k.fingerprint);
                            let checked = matches!(k.state, sa::KeyState::Pinned { checked: true });
                            let id = p.id;
                            let email = p.email.clone();
                            let fp = k.fingerprint.clone();
                            let key = k.key;
                            view! {
                                <li class="key-row" data-email=p.email.clone()>
                                    <strong>{p.email.clone()}</strong>
                                    <div class="mono key-fp">{k.fingerprint.clone()}</div>
                                    <div class=if warn { "error small key-state" } else { "muted small key-state" }>{text}</div>
                                    {button.map(|label| view! {
                                        <button
                                            type="button"
                                            class="ghost small key-action"
                                            on:click=move |_| {
                                                if label == "Trust the new key" {
                                                    if let Some(key) = key {
                                                        trust(id, email.clone(), key, fp.clone());
                                                    }
                                                } else {
                                                    crate::approvals::set_checked(ctx, id, !checked);
                                                }
                                            }
                                        >
                                            {label}
                                        </button>
                                    })}
                                </li>
                            }
                        })
                        .collect_view()
                }}
            </ul>
            <Show when=move || people.get().is_some_and(|p| p.is_empty())>
                <p class="muted small">"No one approves your requests yet."</p>
            </Show>
        </section>
    }
    .into_any()
}

/// Admin > Activity: the changes to the approval rules, newest first.
#[component]
pub(crate) fn RuleLog() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let log: RwSignal<Option<Result<Vec<opnterm_web_core::proto::approvals::LogEntry>, String>>> =
        RwSignal::new(None);
    if let Some(sh) = shared(ctx) {
        leptos::task::spawn_local(async move {
            let r = sa::admin_log(&client(), &sh).await;
            log.set(Some(match r {
                Ok(l) => Ok(l.entries),
                Err(e) if sa::not_supported(&e) => return,
                Err(e) => Err(e.user_message()),
            }));
        });
    }
    move || {
        log.get().map(|r| {
            view! {
                <h3 class="settings-sub">"Approval rules"</h3>
                {match r {
                    Err(e) => view! { <p class="error">{e}</p> }.into_any(),
                    Ok(list) if list.is_empty() => view! { <p class="muted small">"None yet."</p> }.into_any(),
                    Ok(list) => view! {
                        <div class="table-wrap">
                            <table class="ftable approvals-log">
                                <thead><tr><th>"When"</th><th>"Account"</th><th>"What"</th><th>"Detail"</th></tr></thead>
                                <tbody>
                                    {list.into_iter().map(|e| view! {
                                        <tr>
                                            <td class="small">{browser::local_time(e.at)}</td>
                                            <td>{e.email}</td>
                                            <td>{e.event}</td>
                                            <td class="small">{e.detail.unwrap_or_default()}</td>
                                        </tr>
                                    }).collect_view()}
                                </tbody>
                            </table>
                        </div>
                    }
                    .into_any(),
                }}
            }
        })
    }
}
