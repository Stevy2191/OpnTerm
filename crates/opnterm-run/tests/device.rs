// SPDX-License-Identifier: GPL-3.0-or-later
//! Rhai device scripts against a fake switch.

use std::collections::BTreeMap;

use opnterm_core::ids::WorkspaceId;
use opnterm_core::scripts::{Script, ScriptKind, new_script};
use opnterm_core::secret::Secret;
use opnterm_highlight::builtin_profiles;
use opnterm_run::builtin::{SAVE_CONFIG_ID, save_config_script};
use opnterm_run::device::{DeviceFile, DeviceHost, DeviceRun, DeviceStep, safe_file_name};

/// A switch: answers lines with an echo, output and its prompt; pages
/// `show running-config` unless paging is off.
struct Switch {
    name: String,
    mode: &'static str,
    paging: bool,
    typed: Vec<u8>,
    paged: Vec<String>,
    sent: Vec<String>,
    /// The enable password (`>` mode), and whether it is being asked for.
    enable: Option<&'static str>,
    asking: bool,
    /// What `show running-config` prints instead of the 30 lines.
    config: Option<Vec<String>>,
}

impl Switch {
    fn new(name: &str) -> Switch {
        Switch {
            name: name.into(),
            mode: "#",
            paging: true,
            typed: Vec::new(),
            paged: Vec::new(),
            sent: Vec::new(),
            enable: None,
            asking: false,
            config: None,
        }
    }

    fn prompt(&self) -> String {
        format!("{}{}", self.name, self.mode)
    }

    fn input(&mut self, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for &b in bytes {
            if b == b' ' && !self.paged.is_empty() && self.typed.is_empty() {
                out.extend(b"\r          \r");
                let rest = std::mem::take(&mut self.paged);
                for l in rest {
                    out.extend(format!("{l}\r\n").bytes());
                }
                out.extend(self.prompt().bytes());
                continue;
            }
            if b != b'\r' {
                self.typed.push(b);
                continue;
            }
            let line = String::from_utf8(std::mem::take(&mut self.typed)).unwrap();
            self.sent.push(line.clone());
            if self.asking {
                // A password is not echoed.
                self.asking = false;
                out.extend(b"\r\n");
                if Some(line.as_str()) == self.enable {
                    self.mode = "#";
                } else {
                    out.extend(b"% Access denied\r\n");
                }
                out.extend(self.prompt().bytes());
                continue;
            }
            out.extend(format!("{line}\r\n").bytes());
            let body: Vec<String> = match line.as_str() {
                "terminal length 0" => {
                    self.paging = false;
                    vec![]
                }
                "configure terminal" => {
                    self.mode = "(config)#";
                    vec!["Enter configuration commands, one per line.".into()]
                }
                "end" => {
                    self.mode = "#";
                    vec![]
                }
                "enable" if self.mode.ends_with('>') => {
                    self.asking = true;
                    out.extend(b"Password: ");
                    continue;
                }
                "show running-config" if self.config.is_some() => self.config.clone().unwrap(),
                "show running-config" => (1..=30)
                    .map(|i| format!("line {i} of {}", self.name))
                    .collect(),
                "" => vec![],
                other => vec![format!("% Unknown command {other}")],
            };
            if self.paging && body.len() > 10 {
                for l in &body[..10] {
                    out.extend(format!("{l}\r\n").bytes());
                }
                self.paged = body[10..].to_vec();
                out.extend(b" --More-- ");
                continue;
            }
            for l in body {
                out.extend(format!("{l}\r\n").bytes());
            }
            out.extend(self.prompt().bytes());
        }
        out
    }
}

fn rhai(body: &str) -> Script {
    let mut s = new_script(WorkspaceId::new(), "backup", ScriptKind::Rhai);
    s.body = body.into();
    s
}

struct Ran {
    log: String,
    files: Vec<DeviceFile>,
    failed: Option<String>,
    sent: Vec<String>,
}

fn run(script: &Script, values: BTreeMap<String, String>, sw: &mut Switch, banner: &str) -> Ran {
    let host = DeviceHost {
        name: sw.name.clone(),
        address: "10.0.0.1".into(),
        user: "admin".into(),
        ..DeviceHost::default()
    };
    run_on(script, values, sw, banner, &host)
}

fn run_on(
    script: &Script,
    values: BTreeMap<String, String>,
    sw: &mut Switch,
    banner: &str,
    host: &DeviceHost,
) -> Ran {
    let mut r = DeviceRun::new(script, &values, host, builtin_profiles().to_vec(), 0).unwrap();
    let mut now = 0u64;
    let mut ran = Ran {
        log: String::new(),
        files: Vec::new(),
        failed: None,
        sent: Vec::new(),
    };
    let mut steps = r.feed(banner.as_bytes(), now);
    for _ in 0..10_000 {
        let mut next = Vec::new();
        for s in steps {
            match s {
                DeviceStep::Send(b) => {
                    let out = sw.input(&b);
                    if !out.is_empty() {
                        next.extend(r.feed(&out, now));
                    }
                }
                DeviceStep::Log(l) => ran.log.push_str(&l),
                DeviceStep::Done(f) => {
                    ran.files = f;
                    ran.sent = sw.sent.clone();
                    return ran;
                }
                DeviceStep::Failed(why) => {
                    ran.failed = Some(why);
                    ran.sent = sw.sent.clone();
                    return ran;
                }
            }
        }
        if next.is_empty() {
            now += 100;
            next = r.tick(now);
        }
        steps = next;
    }
    panic!("the run did not end; log:\n{}", ran.log);
}

#[test]
fn a_backup_script_writes_one_file_per_switch() {
    let script = rhai(
        r#"// @description Back up the running config
let config = send("show running-config");
write_file(host.name + ".cfg", config);
print("saved " + host.name);
"#,
    );
    for n in 1..=5 {
        let mut sw = Switch::new(&format!("sw{n}"));
        let ran = run(
            &script,
            BTreeMap::new(),
            &mut sw,
            "\r\nUser Access Verification\r\n\r\n",
        );
        assert_eq!(ran.failed, None, "{}", ran.log);
        assert_eq!(ran.files.len(), 1);
        let f = &ran.files[0];
        assert_eq!(f.name, format!("sw{n}.cfg"));
        // Paging was turned off first (a Cisco prompt), so all 30 lines.
        assert_eq!(f.text.lines().count(), 30, "{}", f.text);
        assert_eq!(f.text.lines().next().unwrap(), format!("line 1 of sw{n}"));
        assert!(!f.text.contains("More"));
        assert!(!f.text.contains("show running-config"));
        assert!(ran.log.contains(&format!("saved sw{n}\n")));
        // Printed once although the script ran twice.
        assert_eq!(ran.log.matches("saved").count(), 1);
        assert!(ran.log.contains("cisco-ios"));
        assert_eq!(ran.sent, ["", "terminal length 0", "show running-config"]);
    }
}

#[test]
fn the_prompt_may_change_between_commands() {
    let script = rhai(
        r#"send("configure terminal");
let out = send("bogus");
send("end");
write_file("out.txt", out);
"#,
    );
    let mut sw = Switch::new("core-1");
    let start = std::time::Instant::now();
    let ran = run(&script, BTreeMap::new(), &mut sw, "core-1#");
    assert_eq!(ran.failed, None, "{}", ran.log);
    assert_eq!(ran.files[0].text, "% Unknown command bogus\n");
    // No 15 s wait for a prompt that changed: nothing says "cut short".
    assert!(!ran.log.contains("cut short"), "{}", ran.log);
    assert!(start.elapsed().as_secs() < 5);
}

#[test]
fn params_and_host_are_there_and_throw_fails_the_host() {
    let script = rhai(
        r#"// @param vlan The VLAN to check
if params.vlan == "" { throw "No VLAN given"; }
let out = send("show vlan " + params.vlan);
print(host.address + " " + host.user);
"#,
    );
    let mut sw = Switch::new("sw1");
    let mut v = BTreeMap::new();
    v.insert("vlan".to_string(), "10".to_string());
    let ran = run(&script, v, &mut sw, "sw1#");
    assert_eq!(ran.failed, None, "{}", ran.log);
    assert!(ran.log.contains("10.0.0.1 admin"));
    assert!(ran.sent.contains(&"show vlan 10".to_string()));

    let mut sw = Switch::new("sw1");
    let mut v = BTreeMap::new();
    v.insert("vlan".to_string(), String::new());
    let ran = run(&script, v, &mut sw, "sw1#");
    assert_eq!(ran.failed.as_deref(), Some("No VLAN given"));
    // It stopped before sending anything.
    assert!(ran.sent.is_empty(), "{:?}", ran.sent);
}

#[test]
fn a_missing_value_or_a_syntax_error_is_refused_before_running() {
    let host = DeviceHost::default();
    let s = rhai("// @param target\nsend(params.target);");
    assert!(DeviceRun::new(&s, &BTreeMap::new(), &host, vec![], 0).is_err());
    let s = rhai("let x = ;");
    let e = DeviceRun::new(&s, &BTreeMap::new(), &host, vec![], 0)
        .err()
        .unwrap();
    assert!(e.contains("line 1"), "{e}");
    assert!(opnterm_run::device::check(&s).is_err());
}

#[test]
fn catching_the_wait_does_not_let_a_script_run_ahead() {
    let script = rhai(
        r#"let out = "";
try { out = send("show running-config"); } catch { write_file("early.txt", "x"); }
write_file("late.txt", out);
"#,
    );
    let mut sw = Switch::new("sw1");
    let ran = run(&script, BTreeMap::new(), &mut sw, "sw1#");
    assert_eq!(ran.failed, None, "{}", ran.log);
    let names: Vec<&str> = ran.files.iter().map(|f| f.name.as_str()).collect();
    assert_eq!(names, ["late.txt"]);
}

#[test]
fn a_runaway_script_stops() {
    let script = rhai("loop { }");
    let mut sw = Switch::new("sw1");
    let ran = run(&script, BTreeMap::new(), &mut sw, "sw1#");
    assert!(ran.failed.is_some());
}

#[test]
fn no_prompt_fails_after_30_seconds_after_one_enter() {
    let script = rhai(r#"send("x");"#);
    let host = DeviceHost::default();
    let mut r = DeviceRun::new(&script, &BTreeMap::new(), &host, vec![], 0).unwrap();
    let mut sent = 0;
    let mut failed = None;
    let mut now = 0;
    while now <= 31_000 && failed.is_none() {
        for s in r.tick(now) {
            match s {
                DeviceStep::Send(b) => {
                    assert_eq!(b, b"\r");
                    sent += 1;
                }
                DeviceStep::Failed(w) => failed = Some(w),
                _ => {}
            }
        }
        now += 100;
    }
    assert_eq!(sent, 1);
    assert!(failed.unwrap().contains("no prompt"));
}

#[test]
fn file_names_stay_in_the_folder() {
    assert_eq!(
        safe_file_name("../../etc/passwd").as_deref(),
        Some("passwd")
    );
    assert_eq!(safe_file_name("C:\\x\\sw1.cfg").as_deref(), Some("sw1.cfg"));
    assert_eq!(safe_file_name("a:b?.txt").as_deref(), Some("a_b_.txt"));
    assert_eq!(safe_file_name(".."), None);
    assert_eq!(safe_file_name("  "), None);
}

/// Saving a config (#161): a run of the built-in script on `sw`.
fn save_config(sw: &mut Switch, password: Option<&str>, device_type: Option<&str>) -> Ran {
    let host = DeviceHost {
        name: "core-sw-01".into(),
        address: "10.0.0.1".into(),
        user: "admin".into(),
        device_type: device_type.map(str::to_string),
        enable_password: password.map(Secret::from),
    };
    let script = save_config_script(WorkspaceId::new());
    assert_eq!(script.id, SAVE_CONFIG_ID);
    let banner = sw.prompt();
    let ran = run_on(&script, BTreeMap::new(), sw, &banner, &host);
    for secret in ["s3cret", "hostname core-sw-01", "$1$made$up"] {
        assert!(!ran.log.contains(secret), "in the log: {}", ran.log);
    }
    ran
}

fn cisco_config() -> Option<Vec<String>> {
    Some(
        [
            "Building configuration...",
            "",
            "Current configuration : 1234 bytes",
            "!",
            "! Last configuration change at 10:40:38 UTC Mon Dec 21 2026",
            "hostname core-sw-01",
            "enable secret 5 $1$made$up",
            "interface GigabitEthernet0/1",
            " description uplink",
            "interface GigabitEthernet0/2",
            " shutdown",
            "end",
        ]
        .map(str::to_string)
        .to_vec(),
    )
}

#[test]
fn save_config_from_user_mode() {
    let mut sw = Switch::new("core-sw-01");
    sw.mode = ">";
    sw.enable = Some("s3cret");
    sw.config = cisco_config();
    let ran = save_config(&mut sw, Some("s3cret"), None);
    assert_eq!(ran.failed, None, "{}", ran.log);
    assert_eq!(ran.files.len(), 1);
    assert_eq!(ran.files[0].name, "core-sw-01.cfg");
    let text = &ran.files[0].text;
    assert!(text.starts_with("!\nhostname core-sw-01\n"), "{text}");
    assert!(text.ends_with("\nend\n"), "{text}");
    assert!(!text.contains("Last configuration change"));
    assert_eq!(
        ran.sent,
        [
            "enable",
            "s3cret",
            "terminal length 0",
            "show running-config"
        ]
    );
    assert!(ran.log.contains("not shown here"), "{}", ran.log);
}

#[test]
fn a_wrong_or_missing_enable_password_fails_the_host() {
    for (typed, right) in [(Some("s3cret"), "other"), (None, "other")] {
        let mut sw = Switch::new("core-sw-01");
        sw.mode = ">";
        sw.enable = Some(right);
        let ran = save_config(&mut sw, typed, None);
        assert_eq!(
            ran.failed.as_deref(),
            Some("The switch refused the enable password. Set it as the host's sudo password.")
        );
        assert!(!ran.sent.iter().any(|s| s == "show running-config"));
        assert!(ran.files.is_empty());
    }
}

#[test]
fn an_empty_enable_password_and_a_renamed_edgeswitch() {
    // As it comes, and renamed with its type set on the host.
    for (name, set) in [("(EdgeSwitch) ", None), ("(IDF-2) ", Some("edgeswitch"))] {
        let mut sw = Switch::new(name);
        sw.mode = ">";
        sw.enable = Some("");
        sw.config = Some(vec![
            "!System Up Time          \"5 days 3 hrs 2 mins 10 secs\"".into(),
            "vlan database".into(),
            "vlan 10".into(),
        ]);
        let ran = save_config(&mut sw, None, set);
        assert_eq!(ran.failed, None, "{name}: {}", ran.log);
        assert_eq!(ran.files[0].text, "vlan database\nvlan 10\n");
    }
}

#[test]
fn a_device_without_a_config_command_fails_without_a_file() {
    let mut sw = Switch::new("user@server:~");
    sw.mode = "$";
    let ran = save_config(&mut sw, None, None);
    assert_eq!(
        ran.failed.as_deref(),
        Some(
            "OpnTerm can't save the config of this device yet (it saves Cisco IOS and UniFi EdgeSwitch)."
        )
    );
    assert!(ran.files.is_empty());
    assert!(ran.sent.is_empty(), "{:?}", ran.sent);
}

#[test]
fn already_enabled_skips_enable() {
    let mut sw = Switch::new("core-sw-01");
    sw.config = cisco_config();
    let ran = save_config(&mut sw, Some("s3cret"), None);
    assert_eq!(ran.failed, None, "{}", ran.log);
    assert_eq!(ran.sent, ["terminal length 0", "show running-config"]);
}

#[test]
fn an_error_instead_of_the_config_is_not_saved() {
    let mut sw = Switch::new("core-sw-01");
    sw.config = Some(vec!["% Authorization failed.".into()]);
    let ran = save_config(&mut sw, None, None);
    assert_eq!(
        ran.failed.as_deref(),
        Some("The switch did not print its config: % Authorization failed.")
    );
    assert!(ran.files.is_empty());
}

#[test]
fn a_config_cut_short_is_not_saved() {
    let host = DeviceHost {
        name: "core-sw-01".into(),
        ..DeviceHost::default()
    };
    let script = save_config_script(WorkspaceId::new());
    let mut r = DeviceRun::new(
        &script,
        &BTreeMap::new(),
        &host,
        builtin_profiles().to_vec(),
        0,
    )
    .unwrap();
    let mut now = 0;
    let mut steps = r.feed(b"core-sw-01#", now);
    let mut end = None;
    while end.is_none() && now < 60_000 {
        let mut next = Vec::new();
        for s in steps {
            match s {
                DeviceStep::Send(b) if b == b"terminal length 0\r" => {
                    next.extend(r.feed(b"terminal length 0\r\ncore-sw-01#", now));
                }
                // Half a config, then nothing more.
                DeviceStep::Send(_) => next.extend(r.feed(
                    b"show running-config\r\nhostname core-sw-01\r\ninterface Gi",
                    now,
                )),
                DeviceStep::Log(_) => {}
                over => end = Some(over),
            }
        }
        now += 100;
        next.extend(r.tick(now));
        steps = next;
    }
    match end {
        Some(DeviceStep::Failed(why)) => assert!(why.contains("nothing was saved"), "{why}"),
        other => panic!("{other:?}"),
    }
}
