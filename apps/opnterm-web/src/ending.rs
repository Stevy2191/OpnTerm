// SPDX-License-Identifier: GPL-3.0-or-later
//! Ending a session on the server from the Server page (#117): the row goes
//! at once, and the server is asked to end it 5 seconds later, so the note
//! "Ended Media Server session · Undo" can take it back. Closing the page
//! meanwhile ends it right away.

use std::cell::RefCell;
use std::collections::HashSet;
use std::rc::Rc;
use std::time::Duration;

use leptos::prelude::*;
use uuid::Uuid;

use crate::app::Ctx;
use crate::server_page::{BUSY, net, net_when_free};

/// How long End waits for Undo.
const UNDO_FOR: Duration = Duration::from_secs(5);

thread_local! {
    /// Sessions waiting to be ended (Undo still possible).
    static PENDING: RefCell<HashSet<Uuid>> = RefCell::new(HashSet::new());
}

/// The sessions waiting to be ended.
pub(crate) fn pending() -> HashSet<Uuid> {
    PENDING.with(|p| p.borrow().clone())
}

/// Ends session `id` (on `name`) on the server after [`UNDO_FOR`], taking
/// its row away now.
pub(crate) fn end_with_undo(ctx: Ctx, id: Uuid, name: &str) {
    ends_with_undo(ctx, vec![id], format!("Ended {name} session"));
}

/// [`end_with_undo`] for several ("Ended 3 detached sessions").
pub(crate) fn ends_with_undo(ctx: Ctx, ids: Vec<Uuid>, text: String) {
    if ids.is_empty() {
        return;
    }
    for id in &ids {
        PENDING.with(|p| p.borrow_mut().insert(*id));
        ctx.on_server.hide(*id);
    }
    let undo_ids = ids.clone();
    let undo: Rc<dyn Fn()> = Rc::new(move || {
        for id in &undo_ids {
            PENDING.with(|p| p.borrow_mut().remove(id));
            ctx.on_server.unhide(ctx, *id);
        }
    });
    crate::toast::show(text, Some(("Undo", undo)));
    set_timeout(
        move || {
            let still: Vec<Uuid> = ids
                .into_iter()
                .filter(|id| PENDING.with(|p| p.borrow_mut().remove(id)))
                .collect();
            end_now(ctx, still);
        },
        UNDO_FOR,
    );
}

thread_local! {
    /// Sessions a closed tab is ending: the server lists them until it did.
    static CLOSING: RefCell<HashSet<Uuid>> = RefCell::default();
}

/// Marks a closed tab's session as ending, or (`false`) as still running.
pub(crate) fn closing(id: Uuid, yes: bool) {
    CLOSING.with_borrow_mut(|c| if yes { c.insert(id) } else { c.remove(&id) });
}

/// Whether the session is being ended from here: not one to attach to.
pub(crate) fn is_ending(id: Uuid) -> bool {
    CLOSING.with_borrow(|c| c.contains(&id)) || pending().contains(&id)
}

/// Asks the server to end `ids`; one it refuses comes back with the error.
fn end_now(ctx: Ctx, ids: Vec<Uuid>) {
    for id in ids {
        leptos::task::spawn_local(async move {
            let done = match net_when_free(ctx).await {
                Some(net) => opnterm_web_core::server::end(&net, id).await,
                None => Err(BUSY.to_string()),
            };
            if let Err(e) = done {
                ctx.on_server.unhide(ctx, id);
                crate::toast::show(format!("The session wasn\u{2019}t ended: {e}"), None);
            }
        });
    }
}

/// The page is closing: ends what waits for Undo right away.
pub(crate) fn flush_on_unload(ctx: Ctx) {
    let ids: Vec<Uuid> = PENDING.with(|p| p.borrow_mut().drain().collect());
    if let (false, Some(net)) = (ids.is_empty(), net(ctx)) {
        opnterm_web_core::server::end_on_unload(&net, &ids);
    }
}
