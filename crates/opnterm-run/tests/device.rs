// SPDX-License-Identifier: GPL-3.0-or-later
//! Rhai device scripts against a fake switch.

use std::collections::BTreeMap;

use opnterm_core::ids::WorkspaceId;
use opnterm_core::scripts::{Script, ScriptKind, new_script};
use opnterm_highlight::builtin_profiles;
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
    };
    let mut r = DeviceRun::new(script, &values, &host, builtin_profiles().to_vec(), 0).unwrap();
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
