// SPDX-License-Identifier: GPL-3.0-or-later
//! The phone's Dashboard: host cards and what needs attention.
//!
//! The rules (alerts, the two-failures rule, rings, the summary line) live
//! in `opnterm_state::dashboard`; this builds the same model from what the
//! signed-in servers monitor, and hands Kotlin plain records to draw.

use std::collections::HashMap;
use std::time::Duration;

use opnterm_core::ids::HostId;
use opnterm_metrics::api::{HostMetrics, ServerMetrics};
use opnterm_metrics::{AlertScope, Attention, HostStatus, mount_ignored};
use opnterm_state::appdata::AppData;
use opnterm_state::dashboard::{
    Coverage, DashboardView, HostRow, HostView, Options, attention_first, build_from_history_with,
    host_card, host_views, scope_of, summary_line,
};
use opnterm_state::sidebar::SidebarScope;

use opnterm_state::now_ms;

use crate::core::Core;
use crate::error::MobileError;

/// One host that needs attention, worst first.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PhoneAttention {
    pub host_id: String,
    pub name: String,
    /// "Down", "Disk / 93 %", "container nginx unhealthy".
    pub reason: String,
}

/// A host card: three rings, a status and the containers that are up.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PhoneCard {
    pub host_id: String,
    pub name: String,
    pub address: String,
    /// Whole percent; `None` while the host has no figure (draw "—").
    pub cpu: Option<u8>,
    pub mem: Option<u8>,
    pub disk: Option<u8>,
    /// "Up", "Not answering", "Disk full", "Not checked"…
    pub status: String,
    /// Whether the host needs attention.
    pub attention: bool,
    /// "Docker 4".
    pub docker: Option<String>,
}

/// What the Dashboard tab draws.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PhoneDashboard {
    /// "14 / 16 hosts online · 4 need attention · 12 s since last update".
    pub summary: String,
    pub attention: Vec<PhoneAttention>,
    /// In the view's order: with "attention", the hosts that need it first.
    pub cards: Vec<PhoneCard>,
}

/// How a host's alerts are judged: with metrics, and which mounts never
/// raise one. Resolved host, folder, workspace, app (`opnterm_core::inherit`).
#[derive(Debug, Clone, Default)]
pub(crate) struct HostScope {
    probe: bool,
    ignore_mounts: Vec<String>,
}

pub(crate) type Scopes = HashMap<String, HostScope>;

/// The alert scope of every host of the unlocked workspaces, by host id.
pub(crate) fn alert_scopes(data: &AppData) -> Scopes {
    let scope = scope_of(data, SidebarScope::All);
    scopes_of(&host_views(data, &scope))
}

fn scopes_of(views: &[HostView]) -> Scopes {
    views
        .iter()
        .map(|v| {
            (
                v.host.0.to_string(),
                HostScope {
                    probe: v.coverage == Coverage::Metrics,
                    ignore_mounts: v.ignore_mounts.clone(),
                },
            )
        })
        .collect()
}

/// What the server flagged for `h`, kept to what the host's own settings
/// allow: with metrics off only up/down and sign-in problems stay, and a
/// disk alert on an ignored mount goes.
pub(crate) fn scoped_attention(h: &HostMetrics, scopes: &Scopes) -> Vec<Attention> {
    let Some(s) = scopes.get(&h.latest.host.0.to_string()) else {
        return h.attention.clone();
    };
    let scope = AlertScope {
        probe: s.probe,
        ignore_mounts: &s.ignore_mounts,
    };
    h.attention
        .iter()
        .filter(|a| match a {
            Attention::Down | Attention::HostKeyChanged | Attention::NeedsSignIn => true,
            Attention::DiskHigh { mount, .. } => {
                let fs_type = h
                    .latest
                    .probe
                    .as_ref()
                    .and_then(|p| p.disks.iter().find(|d| d.mount == *mount))
                    .and_then(|d| d.fs_type.as_deref());
                scope.probe && !mount_ignored(mount, fs_type, scope.ignore_mounts)
            }
            Attention::CpuHigh | Attention::MemHigh | Attention::Container { .. } => scope.probe,
        })
        .cloned()
        .collect()
}

/// Builds the Dashboard for `view` ("blocks", "list" or "attention") from
/// what the servers monitor: `monitored` holds each monitored host's
/// newest stored sample. A host not in it is "Not checked", without rings.
pub fn dashboard_from(
    data: &AppData,
    monitored: &[HostMetrics],
    view: &str,
    now_ms: i64,
) -> PhoneDashboard {
    let view = DashboardView::from_key(view);
    let scope = scope_of(data, SidebarScope::All);
    let mut views: Vec<HostView> = host_views(data, &scope);
    let mut history: HashMap<HostId, Vec<opnterm_metrics::HostSample>> = HashMap::new();
    for m in monitored {
        let mut h = Vec::with_capacity(2);
        // The server confirmed it was down (its own two-failures rule);
        // the model needs two samples to say so.
        if m.latest.status == HostStatus::Down && m.attention.contains(&Attention::Down) {
            let mut before = m.latest.clone();
            before.at_ms -= 1;
            h.push(before);
        }
        h.push(m.latest.clone());
        history.insert(m.latest.host, h);
    }
    for v in &mut views {
        if !history.contains_key(&v.host) {
            v.coverage = Coverage::NotChecked;
        }
    }
    // The server's verdict stands (it sees minutes of readings; the phone
    // sees one sample), kept to what each host's own settings allow, so
    // this tab agrees with the Home server card.
    let scopes = scopes_of(&views);
    let verdicts: HashMap<HostId, Vec<Attention>> = monitored
        .iter()
        .map(|m| (m.latest.host, scoped_attention(m, &scopes)))
        .collect();
    let model = build_from_history_with(
        &scope,
        &views,
        &history,
        &verdicts,
        &[],
        now_ms,
        &Options::default(),
    );

    let rows: Vec<HostRow> = if view == DashboardView::Attention {
        let (urgent, groups) = attention_first(&model);
        urgent
            .into_iter()
            .chain(groups.into_iter().flat_map(|g| g.rows))
            .collect()
    } else {
        model.groups.iter().flat_map(|g| g.rows.clone()).collect()
    };
    let cards = rows
        .iter()
        .map(|r| {
            let c = host_card(r, Vec::new());
            PhoneCard {
                host_id: c.host.0.to_string(),
                name: c.name,
                address: c.address,
                cpu: c.rings[0].percent,
                mem: c.rings[1].percent,
                disk: c.rings[2].percent,
                status: c.status_text,
                attention: c.attention,
                docker: c.docker_text,
            }
        })
        .collect();
    let since = model
        .summary
        .last_update_ms
        .map(|t| Duration::from_millis((now_ms - t).max(0) as u64));
    PhoneDashboard {
        summary: summary_line(&model.summary, since),
        attention: model
            .attention
            .iter()
            .map(|a| PhoneAttention {
                host_id: a.host.0.to_string(),
                name: a.name.clone(),
                reason: a.text.clone(),
            })
            .collect(),
        cards,
    }
}

#[uniffi::export]
impl Core {
    /// The Dashboard tab: `view` is "blocks", "list" or "attention" (what
    /// the app saved). Hosts no signed-in server monitors are "Not
    /// checked".
    pub fn dashboard(&self, view: String) -> Result<PhoneDashboard, MobileError> {
        let live = self.servers().live_clients();
        let mut monitored: Vec<HostMetrics> = Vec::new();
        for (client, shared) in live {
            let m = self
                .runtime
                .block_on(opnterm_sync::level2::server_metrics(&client, &shared))
                .ok()
                .and_then(|v| serde_json::from_value::<ServerMetrics>(v).ok());
            if let Some(m) = m
                && m.not_checking.is_none()
                && !m.monitoring_off
            {
                monitored.extend(m.hosts);
            }
        }
        let data = self.data();
        if !data.any_unlocked() {
            return Err(MobileError::Locked);
        }
        Ok(dashboard_from(&data, &monitored, &view, now_ms()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn metrics(attention: Vec<Attention>) -> HostMetrics {
        let latest = serde_json::from_value(serde_json::json!({
            "host": opnterm_core::ids::HostId(uuid::Uuid::from_u128(1)),
            "at_ms": 1, "source": "Server", "status": "Up", "rtt_ms": null,
            "probe": {"os": null, "uptime_secs": null, "load": null, "cpu_percent": null,
                "mem": null, "disks": [{"mount": "/rom", "total_kib": 10, "used_kib": 10, "fs_type": "squashfs"}],
                "docker": "Absent"},
        }))
        .unwrap();
        HostMetrics {
            latest,
            attention,
            alert_since_ms: None,
        }
    }

    fn scopes(probe: bool, ignore: &[&str]) -> Scopes {
        HashMap::from([(
            uuid::Uuid::from_u128(1).to_string(),
            HostScope {
                probe,
                ignore_mounts: ignore.iter().map(|s| s.to_string()).collect(),
            },
        )])
    }

    #[test]
    fn server_alerts_follow_metrics_off_and_ignored_mounts() {
        let disk = Attention::DiskHigh {
            mount: "/rom".into(),
            percent: 100,
            critical: true,
        };
        let m = metrics(vec![disk.clone(), Attention::MemHigh, Attention::Down]);
        // Everything on: as the server said.
        assert_eq!(scoped_attention(&m, &scopes(true, &[])).len(), 3);
        // An ignored filesystem type: no disk alert.
        let kept = scoped_attention(&m, &scopes(true, &["squashfs"]));
        assert_eq!(kept, vec![Attention::MemHigh, Attention::Down]);
        // Metrics off: reachability only.
        assert_eq!(
            scoped_attention(&m, &scopes(false, &[])),
            vec![Attention::Down]
        );
        // A host this phone does not know: unchanged.
        assert_eq!(scoped_attention(&m, &Scopes::new()).len(), 3);
    }
}
