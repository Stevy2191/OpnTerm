// SPDX-License-Identifier: GPL-3.0-or-later
#![forbid(unsafe_code)]
pub mod grid;
pub mod highlight_cache;
pub mod input;
pub mod layout;
pub mod log;
pub mod model;
pub mod mouse;
pub mod paste;
pub mod pty;
pub mod pump;
pub use opnterm_core::reconnect;
pub mod search;
pub mod selection;
/// Sudo prompt detection lives in `opnterm-core` (the web build shares it).
pub use opnterm_core::sudo;
pub mod urls;

pub use highlight_cache::HighlightCache;
pub use input::{Key, KeyInput, Modifiers, Typed, encode_key, encode_keystroke, typed};
pub use log::{LogWriter, SessionLog};
pub use model::{CellSnapshot, Rgb, RowSnapshot, TermMode, TerminalModel};
pub use paste::{bracket_paste, paste_bytes, paste_line_count, paste_needs_warning};
pub use pty::{PtyError, login_args, resolve_shell, spawn_local};
pub use search::{Match, SearchState};
pub use selection::{GridPos, SelRange, Selection, SelectionKind};
pub use urls::find_urls;
