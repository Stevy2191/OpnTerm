// SPDX-License-Identifier: GPL-3.0-or-later
//! "Unlock with my computer login": opens a local workspace from the
//! password kept in the login keychain, with no dialog. The rules for when
//! to do it are `opnterm_state::login_unlock`; the item is
//! `opnterm_vault::login_unlock`.

use gpui::{App, Entity};
use opnterm_core::ids::WorkspaceId;
use opnterm_state::AppData;
use opnterm_vault::VaultError;

use crate::offload::offload;

/// Unlocks `ws` from its keychain item (the read may show the system's
/// one-time "allow access" prompt; the key derivation runs off the main
/// thread). `done(cx, ok)` runs afterwards: `ok` is true when `ws` is
/// unlocked. A password that no longer fits is forgotten; nothing is shown
/// or logged with the secret.
pub fn try_unlock(
    data: &Entity<AppData>,
    ws: WorkspaceId,
    cx: &mut App,
    done: impl FnOnce(&mut App, bool) + 'static,
) {
    let (header, unlocked) = {
        let d = data.read(cx);
        (d.header(ws).cloned(), d.is_unlocked(ws))
    };
    let Some(header) = header.filter(|h| !h.is_server() && !unlocked) else {
        done(cx, unlocked);
        return;
    };
    let rx = offload(cx, move || {
        let pw = opnterm_vault::login_unlock::unlock(ws.0).ok()?;
        match header.unlock(pw.as_str()) {
            Ok(vault) => Some(vault),
            Err(VaultError::WrongPassword) => {
                // Stale (the password changed elsewhere).
                opnterm_vault::login_unlock::forget(ws.0);
                None
            }
            Err(_) => None,
        }
    });
    let data = data.clone();
    cx.spawn(async move |cx| {
        let vault = rx.recv().await.ok().flatten();
        cx.update(|cx| {
            let ok = vault.is_some_and(|v| {
                data.update(cx, |d, cx| {
                    let ok = d.unlock_with(ws, v).is_ok();
                    if ok {
                        cx.notify();
                    }
                    ok
                })
            });
            done(cx, ok);
        });
    })
    .detach();
}

/// Deletes the items of every local workspace (the setting was turned off).
pub fn forget_all(data: &Entity<AppData>, cx: &App) {
    for ws in data.read(cx).login_unlock_workspaces() {
        opnterm_vault::login_unlock::forget(ws.0);
    }
}
