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

/// The first line a host script prints: its process id and group.
pub const PID_MARK: &str = "@@opnterm-pid ";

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
    /// A PowerShell host (WinRM) runs nothing else.
    NeedsPowerShell(ScriptKind),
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
            PlanError::NeedsPowerShell(k) => {
                write!(f, "PowerShell hosts run PowerShell scripts, not {}.", k.label())
            }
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
            // The process group first, for Cancel ([`cancel_command`]): of
            // the shell that becomes the script (under sudo, the one sudo
            // starts), from `ps`, or `/proc` where `ps` is BusyBox's.
            let inner = format!(
                "g=$(ps -o pgid= -p $$ 2>/dev/null || sed 's/.*) //' /proc/$$/stat | cut -d' ' -f3); \
                 echo \"{PID_MARK}$$ $g\"; exec {run} </dev/null"
            );
            let body = match sudo {
                // As root already: no sudo, and nothing reads the password.
                Some(_) => format!(
                    "if [ \"$(id -u)\" = 0 ]; then {inner}; \
                     else exec sudo -S -p '' sh -c {}; fi",
                    shell_quote(&inner)
                ),
                None => inner,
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

/// What to run on a PowerShell host (WinRM), where nothing is copied: the
/// script with `{name}` filled in, and the values for its `param()` block.
/// They go over as they are, never as command text.
pub fn winrm_plan(
    script: &Script,
    values: &BTreeMap<String, String>,
    sudo: bool,
) -> Result<(String, BTreeMap<String, String>), PlanError> {
    if script.kind != ScriptKind::PowerShell {
        return Err(PlanError::NeedsPowerShell(script.kind));
    }
    if sudo {
        return Err(PlanError::SudoOnWindows);
    }
    let named = parameters(script)
        .into_iter()
        .map(|p| match values.get(&p.name) {
            Some(v) => Ok((p.name, v.clone())),
            None => Err(PlanError::MissingValue(p.name)),
        })
        .collect::<Result<_, _>>()?;
    let body = render(&script.body, values).map_err(|m| PlanError::MissingValue(m.0))?;
    Ok((body, named))
}

/// Stops a run that was cancelled and removes its file (POSIX hosts): the
/// script's process group is sent TERM (OpenSSH does not always pass a
/// signal on, and what the script started in the background would stay).
/// `group`: [`HostOutput::group`]. Without it, whatever runs the file is
/// stopped. With sudo when the run used it: give the password on stdin
/// again.
pub fn cancel_command(file: &str, group: Option<u32>, sudo: bool) -> String {
    let path = shell_quote(&format!("./{file}"));
    let kill = match group.filter(|g| *g > 1) {
        Some(g) => format!("kill -TERM -- -{g}"),
        None => format!("pkill -TERM -f {}", shell_quote(file)),
    };
    let body = format!("{kill} 2>/dev/null; rm -f {path}");
    if sudo {
        format!(
            "sh -c {}",
            shell_quote(&format!(
                "if [ \"$(id -u)\" = 0 ]; then {body}; else sudo -S -p '' sh -c {}; fi",
                shell_quote(&body)
            ))
        )
    } else {
        format!("sh -c {}", shell_quote(&body))
    }
}

/// The most output kept back while waiting for the process id line.
const HEAD_LIMIT: usize = 64 * 1024;

/// Reads a host script's output as it comes: takes the process id line
/// off, and turns the bytes into text (a character cut between two reads
/// waits for the rest).
///
/// On a POSIX host the script prints that line before it starts, so what
/// comes before it is sudo's own (the lecture on a first sudo, which goes
/// to the same stream) and is dropped. Output without the line (sudo
/// refused the password) comes out at [`HostOutput::finish`]. A Windows
/// host prints no such line: everything is output as it comes.
#[derive(Default)]
pub struct HostOutput {
    head: Vec<u8>,
    past_head: bool,
    partial: Vec<u8>,
    /// The script's process id, once read.
    pub pid: Option<u32>,
    /// Its process group, once read.
    pub group: Option<u32>,
}

impl HostOutput {
    /// For a script run on a host with `os`.
    pub fn new(os: HostOs) -> HostOutput {
        HostOutput {
            past_head: os == HostOs::Windows,
            ..HostOutput::default()
        }
    }

    /// The text of `bytes` for the log.
    pub fn feed(&mut self, bytes: &[u8]) -> String {
        if self.past_head {
            return self.text(bytes);
        }
        self.head.extend_from_slice(bytes);
        let mark = PID_MARK.as_bytes();
        let found = self
            .head
            .windows(mark.len())
            .position(|w| w == mark)
            .and_then(|at| {
                let nl = self.head[at..].iter().position(|b| *b == b'\n')?;
                Some((at, at + nl))
            });
        let Some((at, nl)) = found else {
            if self.head.len() > HEAD_LIMIT {
                // Something else entirely: show it.
                self.past_head = true;
                let head = std::mem::take(&mut self.head);
                return self.text(&head);
            }
            return String::new();
        };
        let line = String::from_utf8_lossy(&self.head[at..nl]).into_owned();
        let mut ids = line
            .strip_prefix(PID_MARK)
            .unwrap_or_default()
            .split_whitespace()
            .map(|w| w.parse::<u32>().ok());
        self.pid = ids.next().flatten();
        self.group = ids.next().flatten();
        let rest = self.head.split_off(nl + 1);
        self.head.clear();
        self.past_head = true;
        self.text(&rest)
    }

    fn text(&mut self, bytes: &[u8]) -> String {
        self.partial.extend_from_slice(bytes);
        let buf = std::mem::take(&mut self.partial);
        let mut out = String::new();
        let mut rest: &[u8] = &buf;
        loop {
            match std::str::from_utf8(rest) {
                Ok(s) => {
                    out.push_str(s);
                    break;
                }
                Err(e) => {
                    let (ok, bad) = rest.split_at(e.valid_up_to());
                    out.push_str(std::str::from_utf8(ok).unwrap_or_default());
                    match e.error_len() {
                        Some(n) => {
                            out.push('\u{fffd}');
                            rest = &bad[n..];
                        }
                        None => {
                            self.partial = bad.to_vec();
                            break;
                        }
                    }
                }
            }
        }
        out
    }

    /// What is left at the end.
    pub fn finish(&mut self) -> String {
        let mut rest = std::mem::take(&mut self.head);
        rest.append(&mut self.partial);
        self.past_head = true;
        String::from_utf8_lossy(&rest).into_owned()
    }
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
