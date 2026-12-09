// SPDX-License-Identifier: GPL-3.0-or-later
//! Host scripts (#19): what to copy to the host and how to run it.
//!
//! The app copies [`HostPlan::bytes`] over SFTP to [`HostPlan::file`] (a
//! name in the SFTP home folder, where commands start too), runs
//! [`HostPlan::command`] on an exec channel, sends [`HostPlan::stdin`]
//! (the sudo password, so it is never on a command line or in a log) and
//! closes stdin, streams the output into the log, and removes the file
//! afterwards, also after Cancel.
//!
//! Parameters: `{name}` placeholders are filled in for shell and
//! PowerShell (as in snippets). Every value is also given as an
//! environment variable (`env name=value`, a `-` in the name becoming
//! `_`) for sh, bash and Python, and as `-name value` to PowerShell, which
//! binds them to the script's `param()` block.

use std::collections::BTreeMap;

use opnterm_core::scripts::{Script, ScriptKind, encode, parameters};
use opnterm_core::snippets::render;
use opnterm_core::tmux::shell_quote;
use zeroize::Zeroizing;

/// The start of the temporary file's name.
pub const FILE_PREFIX: &str = ".opnterm-run-";

/// The host's kind of system, read from its SFTP home folder.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostOs {
    /// Linux, macOS, BSD: a POSIX shell runs commands.
    Posix,
    /// Windows' OpenSSH: `cmd.exe` (or PowerShell) runs commands.
    Windows,
}

impl HostOs {
    /// Windows' SFTP server shows paths as `/C:/Users/me`.
    pub fn from_home(home: &str) -> HostOs {
        let b = home.as_bytes();
        let drive = |s: &[u8]| s.len() >= 2 && s[0].is_ascii_alphabetic() && s[1] == b':';
        if drive(b) || (b.first() == Some(&b'/') && drive(&b[1..])) {
            HostOs::Windows
        } else {
            HostOs::Posix
        }
    }
}

/// Run with sudo: the password (asked once per run, or the host's saved
/// sudo password).
pub type SudoPassword = Zeroizing<String>;

/// What to do on one host.
pub struct HostPlan {
    /// The temporary file, relative to the home folder.
    pub file: String,
    /// Its contents, in the script's own encoding.
    pub bytes: Vec<u8>,
    /// What to run (exec channel).
    pub command: String,
    /// To send on stdin before closing it.
    pub stdin: Option<Zeroizing<String>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlanError {
    /// Rhai runs inside the app, not on the host.
    NotAHostScript,
    MissingValue(String),
    NeedsPosix(ScriptKind),
    SudoOnWindows,
    PythonParamsOnWindows,
}

impl std::fmt::Display for PlanError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PlanError::NotAHostScript => {
                f.write_str("Rhai scripts run in OpnTerm against a session, not on the host.")
            }
            PlanError::MissingValue(n) => write!(f, "Give a value for {n}."),
            PlanError::NeedsPosix(k) => write!(
                f,
                "{} scripts run on Linux and macOS hosts; this host runs Windows.",
                k.label()
            ),
            PlanError::SudoOnWindows => f.write_str("Run with sudo is for Linux and macOS hosts."),
            PlanError::PythonParamsOnWindows => f.write_str(
                "Python scripts with parameters run on Linux and macOS hosts; this host runs Windows.",
            ),
        }
    }
}

impl std::error::Error for PlanError {}

/// The temporary file's name for run `run_id` (hex, at least 8).
pub fn file_name(kind: ScriptKind, run_id: &str) -> String {
    let id: String = run_id
        .chars()
        .filter(char::is_ascii_alphanumeric)
        .take(16)
        .collect();
    format!("{FILE_PREFIX}{id}.{}", kind.extension())
}

/// An environment variable name for parameter `name`: `-` becomes `_`.
fn env_name(name: &str) -> String {
    name.replace('-', "_")
}

/// Quotes `s` for `cmd.exe` passing it to PowerShell's `-File` arguments:
/// in double quotes, a quote doubled.
fn win_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('"', "\"\""))
}

/// The plan for running `script` on a host of `os`, with parameter
/// `values` (every parameter needs one; it may be empty), with sudo when
/// `sudo` is given. `run_id` names the temporary file.
pub fn plan(
    script: &Script,
    values: &BTreeMap<String, String>,
    os: HostOs,
    sudo: Option<&SudoPassword>,
    run_id: &str,
) -> Result<HostPlan, PlanError> {
    if !script.kind.on_host() {
        return Err(PlanError::NotAHostScript);
    }
    let params = parameters(script);
    for p in &params {
        if !values.contains_key(&p.name) {
            return Err(PlanError::MissingValue(p.name.clone()));
        }
    }
    let kind = script.kind;
    if os == HostOs::Windows {
        if matches!(kind, ScriptKind::Shell | ScriptKind::Bash) {
            return Err(PlanError::NeedsPosix(kind));
        }
        if sudo.is_some() {
            return Err(PlanError::SudoOnWindows);
        }
        if kind == ScriptKind::Python && !params.is_empty() {
            return Err(PlanError::PythonParamsOnWindows);
        }
    }
    // `{name}` filled in where those are parameters (shell, PowerShell).
    let mut filled = script.clone();
    if matches!(
        kind,
        ScriptKind::Shell | ScriptKind::Bash | ScriptKind::PowerShell
    ) {
        filled.body =
            render(&script.body, values).map_err(|m| PlanError::MissingValue(m.0.clone()))?;
    }
    let file = file_name(kind, run_id);
    let bytes = encode(&filled);
    let ordered: Vec<(&str, &str)> = params
        .iter()
        .map(|p| (p.name.as_str(), values[&p.name].as_str()))
        .collect();

    let command = match os {
        HostOs::Windows => {
            let mut c = match kind {
                ScriptKind::PowerShell => format!(
                    "powershell -NoProfile -NonInteractive -ExecutionPolicy Bypass -File {file}"
                ),
                _ => format!("python {file}"),
            };
            if kind == ScriptKind::PowerShell {
                for (n, v) in &ordered {
                    c.push_str(&format!(" -{n} {}", win_quote(v)));
                }
            }
            c
        }
        HostOs::Posix => {
            let path = format!("./{file}");
            let mut run = String::new();
            let env: Vec<String> = ordered
                .iter()
                .map(|(n, v)| shell_quote(&format!("{}={v}", env_name(n))))
                .collect();
            if !env.is_empty() && kind != ScriptKind::PowerShell {
                run.push_str("env ");
                run.push_str(&env.join(" "));
                run.push(' ');
            }
            match kind {
                ScriptKind::Shell => run.push_str(&format!("sh {path}")),
                ScriptKind::Bash => run.push_str(&format!("bash {path}")),
                ScriptKind::Python => run.push_str(&format!("python3 {path}")),
                _ => {
                    run.push_str(&format!("pwsh -NoProfile -NonInteractive -File {path}"));
                    for (n, v) in &ordered {
                        run.push_str(&format!(" -{n} {}", shell_quote(v)));
                    }
                }
            }
            let body = match sudo {
                // As root already: no sudo, and nothing reads the password.
                Some(_) => format!(
                    "if [ \"$(id -u)\" = 0 ]; then exec {run} </dev/null; \
                     else exec sudo -S -p '' {run}; fi"
                ),
                None => format!("exec {run} </dev/null"),
            };
            format!("sh -c {}", shell_quote(&body))
        }
    };
    let stdin = sudo.map(|p| Zeroizing::new(format!("{}\n", p.as_str())));
    Ok(HostPlan {
        file,
        bytes,
        command,
        stdin,
    })
}

/// Whether a failed host script's output says sudo wanted a password it
/// did not get, or got a wrong one.
pub fn sudo_refused(out: &str) -> bool {
    let o = out.to_lowercase();
    o.contains("incorrect password")
        || o.contains("sorry, try again")
        || o.contains("a password is required")
        || o.contains("a terminal is required")
        || o.contains("is not in the sudoers file")
        || o.contains("may not run sudo")
}
