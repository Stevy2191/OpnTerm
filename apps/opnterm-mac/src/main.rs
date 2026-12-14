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
    // Decide off the UI thread whether Touch ID can be kept at all.
    std::thread::spawn(|| {
        let _ = opnterm_vault::biometric::supported();
    });
    app::run();
}
