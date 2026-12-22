// SPDX-License-Identifier: GPL-3.0-or-later
//! What is chosen on the Nmap page, and the command it makes.

use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::nmap::{
    Entry, RunAs, SavedBody, SavedScan, Scan, ShellKind, check_typed, command, fill_target,
    names_address, needs_admin, strip_target,
};

/// Where the scan runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RunFrom {
    ThisComputer,
    Host {
        workspace: WorkspaceId,
        host: HostId,
        /// It signs in as root, so no `sudo`.
        root: bool,
    },
}

pub struct NmapForm {
    pub from: RunFrom,
    /// What to scan, as typed. Change it with `set_targets`.
    pub targets: String,
    scan: Scan,
    /// The command edited by hand: it wins over the options.
    typed: Option<String>,
    /// This computer's shell, nmap and whether it has `sudo`.
    shell: ShellKind,
    program: String,
    sudo: bool,
}

impl NmapForm {
    pub fn new(shell: ShellKind, local_program: String, sudo: bool) -> Self {
        NmapForm {
            from: RunFrom::ThisComputer,
            targets: String::new(),
            scan: Scan::default(),
            typed: None,
            shell,
            program: local_program,
            sudo,
        }
    }

    /// Where this computer's nmap is now: it may be installed while the page
    /// is open.
    pub fn set_local_program(&mut self, program: String) {
        self.program = program;
    }

    /// The target box changed. A command edited by hand follows it, where the
    /// old target stands in it.
    pub fn set_targets(&mut self, targets: String) {
        if let Some(text) = &mut self.typed {
            *text = strip_target(text, &self.targets);
        }
        self.targets = targets;
    }

    /// The edited command has its own target, so the target box does nothing.
    pub fn ignores_target(&self) -> bool {
        !self.targets.trim().is_empty()
            && self
                .typed
                .as_ref()
                .is_some_and(|t| !strip_target(t, &self.targets).contains("{target}"))
    }

    pub fn scan(&self) -> &Scan {
        &self.scan
    }

    pub fn set(&mut self, id: &str, value: &str) {
        self.scan.set(id, value);
    }

    pub fn clear(&mut self, id: &str) {
        self.scan.clear(id);
    }

    pub fn set_extra(&mut self, extra: String) {
        self.scan.extra = extra;
    }

    /// Fills in a ready-made scan; the target stays.
    pub fn pick(&mut self, entry: &Entry) {
        self.scan = (entry.scan)();
        self.typed = None;
    }

    pub fn pick_saved(&mut self, saved: &SavedScan) {
        match &saved.body {
            SavedBody::Options(scan) => {
                self.scan = scan.clone();
                self.typed = None;
            }
            SavedBody::Typed(text) => self.typed = Some(text.clone()),
        }
    }

    /// The command line was edited: the text wins from here.
    pub fn edit_command(&mut self, text: String) {
        self.typed = Some(text);
    }

    /// Scans another device: a command typed by hand still names the old
    /// one, so the options count again.
    pub fn aim_at(&mut self, target: String) {
        self.targets = target;
        self.back_to_options();
    }

    pub fn back_to_options(&mut self) {
        self.typed = None;
    }

    pub fn is_typed(&self) -> bool {
        self.typed.is_some()
    }

    fn run_as(&self) -> RunAs<'_> {
        match self.from {
            RunFrom::ThisComputer => RunAs {
                shell: self.shell,
                sudo: self.sudo,
                program: &self.program,
            },
            RunFrom::Host { root, .. } => RunAs {
                shell: ShellKind::Posix,
                sudo: !root,
                program: "nmap",
            },
        }
    }

    /// The command to run, or why Run has to wait.
    pub fn command(&self) -> Result<String, String> {
        let run = self.run_as();
        match &self.typed {
            Some(text) => {
                let line = fill_target(text, &self.targets, run.shell)?;
                check_typed(&line)?;
                Ok(line)
            }
            None => command(&self.scan, &self.targets, &run),
        }
    }

    /// What the command box shows: the command, with `{target}` while the
    /// target is missing or wrong.
    pub fn shown(&self) -> String {
        if let Ok(line) = self.command() {
            return line;
        }
        match &self.typed {
            Some(text) => text.clone(),
            None => command(&self.scan, "target", &self.run_as())
                .ok()
                .and_then(|line| Some(format!("{}{{target}}", line.strip_suffix("target")?)))
                .unwrap_or_default(),
        }
    }

    pub fn to_save(&self) -> SavedBody {
        match &self.typed {
            Some(text) => SavedBody::Typed(strip_target(text, &self.targets)),
            None => SavedBody::Options(self.scan.clone()),
        }
    }

    /// Saving keeps an address: in the typed text or the extra flags, or the
    /// typed text has no place for the target.
    pub fn keeps_address(&self) -> bool {
        match self.to_save() {
            SavedBody::Typed(t) => !t.contains("{target}") || names_address(&t),
            SavedBody::Options(s) => names_address(&s.extra),
        }
    }

    /// On Windows there is no `sudo` to write: the page says what to do.
    pub fn windows_admin_note(&self) -> bool {
        self.from == RunFrom::ThisComputer
            && !self.sudo
            && self.typed.is_none()
            && needs_admin(&self.scan)
    }
}
