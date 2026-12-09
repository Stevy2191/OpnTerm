// SPDX-License-Identifier: GPL-3.0-or-later
//! System notifications (#30): a watched network's alerts, and the notices
//! of server accounts (#111), shown by the system (Notification Center on
//! macOS, the desktop's notification service on Linux). Shown from a
//! thread of their own, as the system call can wait; a failure (no
//! notification service) is ignored, as the alerts are in the Dashboard
//! either way.

use opnterm_ui::network_watch::WatchAlerts;

/// More alerts than this at once are one notification.
const MAX_SEPARATE: usize = 3;

/// The notifications for one sweep's alerts: (title, body).
pub fn texts(a: &WatchAlerts) -> Vec<(String, String)> {
    if a.alerts.len() <= MAX_SEPARATE {
        return a
            .alerts
            .iter()
            .map(|e| e.notification(&a.network))
            .collect();
    }
    let lines: Vec<String> = a
        .alerts
        .iter()
        .take(MAX_SEPARATE)
        .map(|e| e.text())
        .collect();
    let more = a.alerts.len() - MAX_SEPARATE;
    vec![(
        format!("{} changes on {}", a.alerts.len(), a.network),
        format!("{}\nand {more} more in the Dashboard", lines.join("\n")),
    )]
}

pub fn show(a: &WatchAlerts) {
    if !a.notify {
        return;
    }
    show_texts(texts(a));
}

/// Shows each (title, body) as a system notification (server notices,
/// #111, and the alerts above).
pub fn show_texts(texts: Vec<(String, String)>) {
    if texts.is_empty() {
        return;
    }
    std::thread::spawn(move || {
        #[cfg(target_os = "macos")]
        {
            static APP: std::sync::Once = std::sync::Once::new();
            APP.call_once(|| {
                let _ = notify_rust::set_application("io.github.stevy2191.opnterm");
            });
        }
        for (title, body) in texts {
            let _ = notify_rust::Notification::new()
                .appname("OpnTerm")
                .summary(&title)
                .body(&body)
                .show();
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_discovery::watch::{EventKind, WatchEvent};

    fn ev(title: &str) -> WatchEvent {
        WatchEvent {
            at: 0,
            key: title.into(),
            title: title.into(),
            ip: None,
            vendor: None,
            kind: EventKind::Offline,
            alert: true,
            dismissed: false,
        }
    }

    #[test]
    fn a_few_alone_many_together() {
        let few = WatchAlerts {
            network: "Home".into(),
            alerts: vec![ev("NAS")],
            notify: true,
        };
        assert_eq!(
            texts(&few),
            [(
                "Device offline on Home".to_string(),
                "NAS went offline".to_string()
            )]
        );
        let many = WatchAlerts {
            alerts: (0..5).map(|i| ev(&format!("d{i}"))).collect(),
            ..few
        };
        let t = texts(&many);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].0, "5 changes on Home");
        assert!(t[0].1.ends_with("and 2 more in the Dashboard"));
    }
}
