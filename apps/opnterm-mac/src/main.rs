// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! OpnTerm desktop application.

mod app;
mod connect;
mod files;
mod host_stats;
mod install;
mod menus;
mod notifications;
mod prompter;
mod runtime;
mod tmux;
mod update;

fn main() {
    app::run();
}
