// SPDX-License-Identifier: GPL-3.0-or-later
//! The phone Dashboard from what a server stored: one host at 93 % disk
//! needs attention; a host with metrics off, whose old sample says 100 %
//! disk, does not (#127). A host the server does not monitor is "Not
//! checked".

use opnterm_core::ids::HostId;

use opnterm_core::model::*;
use opnterm_core::order::OrderKey;
use opnterm_metrics::api::HostMetrics;
use opnterm_metrics::{Attention, Disk, HostSample, ProbeResult};
use opnterm_mobile::dashboard_from;
use opnterm_state::appdata::AppData;

const NOW: i64 = 1_800_000_000_000;

fn host(ws: &Workspace, name: &str, metrics_off: bool) -> Host {
    let mut settings = HostSettings::default();
    if metrics_off {
        settings.metrics = Inheritable::Value(false);
    }
    Host {
        id: HostId::new(),
        workspace: ws.id,
        folder: None,
        name: name.into(),
        protocol: Protocol::Ssh,
        address: format!("{name}.example"),
        port: None,
        order_key: OrderKey::first(),
        settings,
    }
}

fn stored(h: &Host, disk_percent: u64, attention: Vec<Attention>) -> HostMetrics {
    let sample: HostSample = serde_json::from_value(serde_json::json!({
        "host": h.id, "at_ms": NOW - 5_000, "source": "Server", "status": "Up", "rtt_ms": 3,
    }))
    .unwrap();
    HostMetrics {
        latest: HostSample {
            probe: Some(ProbeResult {
                cpu_percent: Some(12.0),
                disks: vec![Disk {
                    mount: "/".into(),
                    total_kib: 100,
                    used_kib: disk_percent,
                    fs_type: None,
                }],
                ..ProbeResult::default()
            }),
            ..sample
        },
        attention,
        alert_since_ms: Some(NOW - 60_000),
    }
}

#[test]
fn dashboard_from_server_samples() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = AppData::open(&dir.path().join("opnterm.db")).unwrap();
    let kdf = opnterm_vault::KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };
    let (ws, _) = data
        .create_workspace("Home", WorkspaceKind::Local, "correct horse battery", kdf)
        .unwrap();
    let w = data.workspace(ws).unwrap().clone();
    let nas = host(&w, "nas", false);
    let quiet = host(&w, "quiet", true);
    let unseen = host(&w, "unseen", false);
    data.save_hosts(ws, &[nas.clone(), quiet.clone(), unseen.clone()])
        .unwrap();

    // The stored attention of the metrics-off host is from before it was
    // switched off: it must not show.
    let monitored = [
        stored(
            &nas,
            93,
            vec![Attention::DiskHigh {
                mount: "/".into(),
                percent: 93,
                critical: false,
            }],
        ),
        stored(
            &quiet,
            100,
            vec![Attention::DiskHigh {
                mount: "/".into(),
                percent: 100,
                critical: true,
            }],
        ),
    ];
    let d = dashboard_from(&data, &monitored, "blocks", NOW);

    assert_eq!(d.attention.len(), 1);
    assert_eq!(d.attention[0].name, "nas");
    assert_eq!(d.attention[0].reason, "Disk / 93 %");

    let card = |n: &str| d.cards.iter().find(|c| c.name == n).unwrap();
    assert_eq!(card("nas").disk, Some(93));
    assert_eq!(card("nas").cpu, Some(12));
    assert!(card("nas").attention);
    assert_eq!(card("nas").status, "Disk high");
    // Metrics off: up/down only, no rings, no alert.
    let q = card("quiet");
    assert!(!q.attention);
    assert_eq!((q.cpu, q.mem, q.disk), (None, None, None));
    assert_eq!(q.status, "Up");
    // Not monitored by the server.
    let u = card("unseen");
    assert_eq!(u.status, "Not checked");
    assert_eq!((u.cpu, u.mem, u.disk), (None, None, None));

    assert!(d.summary.contains("1 needs attention"), "{}", d.summary);
    assert!(d.summary.contains("/ 3 hosts online"), "{}", d.summary);

    // Attention first lists the host that needs it before the rest.
    let a = dashboard_from(&data, &monitored, "attention", NOW);
    assert_eq!(a.cards[0].name, "nas");
}

/// The server's "CPU high" needs minutes of readings the phone does not
/// have: the Dashboard keeps the server's verdict, like the Home card.
#[test]
fn server_cpu_high_alert_survives_on_the_dashboard() {
    let dir = tempfile::tempdir().unwrap();
    let mut data = AppData::open(&dir.path().join("opnterm.db")).unwrap();
    let kdf = opnterm_vault::KdfParams {
        m_kib: 64,
        t: 1,
        p: 1,
    };
    let (ws, _) = data
        .create_workspace("Home", WorkspaceKind::Local, "correct horse battery", kdf)
        .unwrap();
    let w = data.workspace(ws).unwrap().clone();
    let busy = host(&w, "busy", false);
    let off = host(&w, "off", true);
    data.save_hosts(ws, &[busy.clone(), off.clone()]).unwrap();

    let monitored = [
        stored(&busy, 10, vec![Attention::CpuHigh]),
        // Metrics off since: the stale CPU alert is dropped.
        stored(&off, 10, vec![Attention::CpuHigh]),
    ];
    let d = dashboard_from(&data, &monitored, "blocks", NOW);
    assert_eq!(d.attention.len(), 1, "{:?}", d.attention);
    assert_eq!(d.attention[0].name, "busy");
    assert!(d.cards.iter().find(|c| c.name == "busy").unwrap().attention);
    assert!(!d.cards.iter().find(|c| c.name == "off").unwrap().attention);
    assert!(d.summary.contains("1 needs attention"), "{}", d.summary);
}
