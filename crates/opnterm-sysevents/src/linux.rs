// SPDX-License-Identifier: GPL-3.0-or-later
//! Linux: logind over D-Bus. `PrepareForSleep(true)` on the manager means
//! the system is about to suspend; the session's `Lock` signal (sent by
//! `loginctl lock-session` and some screen lockers) and its `LockedHint`
//! property turning true (set by GNOME, KDE and others) mean the screen
//! locked.

use std::collections::HashMap;

use zbus::blocking::{Connection, Proxy};
use zbus::zvariant::{OwnedObjectPath, OwnedValue, Value};

use crate::SystemEvent;

/// logind's bus name.
pub const LOGIND: &str = "org.freedesktop.login1";
const MANAGER_PATH: &str = "/org/freedesktop/login1";
const MANAGER: &str = "org.freedesktop.login1.Manager";
const SESSION: &str = "org.freedesktop.login1.Session";
const PROPERTIES: &str = "org.freedesktop.DBus.Properties";

/// The listening threads live as long as the app; there is nothing to undo.
pub struct Watcher;

pub fn watch(events: async_channel::Sender<SystemEvent>) -> Option<Watcher> {
    let conn = Connection::system().ok()?;
    watch_logind(&conn, LOGIND, events)
}

/// Watches the logind service `service` on `conn` (public for tests, which
/// run a stand-in on a private name). Returns `None` when not even the
/// manager can be reached.
pub fn watch_logind(
    conn: &Connection,
    service: &str,
    events: async_channel::Sender<SystemEvent>,
) -> Option<Watcher> {
    let manager = Proxy::new(conn, service.to_string(), MANAGER_PATH, MANAGER).ok()?;
    let sleeps = manager.receive_signal("PrepareForSleep").ok()?;
    {
        let events = events.clone();
        spawn("opnterm-logind-sleep", move || {
            for msg in sleeps {
                if msg.body().deserialize::<bool>() == Ok(true) {
                    let _ = events.try_send(SystemEvent::WillSleep);
                }
            }
        });
    }

    // "auto": the caller's own session (or the user's display session).
    let session: Option<OwnedObjectPath> = manager.call("GetSession", &("auto",)).ok();
    if let Some(path) = session {
        if let Ok(locks) = Proxy::new(conn, service.to_string(), path.clone(), SESSION)
            .and_then(|p| p.receive_signal("Lock"))
        {
            let events = events.clone();
            spawn("opnterm-logind-lock", move || {
                for _ in locks {
                    let _ = events.try_send(SystemEvent::ScreenLocked);
                }
            });
        }
        if let Ok(changes) = Proxy::new(conn, service.to_string(), path, PROPERTIES)
            .and_then(|p| p.receive_signal("PropertiesChanged"))
        {
            spawn("opnterm-logind-hint", move || {
                for msg in changes {
                    let body = msg
                        .body()
                        .deserialize::<(String, HashMap<String, OwnedValue>, Vec<String>)>();
                    if let Ok((iface, changed, _)) = body
                        && iface == SESSION
                        && changed
                            .get("LockedHint")
                            .is_some_and(|v| matches!(&**v, Value::Bool(true)))
                    {
                        let _ = events.try_send(SystemEvent::ScreenLocked);
                    }
                }
            });
        }
    }
    Some(Watcher)
}

fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    // A thread that cannot start only loses that one notification.
    let _ = std::thread::Builder::new().name(name.into()).spawn(f);
}

const PORTAL: &str = "org.freedesktop.portal.Desktop";
const PORTAL_PATH: &str = "/org/freedesktop/portal/desktop";
const PORTAL_SETTINGS: &str = "org.freedesktop.portal.Settings";

/// The desktop's reduced-motion setting: the settings portal first, then
/// `gsettings` (GNOME's `enable-animations`) when there is no portal.
pub fn reduce_motion() -> Option<bool> {
    Connection::session()
        .ok()
        .and_then(|conn| reduce_motion_from_portal(&conn, PORTAL))
        .or_else(|| gsettings_enable_animations().map(|on| !on))
}

/// Reads the motion settings from the portal service `service` on `conn`
/// (public for tests). `None` when it offers none of them.
pub fn reduce_motion_from_portal(conn: &Connection, service: &str) -> Option<bool> {
    let proxy = Proxy::new(conn, service.to_string(), PORTAL_PATH, PORTAL_SETTINGS).ok()?;
    let read = |namespace: &str, key: &str| -> Option<OwnedValue> {
        // `ReadOne` (portal version 2) returns the value; the older `Read`
        // wraps it in one more variant, which `plain` unwraps.
        proxy
            .call::<_, _, OwnedValue>("ReadOne", &(namespace, key))
            .or_else(|_| proxy.call::<_, _, OwnedValue>("Read", &(namespace, key)))
            .ok()
    };
    let appearance = read("org.freedesktop.appearance", "reduced-motion");
    let gnome = read("org.gnome.desktop.interface", "enable-animations");
    let kde = read("org.kde.kdeglobals.KDE", "AnimationDurationFactor");
    decide(
        appearance.as_deref().and_then(|v| match plain(v) {
            Value::U32(n) => Some(*n),
            _ => None,
        }),
        gnome.as_deref().and_then(|v| match plain(v) {
            Value::Bool(b) => Some(*b),
            _ => None,
        }),
        kde.as_deref().and_then(|v| match plain(v) {
            Value::F64(f) => Some(*f),
            _ => None,
        }),
    )
}

fn plain<'a>(v: &'a Value<'a>) -> &'a Value<'a> {
    match v {
        Value::Value(inner) => plain(inner),
        other => other,
    }
}

/// `org.freedesktop.appearance` `reduced-motion` (1: reduce), GNOME's
/// `enable-animations` (false: reduce) and KDE's `AnimationDurationFactor`
/// (0: instant, so reduce). Any one asking for less motion wins; `None`
/// when none was read.
pub fn decide(
    reduced_motion: Option<u32>,
    gnome_animations: Option<bool>,
    kde_factor: Option<f64>,
) -> Option<bool> {
    let asks = [
        reduced_motion.map(|n| n == 1),
        gnome_animations.map(|on| !on),
        kde_factor.map(|f| f <= 0.0),
    ];
    if asks.iter().all(Option::is_none) {
        return None;
    }
    Some(asks.contains(&Some(true)))
}

fn gsettings_enable_animations() -> Option<bool> {
    let out = std::process::Command::new("gsettings")
        .args(["get", "org.gnome.desktop.interface", "enable-animations"])
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    match String::from_utf8_lossy(&out.stdout).trim() {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

pub fn key_event_text() -> Option<String> {
    None
}

/// Links open with `xdg-open` (see [`crate::open_url_behind`]).
pub fn open_url_behind(_: &str) -> bool {
    false
}

#[cfg(test)]
mod tests {
    use super::decide;

    #[test]
    fn reduced_motion_decision() {
        assert_eq!(decide(None, None, None), None);
        assert_eq!(decide(Some(0), None, None), Some(false));
        assert_eq!(decide(Some(1), None, None), Some(true));
        assert_eq!(decide(None, Some(true), None), Some(false));
        assert_eq!(decide(None, Some(false), None), Some(true));
        assert_eq!(decide(None, None, Some(1.0)), Some(false));
        assert_eq!(decide(None, None, Some(0.0)), Some(true));
        // Any one asking for less motion wins.
        assert_eq!(decide(Some(0), Some(false), Some(1.0)), Some(true));
        assert_eq!(decide(Some(0), Some(true), Some(0.5)), Some(false));
    }
}
