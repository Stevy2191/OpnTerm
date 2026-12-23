// SPDX-License-Identifier: GPL-3.0-or-later
//! Running scripts on hosts from the phone (#19), as on the desktop: a
//! library script on chosen hosts, at most N at once, each host's output
//! kept as it comes, Cancel for every host. Host scripts run over SSH,
//! Rhai device scripts against a terminal session
//! (`opnterm_connect::script`); the files a device script writes are kept
//! in the app's files folder until the run is deleted. Signing in asks
//! nothing: saved credentials only, unknown host keys refused.
//!
//! With a backup destination (#21), each host's files (device scripts) or
//! output (host scripts, when they exit 0) are saved there instead
//! (`crate::destinations`).
//!
//! The last 100 runs, logs included, are kept on the phone
//! (`run-history.json`, `opnterm_core::run_history`). The screen reads
//! them with [`Core::runs`] and [`Core::run_detail`] while it is shown.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use opnterm_connect::NeverPrompt;
use opnterm_connect::script::{ScriptEnd, run_device_script, run_host_script};
use opnterm_core::destinations::Destination;
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::model::Protocol;
use opnterm_core::output_name::NameVars;
use opnterm_core::run_history::{
    LocalHistory, MAX_PARALLEL, RunEntry, RunKind, RunTarget, TargetState, duration_text,
};
use opnterm_core::scripts::Script;
use opnterm_run::device::{DeviceFile, DeviceHost, safe_file_name};
use tokio::sync::watch;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::core::{Core, parse_id};
use crate::error::MobileError;

const HISTORY_FILE: &str = "run-history.json";
const FILES_DIR: &str = "run-files";

struct Live {
    workspace: WorkspaceId,
    script: Script,
    hosts: Vec<HostId>,
    values: BTreeMap<String, String>,
    sudo: bool,
    sudo_password: Option<Zeroizing<String>>,
    parallel: usize,
    stop: watch::Sender<bool>,
    destination: Option<Destination>,
}

/// The most of a host script's output kept for a destination.
const MAX_OUTPUT: usize = 16 * 1024 * 1024;
/// A host script's output in a destination's `{file}`.
const OUTPUT_FILE: &str = "output.txt";

/// The phone's runs.
#[derive(Default)]
pub(crate) struct Runs {
    history: Option<LocalHistory>,
    dir: PathBuf,
    live: HashMap<Uuid, Arc<Live>>,
}

impl Runs {
    pub(crate) fn new(dir: PathBuf) -> Runs {
        Runs {
            history: None,
            dir,
            live: HashMap::new(),
        }
    }

    /// The app's folder (the history, run files, the phone's folder
    /// destinations).
    pub(crate) fn dir(&self) -> &Path {
        &self.dir
    }

    fn history(&mut self) -> &mut LocalHistory {
        let path = self.dir.join(HISTORY_FILE);
        self.history.get_or_insert_with(|| {
            std::fs::read_to_string(path)
                .map(|t| LocalHistory::from_json(&t))
                .unwrap_or_default()
        })
    }

    /// A copy of the phone's history (run history's first send, #108).
    pub(crate) fn local_copy(&mut self) -> LocalHistory {
        self.history().clone()
    }

    /// The phone's runs and the ids of those running now.
    pub(crate) fn local_and_live(&mut self) -> (Vec<RunEntry>, Vec<Uuid>) {
        let live = self.live.keys().copied().collect();
        (self.history().runs.clone(), live)
    }

    /// Drops every run but those running now (Clear run history).
    pub(crate) fn clear_finished(&mut self) {
        let live: Vec<Uuid> = self.live.keys().copied().collect();
        self.history().runs.retain(|r| live.contains(&r.id));
        self.prune_files();
        self.save();
    }

    /// Keeps a finished action (Docker, Services, a snippet, tunnels on the
    /// server) in the phone's history.
    pub(crate) fn remember(&mut self, entry: RunEntry) {
        self.history().put(entry);
        self.save();
    }

    fn save(&mut self) {
        let json = self.history().to_json();
        let _ = std::fs::write(self.dir.join(HISTORY_FILE), json);
    }

    fn entry(&mut self, id: Uuid) -> Option<&mut RunEntry> {
        self.history().runs.iter_mut().find(|r| r.id == id)
    }

    fn files_dir(&self, id: Uuid, index: usize) -> PathBuf {
        self.dir
            .join(FILES_DIR)
            .join(id.simple().to_string())
            .join(index.to_string())
    }

    /// Drops the files of runs no longer in the history.
    fn prune_files(&mut self) {
        let keep: Vec<String> = self
            .history()
            .runs
            .iter()
            .map(|r| r.id.simple().to_string())
            .collect();
        let Ok(rd) = std::fs::read_dir(self.dir.join(FILES_DIR)) else {
            return;
        };
        for e in rd.flatten() {
            let name = e.file_name().to_string_lossy().into_owned();
            if !keep.contains(&name) {
                let _ = std::fs::remove_dir_all(e.path());
            }
        }
    }
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// One run in the list.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RunSummary {
    pub id: String,
    pub title: String,
    /// "Bash, with sudo".
    pub detail: String,
    pub started_ms: i64,
    /// "Done", "Running", "Partly failed"…
    pub outcome: String,
    /// "ok", "bad", "busy" or "muted".
    pub tone: String,
    /// "3 done, 1 failed".
    pub counts: String,
    /// "3.2 s" once over.
    pub took: Option<String>,
    /// Still running (Cancel stops it).
    pub live: bool,
    pub script_id: Option<String>,
    /// "Script", "Docker", "Scheduled"... (#108).
    pub kind: String,
    /// The device it ran from ("Phone", a computer's name, "Server").
    pub device: String,
    /// Its hosts' names, "web-1, web-2".
    pub hosts: String,
    /// Delete is offered (not running, not a scheduled run).
    pub deletable: bool,
}

/// One host of a run.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RunHost {
    pub name: String,
    /// "Done", "Failed", "Running"…
    pub state: String,
    pub tone: String,
    /// "Done · exit 0 · 3.2 s".
    pub summary: String,
    pub log: String,
    /// The files a device script wrote (for [`Core::run_file`]).
    pub files: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RunDetail {
    pub run: RunSummary,
    pub hosts: Vec<RunHost>,
    /// The Run again button's label ("Run again", or "Pull again" for a
    /// run that only pulls). Local, never synced.
    pub again_label: String,
    /// The button's tooltip, when it has one.
    pub again_tip: Option<String>,
}

/// A new run.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RunInput {
    pub script_id: String,
    pub host_ids: Vec<String>,
    /// Parameter values by name.
    pub values: HashMap<String, String>,
    /// Run host scripts with sudo.
    pub sudo: bool,
    /// For hosts without a saved sudo password.
    pub sudo_password: Option<String>,
    /// Hosts at once.
    pub parallel: u32,
    /// Save each host's files or output to this backup destination.
    pub destination_id: Option<String>,
}

/// A host a script can run on, for the host picker.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct RunTargetChoice {
    pub host_id: String,
    pub name: String,
    pub address: String,
    /// The folder's path ("" for none).
    pub folder: String,
    /// It has a saved sudo password.
    pub has_sudo_password: bool,
}

pub(crate) fn summary(e: &RunEntry, live: bool) -> RunSummary {
    let o = e.outcome();
    RunSummary {
        id: e.id.to_string(),
        title: e.title.clone(),
        detail: e.detail.clone(),
        started_ms: e.started_ms,
        outcome: o.label().to_string(),
        tone: o.tone().to_string(),
        counts: e.counts_text(),
        took: e.ended_ms.map(|end| duration_text(end - e.started_ms)),
        live,
        script_id: e.script.map(|s| s.0.to_string()),
        kind: e.kind.label().to_string(),
        device: e.device.clone(),
        hosts: e
            .targets
            .iter()
            .map(|t| t.name.as_str())
            .collect::<Vec<_>>()
            .join(", "),
        deletable: !live && opnterm_core::run_book::deletable(e),
    }
}

/// Whether a script (host script or not) runs on a host of `protocol`.
fn runs_on(on_host: bool, protocol: Protocol) -> bool {
    match protocol {
        Protocol::Ssh => true,
        Protocol::Telnet => !on_host,
        _ => false,
    }
}

#[uniffi::export]
impl Core {
    /// The runs, newest first.
    pub fn runs(&self) -> Vec<RunSummary> {
        let mut r = self.runs_state();
        let live: Vec<Uuid> = r.live.keys().copied().collect();
        r.history()
            .runs
            .iter()
            .map(|e| summary(e, live.contains(&e.id)))
            .collect()
    }

    /// A run with its hosts and their output.
    pub fn run_detail(&self, id: String) -> Option<RunDetail> {
        let id = Uuid::parse_str(&id).ok()?;
        let found = self.find_run(id)?;
        let (e, live) = (found.entry, found.live);
        let now = now_ms();
        Some(RunDetail {
            again_label: opnterm_core::run_book::again_label(&e, "Run again").to_string(),
            again_tip: opnterm_core::run_book::again_tip(&e).map(str::to_string),
            run: summary(&e, live),
            hosts: e
                .targets
                .iter()
                .map(|t| RunHost {
                    name: t.name.clone(),
                    state: t.state.label().to_string(),
                    tone: t.state.tone().to_string(),
                    summary: t.summary(now),
                    log: t.log.clone(),
                    files: t.files.clone(),
                })
                .collect(),
        })
    }

    /// The hosts script `script_id` can run on (host scripts: SSH; device
    /// scripts: SSH and Telnet), by folder then name.
    pub fn run_targets(&self, script_id: String) -> Result<Vec<RunTargetChoice>, MobileError> {
        let sid = parse_id(&script_id)?;
        let data = self.data();
        for ws in data.workspaces() {
            let Some(snap) = data.snapshot(ws.id) else {
                continue;
            };
            let Some(s) = snap.scripts.iter().find(|s| s.id.0 == sid) else {
                continue;
            };
            let on_host = s.kind.on_host();
            let mut v: Vec<RunTargetChoice> = snap
                .hosts
                .iter()
                .filter(|h| runs_on(on_host, h.protocol))
                .map(|h| RunTargetChoice {
                    host_id: h.id.0.to_string(),
                    name: h.name.clone(),
                    address: h.address.clone(),
                    folder: h
                        .folder
                        .map(|f| opnterm_state::library::folder_path(snap, "", Some(f)))
                        .map(|p| p.trim_start_matches(" \u{203a} ").to_string())
                        .unwrap_or_default(),
                    has_sudo_password: opnterm_core::inherit::sudo_password_in(h, &snap.folders)
                        .is_some(),
                })
                .collect();
            v.sort_by_key(|c| (c.folder.to_lowercase(), c.name.to_lowercase()));
            return Ok(v);
        }
        Err(MobileError::NotFound)
    }

    /// Starts a run; its id. Returns at once: the hosts run in the
    /// background.
    pub fn start_run(self: Arc<Self>, input: RunInput) -> Result<String, MobileError> {
        let sid = parse_id(&input.script_id)?;
        let (ws, script, names) = {
            let data = self.data();
            let mut found = None;
            for w in data.workspaces() {
                let Some(snap) = data.snapshot(w.id) else {
                    continue;
                };
                if let Some(s) = snap.scripts.iter().find(|s| s.id.0 == sid) {
                    let mut names = Vec::new();
                    for h in &input.host_ids {
                        let id = parse_id(h)?;
                        let host = snap
                            .hosts
                            .iter()
                            .find(|x| x.id.0 == id)
                            .ok_or(MobileError::NotFound)?;
                        names.push((host.id, host.name.clone()));
                    }
                    found = Some((w.id, s.clone(), names));
                    break;
                }
            }
            found.ok_or(MobileError::NotFound)?
        };
        if names.is_empty() {
            return Err(MobileError::Invalid("Pick the hosts to run it on.".into()));
        }
        let destination = match input.destination_id.as_deref() {
            Some(d) if !d.is_empty() => Some(self.find_destination(d)?),
            _ => None,
        };
        let on_host = script.kind.on_host();
        let sudo = input.sudo && on_host;
        let mut entry = RunEntry::new(
            RunKind::Script,
            &script.name,
            names
                .iter()
                .map(|(id, n)| RunTarget::new(Some(*id), n))
                .collect(),
            now_ms(),
        );
        let mut detail = vec![script.kind.label().to_string()];
        if sudo {
            detail.push("with sudo".into());
        }
        let values: BTreeMap<String, String> = input.values.into_iter().collect();
        if !values.is_empty() {
            let v: Vec<String> = values.iter().map(|(k, v)| format!("{k}={v}")).collect();
            detail.push(v.join(" "));
        }
        entry.detail = detail.join(", ");
        entry.workspace = Some(ws);
        entry.script = Some(script.id);
        entry.device = crate::run_book::DEVICE.into();
        let id = entry.id;
        let (stop, _) = watch::channel(false);
        let live = Live {
            workspace: ws,
            script,
            hosts: names.into_iter().map(|(h, _)| h).collect(),
            values,
            sudo,
            sudo_password: input
                .sudo_password
                .filter(|p| !p.is_empty())
                .map(Zeroizing::new),
            parallel: (input.parallel as usize).clamp(1, MAX_PARALLEL),
            stop,
            destination,
        };
        {
            let mut r = self.runs_state();
            r.history().put(entry);
            r.live.insert(id, Arc::new(live));
            r.prune_files();
            r.save();
        }
        self.schedule(id);
        Ok(id.to_string())
    }

    /// Stops a run: queued hosts don't start, running ones are stopped.
    pub fn cancel_run(&self, id: String) {
        let Ok(id) = Uuid::parse_str(&id) else { return };
        let mut r = self.runs_state();
        let Some(live) = r.live.get(&id).cloned() else {
            return;
        };
        let _ = live.stop.send(true);
        let now = now_ms();
        if let Some(e) = r.entry(id) {
            e.cancelled = true;
            for t in &mut e.targets {
                if t.state == TargetState::Queued {
                    t.cancel(now);
                }
            }
        }
        Self::finish_if_over(&mut r, id);
        drop(r);
        self.publish_run(id);
    }

    /// Deletes a finished run and its files, here and from its account's
    /// run history (on the server and its other devices, at the next
    /// round). Scheduled runs stay: the server keeps them.
    pub fn delete_run(&self, id: String) {
        let Ok(id) = Uuid::parse_str(&id) else { return };
        {
            let mut r = self.runs_state();
            if r.live.contains_key(&id) {
                return;
            }
            r.history().remove(id);
            r.prune_files();
            r.save();
        }
        self.delete_from_books(id);
    }

    /// A file a device script wrote: host `index` of run `id`.
    pub fn run_file(
        &self,
        id: String,
        index: u32,
        name: String,
    ) -> Option<crate::scripts::ScriptFile> {
        let id = Uuid::parse_str(&id).ok()?;
        let name = safe_file_name(&name)?;
        let r = self.runs_state();
        let bytes = std::fs::read(r.files_dir(id, index as usize).join(&name)).ok()?;
        Some(crate::scripts::ScriptFile { name, bytes })
    }
}

impl Core {
    fn finish_if_over(r: &mut Runs, id: Uuid) {
        let over = r.entry(id).is_some_and(|e| {
            e.finish_if_over(now_ms());
            e.ended_ms.is_some()
        });
        if over {
            r.live.remove(&id);
        }
        r.save();
    }

    /// Starts the hosts that may start now.
    fn schedule(self: &Arc<Self>, id: Uuid) {
        let mut start = Vec::new();
        {
            let mut r = self.runs_state();
            let Some(live) = r.live.get(&id).cloned() else {
                return;
            };
            let now = now_ms();
            if let Some(e) = r.entry(id) {
                for i in e.startable(live.parallel) {
                    e.targets[i].start(now);
                    start.push((i, live.clone()));
                }
            }
            Self::finish_if_over(&mut r, id);
        }
        self.publish_run(id);
        for (i, live) in start {
            self.clone().start_host(id, i, live);
        }
    }

    /// Passes run `id` as it is now to its account's run history (#108).
    fn publish_run(&self, id: Uuid) {
        let entry = self.runs_state().entry(id).cloned();
        if let Some(e) = entry {
            self.record_run(e);
        }
    }

    fn start_host(self: Arc<Self>, id: Uuid, index: usize, live: Arc<Live>) {
        let Some(host) = live.hosts.get(index).copied() else {
            return;
        };
        let prepared = self.prepare(&live, host);
        let vars = self.name_vars(&live, host);
        let core = self.clone();
        let stop = live.stop.subscribe();
        let run_id = format!("{}{index}", &id.simple().to_string()[..12]);
        let output = Arc::new(std::sync::Mutex::new(String::new()));
        self.runtime.spawn(async move {
            let end = match prepared {
                Err(e) => ScriptEnd::Failed(e),
                Ok((target, device, sudo)) => {
                    let c = core.clone();
                    let keep = live.destination.is_some() && live.script.kind.on_host();
                    let kept = output.clone();
                    let log = move |t: String| {
                        if keep {
                            let mut o = kept.lock().unwrap_or_else(|e| e.into_inner());
                            if o.len() + t.len() <= MAX_OUTPUT {
                                o.push_str(&t);
                            }
                        }
                        if let Some(e) = c.runs_state().entry(id) {
                            e.targets[index].append(&t);
                        }
                    };
                    let prompter = Arc::new(NeverPrompt::new());
                    if live.script.kind.on_host() {
                        run_host_script(
                            &target,
                            prompter,
                            &live.script,
                            &live.values,
                            sudo.as_ref(),
                            &run_id,
                            log,
                            stop,
                        )
                        .await
                    } else {
                        let profiles = opnterm_highlight::builtin_profiles().to_vec();
                        run_device_script(
                            &target,
                            prompter,
                            &live.script,
                            &live.values,
                            &device,
                            profiles,
                            log,
                            stop,
                        )
                        .await
                    }
                }
            };
            let end = match &live.destination {
                Some(d) => {
                    let out =
                        std::mem::take(&mut *output.lock().unwrap_or_else(|e| e.into_inner()));
                    core.to_destination(id, index, d, vars, end, out).await
                }
                None => end,
            };
            core.host_done(id, index, end);
        });
    }

    /// `{job}`, `{host}`, `{folder}`, `{date}` and `{time}` for host `host`.
    fn name_vars(&self, live: &Live, host: HostId) -> NameVars {
        let now = chrono::Local::now();
        let mut v = NameVars {
            job: live.script.name.clone(),
            date: now.format("%Y-%m-%d").to_string(),
            time: now.format("%H-%M-%S").to_string(),
            ..Default::default()
        };
        let data = self.data();
        if let Some(snap) = data.snapshot(live.workspace)
            && let Some(h) = snap.hosts.iter().find(|h| h.id == host)
        {
            v.host = h.name.clone();
            let mut folders: Vec<String> =
                opnterm_core::inherit::folder_chain(&snap.folders, h.folder)
                    .into_iter()
                    .map(|f| f.name.clone())
                    .collect();
            folders.reverse();
            v.folder = folders;
        }
        v
    }

    /// Saves what host `index` made to `d`: a device script's files, or a
    /// host script's output when it exited 0. Its end, a failure when the
    /// files were not saved.
    async fn to_destination(
        &self,
        id: Uuid,
        index: usize,
        d: &Destination,
        vars: NameVars,
        end: ScriptEnd,
        output: String,
    ) -> ScriptEnd {
        let files: Vec<(NameVars, Vec<u8>)> = match &end {
            ScriptEnd::Wrote(f) if !f.is_empty() => f
                .iter()
                .map(|f| {
                    (
                        NameVars {
                            file: f.name.clone(),
                            ..vars.clone()
                        },
                        f.text.clone().into_bytes(),
                    )
                })
                .collect(),
            ScriptEnd::Exited(Some(0)) if !output.is_empty() => vec![(
                NameVars {
                    file: OUTPUT_FILE.into(),
                    ..vars
                },
                output.into_bytes(),
            )],
            _ => return end,
        };
        let log = |t: String| {
            if let Some(e) = self.runs_state().entry(id) {
                e.targets[index].append(&t);
            }
        };
        log(format!("Saving to {}\u{2026}\n", d.name));
        let results = match self.save_to_destination(d, &files).await {
            Ok(r) => r,
            Err(e) => return ScriptEnd::Failed(format!("Not saved to {}: {e}", d.name)),
        };
        let mut failed = Vec::new();
        for ((v, _), r) in files.iter().zip(results) {
            match r {
                Ok(s) => log(format!("{}: {}.\n", v.file, s.describe())),
                Err(e) => failed.push(format!("{}: {e}", v.file)),
            }
        }
        if failed.is_empty() {
            ScriptEnd::Exited(Some(0))
        } else {
            ScriptEnd::Failed(format!("Not saved to {}: {}", d.name, failed.join("; ")))
        }
    }

    /// What host `host` of a run needs: where to connect, the device facts
    /// for a device script, and the sudo password.
    #[allow(clippy::type_complexity)]
    fn prepare(
        &self,
        live: &Live,
        host: HostId,
    ) -> Result<
        (
            opnterm_connect::Target,
            DeviceHost,
            Option<Zeroizing<String>>,
        ),
        String,
    > {
        let host_id = host.0.to_string();
        let (target, hint, _, _) = self.target(&host_id, None).map_err(|e| e.to_string())?;
        let data = self.data();
        let snap = data.snapshot(live.workspace);
        let folders = snap.map(|s| s.folders.clone()).unwrap_or_default();
        let h = snap
            .and_then(|s| s.hosts.iter().find(|h| h.id == host))
            .ok_or("The host was deleted.")?;
        if !runs_on(live.script.kind.on_host(), h.protocol) {
            return Err(if live.script.kind.on_host() {
                "Host scripts run on SSH hosts.".into()
            } else {
                "Device scripts run on SSH and Telnet hosts.".into()
            });
        }
        let sudo = if live.sudo {
            match opnterm_core::inherit::sudo_password_in(h, &folders)
                .map(|p| Zeroizing::new(p.expose().to_string()))
                .or_else(|| live.sudo_password.clone())
            {
                Some(p) => Some(p),
                None => return Err("Run with sudo needs a sudo password for this host.".into()),
            }
        } else {
            None
        };
        let kind = match (snap, data.workspace(live.workspace)) {
            (Some(s), Some(ws)) => opnterm_state::effective(h, s, ws).device_profile.value,
            _ => opnterm_core::model::DeviceProfile::Auto,
        };
        let device = DeviceHost::of(h, &folders, &kind, hint.unwrap_or_default());
        Ok((target, device, sudo))
    }

    fn host_done(self: Arc<Self>, id: Uuid, index: usize, end: ScriptEnd) {
        {
            let mut r = self.runs_state();
            let now = now_ms();
            let dir = r.files_dir(id, index);
            let mut files: Vec<DeviceFile> = Vec::new();
            if let Some(e) = r.entry(id) {
                let t = &mut e.targets[index];
                match end {
                    ScriptEnd::Exited(code) => t.exited(code.map(i64::from), now),
                    ScriptEnd::Wrote(f) => {
                        files = f;
                        t.done(now);
                    }
                    ScriptEnd::Cancelled => t.cancel(now),
                    ScriptEnd::Failed(why) => {
                        t.append(&format!("{why}\n"));
                        t.fail(&why, now);
                    }
                }
            }
            if !files.is_empty() {
                let (saved, errors) = save_files(&dir, files);
                if let Some(e) = r.entry(id) {
                    let t = &mut e.targets[index];
                    if !saved.is_empty() {
                        t.append(&format!("Wrote {}.\n", saved.join(", ")));
                    }
                    t.files.extend(saved);
                    for err in &errors {
                        t.append(&format!("{err}\n"));
                    }
                    if let Some(first) = errors.first() {
                        t.state = TargetState::Failed;
                        t.error = Some(first.clone());
                    }
                }
            }
            r.save();
        }
        self.schedule(id);
    }
}

/// Writes `files` into `dir`; the names written and the errors.
fn save_files(dir: &Path, files: Vec<DeviceFile>) -> (Vec<String>, Vec<String>) {
    let mut saved = Vec::new();
    let mut errors = Vec::new();
    if let Err(e) = std::fs::create_dir_all(dir) {
        return (saved, vec![format!("Could not keep the files: {e}")]);
    }
    for f in files {
        match std::fs::write(dir.join(&f.name), f.text.as_bytes()) {
            Ok(()) => saved.push(f.name),
            Err(e) => errors.push(format!("Could not keep {}: {e}", f.name)),
        }
    }
    (saved, errors)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn files_are_kept_by_run_and_host() {
        let dir = std::env::temp_dir().join(format!("opnterm-mruns-{}", Uuid::new_v4().simple()));
        let r = Runs::new(dir.clone());
        let id = Uuid::new_v4();
        let d = r.files_dir(id, 2);
        let (saved, errors) = save_files(
            &d,
            vec![DeviceFile {
                name: "sw1.cfg".into(),
                text: "hostname sw1\n".into(),
            }],
        );
        assert_eq!(saved, vec!["sw1.cfg".to_string()]);
        assert!(errors.is_empty());
        assert_eq!(
            std::fs::read_to_string(d.join("sw1.cfg")).unwrap(),
            "hostname sw1\n"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn host_scripts_need_ssh() {
        assert!(runs_on(true, Protocol::Ssh));
        assert!(!runs_on(true, Protocol::Telnet));
        assert!(runs_on(false, Protocol::Telnet));
        assert!(!runs_on(false, Protocol::Serial));
    }
}
