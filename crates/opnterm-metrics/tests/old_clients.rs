// SPDX-License-Identifier: GPL-3.0-or-later
//! `GET /v1/metrics` must stay readable by apps from before scheduled jobs
//! (0.5): they read `attention` into an enum with no job variant, so a failed
//! job travels in a field of its own.

use opnterm_core::ids::HostId;
use opnterm_metrics::api::{HostMetrics, ServerMetrics};
use opnterm_metrics::{Attention, HostSample, HostStatus, SampleSource};
use serde::Deserialize;

/// What a 0.5 app reads (its own copy of the types, no job variant, and no
/// `deny_unknown_fields` anywhere, as in the real ones).
mod v05 {
    use serde::Deserialize;

    #[derive(Debug, Deserialize)]
    #[serde(tag = "kind", rename_all = "snake_case")]
    #[allow(dead_code)]
    pub enum Attention {
        Down,
        CpuHigh,
        MemHigh,
        DiskHigh {
            mount: String,
            percent: u8,
            critical: bool,
        },
        Container {
            name: String,
            state: serde_json::Value,
        },
        NeedsSignIn,
        HostKeyChanged,
    }

    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    pub struct HostMetrics {
        pub latest: serde_json::Value,
        pub attention: Vec<Attention>,
        #[serde(default)]
        pub alert_since_ms: Option<i64>,
    }

    #[derive(Debug, Deserialize)]
    #[allow(dead_code)]
    pub struct ServerMetrics {
        pub hosts: Vec<HostMetrics>,
    }
}

fn host(attention: Vec<Attention>) -> HostMetrics {
    HostMetrics {
        latest: HostSample {
            host: HostId::new(),
            at_ms: 5,
            source: SampleSource::Server,
            status: HostStatus::Up,
            rtt_ms: Some(1),
            probe: None,
            refused: false,
            issue: None,
        },
        attention,
        alert_since_ms: Some(5),
    }
}

#[test]
fn an_older_app_still_reads_a_response_with_a_failed_job() {
    let m = ServerMetrics {
        hosts: vec![host(vec![
            Attention::MemHigh,
            Attention::Job {
                name: "certbot".into(),
                exit: Some(1),
            },
        ])],
        ..ServerMetrics::default()
    };
    let json = serde_json::to_string(&m).unwrap();
    assert!(!json.contains("\"kind\":\"job\""), "{json}");
    let old: v05::ServerMetrics = serde_json::from_str(&json).unwrap();
    assert_eq!(old.hosts[0].attention.len(), 1);
    assert!(matches!(old.hosts[0].attention[0], v05::Attention::MemHigh));
    assert_eq!(old.hosts[0].alert_since_ms, Some(5));
    // This version reads its own answer whole.
    let back: ServerMetrics = serde_json::from_str(&json).unwrap();
    assert_eq!(back, m);
}

#[test]
fn a_host_without_failed_jobs_is_written_as_it_always_was() {
    let h = host(vec![Attention::CpuHigh]);
    let v = serde_json::to_value(&h).unwrap();
    assert!(v.get("failed_jobs").is_none());
    assert_eq!(serde_json::from_value::<HostMetrics>(v).unwrap(), h);
    // A response of an older server (no `failed_jobs`) reads too.
    #[derive(Deserialize)]
    struct Probe {
        attention: Vec<serde_json::Value>,
    }
    let p: Probe = serde_json::from_value(serde_json::to_value(&h).unwrap()).unwrap();
    assert_eq!(p.attention.len(), 1);
}
