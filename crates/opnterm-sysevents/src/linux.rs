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
