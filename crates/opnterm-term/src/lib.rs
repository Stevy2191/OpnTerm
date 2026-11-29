// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
pub mod model;
pub mod pty;

pub use model::{CellSnapshot, Rgb, RowSnapshot, TermMode, TerminalModel};
pub use pty::{PtyError, resolve_shell, spawn_local};
