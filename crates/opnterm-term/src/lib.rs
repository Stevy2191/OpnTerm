// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
pub mod input;
pub mod log;
pub mod model;
pub mod paste;
pub mod pty;
pub mod search;
pub mod urls;

pub use input::{Key, KeyInput, encode_key};
pub use log::SessionLog;
pub use model::{CellSnapshot, Rgb, RowSnapshot, TermMode, TerminalModel};
pub use paste::{bracket_paste, paste_needs_warning};
pub use pty::{PtyError, resolve_shell, spawn_local};
pub use search::Match;
pub use urls::find_urls;
