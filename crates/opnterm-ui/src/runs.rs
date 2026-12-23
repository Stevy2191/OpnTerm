// SPDX-License-Identifier: GPL-3.0-or-later
//! Running scripts on hosts (#19): the runs of this computer, live and
//! past. [`start`] runs a library script on the chosen hosts, at most N at
//! once; each host's output goes to its log as it comes; [`cancel`] stops
//! every host. Host scripts run over SSH (`opnterm_connect::script`), Rhai
//! device scripts against a terminal session; the files a device script
//! writes go in the run's folder.
//!
//! The last 100 runs, logs included, are kept on this computer
//! (`run-history.json` in the data folder, `opnterm_core::run_history`).
//! Signing in asks nothing: saved credentials only, unknown host keys
//! refused, as the Dashboard's checks.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use gpui::{App, AsyncApp, Entity, Global};
use opnterm_connect::script::{ScriptEnd, run_device_script, run_host_script};
use opnterm_connect::{CredentialPrompter, NeverPrompt, Target};
use opnterm_core::config_targets::RunSave;
use opnterm_core::ids::{HostId, WorkspaceId};
use opnterm_core::model::Protocol;
use opnterm_core::run_history::{LocalHistory, RunEntry, RunKind, RunTarget, TargetState};
use opnterm_core::scripts::{Script, ScriptKind};
use opnterm_run::device::{DeviceFile, DeviceHost};
use opnterm_state::AppData;
use opnterm_state::host_draft::connect_plan;
use tokio::sync::watch;
use uuid::Uuid;
use zeroize::Zeroizing;

use crate::offload::spawn_async;

/// The history file in the data folder.
pub const HISTORY_FILE: &str = "run-history.json";

/// What to run, where.
#[derive(Clone)]
pub struct RunRequest {
    pub workspace: WorkspaceId,
    pub script: Script,
    pub hosts: Vec<HostId>,
    pub values: BTreeMap<String, String>,
    /// Run host scripts with sudo.
    pub sudo: bool,
    /// The sudo password for hosts without a saved one (asked once).
    pub sudo_password: Option<Zeroizing<String>>,
    /// Hosts at once.
    pub parallel: usize,
    /// Where a device script's files go (a folder per run is made in it).
    pub folder: PathBuf,
    /// Backup destinations (#21) instead: a device script's files, or a
    /// host script's output when it exits 0, are saved there.
    pub save: RunSave,
}

/// The most of a host script's output kept for a destination.
const MAX_OUTPUT: usize = 16 * 1024 * 1024;

struct Live {
    request: Arc<RunRequest>,
    stop: watch::Sender<bool>,
    /// The folder this run's files go in, once made.
    out_dir: Option<PathBuf>,
    /// Each host script's whole output, by host, when it goes to a
    /// destination (the log keeps only the last 64 KiB).
    outputs: HashMap<usize, String>,
}

/// The runs of this computer.
#[derive(Default)]
pub struct ScriptRuns {
    history: LocalHistory,
    path: Option<PathBuf>,
    live: HashMap<Uuid, Live>,
}

impl Global for ScriptRuns {}

impl ScriptRuns {
    /// The runs, newest first.
    pub fn runs(&self) -> &[RunEntry] {
        &self.history.runs
    }

    pub fn get(&self, id: Uuid) -> Option<&RunEntry> {
        self.history.get(id)
    }

    /// Still running (Cancel can stop it).
    pub fn is_live(&self, id: Uuid) -> bool {
        self.live.contains_key(&id)
    }

    /// The folder a run's files went in.
    pub fn out_dir(&self, id: Uuid) -> Option<&Path> {
        self.live.get(&id).and_then(|l| l.out_dir.as_deref())
    }

    fn save(&self) {
        if let Some(p) = &self.path {
            if let Some(dir) = p.parent() {
                let _ = opnterm_state::paths::ensure_private_dir(dir);
            }
            let _ = std::fs::write(p, self.history.to_json());
        }
    }

    fn entry_mut(&mut self, id: Uuid) -> Option<&mut RunEntry> {
        self.history.runs.iter_mut().find(|r| r.id == id)
    }
}

/// Loads the history (once, at start-up).
pub fn init(cx: &mut App) {
    let path = opnterm_state::paths::data_dir().map(|d| d.join(HISTORY_FILE));
    let history = path
        .as_ref()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .map(|t| LocalHistory::from_json(&t))
        .unwrap_or_default();
    cx.set_global(ScriptRuns {
        history,
        path,
        live: HashMap::new(),
    });
}

fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Keeps a finished run of another kind (Docker, Services, a tunnel) in
/// this computer's history.
pub fn remember(entry: RunEntry, cx: &mut App) {
    let r = runs(cx);
    r.history.put(entry);
    r.save();
}

/// Every run kept on this computer, newest first.
pub fn all(cx: &mut App) -> Vec<RunEntry> {
    runs(cx).history.runs.clone()
}

/// Passes run `id` as it is now to its account's book (#108).
fn publish(id: Uuid, cx: &mut App) {
    if let Some(e) = runs(cx).history.get(id).cloned() {
        crate::run_books::record(e, cx);
    }
}

fn runs(cx: &mut App) -> &mut ScriptRuns {
    if !cx.has_global::<ScriptRuns>() {
        cx.set_global(ScriptRuns::default());
    }
    cx.global_mut::<ScriptRuns>()
}

/// The default folder for device scripts' files: `~/OpnTerm Runs`.
pub fn default_folder() -> PathBuf {
    opnterm_core::home_os()
        .map(PathBuf::from)
        .unwrap_or_default()
        .join("OpnTerm Runs")
}

/// "update-docker.sh 2026-12-09 14.05.33": a run's folder name.
fn run_folder_name(script: &str) -> String {
    let stamp = chrono::Local::now().format("%Y-%m-%d %H.%M.%S");
    let name = opnterm_run::device::safe_file_name(script).unwrap_or_else(|| "Run".into());
    format!("{name} {stamp}")
}

/// Starts `req`: returns the run's id (it shows in [`ScriptRuns`] at once).
pub fn start(data: &Entity<AppData>, req: RunRequest, cx: &mut App) -> Uuid {
    let names: Vec<(HostId, String)> = {
        let d = data.read(cx);
        let hosts = d
            .snapshot(req.workspace)
            .map(|s| s.hosts.clone())
            .unwrap_or_default();
        req.hosts
            .iter()
            .map(|id| {
                let name = hosts
                    .iter()
                    .find(|h| h.id == *id)
                    .map_or_else(|| "Deleted host".to_string(), |h| h.name.clone());
                (*id, name)
            })
            .collect()
    };
    let targets = names
        .iter()
        .map(|(id, n)| RunTarget::new(Some(*id), n))
        .collect();
    let now = now_ms();
    let mut entry = RunEntry::new(RunKind::Script, &req.script.name, targets, now);
    entry.detail = detail(&req);
    entry.workspace = Some(req.workspace);
    entry.script = Some(req.script.id);
    entry.device = crate::run_books::device_name();
    let id = entry.id;
    let (stop, _) = watch::channel(false);
    let r = runs(cx);
    r.history.put(entry);
    r.live.insert(
        id,
        Live {
            request: Arc::new(req),
            stop,
            out_dir: None,
            outputs: HashMap::new(),
        },
    );
    r.save();
    publish(id, cx);
    schedule(data, id, cx);
    id
}

/// "Bash, with sudo, 4 at once".
fn detail(req: &RunRequest) -> String {
    let mut parts = vec![req.script.kind.label().to_string()];
    if req.sudo && req.script.kind.on_host() {
        parts.push("with sudo".into());
    }
    if !req.values.is_empty() {
        let v: Vec<String> = req.values.iter().map(|(k, v)| format!("{k}={v}")).collect();
        parts.push(v.join(" "));
    }
    parts.join(", ")
}

/// Stops run `id`: queued hosts won't start, running ones are stopped.
pub fn cancel(id: Uuid, cx: &mut App) {
    let r = runs(cx);
    let Some(live) = r.live.get(&id) else {
        return;
    };
    let _ = live.stop.send(true);
    // Running hosts end as cancelled when their job returns; queued ones now.
    if let Some(e) = r.entry_mut(id) {
        e.cancelled = true;
        let now = now_ms();
        for t in &mut e.targets {
            if t.state == TargetState::Queued {
                t.cancel(now);
            }
        }
    }
    finish_if_over(id, cx);
    cx.refresh_windows();
}

/// Deletes run `id` from the history (not a live one).
pub fn delete(id: Uuid, cx: &mut App) {
    let r = runs(cx);
    if !r.live.contains_key(&id) {
        r.history.remove(id);
        r.save();
    }
}

/// Deletes every finished run.
pub fn clear(cx: &mut App) {
    let r = runs(cx);
    let live: Vec<Uuid> = r.live.keys().copied().collect();
    r.history.runs.retain(|e| live.contains(&e.id));
    r.save();
}

fn finish_if_over(id: Uuid, cx: &mut App) {
    let r = runs(cx);
    let over = r.entry_mut(id).is_some_and(|e| {
        e.finish_if_over(now_ms());
        e.ended_ms.is_some()
    });
    if over {
        r.live.remove(&id);
        r.save();
        publish(id, cx);
    }
}

/// Starts the hosts that may start now.
fn schedule(data: &Entity<AppData>, id: Uuid, cx: &mut App) {
    let r = runs(cx);
    let Some(parallel) = r.live.get(&id).map(|l| l.request.parallel) else {
        return;
    };
    let Some(e) = r.entry_mut(id) else {
        return;
    };
    let next = e.startable(parallel);
    let now = now_ms();
    for i in &next {
        e.targets[*i].start(now);
    }
    for i in next {
        start_host(data, id, i, cx);
    }
    finish_if_over(id, cx);
    cx.refresh_windows();
}

/// What a host's job needs, read on the main thread.
struct HostJob {
    target: Target,
    device: DeviceHost,
    sudo: Option<Zeroizing<String>>,
}

fn host_job(
    data: &Entity<AppData>,
    req: &RunRequest,
    host: HostId,
    cx: &App,
) -> Result<HostJob, String> {
    let d = data.read(cx);
    let ws = d.workspace(req.workspace).ok_or("The workspace is gone.")?;
    let snap = d
        .snapshot(req.workspace)
        .ok_or("The workspace is locked. Unlock it and run again.")?;
    let h = snap
        .hosts
        .iter()
        .find(|h| h.id == host)
        .ok_or("The host was deleted.")?;
    match (req.script.kind, h.protocol) {
        (ScriptKind::Rhai, Protocol::Ssh | Protocol::Telnet) => {}
        (ScriptKind::Rhai, _) => return Err("Device scripts run on SSH and Telnet hosts.".into()),
        (_, Protocol::Ssh) => {}
        _ => return Err("Host scripts run on SSH hosts.".into()),
    }
    // Nowhere to save: said before signing in.
    req.save.of(host)?;
    let plan = connect_plan(h, snap, ws);
    let dialer = crate::networks::dialer(d, &plan);
    let sudo = match req.sudo && req.script.kind.on_host() {
        false => None,
        true => match &opnterm_core::inherit::sudo_password_in(h, &snap.folders) {
            Some(p) => Some(Zeroizing::new(p.expose().to_string())),
            None => match &req.sudo_password {
                Some(p) => Some(p.clone()),
                None => return Err("Run with sudo needs a sudo password for this host.".into()),
            },
        },
    };
    let kind = opnterm_state::effective(h, snap, ws).device_profile.value;
    let user = plan.username_hint.clone().unwrap_or_default();
    let device = DeviceHost::of(h, &snap.folders, &kind, user);
    let target = Target::Remote {
        host: plan.host.clone(),
        settings: plan.settings.clone(),
        known_hosts: plan.known_hosts.clone(),
        command: None,
        forwards: Vec::new(),
        jumps: plan.jumps.clone(),
        dialer,
    };
    Ok(HostJob {
        target,
        device,
        sudo,
    })
}

fn start_host(data: &Entity<AppData>, id: Uuid, index: usize, cx: &mut App) {
    let Some((req, stop)) = runs(cx)
        .live
        .get(&id)
        .map(|l| (l.request.clone(), l.stop.subscribe()))
    else {
        return;
    };
    let Some(host) = req.hosts.get(index).copied() else {
        return;
    };
    let job = match host_job(data, &req, host, cx) {
        Ok(j) => j,
        Err(why) => {
            host_done(data, id, index, ScriptEnd::Failed(why), cx);
            return;
        }
    };
    let prompter: Arc<dyn CredentialPrompter> =
        match cx.try_global::<crate::collector_runner::CollectorRunner>() {
            Some(c) => c.prompter(),
            None => Arc::new(NeverPrompt::new()),
        };
    let (tx, rx) = async_channel::unbounded::<String>();
    let run_id = format!("{}{index}", &id.simple().to_string()[..12]);
    let profiles = opnterm_highlight::builtin_profiles().to_vec();
    let script = req.script.clone();
    let values = req.values.clone();
    let done = spawn_async(cx, async move {
        let log = move |s: String| {
            let _ = tx.try_send(s);
        };
        if script.kind.on_host() {
            run_host_script(
                &job.target,
                prompter,
                &script,
                &values,
                job.sudo.as_ref(),
                &run_id,
                log,
                stop,
            )
            .await
        } else {
            run_device_script(
                &job.target,
                prompter,
                &script,
                &values,
                &job.device,
                profiles,
                log,
                stop,
            )
            .await
        }
    });
    // The log, as it comes (in batches).
    let pump = rx.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        while let Ok(first) = pump.recv().await {
            let mut text = first;
            while let Ok(more) = pump.try_recv() {
                text.push_str(&more);
            }
            cx.update(|cx| {
                let r = runs(cx);
                if let Some(l) = r.live.get_mut(&id)
                    && l.request.save.to_destination()
                    && l.request.script.kind.on_host()
                {
                    let out = l.outputs.entry(index).or_default();
                    if out.len() < MAX_OUTPUT {
                        out.push_str(&text);
                    }
                }
                if let Some(e) = r.entry_mut(id) {
                    e.targets[index].append(&text);
                }
                cx.refresh_windows();
            });
        }
    })
    .detach();
    let data = data.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let end = done
            .recv()
            .await
            .unwrap_or_else(|_| ScriptEnd::Failed("The run stopped unexpectedly.".into()));
        cx.update(|cx| {
            let mut rest = String::new();
            while let Ok(more) = rx.try_recv() {
                rest.push_str(&more);
            }
            if !rest.is_empty() {
                let r = runs(cx);
                if let Some(l) = r.live.get_mut(&id)
                    && l.request.save.to_destination()
                {
                    l.outputs.entry(index).or_default().push_str(&rest);
                }
                if let Some(e) = r.entry_mut(id) {
                    e.targets[index].append(&rest);
                }
            }
            host_done(&data, id, index, end, cx);
        });
    })
    .detach();
}

/// Host `index` of run `id` ended: record it, save its files, start the next.
fn host_done(data: &Entity<AppData>, id: Uuid, index: usize, end: ScriptEnd, cx: &mut App) {
    let (dest, output) = match runs(cx).live.get_mut(&id) {
        Some(l) => (
            l.request
                .hosts
                .get(index)
                .and_then(|h| l.request.save.of(*h).ok().flatten()),
            l.outputs.remove(&index),
        ),
        None => (None, None),
    };
    if let Some(d) = dest {
        let files: Vec<(String, Vec<u8>)> = match &end {
            ScriptEnd::Wrote(f) => f
                .iter()
                .map(|f| (f.name.clone(), f.text.clone().into_bytes()))
                .collect(),
            ScriptEnd::Exited(Some(0)) => {
                vec![(
                    OUTPUT_FILE.to_string(),
                    output.unwrap_or_default().into_bytes(),
                )]
            }
            _ => Vec::new(),
        };
        if !files.is_empty() {
            return save_to_destination(data, id, index, end, d, files, cx);
        }
    }
    record(data, id, index, end, cx);
}

/// `{file}` for a host script's output.
const OUTPUT_FILE: &str = "output.txt";

/// Saves host `index`'s files to `dest` (the host stays Running until
/// then), then records how it ended: a failed save fails the host.
fn save_to_destination(
    data: &Entity<AppData>,
    id: Uuid,
    index: usize,
    end: ScriptEnd,
    dest: opnterm_core::destinations::Destination,
    files: Vec<(String, Vec<u8>)>,
    cx: &mut App,
) {
    let vars = name_vars(data, id, index, cx);
    let files: Vec<(opnterm_core::output_name::NameVars, Vec<u8>)> = files
        .into_iter()
        .map(|(name, bytes)| {
            let mut v = vars.clone();
            v.file = name;
            (v, bytes)
        })
        .collect();
    // A config's line says where in the destination (#161).
    let own_line = matches!(
        runs(cx).live.get(&id).map(|l| &l.request.save),
        Some(RunSave::PerHost(_))
    );
    let name = dest.name.clone();
    let rx = match crate::destinations::access(data.read(cx), &dest) {
        Ok(a) => crate::destinations::save_all(cx, dest, a, files),
        Err(e) => {
            let (tx, rx) = async_channel::bounded(1);
            let _ = tx.try_send(Err(e));
            rx
        }
    };
    let data = data.clone();
    cx.spawn(async move |cx: &mut AsyncApp| {
        let saved = rx
            .recv()
            .await
            .unwrap_or_else(|_| Err("The save stopped.".into()));
        cx.update(|cx| {
            let mut failed = None;
            if let Some(e) = runs(cx).entry_mut(id) {
                let t = &mut e.targets[index];
                match saved {
                    Ok(results) => {
                        for r in results {
                            match r {
                                Ok(s) if own_line => t.append(&format!("{}\n", s.line())),
                                Ok(s) => t.append(&format!("{name}: {}\n", s.describe())),
                                Err(err) => {
                                    t.append(&format!("{name}: {err}\n"));
                                    failed.get_or_insert(err);
                                }
                            }
                        }
                    }
                    Err(err) => {
                        t.append(&format!("{name}: {err}\n"));
                        failed = Some(err);
                    }
                }
            }
            let end = match (failed, end) {
                (Some(why), _) => ScriptEnd::Failed(why),
                // Saved there, not on this computer.
                (None, ScriptEnd::Wrote(_)) => ScriptEnd::Exited(Some(0)),
                (None, end) => end,
            };
            record(&data, id, index, end, cx);
        });
    })
    .detach();
}

/// What a destination's pattern gets for host `index`: its name and
/// folders, the script, and now.
fn name_vars(
    data: &Entity<AppData>,
    id: Uuid,
    index: usize,
    cx: &App,
) -> opnterm_core::output_name::NameVars {
    let now = chrono::Local::now();
    let mut v = opnterm_core::output_name::NameVars {
        date: now.format("%Y-%m-%d").to_string(),
        time: now.format("%H-%M-%S").to_string(),
        ..Default::default()
    };
    let Some(l) = cx.try_global::<ScriptRuns>().and_then(|r| r.live.get(&id)) else {
        return v;
    };
    v.job = l.request.script.name.clone();
    let Some(host) = l.request.hosts.get(index) else {
        return v;
    };
    if let Some(snap) = data.read(cx).snapshot(l.request.workspace)
        && let Some(h) = snap.hosts.iter().find(|h| h.id == *host)
    {
        v.host = h.name.clone();
        let mut folders: Vec<String> = opnterm_core::inherit::folder_chain(&snap.folders, h.folder)
            .into_iter()
            .map(|f| f.name.clone())
            .collect();
        folders.reverse();
        v.folder = folders;
    }
    v
}

/// Records how host `index` ended, saves a device script's files in the
/// run's folder, and starts the next host.
fn record(data: &Entity<AppData>, id: Uuid, index: usize, end: ScriptEnd, cx: &mut App) {
    let now = now_ms();
    let mut files = Vec::new();
    {
        let r = runs(cx);
        let Some(e) = r.entry_mut(id) else {
            return;
        };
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
        save_files(id, index, files, cx);
    }
    runs(cx).save();
    publish(id, cx);
    schedule(data, id, cx);
}

/// Writes a device script's files into the run's folder (made on first
/// use); a name taken already gets " (2)".
fn save_files(id: Uuid, index: usize, files: Vec<DeviceFile>, cx: &mut App) {
    let r = runs(cx);
    let Some(live) = r.live.get_mut(&id) else {
        return;
    };
    let dir = match &live.out_dir {
        Some(d) => d.clone(),
        None => {
            let d = live
                .request
                .folder
                .join(run_folder_name(&live.request.script.name));
            live.out_dir = Some(d.clone());
            d
        }
    };
    let mut saved = Vec::new();
    let mut errors = Vec::new();
    if let Err(e) = std::fs::create_dir_all(&dir) {
        errors.push(format!("Could not make {}: {e}", dir.display()));
    } else {
        for f in files {
            let path = free_name(&dir, &f.name);
            match std::fs::write(&path, f.text.as_bytes()) {
                Ok(()) => saved.push(
                    path.file_name()
                        .map(|n| n.to_string_lossy().into_owned())
                        .unwrap_or_default(),
                ),
                Err(e) => errors.push(format!("Could not save {}: {e}", f.name)),
            }
        }
    }
    if let Some(e) = r.entry_mut(id) {
        let t = &mut e.targets[index];
        if !saved.is_empty() {
            t.append(&format!(
                "Saved {} in {}\n",
                saved.join(", "),
                dir.display()
            ));
        }
        t.files.extend(saved);
        for err in &errors {
            t.append(&format!("{err}\n"));
        }
        if !errors.is_empty() {
            t.state = TargetState::Failed;
            t.error = errors.first().cloned();
        }
    }
}

/// `dir/name`, or `dir/stem (2).ext` and so on when taken.
fn free_name(dir: &Path, name: &str) -> PathBuf {
    let first = dir.join(name);
    if !first.exists() {
        return first;
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.to_string(), String::new()),
    };
    (2..)
        .map(|n| dir.join(format!("{stem} ({n}){ext}")))
        .find(|p| !p.exists())
        .unwrap_or(first)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_taken_name_gets_a_number() {
        let dir = std::env::temp_dir().join(format!("opnterm-runs-{}", Uuid::new_v4().simple()));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_name(&dir, "sw1.txt"), dir.join("sw1.txt"));
        std::fs::write(dir.join("sw1.txt"), "a").unwrap();
        assert_eq!(free_name(&dir, "sw1.txt"), dir.join("sw1 (2).txt"));
        std::fs::write(dir.join("sw1 (2).txt"), "b").unwrap();
        assert_eq!(free_name(&dir, "sw1.txt"), dir.join("sw1 (3).txt"));
        std::fs::write(dir.join("config"), "c").unwrap();
        assert_eq!(free_name(&dir, "config"), dir.join("config (2)"));
        std::fs::write(dir.join(".hidden"), "d").unwrap();
        assert_eq!(free_name(&dir, ".hidden"), dir.join(".hidden (2)"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_run_folder_is_named_after_the_script_and_time() {
        let n = run_folder_name("backup/configs.rhai");
        assert!(!n.contains('/'), "{n}");
        assert!(n.contains(&chrono::Local::now().format("%Y-%m-%d").to_string()));
    }
}
