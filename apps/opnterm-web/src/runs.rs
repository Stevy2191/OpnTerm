// SPDX-License-Identifier: GPL-3.0-or-later
//! The Runs page (#19): run a library script on hosts of the shown
//! workspace, and the runs made in this browser with each host's state and
//! output. A run is made here as in the apps: the script, the hosts (by
//! folder), its parameter values, sudo (host scripts; a host's saved sudo
//! password, else the one typed here) and how many hosts at once. Cancel
//! stops every host. The files a device script writes are offered as
//! downloads (kept until the page is closed), or saved to an SFTP backup
//! destination (#21), as each host's output is for a host script.
//!
//! The history (the last 100 runs, with their output) stays in this
//! browser, sealed with the account key like the item cache.

use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::rc::Rc;

use leptos::prelude::*;
use opnterm_web_core::browser;
use opnterm_web_core::connect::plan;
use opnterm_web_core::core::config_targets::RunSave;
use opnterm_web_core::core::destinations::Destination;
use opnterm_web_core::core::ids::{FolderId, HostId, ScriptId, WorkspaceId};
use opnterm_web_core::core::inherit::{folder_chain, resolve};
use opnterm_web_core::core::model::{Host, Protocol};
use opnterm_web_core::core::output_name::{NameVars, expand};
use opnterm_web_core::core::scripts::{self, HOST_SCRIPT_WARNING, Script};
use opnterm_web_core::dest::DestFile;
use opnterm_web_core::run::ScriptEnd;
use opnterm_web_core::run::device::{DeviceFile, DeviceHost};
use opnterm_web_core::run::run_history::{
    DEFAULT_PARALLEL, LocalHistory, RunEntry, RunKind, RunTarget, TargetState, duration_text,
};
use opnterm_web_core::script::{Stop, run_device_script, run_host_script};
use opnterm_web_core::transfer::save_bytes;
use uuid::Uuid;
use zeroize::Zeroizing;

use opnterm_web_core::core::run_book::{
    AgainPlan, RunFilter, choices, deletable, merged, searching_text,
};

use crate::app::{Ctx, Pane};
use crate::modal::{Ask, ask_then};
use crate::terminal::page_ask;

/// The "at once" choices.
const PARALLEL: [usize; 6] = [1, 2, 4, 8, 16, 32];
/// The id the history is sealed under.
const HISTORY_ID: Uuid = Uuid::from_u128(0x6f70_6e74_6572_6d2d_7275_6e73_0000_0001);

fn history_key(user: Uuid) -> String {
    format!("runs:{user}")
}

/// What a run needs while it runs.
struct Live {
    workspace: WorkspaceId,
    script: Script,
    hosts: Vec<HostId>,
    values: BTreeMap<String, String>,
    sudo: bool,
    sudo_password: Option<Zeroizing<String>>,
    parallel: usize,
    stop: Stop,
    /// Where each host's files (device scripts) or output (host scripts)
    /// are saved (#21).
    save: RunSave,
}

/// The most of a host script's output kept for a destination.
const MAX_OUTPUT: usize = 16 * 1024 * 1024;
/// A host script's output in a destination's `{file}`.
const OUTPUT_FILE: &str = "output.txt";

thread_local! {
    static HISTORY: ArcRwSignal<LocalHistory> = ArcRwSignal::new(LocalHistory::default());
    /// The account whose history is loaded (or loading).
    static LOADED: RefCell<Option<Uuid>> = const { RefCell::new(None) };
    /// The account whose saved history has been read in: saving waits for
    /// it, so a save can't replace the saved runs with a partly loaded list.
    static READY: RefCell<Option<Uuid>> = const { RefCell::new(None) };
    static LIVE: RefCell<HashMap<Uuid, Rc<Live>>> = RefCell::new(HashMap::new());
    /// Device scripts' files, by run and host (this page only).
    static FILES: RefCell<HashMap<(Uuid, usize), Vec<DeviceFile>>> = RefCell::new(HashMap::new());
    /// Runs kept before the history had loaded (#108), put in once it has.
    static PENDING: RefCell<Vec<RunEntry>> = const { RefCell::new(Vec::new()) };
    /// The script "Run on…" picked in the Scripts page.
    static PICKED: ArcRwSignal<Option<ScriptId>> = ArcRwSignal::new(None);
    /// The hosts Run again checks in the new run form (#108).
    static PICKED_HOSTS: ArcRwSignal<Option<Vec<HostId>>> = ArcRwSignal::new(None);
    /// The run the page is to show, one started elsewhere (#161).
    static SHOW: ArcRwSignal<Option<Uuid>> = ArcRwSignal::new(None);
}

fn history() -> ArcRwSignal<LocalHistory> {
    HISTORY.with(Clone::clone)
}

fn is_live(id: Uuid) -> bool {
    LIVE.with(|l| l.borrow().contains_key(&id))
}

/// Shows the Runs page, with `script` picked for a new run.
pub(crate) fn open(ctx: Ctx, script: Option<ScriptId>) {
    if script.is_some() {
        PICKED.with(|p| p.set(script));
    }
    crate::frame::show_page(ctx, Pane::Runs);
}

/// Opens the form for a new run of `script`, with `hosts` ticked.
pub(crate) fn open_on(ctx: Ctx, script: ScriptId, hosts: Vec<HostId>) {
    if !hosts.is_empty() {
        PICKED_HOSTS.with(|p| p.set(Some(hosts)));
    }
    open(ctx, Some(script));
}

/// Every run this page knows of (tracked).
pub(crate) fn all_runs() -> Vec<RunEntry> {
    crate::run_book::rev().track();
    let local = history().get().runs;
    let book = crate::run_book::runs();
    let scheduled = crate::run_book::scheduled().get();
    merged(&[&local, &book, &scheduled])
        .into_iter()
        .cloned()
        .collect()
}

/// Loads the account's history once (after the vault is open).
pub(crate) fn load(ctx: Ctx) {
    let Some(user) = ctx
        .account
        .with_value(|a| a.as_ref().filter(|a| !a.is_locked()).map(|a| a.user().id))
    else {
        return;
    };
    if LOADED.with(|l| *l.borrow() == Some(user)) {
        return;
    }
    LOADED.with(|l| *l.borrow_mut() = Some(user));
    READY.with(|r| *r.borrow_mut() = None);
    history().set(LocalHistory::default());
    leptos::task::spawn_local(async move {
        let opened = match browser::load(&history_key(user)).await {
            // A sync may have the account: wait for it.
            Some(text) => {
                with_account(ctx, user, move |a| Some(a.open_local(HISTORY_ID, &text))).await
            }
            None => Some(None),
        };
        if LOADED.with(|l| *l.borrow() != Some(user)) {
            return;
        }
        let Some(opened) = opened else {
            // The account never came back (signed out): read it next time.
            LOADED.with(|l| *l.borrow_mut() = None);
            return;
        };
        READY.with(|r| *r.borrow_mut() = Some(user));
        if let Some(json) = opened {
            let loaded = LocalHistory::from_json(&json);
            // Runs started while it loaded stay first.
            history().update(|h| {
                let mine = std::mem::take(&mut h.runs);
                h.runs = loaded.runs;
                for r in mine.into_iter().rev() {
                    h.put(r);
                }
            });
        }
        let pending = PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()));
        history().update(|h| pending.into_iter().for_each(|r| h.put(r)));
        // Also keeps runs started while it loaded.
        save(ctx);
        // This browser's runs from before #108 go to the account (once).
        history().with_untracked(|h| crate::run_book::backfill(ctx, user, h));
    });
}

/// Keeps a finished run of another kind (Docker, Services, a snippet,
/// tunnels on the server) in this browser's history.
pub(crate) fn remember(ctx: Ctx, entry: RunEntry) {
    let user = ctx
        .account
        .with_value(|a| a.as_ref().filter(|a| !a.is_locked()).map(|a| a.user().id));
    if user.is_some() && READY.with(|r| *r.borrow() == user) {
        history().update(|h| h.put(entry));
        save(ctx);
    } else {
        // Saved once the history has loaded, so it is not overwritten.
        PENDING.with(|p| p.borrow_mut().push(entry));
        load(ctx);
    }
}

/// Runs `f` on `user`'s open account, waiting (up to 15 s) while a sync
/// has it. `None`: it did not come back, or another account is open.
async fn with_account<T>(
    ctx: Ctx,
    user: Uuid,
    f: impl Fn(&crate::app::Account) -> Option<T>,
) -> Option<T> {
    for _ in 0..150 {
        let r = ctx.account.with_value(|a| {
            a.as_ref()
                .map(|a| (a.user().id == user && !a.is_locked()).then(|| f(a)))
        });
        match r {
            Some(Some(v)) => return v,
            Some(None) => return None,
            None if ctx.screen.get_untracked() == crate::app::Screen::SignIn => return None,
            None => browser::sleep_ms(100).await,
        }
    }
    None
}

/// Saves the history, sealed (best effort; waits while a sync has the
/// account). Not before the saved history has been read in.
fn save(ctx: Ctx) {
    let Some(user) = READY.with(|r| *r.borrow()) else {
        return;
    };
    leptos::task::spawn_local(async move {
        // Sealed as it is when the account is free, so the newest state goes.
        let sealed = with_account(ctx, user, |a| {
            let json = history().with_untracked(|h| h.to_json());
            a.seal_local(HISTORY_ID, &json)
        })
        .await;
        if let Some(text) = sealed {
            browser::save(&history_key(user), &text).await;
        }
    });
}

/// Forgets this browser's history of `user` (signing out on this device).
pub(crate) async fn forget(user: Uuid) {
    browser::remove(&history_key(user)).await;
    if LOADED.with(|l| *l.borrow() == Some(user)) {
        LOADED.with(|l| *l.borrow_mut() = None);
        READY.with(|r| *r.borrow_mut() = None);
        history().set(LocalHistory::default());
        FILES.with(|f| f.borrow_mut().clear());
        PENDING.with(|p| p.borrow_mut().clear());
    }
    crate::run_book::forget();
}

/// Whether a script of this kind runs on `host`.
pub(crate) fn runs_on(on_host: bool, host: &Host) -> bool {
    match host.protocol {
        Protocol::Ssh => true,
        Protocol::Telnet => !on_host,
        _ => false,
    }
}

/// Starts a run; its id.
fn start(ctx: Ctx, live: Live) -> Uuid {
    let names: Vec<(HostId, String)> = live
        .hosts
        .iter()
        .map(|id| {
            let name = ctx
                .with_workspace(live.workspace, |w| w.host(*id).map(|h| h.name.clone()))
                .flatten()
                .unwrap_or_else(|| "Deleted host".into());
            (*id, name)
        })
        .collect();
    let targets = names
        .iter()
        .map(|(id, n)| RunTarget::new(Some(*id), n))
        .collect();
    let mut entry = RunEntry::new(
        RunKind::Script,
        &live.script.name,
        targets,
        browser::unix_ms(),
    );
    let mut detail = vec![live.script.kind.label().to_string()];
    if live.sudo {
        detail.push("with sudo".into());
    }
    if !live.values.is_empty() {
        let v: Vec<String> = live
            .values
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect();
        detail.push(v.join(" "));
    }
    entry.detail = detail.join(", ");
    entry.workspace = Some(live.workspace);
    entry.script = Some(live.script.id);
    entry.device = crate::run_book::DEVICE.into();
    let id = entry.id;
    history().update(|h| h.put(entry));
    LIVE.with(|l| l.borrow_mut().insert(id, Rc::new(live)));
    save(ctx);
    publish(ctx, id);
    schedule(ctx, id);
    id
}

/// Runs the built-in script `script` on `hosts`, each one's files saved
/// where `save` says, and shows Runs (#161).
pub(crate) fn start_built_in(
    ctx: Ctx,
    workspace: WorkspaceId,
    script: Script,
    hosts: Vec<HostId>,
    save: RunSave,
) {
    let live = Live {
        workspace,
        script,
        hosts,
        values: BTreeMap::new(),
        sudo: false,
        sudo_password: None,
        parallel: DEFAULT_PARALLEL,
        stop: Stop::default(),
        save,
    };
    leptos::task::spawn_local(async move {
        // The history first: loading it later would drop this run. It needs
        // the account, which the sync of a changed setting may have.
        if crate::server_page::net_when_free(ctx).await.is_none() {
            return ctx.note.set(Some(crate::server_page::BUSY.into()));
        }
        load(ctx);
        let id = start(ctx, live);
        SHOW.with(|s| s.set(Some(id)));
        open(ctx, None);
    });
}

fn cancel(ctx: Ctx, id: Uuid) {
    let Some(live) = LIVE.with(|l| l.borrow().get(&id).cloned()) else {
        return;
    };
    live.stop.stop();
    let now = browser::unix_ms();
    history().update(|h| {
        if let Some(e) = h.runs.iter_mut().find(|r| r.id == id) {
            e.cancelled = true;
            for t in &mut e.targets {
                if t.state == TargetState::Queued {
                    t.cancel(now);
                }
            }
        }
    });
    finish_if_over(ctx, id);
}

fn finish_if_over(ctx: Ctx, id: Uuid) {
    let mut over = false;
    history().update(|h| {
        if let Some(e) = h.runs.iter_mut().find(|r| r.id == id) {
            e.finish_if_over(browser::unix_ms());
            over = e.ended_ms.is_some();
        }
    });
    if over {
        LIVE.with(|l| l.borrow_mut().remove(&id));
        save(ctx);
        publish(ctx, id);
    }
}

/// Passes run `id` as it is now to the account's run history (#108).
fn publish(ctx: Ctx, id: Uuid) {
    if let Some(e) = history().with_untracked(|h| h.get(id).cloned()) {
        crate::run_book::record(ctx, e);
    }
}

/// Starts the hosts that may start now.
fn schedule(ctx: Ctx, id: Uuid) {
    let Some(live) = LIVE.with(|l| l.borrow().get(&id).cloned()) else {
        return;
    };
    let now = browser::unix_ms();
    let mut next = Vec::new();
    history().update(|h| {
        if let Some(e) = h.runs.iter_mut().find(|r| r.id == id) {
            next = e.startable(live.parallel);
            for i in &next {
                e.targets[*i].start(now);
            }
        }
    });
    for i in next {
        start_host(ctx, id, i, live.clone());
    }
    finish_if_over(ctx, id);
}

fn append(id: Uuid, index: usize, text: &str) {
    history().update(|h| {
        if let Some(t) = h
            .runs
            .iter_mut()
            .find(|r| r.id == id)
            .and_then(|e| e.targets.get_mut(index))
        {
            t.append(text);
        }
    });
}

fn start_host(ctx: Ctx, id: Uuid, index: usize, live: Rc<Live>) {
    let Some(host) = live.hosts.get(index).copied() else {
        return;
    };
    let job = ctx.with_workspace(live.workspace, |w| {
        let mut h = w.host(host).cloned().ok_or("The host was deleted.")?;
        // The sudo password is the host's own, else its folder's.
        h.settings.about.sudo_password =
            opnterm_web_core::core::inherit::sudo_password_in(&h, &w.folders);
        let p = plan(w, host, &[]).map_err(|e| e.to_string())?;
        let mut folder: Vec<String> = folder_chain(&w.folders, h.folder)
            .into_iter()
            .map(|f| f.name.clone())
            .collect();
        folder.reverse();
        // Nowhere to save: said before signing in.
        let to = live.save.of(host)?;
        let ws = w.workspace.as_ref().ok_or("The workspace is gone.")?;
        let kind = resolve(&h, &folder_chain(&w.folders, h.folder), ws, &[])
            .device_profile
            .value;
        let device = DeviceHost::of(&h, &w.folders, &kind, String::new());
        Ok::<_, String>((h, p, folder, to, device))
    });
    let (h, p, folder, to, device) = match job {
        Some(Ok(j)) => j,
        Some(Err(e)) => return host_done(ctx, id, index, ScriptEnd::Failed(e)),
        None => {
            return host_done(
                ctx,
                id,
                index,
                ScriptEnd::Failed("The vault is locked.".into()),
            );
        }
    };
    if !runs_on(live.script.kind.on_host(), &h) {
        let why = if live.script.kind.on_host() {
            "Host scripts run on SSH hosts."
        } else {
            "Device scripts run on SSH and Telnet hosts."
        };
        return host_done(ctx, id, index, ScriptEnd::Failed(why.into()));
    }
    let sudo = if live.sudo {
        match h
            .settings
            .about
            .sudo_password
            .as_ref()
            .map(|p| Zeroizing::new(p.expose().to_string()))
            .or_else(|| live.sudo_password.clone())
        {
            Some(p) => Some(p),
            None => {
                return host_done(
                    ctx,
                    id,
                    index,
                    ScriptEnd::Failed("Run with sudo needs a sudo password for this host.".into()),
                );
            }
        }
    } else {
        None
    };
    let ask = page_ask(ctx, ctx.terms, live.workspace, 0);
    let run_id = format!("{}{index}", &id.simple().to_string()[..12]);
    let (date, time) = crate::snippets::date_time();
    let vars = NameVars {
        job: live.script.name.clone(),
        host: h.name.clone(),
        folder,
        date,
        time,
        ..Default::default()
    };
    leptos::task::spawn_local(async move {
        // Often started right after a setting was changed: its sync may run.
        let Some(net) = crate::server_page::net_when_free(ctx).await else {
            return host_done(
                ctx,
                id,
                index,
                ScriptEnd::Failed(crate::server_page::BUSY.into()),
            );
        };
        // A host script's output, for the destination.
        let keep = to.is_some() && live.script.kind.on_host();
        let mut output = String::new();
        let mut log = |t: String| {
            if keep && output.len() + t.len() <= MAX_OUTPUT {
                output.push_str(&t);
            }
            append(id, index, &t);
        };
        let end = if live.script.kind.on_host() {
            run_host_script(
                &net,
                &p,
                ask,
                &live.script,
                &live.values,
                sudo.as_ref(),
                &run_id,
                &mut log,
                &live.stop,
            )
            .await
        } else {
            let profiles = opnterm_web_core::look::profiles();
            run_device_script(
                &net,
                &p,
                ask,
                &live.script,
                &live.values,
                &device,
                profiles,
                &mut log,
                &live.stop,
            )
            .await
        };
        let own_place = matches!(live.save, RunSave::PerHost(_));
        let end = match &to {
            Some(d) if own_place && !crate::destinations::page_saves(d) => {
                as_download(id, index, d, &vars, end)
            }
            Some(d) => to_destination(ctx, id, index, d, vars, end, output).await,
            None => end,
        };
        host_done(ctx, id, index, end);
    });
}

/// A config whose destination the page can't reach (a share, or a folder on
/// a computer): a download, named as the setting says (#161).
fn as_download(
    id: Uuid,
    index: usize,
    d: &Destination,
    vars: &NameVars,
    end: ScriptEnd,
) -> ScriptEnd {
    let ScriptEnd::Wrote(mut files) = end else {
        return end;
    };
    for f in &mut files {
        let vars = NameVars {
            file: f.name.clone(),
            ..vars.clone()
        };
        if let Some(name) = expand(&d.pattern, &vars).ok().and_then(|mut p| p.pop()) {
            f.name = name;
        }
    }
    append(
        id,
        index,
        &format!(
            "Offered as a download: the page can\u{2019}t save to {}.\n",
            d.name
        ),
    );
    ScriptEnd::Wrote(files)
}

/// Saves what host `index` made to `d`: a device script's files, or a
/// host script's output when it exited 0. Its end, a failure when the
/// files were not saved.
async fn to_destination(
    ctx: Ctx,
    id: Uuid,
    index: usize,
    d: &Destination,
    vars: NameVars,
    end: ScriptEnd,
    output: String,
) -> ScriptEnd {
    let files: Vec<DestFile> = match &end {
        ScriptEnd::Wrote(f) if !f.is_empty() => f
            .iter()
            .map(|f| DestFile {
                vars: NameVars {
                    file: f.name.clone(),
                    ..vars.clone()
                },
                bytes: f.text.clone().into_bytes(),
            })
            .collect(),
        ScriptEnd::Exited(Some(0)) if !output.is_empty() => vec![DestFile {
            vars: NameVars {
                file: OUTPUT_FILE.into(),
                ..vars
            },
            bytes: output.into_bytes(),
        }],
        _ => return end,
    };
    // A config's line says where in the destination (#161).
    let own_line = LIVE.with(|l| {
        l.borrow()
            .get(&id)
            .is_some_and(|l| matches!(l.save, RunSave::PerHost(_)))
    });
    append(id, index, &format!("Saving to {}\u{2026}\n", d.name));
    let results = match crate::destinations::save_to(ctx, d, &files).await {
        Ok(r) => r,
        Err(e) => return ScriptEnd::Failed(format!("Not saved to {}: {e}", d.name)),
    };
    let mut failed = Vec::new();
    for (f, r) in files.iter().zip(results) {
        match r {
            Ok(s) if own_line => append(id, index, &format!("{}\n", s.line())),
            Ok(s) => append(id, index, &format!("{}: {}.\n", f.vars.file, s.describe())),
            Err(e) => failed.push(format!("{}: {e}", f.vars.file)),
        }
    }
    if failed.is_empty() {
        ScriptEnd::Exited(Some(0))
    } else {
        ScriptEnd::Failed(format!("Not saved to {}: {}", d.name, failed.join("; ")))
    }
}

fn host_done(ctx: Ctx, id: Uuid, index: usize, end: ScriptEnd) {
    let now = browser::unix_ms();
    let mut files = Vec::new();
    history().update(|h| {
        let Some(t) = h
            .runs
            .iter_mut()
            .find(|r| r.id == id)
            .and_then(|e| e.targets.get_mut(index))
        else {
            return;
        };
        match end {
            ScriptEnd::Exited(code) => t.exited(code.map(i64::from), now),
            ScriptEnd::Wrote(f) => {
                t.files = f.iter().map(|f| f.name.clone()).collect();
                if !f.is_empty() {
                    t.append(&format!(
                        "Wrote {}. Download them below while this page is open.\n",
                        t.files.join(", ")
                    ));
                }
                files = f;
                t.done(now);
            }
            ScriptEnd::Cancelled => t.cancel(now),
            ScriptEnd::Failed(why) => {
                t.append(&format!("{why}\n"));
                t.fail(&why, now);
            }
        }
    });
    if !files.is_empty() {
        FILES.with(|f| f.borrow_mut().insert((id, index), files));
    }
    save(ctx);
    publish(ctx, id);
    schedule(ctx, id);
}

fn delete(ctx: Ctx, id: Uuid) {
    if is_live(id) {
        return;
    }
    history().update(|h| h.remove(id));
    FILES.with(|f| f.borrow_mut().retain(|k, _| k.0 != id));
    save(ctx);
}

/// Deletes every finished run kept in this browser.
fn clear_local(ctx: Ctx) {
    history().update(|h| h.runs.retain(|r| is_live(r.id)));
    FILES.with(|f| f.borrow_mut().retain(|k, _| is_live(k.0)));
    save(ctx);
}

fn tone_class(t: &str) -> &'static str {
    match t {
        "ok" => "tone-ok",
        "bad" => "tone-bad",
        "busy" => "tone-busy",
        _ => "tone-muted",
    }
}

/// The form for a new run.
#[component]
fn NewRun(on_started: impl Fn(Uuid) + Copy + Send + Sync + 'static) -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    let picked = PICKED.with(Clone::clone);
    let script_id = RwSignal::new(picked.get_untracked());
    let checked = RwSignal::new(HashSet::<HostId>::new());
    let values = RwSignal::new(BTreeMap::<String, String>::new());
    let sudo = RwSignal::new(false);
    let sudo_password = RwSignal::new(String::new());
    let parallel = RwSignal::new(DEFAULT_PARALLEL);
    // The destination's id ("": none).
    let dest = RwSignal::new(String::new());
    let error = RwSignal::new(None::<String>);
    // "Run on…" from the Scripts page.
    Effect::new(move |_| {
        if let Some(s) = picked.get() {
            script_id.set(Some(s));
        }
    });
    // Run again (#108): its hosts checked.
    let picked_hosts = PICKED_HOSTS.with(Clone::clone);
    Effect::new(move |_| {
        if let Some(h) = picked_hosts.get() {
            checked.set(h.into_iter().collect());
            picked_hosts.set(None);
        }
    });
    let all = move || {
        let mut v = ctx
            .with_ws_tracked(|w| w.scripts.clone())
            .unwrap_or_default();
        v.sort_by_key(|s| s.name.to_lowercase());
        v
    };
    let current = move || {
        let id = script_id.get()?;
        all().into_iter().find(|s| s.id == id)
    };
    let groups = move || -> Vec<(String, Vec<Host>)> {
        let Some(s) = current() else {
            return Vec::new();
        };
        let on_host = s.kind.on_host();
        ctx.with_ws_tracked(|w| {
            let mut hosts: Vec<Host> = w
                .hosts
                .iter()
                .filter(|h| runs_on(on_host, h))
                .cloned()
                .collect();
            hosts.sort_by_key(|h| h.name.to_lowercase());
            let mut folders: Vec<(Option<FolderId>, String)> = vec![(None, "No folder".into())];
            let mut fs: Vec<_> = w.folders.iter().collect();
            fs.sort_by_key(|f| f.name.to_lowercase());
            folders.extend(fs.into_iter().map(|f| (Some(f.id), f.name.clone())));
            folders
                .into_iter()
                .map(|(id, name)| {
                    let inside: Vec<Host> =
                        hosts.iter().filter(|h| h.folder == id).cloned().collect();
                    (name, inside)
                })
                .filter(|(_, h)| !h.is_empty())
                .collect()
        })
        .unwrap_or_default()
    };
    let params = move || {
        current()
            .map(|s| scripts::parameters(&s))
            .unwrap_or_default()
    };
    let need_password = move || {
        let c = checked.get();
        ctx.with_ws_tracked(|w| {
            w.hosts
                .iter()
                .filter(|h| {
                    c.contains(&h.id)
                        && opnterm_web_core::core::inherit::sudo_password_in(h, &w.folders)
                            .is_none()
                })
                .count()
        })
        .unwrap_or(0)
    };
    let run = move |_| {
        if !ctx.server.get_untracked().is_ready() {
            error.set(Some(crate::text::NOT_READY.into()));
            return;
        }
        let Some(script) = current() else {
            error.set(Some("Pick a script.".into()));
            return;
        };
        let Some(ws) = ctx.workspace_id() else { return };
        let c = checked.get_untracked();
        let hosts: Vec<HostId> = groups()
            .into_iter()
            .flat_map(|(_, h)| h)
            .map(|h| h.id)
            .filter(|h| c.contains(h))
            .collect();
        if hosts.is_empty() {
            error.set(Some("Check the hosts to run it on.".into()));
            return;
        }
        let vals: BTreeMap<String, String> = params()
            .into_iter()
            .map(|p| {
                let v = values.with_untracked(|v| v.get(&p.name).cloned().unwrap_or_default());
                (p.name, v)
            })
            .collect();
        let with_sudo = sudo.get_untracked() && script.kind.on_host();
        let typed = sudo_password.get_untracked();
        if with_sudo && typed.is_empty() && untrack(need_password) > 0 {
            error.set(Some(
                "Type the sudo password: some of the hosts have none saved.".into(),
            ));
            return;
        }
        let to = dest.get_untracked();
        let destination = match (!to.is_empty()).then(|| crate::destinations::find(ctx, &to)) {
            None => None,
            Some(Some(d)) if crate::destinations::page_saves(&d) => Some(d),
            Some(_) => {
                error.set(Some("The page saves only to SFTP destinations.".into()));
                return;
            }
        };
        sudo_password.set(String::new());
        error.set(None);
        // A rule may hold it until someone approves (#110).
        let items: Vec<crate::approvals::Item> = hosts
            .iter()
            .map(|h| {
                crate::approvals::Item::new(
                    ws,
                    *h,
                    opnterm_web_core::proto::approvals::ActionKind::Snippet,
                    &format!("Run script {}", script.name),
                )
                .text(&script.body)
            })
            .collect();
        leptos::task::spawn_local(async move {
            let approved = match crate::approvals::gate(ctx, items).await {
                Ok(ids) => ids,
                Err(why) => {
                    error.set(Some(why));
                    return;
                }
            };
            crate::approvals::ran(ctx, approved);
            let id = start(
                ctx,
                Live {
                    workspace: ws,
                    script,
                    hosts,
                    values: vals,
                    sudo: with_sudo,
                    sudo_password: (with_sudo && !typed.is_empty()).then(|| Zeroizing::new(typed)),
                    parallel: parallel.get_untracked(),
                    stop: Stop::default(),
                    save: destination.map_or(RunSave::WithRun, RunSave::One),
                },
            );
            on_started(id);
        });
    };
    view! {
        <section class="run-new" id="run-new">
            <h2>"New run"</h2>
            <label>
                "Script"
                <select
                    id="run-script"
                    on:change=move |ev| {
                        let v = event_target_value(&ev);
                        let id = all().into_iter().find(|s| s.id.0.to_string() == v).map(|s| s.id);
                        script_id.set(id);
                        values.set(BTreeMap::new());
                    }
                >
                    <option value="" selected=move || script_id.get().is_none()>
                        "Pick a script"
                    </option>
                    {move || {
                        let cur = script_id.get();
                        all()
                            .into_iter()
                            .map(|s| {
                                let sel = cur == Some(s.id);
                                view! {
                                    <option value=s.id.0.to_string() selected=sel>
                                        {format!("{} \u{b7} {}", s.name, s.kind.label())}
                                    </option>
                                }
                            })
                            .collect_view()
                    }}
                </select>
            </label>
            {move || {
                current()
                    .map(|s| {
                        let text = if s.kind.on_host() {
                            HOST_SCRIPT_WARNING.to_string()
                        } else {
                            "A device script types its commands into a terminal session on each \
                             host; the files it writes are offered as downloads."
                                .to_string()
                        };
                        view! { <p class="caption">{text}</p> }
                    })
            }}
            <fieldset class="run-hosts" id="run-hosts">
                <legend>{move || format!("Hosts ({} checked)", checked.with(HashSet::len))}</legend>
                {move || {
                    let gs = groups();
                    if gs.is_empty() {
                        return view! {
                            <p class="caption">
                                {if current().is_some() {
                                    "No host in this workspace can run it."
                                } else {
                                    "Pick a script first."
                                }}
                            </p>
                        }
                        .into_any();
                    }
                    gs.into_iter()
                        .map(|(name, hosts)| {
                            let ids: Vec<HostId> = hosts.iter().map(|h| h.id).collect();
                            let ids2 = ids.clone();
                            let all_on = move || {
                                checked.with(|c| ids2.iter().all(|h| c.contains(h)))
                            };
                            view! {
                                <div class="run-group">
                                    <label class="check run-group-name">
                                        <input
                                            type="checkbox"
                                            prop:checked=all_on
                                            on:change=move |_| {
                                                let ids = ids.clone();
                                                checked.update(|c| {
                                                    if ids.iter().all(|h| c.contains(h)) {
                                                        for h in &ids {
                                                            c.remove(h);
                                                        }
                                                    } else {
                                                        c.extend(ids);
                                                    }
                                                });
                                            }
                                        />
                                        {name}
                                    </label>
                                    {hosts
                                        .into_iter()
                                        .map(|h| {
                                            let id = h.id;
                                            view! {
                                                <label class="check run-host">
                                                    <input
                                                        type="checkbox"
                                                        data-host=h.name.clone()
                                                        prop:checked=move || checked.with(|c| c.contains(&id))
                                                        on:change=move |_| {
                                                            checked.update(|c| {
                                                                if !c.remove(&id) {
                                                                    c.insert(id);
                                                                }
                                                            });
                                                        }
                                                    />
                                                    {h.name.clone()}
                                                    <span class="caption">{h.address.clone()}</span>
                                                </label>
                                            }
                                        })
                                        .collect_view()}
                                </div>
                            }
                        })
                        .collect_view()
                        .into_any()
                }}
            </fieldset>
            {move || {
                params()
                    .into_iter()
                    .map(|p| {
                        let label = if p.description.is_empty() {
                            p.name.clone()
                        } else {
                            format!("{} ({})", p.name, p.description)
                        };
                        let (n1, n2) = (p.name.clone(), p.name.clone());
                        view! {
                            <label>
                                {label}
                                <input
                                    type="text"
                                    autocomplete="off"
                                    data-param=p.name.clone()
                                    prop:value=move || {
                                        values.with(|v| v.get(&n1).cloned().unwrap_or_default())
                                    }
                                    on:input=move |ev| {
                                        let t = event_target_value(&ev);
                                        values.update(|v| {
                                            v.insert(n2.clone(), t);
                                        });
                                    }
                                />
                            </label>
                        }
                    })
                    .collect_view()
            }}
            <Show when=move || current().is_some_and(|s| s.kind.on_host())>
                <label class="check">
                    <input
                        type="checkbox"
                        id="run-sudo"
                        prop:checked=move || sudo.get()
                        on:change=move |_| sudo.update(|s| *s = !*s)
                    />
                    "Run with sudo (as root)"
                </label>
                <Show when=move || { sudo.get() && need_password() > 0 }>
                    <label>
                        {move || {
                            match need_password() {
                                1 => "Sudo password (1 host without a saved one)".to_string(),
                                n => format!("Sudo password ({n} hosts without a saved one)"),
                            }
                        }}
                        <input
                            type="password"
                            id="run-sudo-password"
                            autocomplete="off"
                            prop:value=move || sudo_password.get()
                            on:input=move |ev| sudo_password.set(event_target_value(&ev))
                        />
                    </label>
                </Show>
            </Show>
            <label>
                "Hosts at once"
                <select
                    id="run-parallel"
                    on:change=move |ev| {
                        if let Ok(n) = event_target_value(&ev).parse() {
                            parallel.set(n);
                        }
                    }
                >
                    {PARALLEL
                        .into_iter()
                        .map(|n| {
                            view! {
                                <option value=n.to_string() selected=move || parallel.get() == n>
                                    {n.to_string()}
                                </option>
                            }
                        })
                        .collect_view()}
                </select>
            </label>
            <label>
                {move || {
                    if current().is_some_and(|s| s.kind.on_host()) {
                        "Save each host\u{2019}s output to"
                    } else {
                        "Save files to"
                    }
                }}
                <select
                    id="run-dest"
                    prop:value=move || dest.get()
                    on:change=move |ev| dest.set(event_target_value(&ev))
                >
                    <option value="" selected=move || dest.get().is_empty()>
                        {move || {
                            if current().is_some_and(|s| s.kind.on_host()) {
                                "Nowhere (the output stays here)"
                            } else {
                                "Downloads"
                            }
                        }}
                    </option>
                    {move || {
                        ctx.with_ws_tracked(crate::destinations::choices)
                            .unwrap_or_default()
                            .into_iter()
                            .map(|(id, label, ok)| {
                                let selected = id == dest.get_untracked();
                                view! { <option value=id selected=selected disabled=!ok>{label}</option> }
                            })
                            .collect_view()
                    }}
                </select>
            </label>
            {move || error.get().map(|e| view! { <p class="error" role="alert">{e}</p> })}
            <div class="actions">
                <button
                    type="button"
                    id="run-start"
                    prop:disabled=move || checked.with(HashSet::is_empty) || current().is_none()
                    on:click=run
                >
                    "Run"
                </button>
            </div>
        </section>
    }
}

/// "14:05" today, else the date too.
fn when(ms: i64) -> String {
    browser::local_time(ms)
}

#[component]
pub(crate) fn RunsPage() -> impl IntoView {
    let ctx = expect_context::<Ctx>();
    load(ctx);
    crate::run_book::kick(ctx);
    crate::run_book::fetch_scheduled(ctx);
    let hist = history();
    let book_rev = crate::run_book::rev();
    let sched = crate::run_book::scheduled();
    let picked = RwSignal::new(None::<Uuid>);
    let shown_host = RwSignal::new(0usize);
    let new_run = RwSignal::new(
        hist.with_untracked(|h| h.runs.is_empty()) || PICKED.with(|p| p.get_untracked().is_some()),
    );
    // Picked in the Commands panel while this page shows.
    let wanted = PICKED.with(Clone::clone);
    Effect::new(move || {
        if wanted.get().is_some() {
            new_run.set(true);
        }
    });
    let show = SHOW.with(Clone::clone);
    Effect::new(move || {
        if let Some(id) = show.get() {
            show.set(None);
            picked.set(Some(id));
            shown_host.set(0);
            new_run.set(false);
        }
    });
    let filter = RwSignal::new(RunFilter::default());
    // This browser's runs, the account's (#108) and the scheduled ones.
    let all = Memo::new(move |_| {
        book_rev.track();
        let local = hist.get().runs;
        let book = crate::run_book::runs();
        let sc = sched.get();
        // Approval requests (#110), as the apps show them.
        let asked = crate::approvals::entries();
        merged(&[&local, &book, &sc, &asked])
            .into_iter()
            .cloned()
            .collect::<Vec<RunEntry>>()
    });
    let more = {
        let rev = crate::run_book::rev();
        move || {
            rev.track();
            crate::run_book::more()
        }
    };
    let visible =
        move || filter.with(|f| all.with(|a| f.apply(a).into_iter().cloned().collect::<Vec<_>>()));
    let current = move || {
        let list = visible();
        let id = picked.get().or_else(|| list.first().map(|r| r.id))?;
        all.with(|a| a.iter().find(|r| r.id == id).cloned())
    };
    let rows = move || {
        let list = visible();
        if list.is_empty() {
            let text = if filter.with(RunFilter::is_empty) {
                "No runs yet."
            } else {
                "No runs match."
            };
            return view! { <p class="caption">{text}</p> }.into_any();
        }
        let cur = picked.get().or_else(|| list.first().map(|r| r.id));
        list.into_iter()
            .map(|r| {
                let id = r.id;
                let o = r.outcome();
                let device = device_label(&r.device);
                view! {
                    <li>
                        <button
                            type="button"
                            class="script-row run-row"
                            class:current=cur == Some(id) && !new_run.get()
                            on:click=move |_| {
                                picked.set(Some(id));
                                shown_host.set(0);
                                new_run.set(false);
                            }
                        >
                            <span class="script-name">
                                {r.title.clone()}
                                " "
                                <span class=format!("run-outcome {}", tone_class(o.tone()))>
                                    {o.label()}
                                </span>
                            </span>
                            <span class="caption">
                                {format!(
                                    "{} \u{b7} {} \u{b7} {} \u{b7} {}",
                                    when(r.started_ms),
                                    r.kind.label(),
                                    device,
                                    r.counts_text(),
                                )}
                            </span>
                        </button>
                    </li>
                }
            })
            .collect_view()
            .into_any()
    };
    let filters = move || {
        let (hosts, devices, kinds) = all.with(|a| choices(a));
        let f = filter.get();
        let opts = |list: Vec<(String, String)>, cur: Option<String>, any: &'static str| {
            let mut v = vec![(String::new(), any.to_string(), cur.is_none())];
            for (value, label) in list {
                let sel = cur.as_deref() == Some(value.as_str());
                v.push((value, label, sel));
            }
            v.into_iter()
                .map(|(value, label, sel)| {
                    view! { <option value=value selected=sel>{label}</option> }
                })
                .collect_view()
        };
        let host_opts = opts(
            hosts.into_iter().map(|h| (h.clone(), h)).collect(),
            f.host.clone(),
            "Any host",
        );
        let device_opts = opts(
            devices
                .into_iter()
                .map(|d| (d.clone(), device_label(&d)))
                .collect(),
            f.device.clone(),
            "Any device",
        );
        let kind_opts = opts(
            kinds
                .iter()
                .map(|k| (k.label().to_string(), k.label().to_string()))
                .collect(),
            f.kind.map(|k| k.label().to_string()),
            "Any kind",
        );
        let kinds2 = kinds.clone();
        view! {
            <div class="run-filters" id="run-filters">
                <select
                    id="run-filter-host"
                    aria-label="Host"
                    on:change=move |ev| {
                        let v = event_target_value(&ev);
                        filter.update(|f| f.host = (!v.is_empty()).then_some(v));
                    }
                >
                    {host_opts}
                </select>
                <select
                    id="run-filter-device"
                    aria-label="Device"
                    on:change=move |ev| {
                        let v = event_target_value(&ev);
                        filter.update(|f| f.device = (!v.is_empty()).then_some(v));
                    }
                >
                    {device_opts}
                </select>
                <select
                    id="run-filter-kind"
                    aria-label="Kind"
                    on:change=move |ev| {
                        let v = event_target_value(&ev);
                        let k = kinds2.iter().copied().find(|k| k.label() == v);
                        filter.update(|f| f.kind = k);
                    }
                >
                    {kind_opts}
                </select>
                <label class="check">
                    <input
                        type="checkbox"
                        id="run-filter-failed"
                        prop:checked=f.failed_only
                        on:change=move |_| filter.update(|f| f.failed_only = !f.failed_only)
                    />
                    "Failed only"
                </label>
            </div>
        }
    };
    let searching = {
        let more = more.clone();
        move || {
            let n = all.with(Vec::len);
            let m = more();
            filter.with(|f| searching_text(f, n, m))
        }
    };
    let clear_all = move |_| {
        let q = Ask::new(
            "Clear run history?",
            "Deletes the runs kept in this browser and the account\u{2019}s run history on the \
             server, for every device of the account. Scheduled runs stay.",
            "Clear",
            true,
        );
        ask_then(q, move || {
            clear_local(ctx);
            crate::run_book::clear(ctx);
            picked.set(None);
        });
    };
    let detail = move || {
        let Some(run) = current() else {
            return view! { <p class="muted">"Each run's hosts and their output show here."</p> }
                .into_any();
        };
        let id = run.id;
        let live = is_live(id);
        let shown = shown_host.get().min(run.targets.len().saturating_sub(1));
        let o = run.outcome();
        let took = run
            .ended_ms
            .map(|e| format!(" \u{b7} {}", duration_text(e - run.started_ms)))
            .unwrap_or_default();
        let detail_text = if run.detail.is_empty() {
            run.kind.label().to_string()
        } else {
            run.detail.clone()
        };
        let facts = format!(
            "{} \u{b7} {} \u{b7} {}{} \u{b7} {}",
            when(run.started_ms),
            device_label(&run.device),
            detail_text,
            took,
            run.counts_text()
        );
        let scheduled = run.kind == RunKind::Scheduled;
        let again = crate::again::plan_for(ctx, &run);
        let again_why = again.as_ref().and_then(|a| a.as_ref().err().cloned());
        let title = run.title.clone();
        let again_button = again.map(|a| {
            let ok = a.is_ok();
            let label = if scheduled {
                "Run now"
            } else {
                opnterm_web_core::core::run_book::again_label(&run, "Run again\u{2026}")
            };
            let tip = opnterm_web_core::core::run_book::again_tip(&run);
            let a = StoredValue::new(a.ok());
            let title = title.clone();
            view! {
                <button
                    type="button"
                    class="secondary"
                    id="run-again"
                    title=tip
                    prop:disabled=!ok
                    on:click=move |_| {
                        let Some(p) = a.get_value() else { return };
                        match p {
                            AgainPlan::Script { workspace, script, hosts } => {
                                ctx.workspace.set(Some(workspace));
                                PICKED.with(|p| p.set(Some(script)));
                                PICKED_HOSTS.with(|p| p.set(Some(hosts)));
                                new_run.set(true);
                            }
                            AgainPlan::SaveConfigs { workspace, hosts } => {
                                crate::save_config::ask(ctx, workspace, hosts);
                            }
                            AgainPlan::Snippet { workspace, snippet, hosts } => {
                                crate::again::snippet(ctx, workspace, snippet, hosts);
                            }
                            AgainPlan::Confirm { question, workspace, host, again } => {
                                crate::again::confirm(ctx, question, title.clone(), workspace, host, again);
                            }
                            AgainPlan::Schedule { schedule } => {
                                crate::again::run_schedule(ctx, schedule);
                            }
                        }
                    }
                >
                    {label}
                </button>
            }
        });
        let can_delete = !live && deletable(&run);
        let now = browser::unix_ms();
        let hosts = run
            .targets
            .iter()
            .enumerate()
            .map(|(i, t)| {
                let files = FILES.with(|f| f.borrow().get(&(id, i)).cloned());
                view! {
                    <li>
                        <button
                            type="button"
                            class="run-target"
                            class:current=i == shown
                            on:click=move |_| shown_host.set(i)
                        >
                            <span class=format!("run-dot {}", tone_class(t.state.tone()))></span>
                            <span class="run-target-name">{t.name.clone()}</span>
                            <span class="caption">{t.summary(now)}</span>
                        </button>
                        {files
                            .map(|fs| {
                                fs.into_iter()
                                    .map(|f| {
                                        let name = f.name.clone();
                                        view! {
                                            <button
                                                type="button"
                                                class="secondary small run-file"
                                                on:click=move |_| {
                                                    let _ = save_bytes(&f.name, f.text.as_bytes());
                                                }
                                            >
                                                {format!("Download {name}")}
                                            </button>
                                        }
                                    })
                                    .collect_view()
                            })}
                    </li>
                }
            })
            .collect_view();
        let log = run
            .targets
            .get(shown)
            .map(|t| {
                if !t.log.is_empty() {
                    t.log.clone()
                } else if scheduled {
                    "Its output is in the schedule\u{2019}s run list (Server page).".into()
                } else if t.state.over() {
                    "No output.".into()
                } else {
                    "Waiting for output\u{2026}".into()
                }
            })
            .unwrap_or_default();
        view! {
            <div class="script-head">
                <h2 id="run-title">{run.title.clone()}</h2>
                <span id="run-outcome" class=format!("run-outcome {}", tone_class(o.tone()))>
                    {o.label()}
                </span>
                {live
                    .then(|| {
                        view! {
                            <button type="button" class="danger" id="run-cancel" on:click=move |_| cancel(ctx, id)>
                                "Cancel"
                            </button>
                        }
                    })}
                {again_button}
                {can_delete
                    .then(|| {
                        view! {
                            <button
                                type="button"
                                class="secondary"
                                id="run-delete"
                                on:click=move |_| {
                                    delete(ctx, id);
                                    crate::run_book::delete(ctx, id);
                                    picked.set(None);
                                }
                            >
                                "Delete"
                            </button>
                        }
                    })}
            </div>
            {again_why.map(|w| view! { <p class="caption" id="run-again-why">{w}</p> })}
            <p class="caption" id="run-facts">{facts}</p>
            <ul class="run-targets" id="run-targets">{hosts}</ul>
            <pre class="run-log mono" id="run-log">{log}</pre>
        }
        .into_any()
    };
    view! {
        <div class="page-body scripts-page runs-page">
            <aside class="scripts-side">
                <crate::scripts::LibraryTabs />
                <h1>"Run history"</h1>
                <div class="actions">
                    <button type="button" id="run-new-button" on:click=move |_| new_run.set(true)>
                        "New run"
                    </button>
                    <button type="button" class="secondary" id="runs-clear" on:click=clear_all>
                        "Clear"
                    </button>
                </div>
                <input
                    type="search"
                    id="run-search"
                    placeholder="Search runs"
                    aria-label="Search runs"
                    prop:value=move || filter.with(|f| f.search.clone())
                    on:input=move |ev| {
                        let v = event_target_value(&ev);
                        filter.update(|f| f.search = v);
                    }
                />
                {filters}
                <p class="caption" id="run-searching">{searching}</p>
                <ul class="script-list" id="run-list">{rows}</ul>
                <Show when=more.clone()>
                    <button
                        type="button"
                        class="secondary"
                        id="runs-more"
                        prop:disabled=move || crate::run_book::loading().get()
                        on:click=move |_| crate::run_book::load_more(ctx)
                    >
                        "Load more"
                    </button>
                </Show>
            </aside>
            <section class="scripts-main">
                <Show when=move || new_run.get() fallback=detail>
                    <NewRun on_started=move |id| {
                        picked.set(Some(id));
                        shown_host.set(0);
                        new_run.set(false);
                        PICKED.with(|p| p.set(None));
                    } />
                </Show>
            </section>
        </div>
    }
}

/// A run's device as the list says it: this browser's runs say so.
fn device_label(device: &str) -> String {
    if device == crate::run_book::DEVICE {
        format!("{device} (this browser)")
    } else if device.is_empty() {
        "Unknown device".into()
    } else {
        device.to_string()
    }
}
