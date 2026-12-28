// SPDX-License-Identifier: GPL-3.0-or-later
//! Running scripts from the library (#19), without I/O, for the desktop,
//! the web page and the phone alike: [`host`] plans a host script (copied
//! over SFTP and run with its interpreter), [`device`] runs a Rhai script
//! against a terminal session. The run itself and its history are
//! `opnterm_core::run_history`.
#![forbid(unsafe_code)]

pub mod builtin;
pub mod device;
pub mod host;

pub use opnterm_core::run_history;

use opnterm_core::model::Protocol;
use opnterm_core::scripts::ScriptKind;

/// Whether a script of `kind` runs on a host of `protocol`.
pub fn runs_on(kind: ScriptKind, protocol: Protocol) -> bool {
    match protocol {
        Protocol::Ssh => true,
        Protocol::Telnet => !kind.on_host(),
        Protocol::WinRm => kind == ScriptKind::PowerShell,
        _ => false,
    }
}

/// The hosts a script of `kind` runs on, said where it was given another.
pub fn runs_on_text(kind: ScriptKind) -> &'static str {
    match kind {
        ScriptKind::Rhai => "Device scripts run on SSH and Telnet hosts.",
        ScriptKind::PowerShell => "PowerShell scripts run on SSH and PowerShell hosts.",
        _ => "This script runs on SSH hosts.",
    }
}

/// How one host's part of a run ended (the desktop, the web page and the
/// phone run it each with their own I/O).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ScriptEnd {
    /// A host script finished with this exit status.
    Exited(Option<u32>),
    /// A device script finished; save these files.
    Wrote(Vec<device::DeviceFile>),
    /// Cancel was pressed.
    Cancelled,
    /// It could not run, or failed, for this reason.
    Failed(String),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn which_scripts_run_where() {
        use Protocol::*;
        let on = |kind| {
            [Ssh, Telnet, Serial, WinRm, Unknown]
                .into_iter()
                .filter(|p| runs_on(kind, *p))
                .collect::<Vec<_>>()
        };
        for kind in [ScriptKind::Shell, ScriptKind::Bash, ScriptKind::Python] {
            assert_eq!(on(kind), [Ssh]);
        }
        assert_eq!(on(ScriptKind::PowerShell), [Ssh, WinRm]);
        assert_eq!(on(ScriptKind::Rhai), [Ssh, Telnet]);
    }
}
