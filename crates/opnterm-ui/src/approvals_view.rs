// SPDX-License-Identifier: GPL-3.0-or-later
//! The Approvals part of the Server tab (#110), one per server account:
//! what waits for this person's vote (Approve or Deny, with an optional
//! reason), their own requests (Cancel while waiting), the recent ones, and
//! the rules: the server's (admins change them) and their own. Admins also
//! see the rule changes.

use std::collections::HashMap;

use gpui::{App, Context, Entity, Render, Window, div, prelude::*, px};
use opnterm_core::approvals::Details;
use opnterm_core::ids::{AccountId, WorkspaceId};
use opnterm_proto::approvals::{
    ActionKind, Approvers, DEFAULT_WAIT, Log, Person, Request, Rule, RuleList, Scope, State,
    check_rule,
};
use opnterm_state::{AppData, ago_text, now_ms};
use opnterm_sync::SyncError;
use opnterm_sync::approvals as sa;
use uuid::Uuid;

use crate::ConfirmDialog;
use crate::approvals::{self, EMPTY_TEXT, UNREADABLE_TEXT};
use crate::modal::ModalLayer;
use crate::server_sessions::{ServerSessions, account_call};
use crate::text_field::TextField;
use crate::theme::Theme;
use crate::widgets::{
    ButtonKind, button, caption, checkbox, disabled, error_text, segment, segments, switch,
};

/// Ended requests listed under Recent.
const RECENT: usize = 20;
/// The waits a rule may pick, in seconds.
const WAITS: [(i64, &str); 5] = [
    (15 * 60, "15 min"),
    (60 * 60, "1 hour"),
    (4 * 60 * 60, "4 hours"),
    (24 * 60 * 60, "1 day"),
    (7 * 24 * 60 * 60, "1 week"),
];

/// A rule being added or changed.
struct Draft {
    rule: Rule,
    new: bool,
    name: Entity<TextField>,
    tag: Entity<TextField>,
    error: Option<String>,
    saving: bool,
}

pub struct ApprovalsView {
    data: Entity<AppData>,
    modals: Entity<ModalLayer>,
    account: AccountId,
    /// A reason field per request waiting for a vote.
    reasons: HashMap<Uuid, Entity<TextField>>,
    /// Requests whose full text is shown.
    expanded: std::collections::HashSet<Uuid>,
    /// Requests a vote is being sent for.
    voting: std::collections::HashSet<Uuid>,
    draft: Option<Draft>,
    /// Everyone on the server (admins, to pick people).
    people: Option<Vec<Person>>,
    asking_people: bool,
    log: Option<Result<Log, String>>,
    asking_log: bool,
    note: Option<(String, bool)>,
    /// The approvers' keys were asked for (Keys).
    keys_asked: bool,
    _sub: gpui::Subscription,
}

/// "in 40 min", "in 3 h", "now".
pub fn expires_text(now_ms: i64, at_ms: i64) -> String {
    let s = (at_ms - now_ms) / 1000;
    match s {
        i64::MIN..=0 => "now".into(),
        1..60 => "in under a minute".into(),
        60..3600 => format!("in {} min", s / 60),
        3600..86_400 => format!("in {} h", s / 3600),
        _ => {
            let d = s / 86_400;
            format!("in {d} day{}", if d == 1 { "" } else { "s" })
        }
    }
}

/// One line about a rule: what it holds, where, and who approves.
pub fn rule_summary(r: &Rule, name: impl Fn(Uuid) -> String) -> String {
    let kinds: Vec<&str> = r.kinds.iter().map(|k| k.short()).collect();
    let mut s = kinds.join(", ");
    if r.risky_only {
        s.push_str(" (risky only)");
    }
    s.push_str(match &r.scope {
        Scope::All => " on all hosts",
        _ => "",
    });
    match &r.scope {
        Scope::Tag { tag } => s.push_str(&format!(" on hosts tagged {tag}")),
        Scope::Folder { .. } => s.push_str(" on hosts in a folder"),
        Scope::Workspace { .. } => s.push_str(" on hosts in a workspace"),
        Scope::Other => s.push_str(" on hosts this app does not know"),
        Scope::All => {}
    }
    let mut who: Vec<String> = Vec::new();
    if r.approvers.admins {
        who.push("the admins".into());
    }
    for p in &r.approvers.people {
        if Some(*p) == r.owner {
            who.push("you, from another device".into());
        } else {
            who.push(name(*p));
        }
    }
    s.push_str(&format!(
        "; {} approval{} from {}",
        r.count,
        if r.count == 1 { "" } else { "s" },
        who.join(" or ")
    ));
    s
}

fn blank_rule(owner: Option<Uuid>) -> Rule {
    Rule {
        id: Uuid::new_v4(),
        name: String::new(),
        on: true,
        order: 0,
        owner,
        kinds: vec![ActionKind::Snippet],
        risky_only: false,
        scope: Scope::All,
        applies_to: vec![],
        approvers: match owner {
            Some(me) => Approvers {
                admins: false,
                people: vec![me],
            },
            None => Approvers {
                admins: true,
                people: vec![],
            },
        },
        count: 1,
        self_ok: owner.is_some(),
        other_device: owner.is_some(),
        wait_secs: DEFAULT_WAIT,
    }
}

fn toggle<T: PartialEq + Copy>(v: &mut Vec<T>, x: T) {
    if let Some(i) = v.iter().position(|y| *y == x) {
        v.remove(i);
    } else {
        v.push(x);
    }
}

fn interrupted<T>() -> Result<T, SyncError> {
    Err(SyncError::Network("interrupted".into()))
}

impl ApprovalsView {
    pub fn new(
        data: Entity<AppData>,
        modals: Entity<ModalLayer>,
        account: AccountId,
        cx: &mut Context<Self>,
    ) -> Self {
        let sub = cx.observe_global::<approvals::Approvals>(|_, cx| cx.notify());
        ApprovalsView {
            data,
            modals,
            account,
            reasons: HashMap::new(),
            expanded: Default::default(),
            voting: Default::default(),
            draft: None,
            people: None,
            asking_people: false,
            log: None,
            asking_log: false,
            note: None,
            keys_asked: false,
            _sub: sub,
        }
    }

    fn me(&self, cx: &App) -> Option<opnterm_proto::UserInfo> {
        ServerSessions::live(self.account, cx).map(|(_, s)| s.user())
    }

    fn host_label(&self, r: &Request, d: Option<&Details>, cx: &App) -> String {
        r.host
            .and_then(|h| {
                approvals::host_name(&self.data, self.account, opnterm_core::ids::HostId(h), cx)
            })
            .or_else(|| d.map(|d| d.host_name.clone()).filter(|n| !n.is_empty()))
            .unwrap_or_else(|| "an unknown host".into())
    }

    fn reason(&mut self, id: Uuid, cx: &mut Context<Self>) -> Entity<TextField> {
        self.reasons
            .entry(id)
            .or_insert_with(|| cx.new(|cx| TextField::new("", cx).placeholder("Reason (optional)")))
            .clone()
    }

    fn vote(&mut self, id: Uuid, yes: bool, cx: &mut Context<Self>) {
        if self.voting.contains(&id) {
            return;
        }
        let reason = self
            .reasons
            .get(&id)
            .map(|f| f.read(cx).text().trim().to_string())
            .filter(|r| !r.is_empty());
        let Some(rx) = account_call(
            &self.data,
            self.account,
            cx,
            move |client, shared| async move { sa::vote(&client, &shared, id, yes, reason).await },
        ) else {
            return;
        };
        self.voting.insert(id);
        self.note = None;
        cx.notify();
        let a = self.account;
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| interrupted());
            let _ = this.update(cx, |v, cx| {
                v.voting.remove(&id);
                match r {
                    Ok(req) => {
                        v.reasons.remove(&id);
                        approvals::took_one(&v.data, a, req, cx);
                    }
                    Err(e) => {
                        v.note = Some((e.user_message(), true));
                        approvals::refresh(&v.data, a, cx);
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn load_people(&mut self, cx: &mut Context<Self>) {
        if self.people.is_some() || self.asking_people {
            return;
        }
        let Some(rx) = account_call(&self.data, self.account, cx, |client, shared| async move {
            sa::people(&client, &shared).await
        }) else {
            return;
        };
        self.asking_people = true;
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| interrupted());
            let _ = this.update(cx, |v, cx| {
                v.asking_people = false;
                v.people = Some(r.map(|p| p.people).unwrap_or_default());
                cx.notify();
            });
        })
        .detach();
    }

    fn load_log(&mut self, cx: &mut Context<Self>) {
        if self.log.is_some() || self.asking_log {
            return;
        }
        let Some(rx) = account_call(&self.data, self.account, cx, |client, shared| async move {
            sa::admin_log(&client, &shared).await
        }) else {
            return;
        };
        self.asking_log = true;
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| interrupted());
            let _ = this.update(cx, |v, cx| {
                v.asking_log = false;
                v.log = Some(r.map_err(|e| e.user_message()));
                cx.notify();
            });
        })
        .detach();
    }

    fn edit(&mut self, rule: Rule, new: bool, cx: &mut Context<Self>) {
        let name = cx.new(|cx| TextField::new(&rule.name, cx).placeholder("Rule name"));
        let tag_text = match &rule.scope {
            Scope::Tag { tag } => tag.clone(),
            _ => String::new(),
        };
        let tag = cx.new(|cx| TextField::new(&tag_text, cx).placeholder("prod"));
        if rule.is_server() {
            self.load_people(cx);
        }
        self.draft = Some(Draft {
            rule,
            new,
            name,
            tag,
            error: None,
            saving: false,
        });
        cx.notify();
    }

    fn draft_mut(&mut self) -> Option<&mut Rule> {
        self.draft.as_mut().map(|d| &mut d.rule)
    }

    fn save_draft(&mut self, cx: &mut Context<Self>) {
        let Some(d) = self.draft.as_mut() else { return };
        if d.saving {
            return;
        }
        let mut rule = d.rule.clone();
        rule.name = d.name.read(cx).text().trim().to_string();
        if let Scope::Tag { .. } = rule.scope {
            rule.scope = Scope::Tag {
                tag: d.tag.read(cx).text().trim().to_string(),
            };
        }
        if let Err(e) = check_rule(&rule) {
            let mut e = e.to_string();
            if let Some(c) = e.get_mut(0..1) {
                c.make_ascii_uppercase();
            }
            d.error = Some(format!("{e}."));
            return cx.notify();
        }
        let Some(rx) = account_call(
            &self.data,
            self.account,
            cx,
            move |client, shared| async move { sa::save_rule(&client, &shared, &rule).await },
        ) else {
            return;
        };
        d.saving = true;
        d.error = None;
        cx.notify();
        let a = self.account;
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| interrupted());
            let _ = this.update(cx, |v, cx| {
                match r {
                    Ok(saved) => {
                        v.draft = None;
                        let mut list = approvals::rules(a, cx).unwrap_or_default();
                        match list.rules.iter().position(|x| x.id == saved.id) {
                            Some(i) => list.rules[i] = saved,
                            None => list.rules.push(saved),
                        }
                        approvals::set_rules(a, list, cx);
                        v.log = None;
                        approvals::refresh(&v.data, a, cx);
                    }
                    Err(e) => {
                        if let Some(d) = v.draft.as_mut() {
                            d.saving = false;
                            d.error = Some(e.user_message());
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn set_on(&mut self, mut rule: Rule, cx: &mut Context<Self>) {
        rule.on = !rule.on;
        let Some(rx) = account_call(
            &self.data,
            self.account,
            cx,
            move |client, shared| async move {
                sa::save_rule(&client, &shared, &rule).await?;
                sa::rules(&client, &shared).await
            },
        ) else {
            return;
        };
        self.after_rules_call(rx, cx);
    }

    fn delete(&mut self, rule: &Rule, cx: &mut Context<Self>) {
        let this = cx.weak_entity();
        let id = rule.id;
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Delete the rule \u{201c}{}\u{201d}?", rule.name),
                "Actions it holds run without approval from now on. Requests waiting under it \
                 stay as they are.",
                "Delete",
                move |cx| {
                    this.update(cx, |v, cx| {
                        let Some(rx) = account_call(
                            &v.data,
                            v.account,
                            cx,
                            move |client, shared| async move {
                                sa::delete_rule(&client, &shared, id).await?;
                                sa::rules(&client, &shared).await
                            },
                        ) else {
                            return;
                        };
                        v.after_rules_call(rx, cx);
                    })
                    .map_err(|_| "The tab is closed.".to_string())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    /// Moves a rule one place up (`-1`) or down among its own kind.
    fn reorder(&mut self, rule: &Rule, step: i64, cx: &mut Context<Self>) {
        let Some(list) = approvals::rules(self.account, cx) else {
            return;
        };
        let mut ids: Vec<Uuid> = list
            .rules
            .iter()
            .filter(|r| r.owner == rule.owner)
            .map(|r| r.id)
            .collect();
        let Some(i) = ids.iter().position(|x| *x == rule.id) else {
            return;
        };
        let j = i as i64 + step;
        if j < 0 || j >= ids.len() as i64 {
            return;
        }
        ids.swap(i, j as usize);
        let Some(rx) = account_call(
            &self.data,
            self.account,
            cx,
            move |client, shared| async move {
                sa::order_rules(&client, &shared, ids).await?;
                sa::rules(&client, &shared).await
            },
        ) else {
            return;
        };
        self.after_rules_call(rx, cx);
    }

    fn after_rules_call<T: Into<Option<RuleList>> + Send + 'static>(
        &mut self,
        rx: async_channel::Receiver<Result<T, SyncError>>,
        cx: &mut Context<Self>,
    ) {
        let a = self.account;
        cx.spawn(async move |this, cx| {
            let r = rx.recv().await.unwrap_or_else(|_| interrupted());
            let _ = this.update(cx, |v, cx| {
                match r {
                    Ok(t) => {
                        if let Some(list) = t.into() {
                            approvals::set_rules(a, list, cx);
                        }
                        v.log = None;
                        // The approvers may have changed: read their keys again.
                        v.keys_asked = false;
                    }
                    Err(e) => v.note = Some((e.user_message(), true)),
                }
                approvals::refresh(&v.data, a, cx);
                cx.notify();
            });
        })
        .detach();
    }

    /// Pins a changed key after the person confirms they compared it.
    fn trust(&mut self, k: &sa::PersonKey, cx: &mut Context<Self>) {
        let Some(key) = k.key else { return };
        let (id, email, fp) = (k.id, k.email.clone(), k.fingerprint.clone());
        let a = self.account;
        let view = cx.new(|cx| {
            ConfirmDialog::new(
                format!("Trust the new key of {email}?"),
                format!(
                    "Only if {email} confirms that OpnTerm shows them {fp}. Requests are \
                     sealed to this key from now on."
                ),
                "Trust",
                move |cx| {
                    approvals::trust_key(a, id, &email, &key, cx);
                    Ok(())
                },
                cx,
            )
        });
        self.modals.update(cx, |m, cx| m.show(view, cx));
    }

    // ----- rendering -----

    /// Keys: this person's own fingerprint, and the approvers' keys of the
    /// rules that apply to them, as pinned on this device.
    fn keys_part(&mut self, theme: &Theme, cx: &mut Context<Self>) -> gpui::Div {
        if !self.keys_asked && approvals::rules(self.account, cx).is_some() {
            self.keys_asked = true;
            approvals::load_keys(&self.data, self.account, cx);
        }
        let mono = |t: String| {
            div()
                .font_family(theme.mono_font.clone())
                .text_size(px(12.0))
                .child(t)
        };
        let mut out = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .pt(px(14.0))
            .child(title("Keys"))
            .child(caption(KEYS_INTRO, theme));
        if let Some(fp) = approvals::my_fingerprint(self.account, cx) {
            out = out.child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.0))
                    .child(
                        div()
                            .font_weight(gpui::FontWeight::SEMIBOLD)
                            .child("Your approval key"),
                    )
                    .child(mono(fp))
                    .child(caption(
                        "Others compare this with what their OpnTerm shows for you.",
                        theme,
                    )),
            );
        }
        for k in approvals::keys(self.account, cx) {
            let mut row = div()
                .flex()
                .flex_col()
                .gap(px(2.0))
                .p(px(8.0))
                .rounded(px(6.0))
                .bg(theme.bg_input)
                .child(
                    div()
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .child(k.email.clone()),
                );
            if !k.fingerprint.is_empty() {
                row = row.child(mono(k.fingerprint.clone()));
            }
            let n = k.id.as_u128() as usize;
            let id = k.id;
            let a = self.account;
            match &k.state {
                sa::KeyState::NoKey => {
                    row = row.child(caption("Has not set up approvals yet", theme));
                }
                sa::KeyState::New => {
                    row = row.child(caption("Not used yet", theme));
                }
                sa::KeyState::Pinned { checked } => {
                    let checked = *checked;
                    let line = div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .child(caption(
                            if checked {
                                "Compared"
                            } else {
                                "Seen on this device"
                            },
                            theme,
                        ))
                        .child(
                            button(
                                ("key-check", n),
                                if checked {
                                    "Unmark"
                                } else {
                                    "Mark as compared"
                                },
                                ButtonKind::Secondary,
                                theme,
                            )
                            .h(px(26.0))
                            .on_click(cx.listener(
                                move |_, _, _, cx| {
                                    approvals::set_key_checked(a, id, !checked, cx);
                                },
                            )),
                        );
                    row = row.child(line);
                }
                sa::KeyState::Changed { pinned } => {
                    row = row.child(error_text(
                        changed_text(pinned, &k.fingerprint, &k.email),
                        theme,
                    ));
                    let kk = k.clone();
                    row = row.child(
                        button(
                            ("key-trust", n),
                            "Trust the new key",
                            ButtonKind::Secondary,
                            theme,
                        )
                        .h(px(26.0))
                        .on_click(cx.listener(move |v, _, _, cx| v.trust(&kk, cx))),
                    );
                }
            }
            out = out.child(row);
        }
        out
    }

    fn request_card(
        &mut self,
        r: &Request,
        d: Option<&Details>,
        voting: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let now = now_ms();
        let title = d
            .map(|d| d.title.clone())
            .unwrap_or_else(|| r.kind.short().to_string());
        let host = self.host_label(r, d, cx);
        let mut card = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .p(px(10.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.border)
            .child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(format!("{title} on {host}")),
            )
            .child(caption(
                format!(
                    "{} \u{b7} asked by {} from {} {} \u{b7} rule {}",
                    r.kind.short(),
                    r.asked_email,
                    r.asked_from,
                    ago_text(now / 1000, r.asked_at / 1000),
                    r.rule_name
                ),
                theme,
            ));
        if r.state == State::Waiting {
            card = card.child(caption(
                format!(
                    "{} of {} approval{} \u{b7} expires {}",
                    r.votes.iter().filter(|v| v.yes).count(),
                    r.count,
                    if r.count == 1 { "" } else { "s" },
                    expires_text(now, r.expires_at)
                ),
                theme,
            ));
        } else {
            card = card.child(caption(r.state.label(), theme));
        }
        for v in &r.votes {
            let what = if v.yes { "Approved" } else { "Denied" };
            let mut line = format!("{what} by {} from {}", v.email, v.from);
            if let Some(reason) = v.reason.as_deref().filter(|x| !x.is_empty()) {
                line.push_str(&format!(": {reason}"));
            }
            card = card.child(caption(line, theme));
        }
        match d {
            None => card = card.child(error_text(UNREADABLE_TEXT, theme)),
            Some(d) => {
                if !d.detail.is_empty() {
                    card = card.child(caption(d.detail.clone(), theme));
                }
                if let Some(text) = d.text.clone() {
                    let id = r.id;
                    let open = self.expanded.contains(&id);
                    card = card.child(
                        button(
                            ("appr-text", id.as_u128() as usize),
                            if open {
                                "Hide the commands"
                            } else {
                                "Show the commands"
                            },
                            ButtonKind::Secondary,
                            theme,
                        )
                        .h(px(26.0))
                        .on_click(cx.listener(move |v, _, _, cx| {
                            if !v.expanded.remove(&id) {
                                v.expanded.insert(id);
                            }
                            cx.notify();
                        })),
                    );
                    if open {
                        card = card.child(
                            div()
                                .p(px(8.0))
                                .rounded(px(6.0))
                                .bg(theme.bg_input)
                                .font_family(theme.mono_font.clone())
                                .text_size(px(12.0))
                                .child(text),
                        );
                    }
                }
            }
        }
        if r.can_vote && r.state == State::Waiting {
            let id = r.id;
            let field = self.reason(id, cx);
            let mut row = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .pt(px(4.0))
                .child(div().flex_1().child(field));
            let approve = button(
                ("appr-yes", id.as_u128() as usize),
                "Approve",
                ButtonKind::Primary,
                theme,
            )
            .h(px(30.0));
            if d.is_some() && !voting {
                row = row
                    .child(approve.on_click(cx.listener(move |v, _, _, cx| v.vote(id, true, cx))));
            } else if d.is_some() {
                row = row.child(disabled(approve));
            }
            let deny = button(
                ("appr-no", id.as_u128() as usize),
                "Deny",
                ButtonKind::Secondary,
                theme,
            )
            .h(px(30.0));
            row = row.child(if voting {
                disabled(deny)
            } else {
                deny.on_click(cx.listener(move |v, _, _, cx| v.vote(id, false, cx)))
            });
            card = card.child(row);
        }
        if (r.from_here || self.me(cx).is_some_and(|u| u.id == r.asked_by))
            && matches!(r.state, State::Waiting | State::Approved)
            && !r.by_server
        {
            let id = r.id;
            card = card.child(
                div().pt(px(4.0)).child(
                    button(
                        ("appr-cancel", id.as_u128() as usize),
                        "Cancel",
                        ButtonKind::Secondary,
                        theme,
                    )
                    .h(px(28.0))
                    .on_click(cx.listener(move |v, _, _, cx| {
                        approvals::cancel_mine(&v.data, v.account, id, cx);
                    })),
                ),
            );
        }
        card
    }

    fn rules_part(
        &mut self,
        me: Uuid,
        admin: bool,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let list = approvals::rules(self.account, cx).unwrap_or_default();
        let admin = admin || list.admin;
        let names: HashMap<Uuid, String> = self
            .people
            .as_ref()
            .map(|p| p.iter().map(|x| (x.id, x.email.clone())).collect())
            .unwrap_or_default();
        let name = |id: Uuid| names.get(&id).cloned().unwrap_or_else(|| "someone".into());
        let mut out = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .pt(px(14.0))
            .child(title("Rules"))
            .child(caption(
                "A rule holds actions until someone approves them. OpnTerm's apps check the \
                 rules before running anything; the server checks them for what it runs \
                 itself. They guard against mistakes, not against someone using another SSH \
                 client.",
                theme,
            ));
        for (server, label) in [(true, "Server rules"), (false, "Your rules")] {
            let rules: Vec<Rule> = list
                .rules
                .iter()
                .filter(|r| r.is_server() == server)
                .cloned()
                .collect();
            let can = !server || admin;
            out = out.child(
                div()
                    .pt(px(6.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child(label),
            );
            if rules.is_empty() {
                out = out.child(caption(
                    if server {
                        "No server rules."
                    } else {
                        "No rules of your own."
                    },
                    theme,
                ));
            }
            for (i, r) in rules.iter().enumerate() {
                let key = r.id.as_u128() as usize;
                let mut controls = div().flex().flex_row().items_center().gap(px(6.0));
                let sw = switch(("rule-on", key), r.on, can, theme);
                controls = controls.child(if can {
                    let rr = r.clone();
                    sw.on_click(cx.listener(move |v, _, _, cx| v.set_on(rr.clone(), cx)))
                } else {
                    sw
                });
                if can {
                    let (up, down, edit, del) = (r.clone(), r.clone(), r.clone(), r.clone());
                    let small = |id: (&'static str, usize), l: &str| {
                        button(id, l.to_string(), ButtonKind::Secondary, theme).h(px(26.0))
                    };
                    if i > 0 {
                        controls = controls.child(
                            small(("rule-up", key), "\u{2191}")
                                .on_click(cx.listener(move |v, _, _, cx| v.reorder(&up, -1, cx))),
                        );
                    }
                    if i + 1 < rules.len() {
                        controls = controls.child(
                            small(("rule-down", key), "\u{2193}")
                                .on_click(cx.listener(move |v, _, _, cx| v.reorder(&down, 1, cx))),
                        );
                    }
                    controls = controls
                        .child(small(("rule-edit", key), "Edit").on_click(
                            cx.listener(move |v, _, _, cx| v.edit(edit.clone(), false, cx)),
                        ))
                        .child(
                            small(("rule-del", key), "Delete")
                                .on_click(cx.listener(move |v, _, _, cx| v.delete(&del, cx))),
                        );
                }
                out = out.child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(12.0))
                        .py(px(6.0))
                        .border_b_1()
                        .border_color(theme.border)
                        .child(
                            div()
                                .flex_1()
                                .flex()
                                .flex_col()
                                .child(r.name.clone())
                                .child(caption(rule_summary(r, name), theme)),
                        )
                        .child(controls),
                );
            }
            if can {
                let owner = (!server).then_some(me);
                out = out.child(
                    div().pt(px(4.0)).child(
                        button(
                            if server {
                                "rule-add-server"
                            } else {
                                "rule-add-own"
                            },
                            if server {
                                "Add a server rule"
                            } else {
                                "Add a rule"
                            },
                            ButtonKind::Secondary,
                            theme,
                        )
                        .h(px(30.0))
                        .on_click(
                            cx.listener(move |v, _, _, cx| v.edit(blank_rule(owner), true, cx)),
                        ),
                    ),
                );
            }
        }
        if let Some(d) = self.draft.as_ref() {
            let editor = self.editor(d.rule.clone(), d.new, me, theme, cx);
            out = out.child(editor);
        }
        if admin {
            self.load_log(cx);
            out = out.child(
                div()
                    .pt(px(10.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Rule changes"),
            );
            match &self.log {
                None => out = out.child(caption("Asking the server\u{2026}", theme)),
                Some(Err(e)) => out = out.child(error_text(e.clone(), theme)),
                Some(Ok(log)) if log.entries.is_empty() => {
                    out = out.child(caption("No changes yet.", theme))
                }
                Some(Ok(log)) => {
                    let now = now_ms() / 1000;
                    for e in log.entries.iter().take(30) {
                        let mut line = format!(
                            "{} \u{b7} {} \u{b7} {}",
                            ago_text(now, e.at / 1000),
                            e.email,
                            e.event
                        );
                        if let Some(d) = &e.detail {
                            line.push_str(&format!(": {d}"));
                        }
                        out = out.child(caption(line, theme));
                    }
                }
            }
        }
        out
    }

    fn editor(
        &mut self,
        rule: Rule,
        new: bool,
        me: Uuid,
        theme: &Theme,
        cx: &mut Context<Self>,
    ) -> gpui::Div {
        let personal = !rule.is_server();
        let (name_field, tag_field, error, saving) = {
            let d = self.draft.as_ref().expect("a draft");
            (d.name.clone(), d.tag.clone(), d.error.clone(), d.saving)
        };
        let label = |t: &str| div().pt(px(8.0)).child(t.to_string());
        let mut g = div()
            .flex()
            .flex_col()
            .gap(px(4.0))
            .mt(px(10.0))
            .p(px(12.0))
            .rounded(px(8.0))
            .border_1()
            .border_color(theme.accent)
            .child(title(if new {
                if personal {
                    "New rule"
                } else {
                    "New server rule"
                }
            } else {
                "Change the rule"
            }))
            .child(label("Name"))
            .child(name_field);
        g = g.child(label("What it holds"));
        for (i, k) in ActionKind::ALL.into_iter().enumerate() {
            let on = rule.kinds.contains(&k);
            g = g.child(
                checkbox(("rule-kind", i), on, true, k.label(), theme).on_click(cx.listener(
                    move |v, _, _, cx| {
                        if let Some(r) = v.draft_mut() {
                            toggle(&mut r.kinds, k);
                        }
                        cx.notify();
                    },
                )),
            );
        }
        g = g.child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .pt(px(4.0))
                .child({
                    let on = rule.risky_only;
                    switch("rule-risky", on, true, theme).on_click(cx.listener(
                        move |v, _, _, cx| {
                            if let Some(r) = v.draft_mut() {
                                r.risky_only = !on;
                            }
                            cx.notify();
                        },
                    ))
                })
                .child("Only risky actions (stop, restart, remove, disable)"),
        );
        g = g.child(label("On which hosts"));
        let mut seg = segments(theme);
        let scopes: Vec<(&str, Scope)> = {
            let mut v = vec![
                ("All", Scope::All),
                ("With a tag", Scope::Tag { tag: String::new() }),
            ];
            if personal {
                let folder = self.folders(cx).first().map(|f| f.0).unwrap_or_default();
                v.push(("In a folder", Scope::Folder { folder }));
                let ws = self
                    .data
                    .read(cx)
                    .workspaces_of(self.account)
                    .first()
                    .map(|w| w.0)
                    .unwrap_or_default();
                v.push(("In a workspace", Scope::Workspace { workspace: ws }));
            }
            v
        };
        for (i, (l, s)) in scopes.into_iter().enumerate() {
            let selected = std::mem::discriminant(&s) == std::mem::discriminant(&rule.scope);
            seg = seg.child(
                segment(("rule-scope", i), l, selected, true, theme).on_click(cx.listener(
                    move |v, _, _, cx| {
                        if let Some(r) = v.draft_mut()
                            && std::mem::discriminant(&r.scope) != std::mem::discriminant(&s)
                        {
                            r.scope = s.clone();
                        }
                        cx.notify();
                    },
                )),
            );
        }
        g = g.child(seg);
        match &rule.scope {
            Scope::Tag { .. } => g = g.child(tag_field),
            Scope::Folder { folder } => {
                for (i, (id, name)) in self.folders(cx).into_iter().enumerate() {
                    g = g.child(
                        checkbox(("rule-folder", i), *folder == id, true, name, theme).on_click(
                            cx.listener(move |v, _, _, cx| {
                                if let Some(r) = v.draft_mut() {
                                    r.scope = Scope::Folder { folder: id };
                                }
                                cx.notify();
                            }),
                        ),
                    );
                }
            }
            Scope::Workspace { workspace } => {
                let wss: Vec<(Uuid, String)> = {
                    let d = self.data.read(cx);
                    d.workspaces_of(self.account)
                        .iter()
                        .filter_map(|w| d.workspace(*w).map(|x| (w.0, x.name.clone())))
                        .collect()
                };
                for (i, (id, name)) in wss.into_iter().enumerate() {
                    g = g.child(
                        checkbox(("rule-ws", i), *workspace == id, true, name, theme).on_click(
                            cx.listener(move |v, _, _, cx| {
                                if let Some(r) = v.draft_mut() {
                                    r.scope = Scope::Workspace { workspace: id };
                                }
                                cx.notify();
                            }),
                        ),
                    );
                }
            }
            _ => {}
        }
        let people = self.people.clone().unwrap_or_default();
        if !personal {
            g = g.child(label("Who it applies to"));
            let everyone = rule.applies_to.is_empty();
            g = g.child(
                checkbox("rule-everyone", everyone, true, "Everyone", theme).on_click(cx.listener(
                    move |v, _, _, cx| {
                        if let Some(r) = v.draft_mut() {
                            r.applies_to.clear();
                        }
                        cx.notify();
                    },
                )),
            );
            for (i, p) in people.iter().enumerate() {
                let id = p.id;
                let on = rule.applies_to.contains(&id);
                g = g.child(
                    checkbox(("rule-applies", i), on, true, p.email.clone(), theme).on_click(
                        cx.listener(move |v, _, _, cx| {
                            if let Some(r) = v.draft_mut() {
                                toggle(&mut r.applies_to, id);
                            }
                            cx.notify();
                        }),
                    ),
                );
            }
        }
        g = g.child(label("Who may approve"));
        let admins = rule.approvers.admins;
        g = g.child(
            checkbox("rule-admins", admins, true, "The admins", theme).on_click(cx.listener(
                move |v, _, _, cx| {
                    if let Some(r) = v.draft_mut() {
                        r.approvers.admins = !admins;
                    }
                    cx.notify();
                },
            )),
        );
        if personal {
            let mine = rule.approvers.people.contains(&me);
            g = g.child(
                checkbox("rule-me", mine, true, "Me, from another device", theme).on_click(
                    cx.listener(move |v, _, _, cx| {
                        if let Some(r) = v.draft_mut() {
                            toggle(&mut r.approvers.people, me);
                            if r.approvers.people.contains(&me) {
                                r.self_ok = true;
                                r.other_device = true;
                            }
                        }
                        cx.notify();
                    }),
                ),
            );
        } else {
            for (i, p) in people.iter().enumerate() {
                let id = p.id;
                let on = rule.approvers.people.contains(&id);
                let mut text = p.email.clone();
                if p.public_key.is_none() {
                    text.push_str(" (has not set up approvals yet)");
                }
                g = g.child(
                    checkbox(("rule-approver", i), on, true, text, theme).on_click(cx.listener(
                        move |v, _, _, cx| {
                            if let Some(r) = v.draft_mut() {
                                toggle(&mut r.approvers.people, id);
                            }
                            cx.notify();
                        },
                    )),
                );
            }
        }
        g = g.child(label("Approvals needed"));
        let mut counts = segments(theme);
        for n in 1..=5u8 {
            counts = counts.child(
                segment(
                    ("rule-count", n as usize),
                    n.to_string(),
                    rule.count == n,
                    true,
                    theme,
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    if let Some(r) = v.draft_mut() {
                        r.count = n;
                    }
                    cx.notify();
                })),
            );
        }
        g = g.child(counts);
        for (id, text, on, which) in [
            (
                "rule-self",
                "The person who asked may approve",
                rule.self_ok,
                0,
            ),
            (
                "rule-other",
                "Only from another device than the one that asked",
                rule.other_device,
                1,
            ),
        ] {
            g = g.child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .pt(px(4.0))
                    .child(
                        switch(id, on, true, theme).on_click(cx.listener(move |v, _, _, cx| {
                            if let Some(r) = v.draft_mut() {
                                if which == 0 {
                                    r.self_ok = !on;
                                } else {
                                    r.other_device = !on;
                                }
                            }
                            cx.notify();
                        })),
                    )
                    .child(text),
            );
        }
        g = g.child(label("A request waits"));
        let mut waits = segments(theme);
        for (i, (secs, l)) in WAITS.into_iter().enumerate() {
            waits = waits.child(
                segment(("rule-wait", i), l, rule.wait_secs == secs, true, theme).on_click(
                    cx.listener(move |v, _, _, cx| {
                        if let Some(r) = v.draft_mut() {
                            r.wait_secs = secs;
                        }
                        cx.notify();
                    }),
                ),
            );
        }
        g = g.child(waits);
        if let Some(e) = error {
            g = g.child(error_text(e, theme).pt(px(6.0)));
        }
        let save = button("rule-save", "Save", ButtonKind::Primary, theme).h(px(30.0));
        g.child(
            div()
                .flex()
                .flex_row()
                .gap(px(6.0))
                .pt(px(8.0))
                .child(if saving {
                    disabled(save)
                } else {
                    save.on_click(cx.listener(|v, _, _, cx| v.save_draft(cx)))
                })
                .child(
                    button("rule-cancel", "Cancel", ButtonKind::Secondary, theme)
                        .h(px(30.0))
                        .on_click(cx.listener(|v, _, _, cx| {
                            v.draft = None;
                            cx.notify();
                        })),
                ),
        )
    }

    /// The folders of the account's workspaces: (id, name).
    fn folders(&self, cx: &App) -> Vec<(Uuid, String)> {
        let d = self.data.read(cx);
        let wss: Vec<WorkspaceId> = d.workspaces_of(self.account);
        let several = wss.len() > 1;
        let mut out = Vec::new();
        for ws in wss {
            let wname = d.workspace(ws).map(|w| w.name.clone()).unwrap_or_default();
            if let Some(s) = d.snapshot(ws) {
                for f in &s.folders {
                    let name = if several {
                        format!("{wname} / {}", f.name)
                    } else {
                        f.name.clone()
                    };
                    out.push((f.id.0, name));
                }
            }
        }
        out
    }
}

/// The line at the top of Keys.
pub const KEYS_INTRO: &str = "Requests are sealed to these keys. Compare each fingerprint with \
     its owner (in person or by phone); a key that changes without reason may mean the server \
     was tampered with.";

/// What a changed key says.
pub fn changed_text(pinned: &str, now: &str, email: &str) -> String {
    format!(
        "This key changed: it was {pinned}, the server now shows {now}. Compare with {email} \
         before trusting it."
    )
}

fn title(t: &str) -> gpui::Div {
    div()
        .text_size(px(15.0))
        .font_weight(gpui::FontWeight::SEMIBOLD)
        .child(t.to_string())
}

impl Render for ApprovalsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = Theme::get(cx).clone();
        if !approvals::supported(self.account, cx) {
            return div();
        }
        let Some(user) = self.me(cx) else {
            return div();
        };
        let all = approvals::requests(self.account, cx);
        let waiting: Vec<&(Request, Option<Details>)> = all
            .iter()
            .filter(|(r, _)| r.can_vote && r.state == State::Waiting)
            .collect();
        let mine: Vec<&(Request, Option<Details>)> = all
            .iter()
            .filter(|(r, _)| r.asked_by == user.id && !r.state.over())
            .collect();
        let recent: Vec<&(Request, Option<Details>)> = all
            .iter()
            .filter(|(r, _)| r.state.over())
            .take(RECENT)
            .collect();
        let heading = if waiting.is_empty() {
            "Approvals".to_string()
        } else {
            format!("Approvals ({})", waiting.len())
        };
        let mut out = div()
            .flex()
            .flex_col()
            .gap(px(6.0))
            .pt(px(22.0))
            .child(title(&heading));
        if waiting.is_empty() && mine.is_empty() {
            out = out.child(caption(EMPTY_TEXT, &theme));
        }
        if !waiting.is_empty() {
            out = out.child(
                div()
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Waiting for you"),
            );
            for (r, d) in waiting {
                let voting = self.voting.contains(&r.id);
                let card = self.request_card(r, d.as_ref(), voting, &theme, cx);
                out = out.child(card);
            }
        }
        if !mine.is_empty() {
            out = out.child(
                div()
                    .pt(px(6.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Mine"),
            );
            for (r, d) in mine {
                let card = self.request_card(r, d.as_ref(), false, &theme, cx);
                out = out.child(card);
            }
        }
        if !recent.is_empty() {
            out = out.child(
                div()
                    .pt(px(6.0))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .child("Recent"),
            );
            for (r, d) in recent {
                let title = d
                    .as_ref()
                    .map(|d| d.title.clone())
                    .unwrap_or_else(|| r.kind.short().to_string());
                let host = self.host_label(r, d.as_ref(), cx);
                out = out.child(caption(
                    format!(
                        "{} \u{b7} {title} on {host} \u{b7} asked by {} {}",
                        r.state.label(),
                        r.asked_email,
                        ago_text(now_ms() / 1000, r.asked_at / 1000)
                    ),
                    &theme,
                ));
            }
        }
        if let Some((n, bad)) = self.note.clone() {
            out = out.child(if bad {
                error_text(n, &theme)
            } else {
                caption(n, &theme)
            });
        }
        let rules = self.rules_part(user.id, user.is_admin, &theme, cx);
        let keys = self.keys_part(&theme, cx);
        out.child(rules).child(keys)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expiry_reads_naturally() {
        assert_eq!(expires_text(0, 0), "now");
        assert_eq!(expires_text(0, 30_000), "in under a minute");
        assert_eq!(expires_text(0, 40 * 60_000), "in 40 min");
        assert_eq!(expires_text(0, 3 * 3_600_000), "in 3 h");
        assert_eq!(expires_text(0, 86_400_000), "in 1 day");
    }

    #[test]
    fn a_rule_reads_as_one_line() {
        let me = Uuid::new_v4();
        let mut r = blank_rule(Some(me));
        r.kinds = vec![ActionKind::Service, ActionKind::Docker];
        r.risky_only = true;
        r.scope = Scope::Tag { tag: "prod".into() };
        assert_eq!(
            rule_summary(&r, |_| "x".into()),
            "Service, Docker (risky only) on hosts tagged prod; 1 approval from you, from \
             another device"
        );
        let s = blank_rule(None);
        assert_eq!(
            rule_summary(&s, |_| "x".into()),
            "Snippet on all hosts; 1 approval from the admins"
        );
        assert_eq!(check_rule(&blank_rule(Some(me))).ok(), None, "needs a name");
    }

    #[test]
    fn a_new_personal_rule_approves_from_another_device() {
        let me = Uuid::new_v4();
        let mut r = blank_rule(Some(me));
        r.name = "Mine".into();
        assert_eq!(check_rule(&r), Ok(()));
        let mut s = blank_rule(None);
        s.name = "Prod".into();
        assert_eq!(check_rule(&s), Ok(()));
    }

    #[test]
    fn a_changed_key_names_both_fingerprints() {
        let t = changed_text("AAAA", "BBBB", "ann@x");
        assert!(t.contains("it was AAAA") && t.contains("now shows BBBB"));
        assert!(t.contains("Compare with ann@x"));
    }
}
