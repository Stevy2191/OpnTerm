# Host Metrics Page Implementation Plan

**Goal:** a per-host metrics page for server hosts. Each SSH host row in the
sidebar gets a metrics button, next to the terminal and files buttons, and the
Dashboard's row menu gets "Open metrics". It opens a Metrics tab for that host.
The tab shows these panels:

- live CPU, memory and disk panels, each scrollable with more detail
- network interfaces
- system information and uptime
- recent SSH logins
- graphs for the live view and for 1H / 6H / 24H / 7D

It works offline from the last values and recorded history.

**Layout reference:** the owner's Termix screenshot of 2026-12-02, drawn in
OpnTerm's own skins with skin tokens, not a copy of Termix's look.

## Owner decisions (2026-12-02)

1. **History:**
   - the desktop records it now, while the app runs and polls;
   - it is kept 7 days on this computer and thinned out with age;
   - gaps appear while the app was closed;
   - later, server-collected history fills the gaps, using the existing `newer()` merge rule per point.
2. **Refresh** every 5 s while a Metrics tab is visible. It reuses the
   collector's kept SSH connection (one login). The background Dashboard
   check stays at 60 s.
3. **Sections:**
   - CPU, memory and disk (filesystems plus physical disks);
   - network interfaces;
   - system information and uptime;
   - SSH login history.

## Global constraints (same as the Dashboard plan)

- **Read-only, never sudo.** Nothing is installed on the host. If a source is
  not readable, its section says so.
- **Background polling never prompts:** it uses `NeverPrompt` and parked hosts
  stay parked. A host with no metrics, such as a switch, opens a page that says
  why, with no figures.
- **Nothing private is logged.** No secrets and no command output are ever
  logged. Parsed figures may be shown and stored. Login records (user, from
  address, time) are shown, never logged. They are stored only as the latest
  list, never as history.
- **Stays on this device.** Metrics and history are never synced or sent to a
  server in this plan.
- **Nothing slow on the UI thread:** no SQLite reads in `render`, and history is
  loaded off the UI thread.
- **Fixed layout:** panels keep their size whatever the data, and missing
  values show "—".
- **Store migration:** take the next free `user_version` on main when you get
  there (today index 3 → user_version 4).

## Tasks

### Task 1: Detail probe, parser, history store (no UI)

- **`opnterm-metrics`:** a second read-only command, `DETAIL_COMMAND`, run only
  for an open Metrics tab. It is parsed section by section and never fails as a
  whole. Its sections:
  - **CPU:** the whole `/proc/stat` CPU block twice, 1 s apart, giving
    per-core % and the user/system/iowait/steal/irq split; `nproc`; the model
    from `/proc/cpuinfo`.
  - **Memory:** all of `/proc/meminfo`, for detail: available, cached,
    buffers, swap, committed, slab.
  - **Disks:**
    - filesystems from `df -P -k`, with type from `df -T` where supported;
    - physical disks from `/proc/diskstats`, read twice to get read/write B/s,
      busy % and average latency;
    - from `/sys/block/*`: model (`device/model`), rotational, size and removable.
  - **Network:** `/proc/net/dev` twice to get per-interface in/out B/s;
    addresses from `ip -o addr` (or `/sys/class/net/*/address`); up/down from
    `/sys/class/net/*/operstate`.
  - **System:**
    - hostname;
    - `/etc/os-release` PRETTY_NAME;
    - `uname -sr`;
    - uptime;
    - load;
    - virtualization from `systemd-detect-virt` if present;
    - Docker containers, as the Dashboard probe gets them.
  - **Logins:** `last -n 20 -w` (or `last -n 20`). This reads wtmp, which is
    usually world-readable. Parse user, from, time and still-logged-in. If
    unreadable, the section is empty with a reason.
- **Types and tests:** `HostDetail` (serde) holds all of the above. Tests use
  fixtures for Ubuntu, Debian, Fedora, Alpine/BusyBox, a container (no
  `/sys/block`) and garbage, which must never panic.
- **`opnterm-core` (store migration):**
  - Table `metrics_history(workspace, host, at, cpu, mem_used, mem_total,
    disk_used, disk_total, net_in, net_out, disk_read, disk_write,
    PRIMARY KEY(workspace, host, at))` holds the series the graphs need.
    Per-core values and per-device/per-interface series are only in the live
    view, not stored.
  - Table `host_detail_latest(workspace, host, detail TEXT)` holds the last
    full detail, so the page opens offline.
  - Downsampling keeps:
    - 5 s points for 1 h;
    - 1 min averages for 24 h;
    - 10 min averages for 7 days;
    - nothing older.

    It is done in one transaction per flush, and its rule is a pure function
    with tests.
  - Deleting a host or workspace deletes its rows.
- **Feeding the history:** the Dashboard collector's 60 s samples are recorded
  too, so history exists for every metrics host even without a Metrics tab open.

### Task 2: Metrics tab, button, live polling

- **Tab:** `TabKind::Metrics(HostId)`, one per host per window. Open it from:
  - the sidebar row's new metrics button, shown for SSH hosts whose metrics are
    not off;
  - the Dashboard row menu, "Open metrics";
  - the host row's right-click menu.
- **Polling:**
  - `CollectorRunner` gains a "watch detail" request. It runs `DETAIL_COMMAND`
    every 5 s on the kept connection, off the UI thread, and stops when no
    Metrics tab for that host is visible.
  - It respects lock: stop on lock, resume on unlock.
  - It respects parking: a parked host shows its reason and does not poll.
- **Layout:** a header with the name, `user@address`, status, last update or age
  and a refresh button. Below it, the panels:
  - **CPU:**
    - big %, cores, load 1/5/15;
    - a graph;
    - the user/sys/iowait/steal line;
    - per-core bars, with the panel scrolling;
  - **Memory:**
    - big %, used/total, free;
    - a graph;
    - cache and swap;
    - detail rows, with the panel scrolling;
  - **Disk:**
    - a filesystem picker defaulting to `/` or the fullest;
    - big %, used/total, available;
    - a graph;
    - physical devices with model, rotational, capacity, busy %, read and write
      throughput, latency, and small graphs, with the panel scrolling;
  - **Uptime:** big uptime;
  - **System information:** hostname, OS, kernel, uptime, CPU model,
    virtualization;
  - **Network interfaces:** name, address, up/down, ↓/↑ rates, and a graph per
    interface;
  - **SSH logins:** user, from and time, newest first.
- **Range picker:** each graph panel has LIVE / 1H / 6H / 24H / 7D. LIVE uses
  the in-memory 5 s ring, about 10 min. The others read `metrics_history` off
  the UI thread, with gaps drawn as gaps.
- **Look and fit:**
  - drawn with skin tokens and the existing `canvas` graph style;
  - every panel has a fixed height and scrolls inside;
  - narrow windows stack the panels.
- **Offline:** show the stored `host_detail_latest` with its age, and history
  from the store.
- **Docs:** a "Host metrics" section in `docs/FEATURES.md` and the design doc.
- **Smoke under Xvfb:**
  - the local sshd host shows live figures that change;
  - the ranges work;
  - a switch-like host (ForceCommand CLI) shows the reason;
  - lock stops polling;
  - an offline restart shows the stored detail with its age;
  - 50 open-and-close cycles leak nothing.

## Build steps (one green push each)

1. Task 1
2. Task 2, then review, fixes, release when the owner asks.
