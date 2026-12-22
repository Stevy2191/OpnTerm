// SPDX-License-Identifier: GPL-3.0-or-later
//! What the server runs and keeps, for the phone (#117): the Sessions
//! tab's "On the server" list (one account at a time), a host's "Kept on
//! the server" part of its page, and the scheduled snippets under
//! Snippets. The words and rules are the desktop's and the web page's
//! ([`opnterm_sync::server_page`]).

use std::time::Duration;

use opnterm_core::ids::AccountId;
use opnterm_core::server_work::places;
use opnterm_proto::level2::{
    Schedule, ScheduleRequest, Scheduled, TunnelForward, TunnelRequest, TunnelState,
};
use opnterm_proto::server_sessions::{Kind, Protocol, RunningList};
use opnterm_sync::server_page::{
    Fill, NO_HOST, RUNNING_EMPTY, SCHEDULED_EMPTY_BODY, SCHEDULED_EMPTY_TITLE, SCHEDULED_NEEDS,
    allowed_text, fill, fill_share, idle_line, where_text,
};
use opnterm_sync::server_tabs::{end_all_detached_label, viewers_text};
use uuid::Uuid;

use crate::MobileError;
use crate::core::{Core, parse_id};
use crate::server_sessions::ServerSessionRow;

/// How long the phone waits for the server.
const WAIT: Duration = Duration::from_secs(8);

/// The Sessions tab's "On the server" list for one account.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct ServerPageInfo {
    /// "4 of 20 allowed".
    pub allowed: String,
    /// The bar's colour: "room", "nearly" or "full".
    pub fill: String,
    /// The bar's filled share, 0 to 1.
    pub share: f32,
    /// "A session nobody attaches to ends by itself after 8 h …".
    pub idle_line: String,
    pub sessions: Vec<ServerSessionRow>,
    /// "End all detached (3)"; `None` when none is detached.
    pub end_all_detached: Option<String>,
    /// What the list says when it is empty.
    pub empty: String,
}

/// A host's "Kept on the server" part of its page.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KeptInfo {
    /// "Kept on the server · monitored".
    pub line: String,
    /// SSH: tunnels can be added.
    pub ssh: bool,
    pub tunnels: Vec<KeptTunnel>,
}

/// One of a kept host's tunnels on the server.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KeptTunnel {
    /// "db.lan:5432", as typed.
    pub target: String,
    /// "port 41022 · listening · 1 open".
    pub state: String,
    pub failed: bool,
}

/// A scheduled snippet, for Snippets.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScheduledInfo {
    pub id: String,
    /// The server account it runs under.
    pub account_id: String,
    pub host_id: String,
    /// The host's name, or "a deleted host".
    pub host: String,
    /// Its snippet; `None`: it has to be picked again.
    pub snippet_id: Option<String>,
    pub name: String,
    pub body: String,
    /// "every 30m", "daily 03:30": what the form shows.
    pub every: String,
    /// "every 30 minutes", "every day at 03:30", "off", "off \u{b7} why".
    pub describe: String,
    pub enabled: bool,
    /// The server turned it off: saving it again turns it on.
    pub turned_off: bool,
    /// "exit 0 · 14:02 · 1.2 s", once it has run.
    pub last: Option<String>,
}

/// An SSH host a scheduled snippet can run on.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScheduleHost {
    pub account_id: String,
    pub host_id: String,
    pub name: String,
    /// What can run there.
    pub snippets: Vec<ScheduleSnippet>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScheduleSnippet {
    pub id: String,
    pub name: String,
}

/// Snippets' scheduled part.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScheduledList {
    pub snippets: Vec<ScheduledInfo>,
    /// The hosts New scheduled snippet offers, each with a snippet.
    pub hosts: Vec<ScheduleHost>,
    /// What to say with no host to offer.
    pub needs: String,
    /// "No scheduled snippets".
    pub empty_title: String,
    /// "Run a snippet on an SSH host on a schedule, …".
    pub empty_body: String,
}

fn fill_key(f: Fill) -> String {
    match f {
        Fill::Room => "room",
        Fill::Nearly => "nearly",
        Fill::Full => "full",
    }
    .into()
}

fn local_offset_minutes() -> i16 {
    (chrono::Local::now().offset().local_minus_utc() / 60) as i16
}

fn server_err(e: opnterm_sync::SyncError) -> MobileError {
    MobileError::Invalid(e.user_message())
}

fn no_answer<T>(_: T) -> MobileError {
    MobileError::Invalid("The server didn\u{2019}t answer.".into())
}

/// The rows of a running list; `names` gives the hosts' names (and with
/// them, which can be attached to from here).
pub(crate) fn rows_of(list: &RunningList, names: &[(Uuid, String)]) -> Vec<ServerSessionRow> {
    let mut rows: Vec<ServerSessionRow> = list
        .sessions
        .iter()
        .map(|r| {
            let known = names.iter().find(|(id, _)| *id == r.host);
            ServerSessionRow {
                id: r.id.to_string(),
                host: known.map_or_else(|| r.address.clone(), |(_, n)| n.clone()),
                state: viewers_text(r.viewers),
                detached: r.viewers == 0,
                kind: match r.kind {
                    Kind::Terminal => "terminal".into(),
                    Kind::Files => "files".into(),
                },
                started: opnterm_state::clock(r.started * 1000),
                place: where_text(r),
                attach_host: known
                    .filter(|_| r.kind == Kind::Terminal)
                    .map(|_| r.host.to_string()),
            }
        })
        .collect();
    rows.sort_by(|a, b| (!a.detached, &a.host).cmp(&(!b.detached, &b.host)));
    rows
}

type Live = (
    std::sync::Arc<opnterm_sync::ServerClient<opnterm_sync::HttpTransport>>,
    opnterm_sync::SharedSession,
);

impl Core {
    fn live_of(&self, account_id: &str) -> Result<(AccountId, Live), MobileError> {
        let a = AccountId(
            Uuid::parse_str(account_id)
                .map_err(|_| MobileError::Invalid("no such server".into()))?,
        );
        let live = self.servers().live_client(a).ok_or_else(|| {
            MobileError::Invalid("This server isn\u{2019}t signed in here.".into())
        })?;
        Ok((a, live))
    }

    /// The names of the hosts in account `a`'s unlocked workspaces.
    fn names_of(&self, a: AccountId) -> Vec<(Uuid, String)> {
        let data = self.data();
        data.workspaces_of(a)
            .into_iter()
            .filter(|ws| data.is_unlocked(*ws))
            .filter_map(|ws| data.snapshot(ws))
            .flat_map(|s| s.hosts.iter().map(|h| (h.id.0, h.name.clone())))
            .collect()
    }

    /// What a scheduled snippet can run in account `a`'s unlocked
    /// workspaces.
    fn places_of(&self, a: AccountId) -> Vec<ScheduleHost> {
        let data = self.data();
        data.workspaces_of(a)
            .into_iter()
            .filter(|ws| data.is_unlocked(*ws))
            .filter_map(|ws| Some(places(data.snapshot(ws)?, data.workspace(ws)?)))
            .flatten()
            .filter(|p| !p.snippets.is_empty())
            .map(|p| ScheduleHost {
                account_id: a.0.to_string(),
                host_id: p.host.0.to_string(),
                name: p.name,
                snippets: p
                    .snippets
                    .into_iter()
                    .map(|(id, name)| ScheduleSnippet {
                        id: id.0.to_string(),
                        name,
                    })
                    .collect(),
            })
            .collect()
    }

    fn wait<T>(
        &self,
        f: impl Future<Output = Result<T, opnterm_sync::SyncError>>,
    ) -> Result<T, MobileError> {
        self.runtime
            .block_on(async { tokio::time::timeout(WAIT, f).await })
            .map_err(no_answer)?
            .map_err(server_err)
    }
}

#[uniffi::export]
impl Core {
    /// Account `account_id`'s sessions on the server, for the Sessions
    /// tab's "On the server". Blocks: call it off the main thread.
    pub fn server_page(&self, account_id: String) -> Result<ServerPageInfo, MobileError> {
        let (a, (client, shared)) = self.live_of(&account_id)?;
        let list = self.wait(opnterm_sync::running_server_sessions(&client, &shared))?;
        let names = self.names_of(a);
        let n = list.sessions.len();
        let detached = list.sessions.iter().filter(|r| r.viewers == 0).count();
        Ok(ServerPageInfo {
            allowed: allowed_text(&list),
            fill: fill_key(fill(n, list.max_per_user)),
            share: fill_share(n, list.max_per_user),
            idle_line: idle_line(&list),
            sessions: rows_of(&list, &names),
            end_all_detached: (detached > 0).then(|| end_all_detached_label(detached)),
            empty: RUNNING_EMPTY.into(),
        })
    }

    /// Ends sessions `ids` of account `account_id`. Blocks.
    pub fn end_on_server(&self, account_id: String, ids: Vec<String>) -> Result<(), MobileError> {
        let (_, (client, shared)) = self.live_of(&account_id)?;
        let ids: Vec<Uuid> = ids.iter().filter_map(|i| Uuid::parse_str(i).ok()).collect();
        let ends = ids
            .iter()
            .map(|id| opnterm_sync::end_server_session(&client, &shared, *id));
        let done = self
            .runtime
            .block_on(async { tokio::time::timeout(WAIT, futures::future::join_all(ends)).await })
            .map_err(no_answer)?;
        match done.into_iter().find_map(Result::err) {
            Some(e) => Err(server_err(e)),
            None => Ok(()),
        }
    }

    /// Host `host_id` as the server keeps it, or `None` when it doesn't (or
    /// the workspace isn't signed in). Blocks.
    pub fn kept_on_server(&self, host_id: String) -> Result<Option<KeptInfo>, MobileError> {
        let uuid = parse_id(&host_id)?;
        let Ok((client, shared)) = self.host_account(&host_id) else {
            return Ok(None);
        };
        let stored = self.wait(opnterm_sync::level2::stored_credentials(&client, &shared))?;
        let Some(c) = stored.credentials.iter().find(|c| c.host == uuid) else {
            return Ok(None);
        };
        let tunnels = self.wait(opnterm_sync::level2::tunnels(&client, &shared))?;
        let mut line = "Kept on the server".to_string();
        if c.metrics {
            line.push_str(" \u{b7} monitored");
        }
        Ok(Some(KeptInfo {
            line,
            ssh: c.protocol == Protocol::Ssh,
            tunnels: tunnels
                .tunnels
                .iter()
                .filter(|t| t.host == uuid)
                .map(|t| {
                    let state = match t.state {
                        TunnelState::Starting => "starting".to_string(),
                        TunnelState::Listening => {
                            format!("listening \u{b7} {} open", t.connections)
                        }
                        TunnelState::Failed => {
                            format!("failed: {}", t.error.as_deref().unwrap_or("?"))
                        }
                    };
                    KeptTunnel {
                        target: TunnelForward {
                            to_host: t.to_host.clone(),
                            to_port: t.to_port,
                        }
                        .text(),
                        state: format!("port {} \u{b7} {state}", t.port),
                        failed: t.state == TunnelState::Failed,
                    }
                })
                .collect(),
        }))
    }

    /// Sets host `host_id`'s tunnels on the server to `targets` (each
    /// "host:port"). Blocks.
    pub fn set_kept_tunnels(
        &self,
        host_id: String,
        targets: Vec<String>,
    ) -> Result<(), MobileError> {
        let uuid = parse_id(&host_id)?;
        let (client, shared) = self.host_account(&host_id)?;
        let forwards = targets
            .iter()
            .map(|t| TunnelForward::parse(t))
            .collect::<Result<Vec<_>, _>>()
            .map_err(MobileError::Invalid)?;
        // The run history (#108): they run on the server, so the entry is
        // the change.
        let texts: Vec<String> = forwards.iter().map(|f| f.text()).collect();
        let title = if texts.is_empty() {
            "Stop tunnels on the server"
        } else {
            "Tunnels on the server"
        };
        let entry = self.run_action(
            opnterm_core::run_history::RunKind::Tunnel,
            title,
            &host_id,
            Some(opnterm_core::run_history::Again::ServerTunnels {
                forwards: texts.clone(),
            }),
        );
        let r = self
            .wait(opnterm_sync::level2::set_tunnels(
                &client,
                &shared,
                uuid,
                &TunnelRequest {
                    // An approved request (#110), when a rule held it;
                    // stopping them is never held.
                    approval: if forwards.is_empty() {
                        None
                    } else {
                        self.take_armed(uuid, opnterm_proto::approvals::ActionKind::Tunnel)
                    },
                    forwards,
                },
            ))
            .map(|_| ());
        if let Some(mut e) = entry {
            e.detail = texts.join(", ");
            let failed = r.as_ref().err().map(|e| e.to_string());
            e.action_ended(failed.as_deref(), opnterm_state::now_ms());
            self.log_run(e);
        }
        r
    }

    /// Deletes host `host_id`'s credential on the server, with its tunnels
    /// and scheduled snippets. Blocks.
    pub fn forget_kept(&self, host_id: String) -> Result<(), MobileError> {
        let uuid = parse_id(&host_id)?;
        let (client, shared) = self.host_account(&host_id)?;
        self.wait(opnterm_sync::level2::forget_credential(
            &client, &shared, uuid,
        ))
    }

    /// Every signed-in account's scheduled snippets, and what a new one can
    /// run. Blocks.
    pub fn scheduled_snippets(&self) -> Result<ScheduledList, MobileError> {
        let accounts: Vec<AccountId> = {
            let data = self.data();
            data.accounts().iter().map(|r| r.id).collect()
        };
        let offset = local_offset_minutes();
        let mut snippets = Vec::new();
        let mut hosts = Vec::new();
        for a in accounts {
            let Some((client, shared)) = self.servers().live_client(a) else {
                continue;
            };
            let names = self.names_of(a);
            let name_of = |h: Uuid| {
                names
                    .iter()
                    .find(|(id, _)| *id == h)
                    .map(|(_, n)| n.clone())
            };
            // A server without server sessions has none: skip it.
            let status = self.wait(opnterm_sync::server_sessions(&client, &shared));
            if !status.is_ok_and(|s| s.allowed && (s.per_session || s.stored)) {
                continue;
            }
            hosts.extend(self.places_of(a));
            let list = self.wait(opnterm_sync::level2::schedules(&client, &shared))?;
            snippets.extend(list.schedules.iter().map(|s| ScheduledInfo {
                id: s.id.to_string(),
                account_id: a.0.to_string(),
                host_id: s.host.to_string(),
                host: name_of(s.host).unwrap_or_else(|| NO_HOST.into()),
                snippet_id: s.snippet.map(|i| i.to_string()),
                name: s.name.clone(),
                body: s.body.clone(),
                every: s.schedule.text(),
                describe: s.when_text(offset),
                enabled: s.enabled,
                turned_off: s.off_reason.is_some(),
                last: s.last.as_ref().map(|r| {
                    let how = match (&r.error, r.exit) {
                        (Some(e), _) => format!("failed: {e}"),
                        (None, Some(n)) => format!("exit {n}"),
                        (None, None) => "ended".into(),
                    };
                    format!(
                        "{how} \u{b7} {} \u{b7} {:.1} s",
                        opnterm_state::clock(r.at * 1000),
                        r.duration_ms as f64 / 1000.0
                    )
                }),
            }));
        }
        snippets.sort_by_key(|s| s.name.to_lowercase());
        Ok(ScheduledList {
            snippets,
            hosts,
            needs: SCHEDULED_NEEDS.into(),
            empty_title: SCHEDULED_EMPTY_TITLE.into(),
            empty_body: SCHEDULED_EMPTY_BODY.into(),
        })
    }

    /// Adds a scheduled snippet (`id` `None`) or changes one, on account
    /// `account_id`'s server. `every`: "every 30m", "daily 03:30". Blocks.
    pub fn save_scheduled(
        &self,
        account_id: String,
        id: Option<String>,
        host_id: String,
        snippet_id: String,
        every: String,
        enabled: bool,
    ) -> Result<(), MobileError> {
        let (_, (client, shared)) = self.live_of(&account_id)?;
        let host = parse_id(&host_id)?;
        let req = ScheduleRequest {
            host,
            snippet: parse_id(&snippet_id)?,
            schedule: Schedule::parse(&every, local_offset_minutes())
                .map_err(MobileError::Invalid)?,
            enabled,
        };
        let _: Scheduled = match id {
            None => self.wait(opnterm_sync::level2::add_schedule(&client, &shared, &req))?,
            Some(id) => {
                let id = parse_id(&id)?;
                self.wait(opnterm_sync::level2::update_schedule(
                    &client, &shared, id, &req,
                ))?
            }
        };
        Ok(())
    }

    /// Deletes scheduled snippet `id`. Blocks.
    pub fn remove_scheduled(&self, account_id: String, id: String) -> Result<(), MobileError> {
        let (_, (client, shared)) = self.live_of(&account_id)?;
        let id = parse_id(&id)?;
        self.wait(opnterm_sync::level2::remove_schedule(&client, &shared, id))
    }

    /// Runs scheduled snippet `id` now, on the server. Blocks.
    pub fn run_scheduled_now(&self, account_id: String, id: String) -> Result<(), MobileError> {
        let (_, (client, shared)) = self.live_of(&account_id)?;
        let id = parse_id(&id)?;
        self.wait(opnterm_sync::level2::run_schedule_now(&client, &shared, id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_proto::server_sessions::{Level, Running};

    fn running(host: Uuid, kind: Kind, viewers: u32) -> Running {
        Running {
            id: Uuid::new_v4(),
            host,
            level: Level::PerSession,
            kind,
            protocol: Protocol::Ssh,
            address: "10.0.0.5".into(),
            port: 22,
            started: 0,
            active: 0,
            viewers,
            title: None,
        }
    }

    #[test]
    fn detached_first_and_attach_only_to_known_terminals() {
        let (web, gone) = (Uuid::new_v4(), Uuid::new_v4());
        let list = RunningList {
            sessions: vec![
                running(web, Kind::Terminal, 1),
                running(gone, Kind::Terminal, 0),
                running(web, Kind::Files, 0),
            ],
            max_per_user: 20,
            idle_secs: 8 * 3600,
            idle_tmux_secs: 24 * 3600,
        };
        let rows = rows_of(&list, &[(web, "web".into())]);
        assert!(rows[0].detached && rows[1].detached && !rows[2].detached);
        // Not in a workspace here: its address, and no Attach.
        let gone_row = rows.iter().find(|r| r.host == "10.0.0.5").unwrap();
        assert_eq!(gone_row.attach_host, None);
        // Files can't be attached to from a terminal.
        let files = rows.iter().find(|r| r.kind == "files").unwrap();
        assert_eq!(files.attach_host, None);
        let term = rows
            .iter()
            .find(|r| r.host == "web" && r.kind == "terminal")
            .unwrap();
        assert_eq!(term.attach_host, Some(web.to_string()));
        assert_eq!(term.state, "1 device attached");
    }
}
