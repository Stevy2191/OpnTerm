// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! OpnTerm desktop application.

mod app;
mod connect;
mod menus;
mod prompter;
mod runtime;

fn main() {
    app::run();
}
