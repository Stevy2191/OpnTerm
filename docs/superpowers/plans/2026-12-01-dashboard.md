# Dashboard Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development (recommended) or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Goal:** OpnTerm opens on a Dashboard tab that shows, for the hosts in view, whether each is up, and its CPU, memory, disk, load, uptime and Docker container health, plus what needs attention and recent activity — working fully offline, with the numbers gathered by the app itself.

**Architecture:** A new GUI-free crate `opnterm-metrics` holds the probe (one POSIX shell command run over SSH), its parser, the status check, thresholds and the sample types; it is written so the server can reuse it unchanged later. The app runs a background collector (on the existing tokio Runtime) that reuses `opnterm-connect` to sign in with each host's saved credential — never prompting — and stores the latest sample per host on the device, so the Dashboard shows last known values offline and after a restart. The Dashboard is a new tab kind in `opnterm-ui`, opened at start instead of the local shell.

**Tech Stack:** Rust workspace; `opnterm-ssh` (russh `exec_output`), `opnterm-connect` (`open_client`, routes and jump hosts), `opnterm-core` (store, models), `opnterm-state` (pure logic), `opnterm-ui` (GPUI), `apps/opnterm-mac`. No new network or crypto crates.

**Spec:** this plan (owner requests of 2026-12-01: "the app starts on a dashboard … hosts status, CPU, MEM and Disk", "no matter where I am I see what the hosts are at", "the Mac app must work completely offline"). Layout reference: the owner's Termix screenshot — summary cards, Needs attention, Host status list with CPU/RAM/Disk and an Online badge, Recent activity — drawn in OpnTerm's own skins (not a copy of Termix's look). Design doc `docs/superpowers/specs/2026-11-29-opnterm-design.md` gets a short "Dashboard" section in the last task.

## How the metrics work (for the owner)

- **Up/down:** every 30 s the app opens a TCP connection to the host's port (22 for SSH, 3389 for RDP, …) and closes it. Open = up, with the time it took; refused or timed out twice in a row = down. Works for every host type, nothing to install, no login.
- **CPU, memory, disk, load, uptime, Docker:** every 60 s, for SSH hosts with "Collect metrics" on, the app signs in with the host's saved credential (exactly as a terminal would — same route, jump hosts and host key check), runs one short read-only command that prints `/proc` figures, `df` and `docker ps`, and signs out (the connection is kept open between polls while the app is unlocked, so it is one login, not one per minute). Nothing is installed on the host. Linux hosts get full metrics; other SSH systems and non-SSH hosts get up/down only.
- **Never prompts:** a host whose credential needs typing (password prompt, keyboard-interactive, unknown host key) shows "Needs sign-in once" instead of asking. Connect to it once from the app to fix that.
- **Offline / away:** the latest sample of every host is saved on the device. With no network, or away from the LAN, the Dashboard shows the last values with their age ("12 min ago"). The app keeps checking and updates as soon as a host is reachable (on the LAN, a VPN, or later the gateway/WireGuard).
- **Server side as well (later plan, not this one):** once an account has *Server access* on (owner-approved, per account), the server runs the same `opnterm-metrics` code 24/7 and keeps history. The app then shows, per host, **whichever sample is newer** — the server's (so away from home you still see current values) or its own (so offline it still works). This plan prepares for that: the sample type is serializable and carries its source and time, and the merge rule is implemented and tested now with the app as the only source.

## Owner decisions this plan assumes (confirm when approving)

1. **Start screen:** Settings → General → "On start, open": **Dashboard** (default) / Local shell / Nothing. The local shell stays one click (and ⌘T) away.
2. **Metrics on by default** for SSH hosts (setting "Collect metrics", inheritable per folder/host like other host settings; workspace default on). Turning it off for a folder stops all logins to those hosts.
3. **Intervals and parallel checks:** up/down every 30 s, metrics every 60 s. Up to **16 up/down checks** run at the same time (a plain connection test, no login) and up to **4 metrics checks** (SSH logins) at the same time; both numbers and both intervals are adjustable in Settings → Dashboard (up/down parallel 1–64, metrics parallel 1–16, up/down interval 10–300 s, metrics interval 30–600 s). Checks are spread over the interval (no burst at :00). If there are more hosts than fit in an interval, each host is simply checked a little less often; none is skipped. Polling stops while the workspace is locked.
4. **Thresholds for "Needs attention":** host down; CPU ≥ 90 % for 5 minutes; memory ≥ 90 %; any disk ≥ 90 % (≥ 95 % shows red); a Docker container `unhealthy`, `restarting` or `exited` with a non-zero code; "needs sign-in once"; host key changed. Thresholds are fixed in this version (configurable later).
5. **Recent activity:** the last 50 events on this device — connections opened/closed, file transfers, hosts that went down/up — from the existing local session log; device-local, never synced or uploaded.
6. **Scope:** the Dashboard follows the sidebar's account/workspace switcher (phase 3.2). Before 3.2 lands it shows all unlocked workspaces.

## Global Constraints

- Metrics and status never leave the device in this plan (no server endpoints, nothing synced). The probe is read-only and runs without `sudo`.
- Background polling never prompts, never trusts an unknown or changed host key, and never logs secrets or command output.
- GPUI thread never blocks: probes run on the tokio Runtime (`spawn_async`/`Runtime`), results come back as messages.
- New host setting `metrics: Inheritable<bool>` is **additive** (old records without it read as `Inherit`; serde default); `RECORD_FORMAT` is not bumped (3.2 builder clarification 5).
- New store table via a new client migration (the next `user_version` after 3.2's; coordinate the number at build time — if 3.2 has not landed, take 2 and 3.2 takes 3).
- Every file starts with `// SPDX-License-Identifier: GPL-3.0-or-later`. CLAUDE.md is binding (owner identity, no Claude trailers, the three checks before every push, push each green step, no releases).

## Review Focus

1. **A host that asks for a password or has a new host key** → shows "Needs sign-in once" / "Host key changed", never a dialog, never auto-trusts. (Task 3 `never_prompts`, `unknown_host_key_skipped`.)
2. **BusyBox / Alpine / old `df`, no `/proc/meminfo` MemAvailable, Docker installed but permission denied** → parser degrades field by field (missing figure shows "—"), never fails the whole sample. (Task 1 fixtures.)
3. **Laptop sleeps or goes offline for hours** → no burst of 100 stale polls on wake; values show their age; the first round after wake is spread out like any other. (Task 3 `wake_does_not_burst`.)
4. **100+ hosts** → at most 16 status checks and 4 metrics probes at once (or the Settings values), one kept connection per host, UI stays responsive, Dashboard list virtualised. (Task 3 `concurrency_caps_separate`, Task 5 large list.)
5. **Workspace locked mid-poll** → probes stop, kept connections close, nothing is written after lock. (Task 3 `lock_stops_polling`.)

---

## File Structure

| Path | Responsibility |
|---|---|
| `crates/opnterm-metrics/` (create) | `probe.rs` command text + parser, `status.rs` TCP check, `sample.rs` types + merge rule, `attention.rs` thresholds |
| `crates/opnterm-metrics/tests/fixtures/*.txt` | Real probe outputs (Ubuntu, Debian, RHEL, Alpine/BusyBox, Proxmox, Docker variants) |
| `crates/opnterm-core/src/model.rs` (modify) | `HostSettings.metrics` |
| `crates/opnterm-core/src/metrics_store.rs` (create) | Device-local latest samples + activity log table |
| `crates/opnterm-state/src/collector.rs` (create) | Pure scheduler: who to poll when, concurrency, backoff, wake |
| `crates/opnterm-ui/src/collector_runner.rs` (create) | Runs probes on the Runtime via `opnterm-connect`, feeds results back |
| `crates/opnterm-ui/src/dashboard.rs` (create) | The Dashboard tab |
| `crates/opnterm-ui/src/settings.rs`, `host_editor.rs` (modify) | "On start, open", "Collect metrics" |
| `apps/opnterm-mac/src/app.rs`, `menus.rs` (modify, small) | Open Dashboard at start; View → Dashboard (⌘0) |

---

### Task 1: `opnterm-metrics` — probe and parser

**Files:**
- Create: `crates/opnterm-metrics/Cargo.toml`, `src/lib.rs`, `src/probe.rs`, `src/sample.rs`
- Test: `crates/opnterm-metrics/tests/parse.rs`, fixtures

**Interfaces:**
- Produces:
  - `pub const PROBE_COMMAND: &str` — exactly this POSIX sh (one `exec`, read-only, no sudo, ≤ 2 s):
    ```sh
    LC_ALL=C; export LC_ALL
    echo '@@os'; uname -sr
    echo '@@uptime'; cat /proc/uptime 2>/dev/null
    echo '@@load'; cat /proc/loadavg 2>/dev/null
    echo '@@cpu'; head -n1 /proc/stat 2>/dev/null; sleep 1; head -n1 /proc/stat 2>/dev/null
    echo '@@mem'; grep -E '^(MemTotal|MemAvailable|MemFree|Buffers|Cached|SwapTotal|SwapFree):' /proc/meminfo 2>/dev/null
    echo '@@df'; df -P -k 2>/dev/null
    echo '@@docker'; if command -v docker >/dev/null 2>&1; then docker ps -a --format '{{.Names}}|{{.Status}}' 2>&1 | head -n 300; else echo 'absent'; fi
    echo '@@end'
    ```
  - `pub fn parse_probe(output: &str) -> ProbeResult` — never fails; each section is optional.
  - `struct ProbeResult { os: Option<String>, uptime_secs: Option<u64>, load: Option<[f32; 3]>, cpu_percent: Option<f32>, mem: Option<Mem>, disks: Vec<Disk>, docker: DockerState }`
  - `struct Mem { total_kib: u64, used_kib: u64 /* total − MemAvailable, or total − free − buffers − cached when MemAvailable is missing */, swap_total_kib: u64, swap_used_kib: u64 }`
  - `struct Disk { mount: String, total_kib: u64, used_kib: u64 }` — skip filesystems `tmpfs devtmpfs overlay squashfs proc sysfs cgroup* efivarfs` and mounts under `/snap/`, `/run/`, `/sys/`, `/proc/`, `/dev/`; keep `/`, `/boot`, `/home`, `/var`, `/mnt/*`, `/srv/*` etc.
  - `enum DockerState { Absent, NoPermission, Containers(Vec<Container>) }`; `struct Container { name: String, state: ContainerState }`; `enum ContainerState { Running, Healthy, Unhealthy, Restarting, Exited(i32), Paused, Other }` parsed from the `Status` text (`Up 3 hours (healthy)`, `Up 2 days (unhealthy)`, `Restarting (1) 5 seconds ago`, `Exited (137) 2 hours ago`, `Up 5 minutes (Paused)`).
  - `struct HostSample { host: HostId, at_ms: i64, source: SampleSource /* App | Server */, status: HostStatus, rtt_ms: Option<u32>, probe: Option<ProbeResult> }` (serde) and `enum HostStatus { Up, Down, NeedsSignIn, HostKeyChanged, NotSupported, Unknown }`.
  - `pub fn newer(a: &HostSample, b: &HostSample) -> &HostSample` — larger `at_ms` wins; tie → `App` (the merge rule the server-side plan will use).
- [ ] **Step 1: Write failing tests** with fixtures captured from real systems: `ubuntu_full`, `debian_no_docker`, `rhel_docker_permission_denied` (`NoPermission`), `alpine_busybox_df` (BusyBox column layout), `proxmox_many_mounts` (filters ZFS/bind mounts sensibly, keeps `rpool` datasets as disks), `old_kernel_no_memavailable`, `macos_no_proc` (os `Darwin`, only `df`), `docker_statuses_all_kinds`, `truncated_output` (missing `@@end` → what parsed so far), `cpu_percent_from_two_lines` (exact value from two fixed `/proc/stat` lines), `newer_prefers_later_then_app`.
- [ ] **Step 2: Run** `cargo test -p opnterm-metrics` → FAIL.
- [ ] **Step 3: Implement.** Pure string parsing, no regex crate needed.
- [ ] **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(metrics): host probe and parser`.

### Task 2: Status check, thresholds, setting, device store

**Files:**
- Create: `crates/opnterm-metrics/src/status.rs`, `src/attention.rs`, `crates/opnterm-core/src/metrics_store.rs`
- Modify: `crates/opnterm-core/src/model.rs` (`HostSettings.metrics: Inheritable<bool>`, `#[serde(default)]`), `crates/opnterm-core/src/inherit.rs` (resolve it like the other inheritable settings; workspace default `Value(true)`), `crates/opnterm-core/src/store.rs` (migration)
- Test: `crates/opnterm-metrics/tests/status.rs`, `tests/attention.rs`, `crates/opnterm-core/tests/metrics_store.rs`

**Interfaces:**
- Produces:
  - `pub async fn tcp_check(addr: &str, port: u16, timeout: Duration) -> Result<Duration, CheckError>` (tokio `TcpStream::connect` + timeout 3 s; resolves names; IPv4/IPv6).
  - `pub fn attention(sample: &HostSample, history: &[HostSample], now_ms: i64) -> Vec<Attention>`; `enum Attention { Down, CpuHigh, MemHigh, DiskHigh { mount: String, percent: u8, critical: bool }, Container { name: String, state: ContainerState }, NeedsSignIn, HostKeyChanged }` with the thresholds of owner decision 4 (CPU high only when every sample of the last 5 minutes is ≥ 90 %; down only after 2 failed checks in a row).
  - Migration: `CREATE TABLE host_metrics(workspace BLOB NOT NULL, host BLOB NOT NULL, sample TEXT NOT NULL /* HostSample JSON */, PRIMARY KEY(workspace, host)); CREATE TABLE activity(id INTEGER PRIMARY KEY, workspace BLOB, host BLOB, at INTEGER NOT NULL, kind TEXT NOT NULL, detail TEXT);` — device-local (never in sync, snapshot or export). Samples hold numbers, mount and container names only; no addresses, names or secrets.
  - `Store::save_sample(ws, &HostSample)`, `samples(ws) -> Vec<HostSample>`, `delete_samples_for_host(ws, host)` (called when a host is deleted), `log_activity(ws, host, kind, detail)`, `recent_activity(limit) -> Vec<Activity>` (keeps the newest 500).
- [ ] **Step 1: Write failing tests:** `tcp_check_up_and_down` (local listener / closed port), `tcp_check_times_out`, `attention_thresholds` (each rule incl. 89 % vs 90 %, 95 % critical, CPU needs 5 minutes), `down_needs_two_failures`, `metrics_setting_inherits` (folder off → host off; old JSON without the field reads Inherit → on), `samples_survive_reopen`, `samples_never_in_snapshot_or_export`, `activity_keeps_newest_500`.
- [ ] **Step 2: Run** `cargo test -p opnterm-metrics -p opnterm-core` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(metrics): status checks, thresholds and device-local samples`.

### Task 3: The collector

**Files:**
- Create: `crates/opnterm-state/src/collector.rs` (pure), `crates/opnterm-ui/src/collector_runner.rs`
- Modify: `crates/opnterm-connect/src/lib.rs` (a `NeverPrompt` `CredentialPrompter` that answers every prompt with "cancel" and refuses new host keys; small), `apps/opnterm-mac/src/app.rs` (start/stop with unlock/lock; small)
- Test: `crates/opnterm-state/tests/collector.rs`, `crates/opnterm-connect/tests/never_prompt.rs`

**Interfaces:**
- Consumes: Task 1–2 APIs; `opnterm_connect::open_client(target, prompter) -> (SshClient, Option<KnownHostEntry>)`; `SshClient::exec_output(cmd) -> ExecOutput`.
- Produces:
  - Pure `struct Collector` with `fn due(&mut self, now_ms) -> Vec<Job>` (`Job::Status(host)` / `Job::Metrics(host)`), `fn done(&mut self, job, Result<HostSample, ProbeError>, now_ms)`, `fn set_hosts(&mut self, hosts: Vec<Polled>)` (host id, address, port, protocol, metrics on/off), `fn pause()`/`resume(now_ms)`, `fn set_limits(&mut self, l: Limits)` with `struct Limits { status_interval_s: u32 /* 10..=300, default 30 */, metrics_interval_s: u32 /* 30..=600, default 60 */, status_parallel: u8 /* 1..=64, default 16 */, metrics_parallel: u8 /* 1..=16, default 4 */ }` (values outside the range are clamped). Rules: intervals from `Limits`; jobs spread by a per-host offset (`hash(host id) % interval`); at most `status_parallel` (default 16) status jobs and `metrics_parallel` (default 4) metrics jobs in flight, counted separately; a host's metrics job never overlaps its previous one; after a failure back off 60 s → 5 min (cap) for that host; on `resume` after more than one interval asleep, every host is rescheduled across the next interval (no burst).
  - `collector_runner`: keeps one `SshClient` per host while unlocked (reconnect on error), runs `PROBE_COMMAND` with a 10 s timeout, maps `ConnectError` to `HostStatus` (auth needs input → `NeedsSignIn`, host key mismatch → `HostKeyChanged`, non-SSH → status only), saves the sample, logs up/down transitions to `activity`, notifies the Dashboard. Closes every connection on lock.
- [ ] **Step 1: Write failing tests:** `schedules_status_30s_metrics_60s`, `spread_over_interval`, `concurrency_caps_separate` (17 status jobs due → 16 run; 5 metrics jobs due → 4 run, independently), `limits_clamped`, `more_hosts_than_fit_are_all_checked` (300 hosts, every host checked within 3 intervals), `no_overlap_per_host`, `backoff_and_reset`, `wake_does_not_burst`, `metrics_off_means_status_only`, `lock_stops_polling` (pause → `due` empty), `never_prompts` (prompter returns cancel for password and keyboard-interactive; result `NeedsSignIn`), `unknown_host_key_skipped` (no known-hosts entry written).
- [ ] **Step 2: Run** `cargo test -p opnterm-state --test collector`, `cargo test -p opnterm-connect --test never_prompt` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** → PASS; plus a manual check against a local `sshd` in the xvfb smoke (Task 5).
- [ ] **Step 5: Commit** `feat: collect host status and metrics in the background`.

### Task 4: Dashboard view-model

**Files:**
- Create: `crates/opnterm-state/src/dashboard.rs`
- Test: `crates/opnterm-state/tests/dashboard.rs`

**Interfaces:**
- Produces:
  - `struct DashboardModel { summary: Summary, attention: Vec<AttentionRow>, hosts: Vec<HostRow>, activity: Vec<ActivityRow> }` built by `fn build(scope: &Scope, hosts: &[HostView], samples: &[HostSample], activity: &[Activity], now_ms: i64, sort: HostSort) -> DashboardModel`.
  - `Summary { online: usize, total: usize, attention: usize, sync: Vec<(String, SyncBadge)> /* empty before 3.2 */ }`.
  - `HostRow { host: HostId, name, address, status: HostStatus, cpu: Option<f32>, mem: Option<(u64,u64)>, disk_worst: Option<(String, u8)>, docker: Option<(usize, usize) /* healthy, total */>, uptime, load, age: Option<Duration> /* None when fresh (< 2 intervals) */ }`.
  - `enum HostSort { Default /* sidebar order */, Name, Status, Cpu, Memory, Disk }`; down hosts first within `Status`.
  - Scaling to many hosts: `enum Grouping { Folder /* default */, Workspace, None }`; `struct Filter { text: String /* matches name or address, case-insensitive */, attention_only: bool }`; `build` returns `groups: Vec<HostGroup>` with `HostGroup { title, online, total, attention, collapsed, rows: Vec<HostRow> }` (folder groups follow sidebar order, nested folders flattened as "Parent / Child"; collapsed state remembered per device). Summary cards always count every host in scope, not just the filtered ones.
  - Text helpers: `fn age_text(Duration) -> String` ("just now", "3 min ago", "2 h ago", "yesterday"), `fn bytes_text(kib) -> String` (GiB/TiB, one decimal).
- [ ] **Step 1: Write failing tests:** `counts_online_of_total`, `scope_filters`, `sort_orders`, `stale_values_show_age`, `attention_rows_sorted_critical_first`, `groups_by_folder_with_counts`, `filter_by_text_and_attention`, `summary_ignores_filter`, `five_hundred_hosts_build_under_10ms` (release build), `no_samples_shows_unknown`, `age_and_bytes_text`.
- [ ] **Step 2: Run** `cargo test -p opnterm-state --test dashboard` → FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** → PASS.
- [ ] **Step 5: Commit** `feat(state): dashboard model`.

### Task 5: Dashboard tab, start screen, settings

**Files:**
- Create: `crates/opnterm-ui/src/dashboard.rs`
- Modify: `crates/opnterm-ui/src/panes.rs`/`tabs.rs` (new tab kind `Dashboard`, one per window, not closable-by-accident: ⌘W closes it like any tab, ⌘0 reopens), `crates/opnterm-ui/src/settings.rs` ("On start, open"; a Dashboard section with the two intervals and the two parallel limits, stored in AppSettings, applied live via `Collector::set_limits`), `crates/opnterm-ui/src/host_editor.rs` ("Collect metrics" in Advanced, inheritable), `apps/opnterm-mac/src/app.rs`, `apps/opnterm-mac/src/menus.rs` (View → Dashboard ⌘0), design doc (short "Dashboard" section)
- Test: GPUI-free logic is in Task 4; here an xvfb smoke and screenshots.

**Interfaces:**
- Consumes: Task 4 model; Task 3 notifications.
- Layout (top to bottom, skin colours and fonts, works at narrow widths):
  - Header: "Dashboard", today's date, scope name.
  - Summary cards: **Hosts online** `14 / 14`; **Needs attention** count (red when > 0); **Sync** per account (after 3.2); **Last update** age.
  - Two columns: **Needs attention** (icon, host, text e.g. "Disk / 93 %", "container nginx unhealthy"; click → selects the host row) and **Recent activity** (time, text).
  - **Host status** list: status dot, name, address, CPU bar + %, Memory bar + "3.1 / 8 GiB", Disk (worst mount) bar + %, Docker "17/18 healthy", uptime, an age chip when stale; sort menu (Task 4 sorts); virtualised for large lists. Double-click → open a terminal; context menu: Open terminal, Open files, Turn metrics off for this host, Copy address.
  - Fixed columns: every row uses the same column widths (status dot, name, address, CPU, Memory, Disk, Docker, uptime, status badge), set by the list, not by each row's content. A host without a value (down, status only, metrics off) shows an empty bar track and "—" in that column, so CPU/RAM/Disk stay lined up whatever a row's status; the status badge has a fixed-width column at the end; long names and addresses are truncated with an ellipsis (full text in a tooltip).
  - Many hosts: the list scrolls inside its own panel (cards and Needs attention stay put), folder groups have sticky headers ("Docker Machines · 9/10 online · 1 needs attention", click to collapse), a filter box (⌘F while the Dashboard is focused), chips for All / Needs attention, Group by and Sort menus, and a Compact density (one-line rows, about twice as many on screen) remembered per device. Only visible rows are drawn (GPUI `uniform_list`), checked with 500 fake hosts in the smoke.
  - Empty states: no hosts ("Add a host to see it here"); all metrics off.
- [ ] **Step 1:** Build the tab and settings; `cargo build -p opnterm-mac`, clippy.
- [ ] **Step 2: xvfb smoke** (as in phase 3.1): a local `sshd` in the session (key auth) and two fake hosts (one closed port, one password-only): app starts on the Dashboard; the sshd host shows CPU/RAM/Disk within ~60 s; the closed port shows Down after two checks; the password host shows "Needs sign-in once" with no dialog; lock → polling stops; restart offline (no network namespace) → last values with ages; "On start, open: Local shell" restores the old behaviour. Screenshots to the scratchpad.
- [ ] **Step 3:** The three cargo checks.
- [ ] **Step 4: Commit** `feat(ui): dashboard` and push.

---

## Later (separate plan, after 3.2 and per-account Server access)

Server-side monitoring: the server (with Server access on for an account) runs `opnterm-metrics` 24/7 through its own SSH client with that account's decrypted credentials, keeps 30 days of history, raises the same `attention` rules as alerts (email/push), and serves `GET /v1/metrics` for the account. The app merges with `newer()` per host, so away from home it shows the server's current values and offline its own last ones. Nothing in this plan needs to change for that.

## Build steps (one green push each)

1. Task 1. 2. Task 2. 3. Task 3. 4. Task 4 + Task 5.
