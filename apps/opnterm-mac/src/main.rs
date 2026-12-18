// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
// Windows: a GUI app, with no console window behind it.
#![cfg_attr(windows, windows_subsystem = "windows")]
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
