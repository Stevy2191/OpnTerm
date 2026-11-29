// SPDX-License-Identifier: GPL-3.0-or-later
//! How views reach the network: the app installs a [`Connector`] that runs
//! connections on its async runtime (the UI crate has none).

use std::rc::Rc;

use gpui::{App, Global};
use opnterm_state::ConnectPlan;

/// Called with the outcome of a test: `Ok` or the error text.
pub type TestDone = Box<dyn FnOnce(Result<(), String>, &mut App)>;

pub trait Connector {
    /// Connects and authenticates to `plan.host`, then disconnects.
    fn test(&self, plan: ConnectPlan, cx: &mut App, done: TestDone);
}

/// The installed [`Connector`], as a GPUI global.
#[derive(Clone)]
pub struct ConnectorHandle(pub Rc<dyn Connector>);

impl Global for ConnectorHandle {}

impl ConnectorHandle {
    /// Runs a test with the installed connector; without one, reports an error.
    pub fn test(plan: ConnectPlan, cx: &mut App, done: TestDone) {
        match cx.try_global::<ConnectorHandle>().cloned() {
            Some(c) => c.0.test(plan, cx, done),
            None => done(Err("no connector installed".into()), cx),
        }
    }
}
