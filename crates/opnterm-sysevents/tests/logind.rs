// SPDX-License-Identifier: GPL-3.0-or-later
//! The Linux watcher against a stand-in logind on the session bus, under a
//! private name. Skipped (with a note) where there is no session bus.
#![cfg(target_os = "linux")]

use std::collections::HashMap;
use std::time::{Duration, Instant};

use opnterm_sysevents::SystemEvent;
use opnterm_sysevents::linux::watch_logind;
use zbus::blocking::Connection;
use zbus::zvariant::{OwnedObjectPath, Value};

const MANAGER_PATH: &str = "/org/freedesktop/login1";
const SESSION_PATH: &str = "/org/freedesktop/login1/session/test";

struct FakeManager;

#[zbus::interface(name = "org.freedesktop.login1.Manager")]
impl FakeManager {
    fn get_session(&self, id: &str) -> zbus::fdo::Result<OwnedObjectPath> {
        assert_eq!(id, "auto");
        Ok(OwnedObjectPath::try_from(SESSION_PATH).unwrap())
    }
}

fn hint_changed(service: &Connection, iface: &str, locked: bool) {
    let changed: HashMap<&str, Value<'_>> = HashMap::from([("LockedHint", Value::Bool(locked))]);
    service
        .emit_signal(
            None::<&str>,
            SESSION_PATH,
            "org.freedesktop.DBus.Properties",
            "PropertiesChanged",
            &(iface, changed, Vec::<&str>::new()),
        )
        .unwrap();
}

#[test]
fn logind_signals_become_events() {
    let name = format!("org.opnterm.test.login1.p{}", std::process::id());
    let Ok(service) = zbus::blocking::connection::Builder::session()
        .and_then(|b| b.name(name.clone()))
        .and_then(|b| b.serve_at(MANAGER_PATH, FakeManager))
        .and_then(|b| b.build())
    else {
        eprintln!("no D-Bus session bus here; skipping");
        return;
    };
    let client = Connection::session().unwrap();
    let (tx, rx) = async_channel::unbounded();
    let _watcher = watch_logind(&client, &name, tx).expect("manager reachable");

    let manager = "org.freedesktop.login1.Manager";
    let session = "org.freedesktop.login1.Session";
    let emit = |path: &str, iface: &str, signal: &str| {
        service
            .emit_signal(None::<&str>, path, iface, signal, &())
            .unwrap()
    };
    // Waking up (false) is not an event; going to sleep (true) is.
    service
        .emit_signal(
            None::<&str>,
            MANAGER_PATH,
            manager,
            "PrepareForSleep",
            &(false,),
        )
        .unwrap();
    service
        .emit_signal(
            None::<&str>,
            MANAGER_PATH,
            manager,
            "PrepareForSleep",
            &(true,),
        )
        .unwrap();
    emit(SESSION_PATH, session, "Lock");
    // Unlocking, and other interfaces' properties, are not events.
    hint_changed(&service, session, false);
    hint_changed(&service, "org.example.Other", true);
    hint_changed(&service, session, true);

    let mut got = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        match rx.try_recv() {
            Ok(e) => got.push(e),
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
    let count = |e: SystemEvent| got.iter().filter(|g| **g == e).count();
    assert_eq!(count(SystemEvent::WillSleep), 1, "{got:?}");
    assert_eq!(count(SystemEvent::ScreenLocked), 2, "{got:?}");
}
