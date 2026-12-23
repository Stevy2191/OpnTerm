// SPDX-License-Identifier: GPL-3.0-or-later
//! Device scripts (#19): a Rhai script run inside OpnTerm against a
//! terminal session (SSH or Telnet) to a switch, router or server.
//!
//! [`DeviceRun`] is the whole run without I/O: the app opens the session,
//! hands it every byte that arrives ([`DeviceRun::feed`]), calls
//! [`DeviceRun::tick`] a few times a second, sends what the run asks for,
//! adds its log lines, and saves its files when it is done.
//!
//! - First the device's prompt: the line it shows once it is quiet after
//!   signing in (a lone Enter is sent if nothing shows).
//! - The script's `send(command)` sends the command and gives back what it
//!   printed, read until the prompt is back, through the same capture as
//!   "Send and save output" (#17), paging included for known devices. The
//!   prompt may change (`enable`, `configure terminal`).
//!
//! **Replay.** A script can't wait for the network in the middle of
//! running in the browser, so `send` never waits: when the script asks for
//! output it doesn't have yet, it stops there, the command is sent, and
//! once the output is in, the script runs again from the start with every
//! answer so far. Scripts have no clock or random numbers (`no_time`), so
//! each run takes the same path. Only output a run hasn't printed before
//! goes to the log, and files are kept from the last run alone.
//!
//! What a script has:
//! - `send(command)`: the command's output (a string).
//! - `enable()`: from the `>` prompt to `#`, on devices that have one. The
//!   password is typed for the script, which never sees it; it is not in
//!   the log either.
//! - `config()`: the device's whole config, without the lines that change
//!   on their own (#161). Unlike `send`, it is not in the log: configs hold
//!   password hashes and communities.
//! - `write_file(name, text)`: a file of the run (one per host, usually
//!   named after `host.name`).
//! - `print(...)`, `debug(...)`: a line in the log.
//! - `host`: `name`, `address`, `user`, and `profile` (the detected device
//!   type, such as `cisco-ios`, or `""`).
//! - `params`: the run's parameter values by name.
//! - `throw "why"`: fail this host with that message.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};

use opnterm_core::model::{DeviceProfile, Folder, Host};
use opnterm_core::scripts::{Script, ScriptKind, parameters};
use opnterm_core::secret::Secret;
use opnterm_highlight::Profile;
use opnterm_highlight::capture::{Capture, Ending, Lines, SETTLE_MS, Step, same_device_prompt};
use opnterm_highlight::{compile, config};
use rhai::{AST, Dynamic, Engine, EvalAltResult, Map, Scope};

/// Quiet for this long with a line showing: that line is the prompt.
pub const PROMPT_QUIET_MS: u64 = 800;
/// Nothing showing for this long: send Enter once.
pub const NUDGE_MS: u64 = 4_000;
/// No prompt by then: give up.
pub const PROMPT_LIMIT_MS: u64 = 30_000;
/// Commands one host's run may send.
pub const MAX_SENDS: usize = 1_000;
/// Bytes of files one host's run may write.
pub const MAX_FILE_BYTES: usize = 16 << 20;
/// Steps one run of the script may take (each replay).
const MAX_OPERATIONS: u64 = 5_000_000;

/// The host a device script runs against.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DeviceHost {
    pub name: String,
    pub address: String,
    pub user: String,
    /// The device type set on the host or its folder; without one the
    /// device is recognised by its prompt.
    pub device_type: Option<String>,
    /// For `enable()` (the host's sudo password). Scripts never see it.
    pub enable_password: Option<Secret>,
}

impl DeviceHost {
    /// `host` among its workspace's `folders`, with its resolved
    /// `device_type`; `user` as far as known.
    pub fn of(host: &Host, folders: &[Folder], device_type: &DeviceProfile, user: String) -> Self {
        DeviceHost {
            name: host.name.clone(),
            address: host.address.clone(),
            user,
            device_type: match device_type {
                DeviceProfile::Named(id) => Some(id.clone()),
                DeviceProfile::Auto => None,
            },
            enable_password: opnterm_core::inherit::sudo_password_in(host, folders),
        }
    }
}

/// A file a device script wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DeviceFile {
    pub name: String,
    pub text: String,
}

/// What the app does next.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DeviceStep {
    /// Send these bytes on the session.
    Send(Vec<u8>),
    /// Add this to the host's log (it ends in a newline).
    Log(String),
    /// The script ended: save these files, then close the session.
    Done(Vec<DeviceFile>),
    /// This host failed, for this reason; close the session.
    Failed(String),
}

/// What the script did in one replay.
#[derive(Default)]
struct Replay {
    /// Every answer so far, in order: a command's output, or why it failed
    /// (thrown in the script).
    answers: Vec<Result<String, String>>,
    /// The next answer to hand out.
    next: usize,
    /// What the script waits for (this replay stops).
    need: Option<Need>,
    /// Lines printed in this replay.
    prints: Vec<String>,
    files: Vec<DeviceFile>,
    file_bytes: usize,
}

/// What a script asks of the device.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Need {
    Send(String),
    Enable,
    Config,
}

/// `enable()` was refused.
pub const ENABLE_REFUSED: &str =
    "The switch refused the enable password. Set it as the host's sudo password.";
/// `config()` on a device whose profile does not say how.
pub const NO_CONFIG: &str =
    "OpnTerm can't save the config of this device yet (it saves Cisco IOS and UniFi EdgeSwitch).";
/// The device stopped answering `enable()`.
const ENABLE_SILENT: &str = "The switch did not answer the enable command.";
/// A config that is not complete is never saved.
const CONFIG_CUT: &str =
    "The switch stopped before the end of its config, so nothing was saved. Try again.";
/// `enable()` waits at most this long for each answer.
const ENABLE_LIMIT_MS: u64 = 15_000;

/// The message of the error that stops a replay at a new `send`. A script
/// that catches it is stopped all the same (see [`DeviceRun::replay`]).
const NEED_SEND: &str = "opnterm: waiting for the device";

enum Phase {
    /// Waiting for the prompt after signing in.
    Prompt {
        nudged: bool,
    },
    /// A command's output is being read; `config`: it is the config.
    Sending {
        capture: Box<Capture>,
        config: bool,
    },
    /// After the enable command: the password prompt, then the new prompt.
    Enabling {
        lines: Lines,
        /// The password was typed.
        typed: bool,
    },
    Over,
}

/// One host's device script run.
pub struct DeviceRun {
    engine: Engine,
    ast: AST,
    host: Map,
    params: Map,
    replay: Arc<Mutex<Replay>>,
    phase: Phase,
    lines: Lines,
    profiles: Vec<Profile>,
    profile: Option<Profile>,
    prompt: String,
    device_type: Option<String>,
    enable_password: Option<Secret>,
    started_ms: u64,
    last_byte_ms: u64,
    /// Prints already in the log (from earlier replays).
    printed: usize,
}

/// A name `write_file` may use: no folders, no characters file systems
/// refuse; at most 120 characters. `None` when nothing is left.
pub fn safe_file_name(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next().unwrap_or(name);
    let clean: String = base
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, ':' | '*' | '?' | '"' | '<' | '>' | '|') {
                '_'
            } else {
                c
            }
        })
        .take(120)
        .collect();
    let clean = clean.trim().trim_matches('.').trim().to_string();
    (!clean.is_empty()).then_some(clean)
}

fn lock(r: &Arc<Mutex<Replay>>) -> std::sync::MutexGuard<'_, Replay> {
    r.lock().unwrap_or_else(|e| e.into_inner())
}

fn runtime_error(msg: &str) -> Box<EvalAltResult> {
    msg.into()
}

/// The engine, with the functions scripts have, wired to `replay`.
fn engine(replay: &Arc<Mutex<Replay>>) -> Engine {
    let mut e = Engine::new();
    e.set_max_operations(MAX_OPERATIONS);
    e.set_max_call_levels(64);
    e.set_max_expr_depths(128, 64);
    e.set_max_string_size(MAX_FILE_BYTES);
    e.set_max_array_size(100_000);
    e.set_max_map_size(100_000);
    e.disable_symbol("eval");

    let r = replay.clone();
    e.on_print(move |s| lock(&r).prints.push(s.to_string()));
    let r = replay.clone();
    e.on_debug(move |s, _, pos| {
        let line = if pos.is_none() {
            s.to_string()
        } else {
            format!("{s} ({pos})")
        };
        lock(&r).prints.push(line)
    });

    /// The next answer, or the stop that gets it.
    fn ask(r: &Arc<Mutex<Replay>>, need: Need) -> Result<String, Box<EvalAltResult>> {
        let mut st = lock(r);
        if st.need.is_some() {
            return Err(runtime_error(NEED_SEND));
        }
        if let Some(a) = st.answers.get(st.next).cloned() {
            st.next += 1;
            return a.map_err(|why| runtime_error(&why));
        }
        if st.answers.len() >= MAX_SENDS {
            return Err(runtime_error(&format!(
                "A script may send at most {MAX_SENDS} commands to one host."
            )));
        }
        st.need = Some(need);
        Err(runtime_error(NEED_SEND))
    }
    let r = replay.clone();
    e.register_fn(
        "send",
        move |command: &str| -> Result<String, Box<EvalAltResult>> {
            ask(&r, Need::Send(command.to_string()))
        },
    );
    let r = replay.clone();
    e.register_fn("enable", move || -> Result<(), Box<EvalAltResult>> {
        ask(&r, Need::Enable).map(|_| ())
    });
    let r = replay.clone();
    e.register_fn("config", move || -> Result<String, Box<EvalAltResult>> {
        ask(&r, Need::Config)
    });

    fn write(r: &Arc<Mutex<Replay>>, name: &str, text: String) -> Result<(), Box<EvalAltResult>> {
        let mut st = lock(r);
        if st.need.is_some() {
            return Err(runtime_error(NEED_SEND));
        }
        let Some(name) = safe_file_name(name) else {
            return Err(runtime_error("write_file needs a file name."));
        };
        st.file_bytes += text.len();
        if st.file_bytes > MAX_FILE_BYTES {
            return Err(runtime_error(&format!(
                "A script may write at most {} MiB of files per host.",
                MAX_FILE_BYTES >> 20
            )));
        }
        match st.files.iter_mut().find(|f| f.name == name) {
            Some(f) => f.text = text,
            None => st.files.push(DeviceFile { name, text }),
        }
        Ok(())
    }
    let r = replay.clone();
    e.register_fn(
        "write_file",
        move |name: &str, text: &str| -> Result<(), Box<EvalAltResult>> {
            write(&r, name, text.to_string())
        },
    );
    let r = replay.clone();
    e.register_fn(
        "write_file",
        move |name: &str, value: Dynamic| -> Result<(), Box<EvalAltResult>> {
            write(&r, name, value.to_string())
        },
    );
    e
}

/// Checks a device script without running it: the error, with its line,
/// if it doesn't parse.
pub fn check(script: &Script) -> Result<(), String> {
    if script.kind != ScriptKind::Rhai {
        return Ok(());
    }
    let replay = Arc::new(Mutex::new(Replay::default()));
    engine(&replay)
        .compile(&script.body)
        .map(|_| ())
        .map_err(|e| format!("The script has an error: {e}."))
}

impl DeviceRun {
    /// A run of `script` (a Rhai script) on `host` with parameter
    /// `values`. `profiles`: the device profiles to recognise the device
    /// by (for paging). `now_ms`: the app's clock, when the session opened.
    pub fn new(
        script: &Script,
        values: &BTreeMap<String, String>,
        host: &DeviceHost,
        profiles: Vec<Profile>,
        now_ms: u64,
    ) -> Result<DeviceRun, String> {
        if script.kind != ScriptKind::Rhai {
            return Err("Only Rhai scripts run against a session.".into());
        }
        for p in parameters(script) {
            if !values.contains_key(&p.name) {
                return Err(format!("Give a value for {}.", p.name));
            }
        }
        let replay = Arc::new(Mutex::new(Replay::default()));
        let engine = engine(&replay);
        let ast = engine
            .compile(&script.body)
            .map_err(|e| format!("The script has an error: {e}."))?;
        let mut h = Map::new();
        h.insert("name".into(), host.name.clone().into());
        h.insert("address".into(), host.address.clone().into());
        h.insert("user".into(), host.user.clone().into());
        h.insert("profile".into(), "".into());
        let mut params = Map::new();
        for (k, v) in values {
            params.insert(k.as_str().into(), v.clone().into());
        }
        Ok(DeviceRun {
            engine,
            ast,
            host: h,
            params,
            replay,
            phase: Phase::Prompt { nudged: false },
            lines: Lines::default(),
            profiles,
            profile: None,
            prompt: String::new(),
            device_type: host.device_type.clone(),
            enable_password: host.enable_password.clone(),
            started_ms: now_ms,
            last_byte_ms: now_ms,
            printed: 0,
        })
    }

    /// The device's prompt, once found.
    pub fn prompt(&self) -> &str {
        &self.prompt
    }

    /// The detected device profile's id.
    pub fn profile(&self) -> Option<&str> {
        self.profile.as_ref().map(|p| p.id.as_str())
    }

    pub fn over(&self) -> bool {
        matches!(self.phase, Phase::Over)
    }

    /// Bytes from the session.
    pub fn feed(&mut self, bytes: &[u8], now_ms: u64) -> Vec<DeviceStep> {
        self.last_byte_ms = now_ms;
        match &mut self.phase {
            Phase::Prompt { .. } => {
                self.lines.feed(bytes);
                Vec::new()
            }
            Phase::Enabling { lines, .. } => {
                lines.feed(bytes);
                Vec::new()
            }
            Phase::Sending { capture: c, .. } => match c.feed(bytes, now_ms) {
                Some(Step::Send(b)) => vec![DeviceStep::Send(b)],
                Some(Step::Done(o)) => self.answered(o.text, o.ending, now_ms),
                None => Vec::new(),
            },
            Phase::Over => Vec::new(),
        }
    }

    /// Call a few times a second.
    pub fn tick(&mut self, now_ms: u64) -> Vec<DeviceStep> {
        match &mut self.phase {
            Phase::Prompt { nudged } => {
                let quiet = now_ms.saturating_sub(self.last_byte_ms);
                let line = self.lines.current();
                if !line.trim().is_empty() && quiet >= PROMPT_QUIET_MS {
                    return self.found_prompt(line, now_ms);
                }
                if now_ms.saturating_sub(self.started_ms) >= PROMPT_LIMIT_MS {
                    return self.fail("The device showed no prompt in 30 seconds.");
                }
                if !*nudged && quiet >= NUDGE_MS {
                    *nudged = true;
                    return vec![DeviceStep::Send(b"\r".to_vec())];
                }
                Vec::new()
            }
            Phase::Enabling { .. } => self.tick_enable(now_ms),
            Phase::Sending { capture: c, .. } => match c.tick(now_ms) {
                Some(Step::Send(b)) => vec![DeviceStep::Send(b)],
                Some(Step::Done(o)) => self.answered(o.text, o.ending, now_ms),
                None => Vec::new(),
            },
            Phase::Over => Vec::new(),
        }
    }

    /// Stops the run (Cancel, or the session closed): no more steps.
    pub fn stop(&mut self) {
        self.phase = Phase::Over;
    }

    fn fail(&mut self, why: &str) -> Vec<DeviceStep> {
        self.phase = Phase::Over;
        vec![DeviceStep::Failed(why.to_string())]
    }

    fn found_prompt(&mut self, prompt: String, now_ms: u64) -> Vec<DeviceStep> {
        let all = self.lines.all();
        let refs: Vec<&str> = all.iter().map(String::as_str).collect();
        // The type set on the host wins: a renamed switch's prompt may not
        // say what it is.
        let set = self
            .device_type
            .as_deref()
            .and_then(|id| self.profiles.iter().find(|p| p.id == id));
        self.profile = set
            .or_else(|| opnterm_highlight::detect(&self.profiles, &refs))
            .cloned();
        let id = self
            .profile
            .as_ref()
            .map(|p| p.id.clone())
            .unwrap_or_default();
        self.host.insert("profile".into(), id.clone().into());
        self.prompt = prompt;
        let mut out = vec![DeviceStep::Log(match id.as_str() {
            "" => format!("Signed in; the prompt is {}\n", self.prompt),
            _ => format!(
                "Signed in to a {id} device; the prompt is {}\n",
                self.prompt
            ),
        })];
        out.extend(self.replay(now_ms));
        out
    }

    /// A command's output is in: the script runs again with it.
    fn answered(&mut self, text: String, ending: Ending, now_ms: u64) -> Vec<DeviceStep> {
        let mut out = Vec::new();
        let mut is_config = false;
        if let Phase::Sending { capture, config } = &self.phase {
            is_config = *config;
            let line = capture.current_line();
            if ending == Ending::Prompt && !line.trim().is_empty() {
                self.prompt = line;
            }
        }
        if is_config {
            return self.config_answered(&text, ending, now_ms);
        }
        out.push(DeviceStep::Log(text.clone()));
        match ending {
            Ending::Prompt => {}
            Ending::Quiet => out.push(DeviceStep::Log(
                "(The prompt did not come back within 15 seconds: the output may be cut short.)\n"
                    .into(),
            )),
            Ending::TooLarge => out.push(DeviceStep::Log(
                "(The output was too large: cut short.)\n".into(),
            )),
        }
        lock(&self.replay).answers.push(Ok(text));
        out.extend(self.replay(now_ms));
        out
    }

    /// The config is in: checked and cleaned, and only its size goes to the
    /// log.
    fn config_answered(&mut self, text: &str, ending: Ending, now_ms: u64) -> Vec<DeviceStep> {
        let cleaned = match self.profile.as_ref().and_then(|p| p.config.as_ref()) {
            Some(c) => config::clean(c, text),
            None => String::new(),
        };
        let first = cleaned.lines().next().unwrap_or_default();
        let answer = if ending != Ending::Prompt {
            Err(CONFIG_CUT.to_string())
        } else if cleaned.is_empty() {
            Err("The switch printed no config.".to_string())
        } else if first.starts_with('%') && cleaned.lines().count() <= 5 {
            // "% Invalid input detected", "% Authorization failed".
            Err(format!("The switch did not print its config: {first}"))
        } else {
            Ok(cleaned)
        };
        let mut out = Vec::new();
        if let Ok(c) = &answer {
            out.push(DeviceStep::Log(format!(
                "(The config, {} lines, is not shown here.)\n",
                c.lines().count()
            )));
        }
        out.extend(self.answer(answer, now_ms));
        out
    }

    /// An answer that is not a command's output: the script runs again.
    fn answer(&mut self, answer: Result<String, String>, now_ms: u64) -> Vec<DeviceStep> {
        lock(&self.replay).answers.push(answer);
        self.replay(now_ms)
    }

    /// Starts `enable()`: nothing to do at a `#` prompt, or on a device
    /// without an enable command.
    fn start_enable(&mut self, now_ms: u64) -> Vec<DeviceStep> {
        let enable = self.profile.as_ref().and_then(|p| p.enable.as_ref());
        let (Some(enable), false) = (enable, self.prompt.trim_end().ends_with('#')) else {
            return self.answer(Ok(String::new()), now_ms);
        };
        let command = enable.command.trim().to_string();
        self.phase = Phase::Enabling {
            lines: Lines::default(),
            typed: false,
        };
        self.last_byte_ms = now_ms;
        vec![
            DeviceStep::Log(format!("{} {command}\n", self.prompt)),
            DeviceStep::Send(format!("{command}\r").into_bytes()),
        ]
    }

    fn tick_enable(&mut self, now_ms: u64) -> Vec<DeviceStep> {
        let Phase::Enabling { lines, typed } = &mut self.phase else {
            return Vec::new();
        };
        let quiet = now_ms.saturating_sub(self.last_byte_ms);
        if quiet < SETTLE_MS {
            return Vec::new();
        }
        let line = lines.current();
        let asks = self
            .profile
            .as_ref()
            .and_then(|p| p.enable.as_ref())
            .and_then(|e| compile(&e.password_pattern).ok())
            .is_some_and(|re| re.is_match(&line));
        if asks {
            if *typed {
                // It asks again: refused.
                return self.answer(Err(ENABLE_REFUSED.into()), now_ms);
            }
            *typed = true;
            *lines = Lines::default();
            self.last_byte_ms = now_ms;
            let mut bytes = self
                .enable_password
                .as_ref()
                .map(|p| p.expose().as_bytes().to_vec())
                .unwrap_or_default();
            bytes.push(b'\r');
            return vec![DeviceStep::Send(bytes)];
        }
        // The prompt is back, below the command (or the password).
        if lines.all().len() > 1 && same_device_prompt(&line, &self.prompt) {
            self.prompt = line;
            let answer = if self.prompt.trim_end().ends_with('#') {
                Ok(String::new())
            } else {
                Err(ENABLE_REFUSED.to_string())
            };
            return self.answer(answer, now_ms);
        }
        if quiet >= ENABLE_LIMIT_MS {
            return self.answer(Err(ENABLE_SILENT.into()), now_ms);
        }
        Vec::new()
    }

    /// Runs the script from the start with the answers so far.
    fn replay(&mut self, now_ms: u64) -> Vec<DeviceStep> {
        {
            let mut st = lock(&self.replay);
            st.next = 0;
            st.need = None;
            st.prints.clear();
            st.files.clear();
            st.file_bytes = 0;
        }
        let mut scope = Scope::new();
        scope.push_constant("host", self.host.clone());
        scope.push_constant("params", self.params.clone());
        let result = self.engine.run_ast_with_scope(&mut scope, &self.ast);
        let (need, prints, files) = {
            let mut st = lock(&self.replay);
            (
                st.need.take(),
                std::mem::take(&mut st.prints),
                std::mem::take(&mut st.files),
            )
        };
        let mut out: Vec<DeviceStep> = prints
            .iter()
            .skip(self.printed)
            .map(|p| DeviceStep::Log(format!("{p}\n")))
            .collect();
        self.printed = self.printed.max(prints.len());
        // Waiting for a command, whatever the script did after (it may have
        // caught the stop).
        if let Some(need) = need {
            let (command, is_config) = match need {
                Need::Send(c) => (c, false),
                Need::Enable => {
                    out.extend(self.start_enable(now_ms));
                    return out;
                }
                Need::Config => match self.profile.as_ref().and_then(|p| p.config.as_ref()) {
                    Some(c) => (c.command.clone(), true),
                    None => {
                        out.extend(self.answer(Err(NO_CONFIG.into()), now_ms));
                        return out;
                    }
                },
            };
            out.push(DeviceStep::Log(format!(
                "{} {}\n",
                self.prompt,
                command.trim()
            )));
            let mut c = Capture::new(&self.prompt, &command, self.profile.as_ref(), now_ms)
                .prompt_may_change();
            match c.start(now_ms) {
                Some(bytes) => {
                    self.phase = Phase::Sending {
                        capture: Box::new(c),
                        config: is_config,
                    };
                    out.push(DeviceStep::Send(bytes));
                }
                // Nothing to send (an empty command): its output is empty.
                None => {
                    self.phase = Phase::Sending {
                        capture: Box::new(c),
                        config: is_config,
                    };
                    out.extend(self.answered(String::new(), Ending::Prompt, now_ms));
                }
            }
            return out;
        }
        self.phase = Phase::Over;
        match result {
            Ok(()) => out.push(DeviceStep::Done(files)),
            Err(e) => out.push(DeviceStep::Failed(error_text(&e))),
        }
        out
    }
}

/// A script error for the log: a `throw`n value as it is, anything else
/// with its line.
fn error_text(e: &EvalAltResult) -> String {
    match e {
        EvalAltResult::ErrorRuntime(v, _) => v.to_string(),
        other => format!("The script stopped: {other}"),
    }
}
