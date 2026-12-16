// SPDX-License-Identifier: GPL-3.0-or-later
//! How views reach the network: the app installs a [`Connector`] that runs
//! connections on its async runtime (the UI crate has none).

use std::rc::Rc;

use gpui::{App, Global};
use opnterm_state::ConnectPlan;

/// Called with the outcome of a test: `Ok` or the error text.
pub type TestDone = Box<dyn FnOnce(Result<(), String>, &mut App)>;

/// What a command printed: exit status (`None` when the host did not say),
/// stdout and stderr; or the error text when it could not be run.
pub type ExecResult = Result<(Option<u32>, Vec<u8>, Vec<u8>), String>;

/// Called with the outcome of [`Connector::exec`].
pub type ExecDone = Box<dyn FnOnce(ExecResult, &mut App)>;

pub trait Connector {
    /// Connects and authenticates to `plan.host`, then disconnects.
    fn test(&self, plan: ConnectPlan, cx: &mut App, done: TestDone);

    /// Signs in to `plan.host` as a terminal would (its effective
    /// credential, jump hosts, and a prompt for an "ask each time" one),
    /// runs `command` there and disconnects.
    fn exec(&self, _plan: ConnectPlan, _command: String, cx: &mut App, done: ExecDone) {
        done(Err("this connector cannot run commands".into()), cx);
    }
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

impl ConnectorHandle {
    /// Runs `command` on `plan.host` with the installed connector; without
    /// one, reports an error.
    pub fn exec(plan: ConnectPlan, command: String, cx: &mut App, done: ExecDone) {
        match cx.try_global::<ConnectorHandle>().cloned() {
            Some(c) => c.0.exec(plan, command, cx, done),
            None => done(Err("no connector installed".into()), cx),
        }
    }
}
