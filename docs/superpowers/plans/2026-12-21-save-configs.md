<!-- SPDX-License-Identifier: GPL-3.0-or-later -->

# Save Switch Configs Implementation Plan

> **For agentic workers:** REQUIRED SUB-SKILL: Use superpowers:subagent-driven-development or superpowers:executing-plans to implement this plan task-by-task. Steps use checkbox (`- [ ]`) syntax for tracking.

**Status:** written, **not started**. Sean decides when it is built (feature request #161).

**Goal:** One click saves a Cisco IOS or UniFi EdgeSwitch config into the folder the host's OpnTerm folder points at, on the desktop app and the web page.

**Architecture:** Device profiles learn how to enable and which command prints the config. Device scripts get two built-in functions, `enable()` and `config()`. A built-in script uses them in an ordinary run. A new inherited setting, **Save configs to** (destination + subfolder), becomes a per-host destination for that run, with the pattern `<folder>/<file name format>` (default `{host} {date}_{time}.cfg`) and "only save when it changed".

**Tech Stack:** Rust, Rhai (device scripts), GPUI (desktop), Leptos/wasm (web), Chromium specs in `tests/web`.

**Spec:** `docs/superpowers/specs/2026-12-21-save-configs-design.md`

## Global Constraints

- Follow `CLAUDE.md`: commit on `main` as Stevy2191, conventional messages, no Claude trailers, `// SPDX-License-Identifier: GPL-3.0-or-later` on every new file.
- Before each push: `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings`, `cargo test --workspace`. Web changes also: `cargo clippy -p opnterm-web-core -p opnterm-web --target wasm32-unknown-unknown -- -D warnings`.
- No new dependencies.
- **The config text never goes into a log line, the run history or a test snapshot of the log.** Log lines carry the file name and result only.
- **The enable password is never logged, never visible to the script, and never in `DeviceStep::Log`.** It is sent only in answer to the profile's `[enable] password` prompt.
- Tests use the fake switch in `crates/opnterm-run/tests/device.rs`, with made-up names (`core-sw-01`, `edge-sw-02`). No real addresses, names or configs from Sean's networks.
- User-facing words are the ones quoted in the spec.
- No release. Sean decides that.

## Review Focus

1. **A config that hasn't changed must save nothing**, even when the switch's uptime or clock lines moved. (Tasks 1, 2)
2. **A subfolder with `..`, braces or a leading `/`** must be refused before it reaches the destination's pattern. (Task 4)
3. **A wrong or missing enable password** fails the host with the spec's sentence, and the password never shows in the log. (Task 3)
4. **A host set to Auto that turns out to be Linux** fails with "OpnTerm can't save the config of this device yet…", and no file is written. (Task 3)
5. **A file name format without `{host}`** must be refused, or every switch in the folder overwrites the same file. (Task 4)
6. **A setting that points at a Folder destination made on another computer** fails with the spec's sentence instead of writing somewhere else. (Task 6)

---

### Task 1: Profiles learn enable and config

**Files:**
- Modify: `crates/opnterm-highlight/src/lib.rs` (`Profile`, `parse_profile`)
- Modify: `crates/opnterm-highlight/profiles/cisco-ios.toml`
- Create: `crates/opnterm-highlight/profiles/edgeswitch.toml`
- Modify: `crates/opnterm-highlight/src/builtin.rs` (add it to the list)
- Test: `crates/opnterm-highlight/tests/profile.rs`

**Interfaces:**
- Produces: `pub struct Enable { pub command: String, pub password_pattern: String }`, `pub struct ConfigCommand { pub command: String, pub drop: Vec<String> }`, and the fields `Profile.enable: Option<Enable>`, `Profile.config: Option<ConfigCommand>`. TOML keys: `[enable] command, password` and `[config] command, drop`. The `drop` entries are regexes, checked at parse time like the detect patterns.

- [ ] **Step 1: Write the failing tests**
  - `cisco_ios_has_enable_and_config`: the built-in `cisco-ios` profile has `enable.command == "enable"` and `config.command == "show running-config"`, and its `drop` matches `! Last configuration change at 10:40:38 UTC Mon Dec 21 2026` and `ntp clock-period 17179870`.
  - `edgeswitch_is_recognised`: the built-in `edgeswitch` profile detects `(EdgeSwitch) >` and `(UBNT EdgeSwitch) #`, and does not detect `core-sw-01#`. `cisco-ios` does not detect `(EdgeSwitch) >`.
  - `edgeswitch_paging_and_drop`: `paging.off_command == Some("terminal length 0")`, the more pattern matches `--More-- or (q)uit`, and `drop` matches `!System Up Time "5 days 3 hrs 2 mins 10 secs"` and `!Current SNTP Synchronized Time: Dec 21 10:40:38 2026 UTC`.
  - `bad_drop_regex_is_refused`: `parse_profile` with `drop = ['(']` returns an error.
  - `linux_has_no_config`: `linux.config.is_none()`.
- [ ] **Step 2: Run** `cargo test -p opnterm-highlight --test profile`. Expected: FAIL (no such fields).
- [ ] **Step 3: Implement** the fields, the parsing (with limits like `MAX_PAGING_COMMAND` for commands; at most 32 `drop` entries) and the two TOML files, with the values in the spec's "Profiles" section. The Cisco `drop` list: `^Building configuration\.\.\.`, `^Current configuration : \d+ bytes`, `^! Last configuration change`, `^! NVRAM config last updated`, `^! No configuration change since`, `^ntp clock-period`.
- [ ] **Step 4: Run** the tests again. Expected: PASS.
- [ ] **Step 5: Commit** `feat(highlight): enable and config commands in device profiles, UniFi EdgeSwitch profile`

### Task 2: Cleaning a config

**Files:**
- Create: `crates/opnterm-highlight/src/config.rs` (and `pub mod config;`)
- Test: `crates/opnterm-highlight/tests/config.rs`

**Interfaces:**
- Produces: `pub fn clean(config: &ConfigCommand, output: &str) -> String`. Input: the output of the config command as the capture returns it (without the echo and the prompt). Output: lines matching any `drop` regex removed, `\r\n` and lone `\r` turned into `\n`, trailing spaces trimmed on each line, and leading and trailing blank lines removed. It ends with exactly one `\n`, or is empty.

- [ ] **Step 1: Write the failing tests**
  - `two_cisco_saves_minutes_apart_are_equal`: two made-up Cisco outputs that differ only in `Current configuration : 1234 bytes` vs `: 1240 bytes`, the `! Last configuration change…` time and `ntp clock-period`. `clean` gives the same string for both, and it contains `hostname core-sw-01`.
  - `edgeswitch_uptime_is_dropped`: outputs that differ only in `!System Up Time` and `!Current SNTP Synchronized Time` clean to the same string.
  - `line_endings_and_trailing_space`: `"a \r\nb\r\n\r\n"` cleans to `"a\nb\n"`.
  - `a_real_change_still_shows`: changing `description uplink` to `description uplink-2` gives a different result.
- [ ] **Step 2: Run** `cargo test -p opnterm-highlight --test config`. Expected: FAIL.
- [ ] **Step 3: Implement `clean`.**
- [ ] **Step 4: Run** the tests. Expected: PASS.
- [ ] **Step 5: Commit** `feat(highlight): clean a device config so unchanged configs compare equal`

### Task 3: `enable()` and `config()` in device scripts, and the built-in script

**Files:**
- Modify: `crates/opnterm-run/src/device.rs`
- Create: `crates/opnterm-run/src/builtin.rs` (and `pub mod builtin;`)
- Modify: `crates/opnterm-connect/src/script.rs` and `crates/opnterm-web-core/src/script.rs` (pass the enable password through)
- Test: `crates/opnterm-run/tests/device.rs` (extend the fake switch: a `>` mode, `enable` with an optional password, an EdgeSwitch-style prompt)

**Interfaces:**
- Consumes: `Profile.enable`, `Profile.config` (Task 1), `opnterm_highlight::config::clean` (Task 2).
- Produces:
  - `DeviceRun::new(script, values, host, profiles, enable_password: Option<Secret>, now_ms)`. The new parameter goes before `now_ms`, and both callers are updated.
  - Rhai `enable()`: does nothing when the prompt ends in `#`. Otherwise it sends the profile's enable command. On the password prompt it types `enable_password`, or an empty line if there is none. It throws `"The switch refused the enable password. Set it as the host's sudo password."` if the prompt doesn't end in `#` afterwards.
  - Rhai `config()`: sends the profile's config command and returns `clean(..)` of the output. If the profile has no `[config]`, it throws `"OpnTerm can't save the config of this device yet (it saves Cisco IOS and UniFi EdgeSwitch)."`.
  - `opnterm_run::builtin::SAVE_CONFIG_ID: ScriptId` (a fixed UUID) and `pub fn save_config_script(workspace: WorkspaceId) -> Script`. The script is a Rhai script named "Save config", with the body `enable(); write_file(host.name + ".cfg", config());`. It never prints the config.

- [ ] **Step 1: Write the failing tests** (fake switch):
  - `save_config_from_user_mode`: the switch starts at `core-sw-01>`, enable has the password `s3cret`, and the run is given `Some("s3cret")`. Result: `Done` with one file `core-sw-01.cfg` whose text is the cleaned config. The switch saw `enable`, then `terminal length 0`, then `show running-config`. No `DeviceStep::Log` contains `s3cret` or `hostname core-sw-01`.
  - `wrong_enable_password_fails`: the switch refuses. Result: `Failed("The switch refused the enable password. Set it as the host's sudo password.")`, and no log contains the password.
  - `empty_enable_password_for_edgeswitch`: the prompt is `(EdgeSwitch) >`, the switch accepts an empty password, and the run is given `None`. Result: `Done` with the file.
  - `linux_host_fails_without_a_file`: the fake answers with a `user@server:~$` prompt. Result: `Failed` with the "can't save the config" sentence, and `Done` is never returned.
  - `already_enabled_skips_enable`: the prompt is `core-sw-01#`. `enable` is never sent.
- [ ] **Step 2: Run** `cargo test -p opnterm-run --test device`. Expected: FAIL.
- [ ] **Step 3: Implement.** In the replay model, `enable()` is an answer like `send` (a recorded result, not the password). The password is held in `DeviceRun` and written only into `DeviceStep::Send` in answer to the prompt.
- [ ] **Step 4: Run** `cargo test -p opnterm-run -p opnterm-connect -p opnterm-web-core`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(run): enable() and config() for device scripts, built-in Save config script`

### Task 4: The Save configs to setting

**Files:**
- Modify: `crates/opnterm-core/src/model.rs` (`HostSettings`, `HostSettingsRecord`, `app_defaults`)
- Modify: `crates/opnterm-core/src/inherit.rs` (`EffectiveSettings.config_save`)
- Modify: `crates/opnterm-core/src/destinations.rs`
- Test: `crates/opnterm-core/tests/config_save.rs`

**Interfaces:**
- Produces:
  - `pub struct ConfigSave { pub destination: DestinationId, pub folder: String, #[serde(default = "default_config_name")] pub name: String }` (serde, in `model.rs`), with `pub const DEFAULT_CONFIG_NAME: &str = "{host} {date}_{time}.cfg"`.
  - `HostSettings.config_save: Inheritable<Option<ConfigSave>>`, with `#[serde(default)]` so older files load, and the app default `Value(None)`.
  - `EffectiveSettings.config_save: Sourced<Option<ConfigSave>>`.
  - `destinations::check_config_folder(folder: &str) -> Result<String, String>`: trims, turns `\` into `/`, and returns the cleaned folder. It refuses `..`, `{`, `}`, a leading `/`, empty parts and more than `MAX_FIELD` characters, with "Give a folder inside the destination, like Switch Configs/ATS."
  - `destinations::check_config_name(name: &str) -> Result<String, String>`: trims; refuses an empty name, `/`, `\`, `..`, `{job}`, `{file}`, unknown variables (through `expand` with `sample_vars()`) and a name without `{host}`, with "The file name needs {host}, so each switch gets its own file." for the last.
  - `destinations::config_destination(d: &Destination, save: &ConfigSave) -> Result<Destination, String>`: a copy of `d` with `pattern = "<folder>/<name>"` (no leading `/` when the folder is empty) and `only_changed = true`, keeping `keep`.

- [ ] **Step 1: Write the failing tests**
  - `folder_setting_is_inherited`: Network sets `NAS`/`Switch Configs`, and ATS inside it sets `NAS`/`Switch Configs/ATS/Switches`. A host in ATS resolves to the ATS value with `Source::Folder(ats)`. A host directly in Network gets Network's value.
  - `old_files_load_without_it`: a host-settings JSON without `config_save` deserialises to `Inherit`.
  - `bad_folders_are_refused`: `../x`, `/abs`, `a//b`, `a/{host}` and `a/..` all give `Err`. `Switch Configs\ATS` gives `Ok("Switch Configs/ATS")`.
  - `config_names`: `{host}.cfg` and `{folder}-{host} {date}.txt` are `Ok`; `{date}.cfg`, `a/{host}.cfg`, `{file}-{host}` and `{nope}-{host}` are `Err`. A `ConfigSave` JSON without `name` loads with `DEFAULT_CONFIG_NAME`.
  - `fixed_name_replaces`: with the name `{host}.cfg`, two different configs saved in a row through a folder destination in a temp dir leave one file `core-sw-01.cfg` holding the second config (with `Keep::All`, the save overwrites since the name is the same).
  - `config_destination_pattern`: with the folder `Switch Configs/ATS` and the default name, the `NameVars` host `core-sw-01`, the date `2026-12-21` and the time `10-40-38`, the expanded path is `Switch Configs/ATS/core-sw-01 2026-12-21_10-40-38.cfg`. `only_changed` is true, and `keep` is unchanged.
  - `copies_are_per_switch`: `Copies::of` for `core-sw-01` matches `core-sw-01 2026-12-14_09-02-11.cfg` and not `core-sw-02 2026-12-14_09-02-11.cfg`.
- [ ] **Step 2: Run** `cargo test -p opnterm-core --test config_save`. Expected: FAIL.
- [ ] **Step 3: Implement.** Also export and import it like the other settings (`export.rs`: the setting holds no secret, so it stays in plain exports).
- [ ] **Step 4: Run** `cargo test -p opnterm-core`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): Save configs to, an inherited destination and folder for switch configs`

### Task 5: Which hosts a Save configs run takes

**Files:**
- Create: `crates/opnterm-core/src/config_targets.rs` (and `pub mod config_targets;`)
- Test: `crates/opnterm-core/tests/config_save.rs` (same file as Task 4)

**Interfaces:**
- Produces:
  - `pub fn folder_targets(folder: FolderId, ws: &Workspace, hosts: &[Host], folders: &[Folder], can_save: impl Fn(&str) -> bool) -> Vec<HostId>`: the hosts in the folder and its subfolders that are SSH or Telnet, and whose resolved `device_profile` is `Named(id)` with `can_save(id)` true. They come in the hosts list's order.
  - `pub fn host_offers_save(host: &Host, resolved: &DeviceProfile, can_save: impl Fn(&str) -> bool) -> bool`: true for SSH or Telnet hosts with `Auto`, or with `Named(id)` where `can_save(id)` is true.
  - The apps pass `can_save = |id| builtin profile id has config.is_some()`.

- [ ] **Step 1: Write the failing tests**
  - `folder_targets_takes_switches_only`: ATS holds `core-sw-01` (Cisco IOS) and `nvr-01` (Linux), and its subfolder Switches holds `edge-sw-02` (EdgeSwitch, inherited from the folder) and `ap-01` (Auto). The result is `[core-sw-01, edge-sw-02]`.
  - `rdp_and_vnc_hosts_are_never_offered`: `host_offers_save` is false for an RDP host set to Cisco IOS.
  - `auto_host_is_offered_alone`: an SSH host on Auto is offered by `host_offers_save`, but is not in `folder_targets`.
- [ ] **Step 2: Run.** Expected: FAIL. **Step 3: Implement.** **Step 4: Run.** Expected: PASS.
- [ ] **Step 5: Commit** `feat(core): pick the switches a Save configs run takes`

### Task 6: Per-host destinations in runs (desktop)

**Files:**
- Modify: `crates/opnterm-ui/src/runs.rs` (the run request and where a device run's files are saved)
- Modify: `crates/opnterm-ui/src/destinations.rs` (find a destination by id, or say it is on another computer)
- Test: `crates/opnterm-ui/tests/runs_save.rs` (or the crate's existing run tests, if they hold the request type)

**Interfaces:**
- Consumes: `config_destination`, `check_config_folder`, `check_config_name` (Task 4); `save_config_script`, `SAVE_CONFIG_ID` (Task 3).
- Produces: the run request carries `save: RunSave`, where `pub enum RunSave { None, One(DestinationId), PerHost(BTreeMap<HostId, Destination>) }`. Today's single destination becomes `One`. `PerHost` destinations are already rewritten by `config_destination`. A host missing from the map fails with the spec's "on another computer" sentence, which is set when the map is built.
- The log line after a save is `Saved::describe()`, with the first letter capitalised: "Saved …" or "Unchanged since …, not saved again".

- [ ] **Step 1: Write the failing tests** (pure parts, without GPUI):
  - `per_host_save_targets`: two hosts resolve to different destinations and folders. Building the map gives each host its own pattern.
  - `folder_destination_from_another_computer`: the setting names a Folder destination that isn't in this device's list. The host's entry is an error with "Save configs to uses NAS, which is on another computer. Choose a destination on this one."
- [ ] **Step 2: Run.** Expected: FAIL. **Step 3: Implement**, keeping `One` working for the run dialog. **Step 4: Run** `cargo test -p opnterm-ui`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(ui): runs can save each host's files to its own destination`

### Task 7: Desktop: the setting row and the menu items

**Files:**
- Modify: `crates/opnterm-ui/src/host_editor.rs` and `crates/opnterm-ui/src/host_editor/` (the row, next to Credential, on hosts and folder defaults)
- Modify: `crates/opnterm-ui/src/sidebar.rs` (host ⋯ menu: **Save config**; folder menu: **Save configs**)
- Modify: `docs/FEATURES.md`, `README.md` (one bullet under Organising)

**Interfaces:**
- Consumes: Tasks 4–6.
- The row is called **Save configs to**. It has a destination dropdown (the workspace's destinations), a **Folder in it** text field, a **File name** text field (default `{host} {date}_{time}.cfg`, with an example of the result under it, as in the destination editor), and a source label such as "from folder ATS", exactly like the credential row. Errors from `check_config_folder` and `check_config_name` show under their fields.
- **Save config** starts a run of `save_config_script` on that host. **Save configs** first shows the confirm sheet with the spec's words and the count from `folder_targets`, then starts one run on those hosts. When the setting isn't set, the message is "Choose where configs are saved first", with a button that opens the right editor at the row.

- [ ] **Step 1:** Add the row, then check by hand in the test copy (`OPNTERM_DATA_DIR` sample data, never Sean's profile) that it inherits and shows its source.
- [ ] **Step 2:** Add the menu items, and check against a local fake switch that a run appears in Runs with "Saved …" and that a second save says "Unchanged since …". The fake can be a test sshd whose shell is a script printing the fake switch's prompts.
- [ ] **Step 3:** Update `docs/FEATURES.md` (a **Save switch configs** section under Running scripts on hosts) and `README.md`.
- [ ] **Step 4:** Run `cargo fmt --check`, `cargo clippy --workspace --all-targets -- -D warnings` and `cargo test --workspace`. Expected: clean.
- [ ] **Step 5: Commit** `feat(ui): Save config and Save configs on the desktop`

### Task 8: Web page

**Files:**
- Modify: `apps/opnterm-web/src/runs.rs` (per-host save, downloads for SMB and Folder destinations)
- Modify: the web host editor and folder defaults (the same row), and the host and folder menus
- Test: `tests/web/w31_runs.py`, which already drives device runs. Add a case for Save config.

**Interfaces:**
- Consumes: Tasks 3–5, and `RunSave` from Task 6 (mirrored in the web crate if it has its own request type).
- SFTP destinations are written through the server, as Runs do now. For SMB and Folder destinations, each file is offered as a download named by the file name format, and the log says "Offered as a download".

- [ ] **Step 1: Write the failing web case** in `w31_runs.py`: set Save configs to on a folder (an SFTP destination to the test sshd), run **Save configs**, and wait for "Saved" in the host's log. Run it again and wait for "Unchanged since".
- [ ] **Step 2: Run** `tests/web/run.sh w31_runs`. Expected: FAIL.
- [ ] **Step 3: Implement.**
- [ ] **Step 4: Run** the web clippy from Global Constraints and `tests/web/run.sh w31_runs`. Expected: PASS.
- [ ] **Step 5: Commit** `feat(web): Save config and Save configs on the web page`

### Task 9: Sean's check against real switches (Sean runs it)

Not code. Before a release, Sean saves one Cisco and one EdgeSwitch config twice, an hour apart, with the test build.

- [ ] Each second save says "Unchanged since …". If one doesn't, Sean compares the two files, and the line that differs goes into that profile's `drop` list (with a made-up test line in Task 2's tests).
- [ ] The files open cleanly: no `--More--`, no prompt at the end, and nothing cut off.
- [ ] The real configs stay out of git and issues.
