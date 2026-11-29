// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
//! OpnTerm desktop application.

mod app;
mod menus;
mod runtime;

fn main() {
    app::run();
}
