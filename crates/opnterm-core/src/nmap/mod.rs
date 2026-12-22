// SPDX-License-Identifier: GPL-3.0-or-later
//! The Nmap page without its screen: the options and the library to choose
//! from, the checks, and the command line they make. OpnTerm does not
//! include nmap: it types the command into a terminal, where a copy the
//! user installed runs it, and never reads the results.

mod command;
mod library;
mod options;
mod probe;

pub use command::{
    RunAs, ShellKind, check_typed, command, names_address, needs_admin, parse_targets,
    script_warning,
};
pub use library::{Entry, LIBRARY, NmapPrefs, SavedBody, SavedScan, fill_target, strip_target};
pub use options::{Group, OPTIONS, Opt, SPEEDS, Scan, ValueKind, clashes, option};
pub use probe::{
    LOCAL_FOLDERS, Os, PROBE_COMMAND, Probe, find_local, install_command, local_os, parse_probe,
};
