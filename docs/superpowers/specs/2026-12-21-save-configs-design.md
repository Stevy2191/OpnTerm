<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Save switch configs: design

Feature request: #161. Status: approved for planning, **not built yet**.

## Why

Today, saving a switch's config means signing in, running `show running-config`, selecting
the output and pasting it into a text file. Sean keeps configs per site (for example
`Network > Switch Configs > ATS > Switches`). OpnTerm already signs in to the switches. It
should save the config to the right folder in one click.

OpnTerm is a **toolbox**, not a monitor: Sean's Sentinel does monitoring. So the first step
saves configs when you press the button. Schedules come later, with the server hub (#131),
for people who don't run a monitor.

## Goals (this step)

- **Save config** in a switch's ⋯ menu, and **Save configs** in a folder's menu (it saves
  every switch inside, subfolders included), on the **desktop app** and the **web page**.
- Supports **Cisco IOS** and **UniFi EdgeSwitch** (standalone firmware).
- A new folder and host setting, **Save configs to**: a backup destination plus a
  subfolder, such as "NAS" + `Switch Configs/ATS/Switches`. Like any other folder setting,
  it is passed down to the folder's hosts and subfolders, which can set their own. The host
  editor shows where the value comes from ("from folder ATS").
- Each save writes `<subfolder>/<file name>`. The file name format is part of the setting,
  `{host} {date}_{time}.cfg` by default, and can be changed (for example `{host}.cfg` for a
  git repository). If the config is the same as the newest copy, nothing is written
  ("Unchanged since …").
- The run shows in **Runs** like any other script run: progress, Cancel, each switch's
  result, history, Run again.

## Non-goals

- **UniFi switches managed by a UniFi controller.** Their config lives in the controller,
  which has its own backups. They are not offered.
- Junos, Aruba, MikroTik and the rest. Adding a make later is a few lines in its profile
  file (see "Profiles"), but nothing is added without a real device to check it against.
- The phone app (it can come later; Runs already exist there).
- Pushing a config back to a switch, and comparing two configs inside OpnTerm. The files
  are plain text: any diff tool or git works on them.

## Anti-goals

- **No monitoring:** no alerts on change, no Dashboard entries, nothing running in the
  background in this step.
- **The config never goes into the run's log or the run history.** Configs hold password
  hashes and SNMP communities. Only the file name and the result go in the log.
- **The enable password is never logged,** never shown to the script, and never sent
  anywhere except to the switch's password prompt.

## Approaches considered

1. **On top of Runs (picked by Sean).** Save config starts an ordinary run of a built-in
   device script on the chosen switches. Runs already give progress, Cancel, per-host
   results and history. Backup destinations already give SMB, SFTP and local folders, the
   "keep" setting and "only save when it changed". The later schedules become "run this on a
   schedule". Cost: the built-in script must keep working through Rhai changes. Tests cover
   that.
2. **A separate Save config feature** with its own window and save code. Slightly more
   polished, but it duplicates Runs and destinations, and schedules would be built twice.
3. **Copy the file over SCP.** Exact and fast, but Cisco needs `ip scp server enable`, and
   EdgeSwitch can't do it. It may come later as an extra for Cisco.

## How it works

### Profiles

The highlighting profiles (`crates/opnterm-highlight/profiles/*.toml`) already say how to
recognise a device and how to turn off paging. Two optional sections are added:

```toml
[enable]                      # getting from ">" to "#"
command = "enable"
password = '(?i)password:\s*$'

[config]                      # what prints the whole config
command = "show running-config"
drop = ['^! Last configuration change', '^ntp clock-period']   # lines that change on their own
```

- **Cisco IOS** (`cisco-ios.toml`): `[enable]` as above. `[config]` uses
  `show running-config`. It drops the volatile lines that would otherwise make every save
  look changed: `Building configuration...`, `Current configuration : N bytes`,
  `! Last configuration change at …`, `! NVRAM config last updated at …`,
  `! No configuration change since last restart` and `ntp clock-period …`.
- **UniFi EdgeSwitch** (new `edgeswitch.toml`):
  - recognised by its `(EdgeSwitch) >` style prompt (any text in the brackets that contains
    `EdgeSwitch`, then `>` or `#`);
  - paging is turned off with `terminal length 0`, and the pager prompt is
    `--More-- or (q)uit`;
  - `[enable]` as above;
  - `[config]` uses `show running-config` and drops `!System Up Time …` and
    `!Current SNTP Synchronized Time: …`;
  - highlighting rules for its ports (`0/1`), IPs, MACs and up/down words.

A profile with a `[config]` section is a make OpnTerm can save. The exact `drop` lines must
be checked against real output from Sean's switches before the release. **Sean runs that
check himself** (see the plan's last task).

### The save flow (per switch)

1. Sign in as for any run (the host's credential; trusted host keys only).
2. Wait for the prompt, recognise the profile, and turn paging off (all existing).
3. If the prompt ends in `>`, send the profile's enable command. If the switch asks for a
   password, type the host's **sudo password**, the one a host or folder can already keep
   ("Typed into sudo prompts"). If none is set, press Enter once, since the EdgeSwitch
   default is an empty enable password. If the prompt doesn't change to `#`, the switch
   fails with "The switch refused the enable password. Set it as the host's sudo password."
4. Send the config command, read the output until the prompt is back, and clean it:
   - drop the echoed command and the final prompt;
   - drop the profile's volatile lines;
   - use `\n` line endings, with one newline at the end.
5. Save through the destination, as below. The log gets one line, such as
   `Saved Switch Configs/ATS/Switches/core-sw-01 2026-12-21_10-40-38.cfg` or
   `Unchanged since core-sw-01 2026-12-14_09-02-11.cfg`.

A switch whose profile has no `[config]` section fails with "OpnTerm can't save the config of
this device yet (it saves Cisco IOS and UniFi EdgeSwitch)."

### Save configs to (the setting)

- Stored as `HostSettings.config_save: Inheritable<Option<ConfigSave>>`. `ConfigSave` is
  `{ destination: DestinationId, folder: String, name: String }`. The setting works with the inheritance
  that the credential and the device type already use.
- The subfolder is relative, uses `/` between folders, and may be empty. `..`, `{`, `}`, a
  leading `/` and empty parts are refused when the setting is saved.
- **File name** (`name`): the same variables as destination patterns: `{host}`, `{folder}`
  (the host's OpnTerm folders), `{date}`, `{time}`. The default is `{host} {date}_{time}.cfg`.
  It must contain `{host}`, so two switches never write the same file, and may not contain
  `/`, `..` or `{job}`/`{file}`. The editor shows an example under the field
  ("core-sw-01 2026-12-21_10-40-38.cfg"), like the destination editor does. Without
  `{date}` or `{time}` each save replaces the switch's one file, which suits a git
  repository; "only save when it changed" still skips identical configs.
- The file path inside the destination becomes the pattern `<folder>/<name>`.
  It always uses **only save when it changed**. The destination's own **Keeps** setting
  (every copy, last N, N days) applies, counted per switch.
- **Folder** destinations stay on the computer that made them (as today). When the setting
  points at one that isn't on this device, the save fails with "Save configs to uses <name>,
  which is on another computer. Choose a destination on this one."
- **Not set:** the menu item opens a message, "Choose where configs are saved first", with a
  button that opens the editor (the host's for Save config, the folder's for Save configs)
  at **Save configs to**.

### Which hosts

- **Save config** (one host) shows on SSH and Telnet hosts, unless the host's device type is
  set to a profile without `[config]`, such as Linux. A host set to Auto is tried, and fails
  with the sentence above if it turns out not to be a supported make.
- **Save configs** (a folder) takes the folder's hosts, subfolders included, whose device type
  resolves to Cisco IOS or UniFi EdgeSwitch. The confirm sheet says "Save the configs of N
  switches?" with "Hosts whose device type is Cisco IOS or UniFi EdgeSwitch. Set the device
  type on a folder to include its hosts." That way a folder that mixes servers and switches
  doesn't fill Runs with failures.
- Runs 4 switches at once, as Runs do by default.

### Desktop and web page

- **Desktop:** saves to Folder, SMB and SFTP destinations, as Runs already do.
- **Web page:** SFTP destinations are written through the server, as Runs already do. For
  SMB and Folder destinations, each config is offered as a download named
  by the file name format (its last part, without folders), as Runs already do for files. "Only save when it changed"
  can't apply to a download, so every config is offered.

## Later, with hub piece 4 (#131)

- Schedules ("every night at 2:00") on the server, for people without a monitor.
- The server writing to SMB itself, so the web page no longer falls back to downloads.
- NFS: mount the share into the server's container and add a **Folder on the server**
  destination.

## Left to the builder

- How the built-in script is stored, so Runs' **Run again** finds it (a fixed id is the
  obvious way).
- How `enable` fits the replay model of device scripts (see `opnterm-run/src/device.rs`),
  as long as the password stays out of the script, the log and the run history.
- The exact layout of the setting's row in the host and folder editors, following the
  credential row next to it.
