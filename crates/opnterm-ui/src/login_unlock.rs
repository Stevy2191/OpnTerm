// SPDX-License-Identifier: GPL-3.0-or-later
//! "Unlock with my computer login": opens a workspace (local, or a server
//! account's) from the password kept in the login keychain, with no dialog. The rules for when
//! to do it are `opnterm_state::login_unlock`; the item is
//! `opnterm_vault::login_unlock`.

use gpui::{App, Entity};
use opnterm_core::ids::WorkspaceId;
use opnterm_core::secret::Secret;
use opnterm_state::AppData;
use opnterm_vault::VaultError;

use crate::offload::offload;

/// Unlocks `ws` from its keychain item (never with a system prompt; the key
/// derivation runs off the main thread). `done(cx, ok)` runs afterwards: `ok` is true when `ws` is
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
    // A server account's header opens with the plain unlock too (the
    // sign-in key it also gives is not needed: the session resumes).
    let Some(header) = header.filter(|_| !unlocked) else {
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

/// Deletes the items of every workspace (the setting was turned off).
pub fn forget_all(data: &Entity<AppData>, cx: &App) {
    for w in data.read(cx).workspaces() {
        opnterm_vault::login_unlock::forget(w.id.0);
    }
}

/// After `ws` unlocked with the master password `pw`: keeps it for the
/// computer-login unlock when the setting is on, the workspace is not left
/// out and has no item it can read (a workspace added after the setting was
/// turned on, one whose item went stale, or the first unlock after an
/// update). Nothing is shown if the keychain
/// refuses: the password keeps working.
pub fn remember_after_unlock(data: &Entity<AppData>, ws: WorkspaceId, pw: &Secret, cx: &App) {
    let s = crate::AppSettings::get(cx);
    if !s.login_unlock || !opnterm_vault::login_unlock::supported() {
        return;
    }
    let key = data.read(cx).login_unlock_key(ws);
    if !opnterm_state::login_unlock::keep_password(
        s.login_unlock,
        s.login_unlock_skip.contains(&key),
        opnterm_vault::login_unlock::has(key.0),
        opnterm_vault::login_unlock::was_refused(key.0),
    ) {
        return;
    }
    if let Err(e) = opnterm_vault::login_unlock::store(key.0, pw.expose()) {
        eprintln!("OpnTerm: could not keep the password for the computer login: {e}");
    }
}
