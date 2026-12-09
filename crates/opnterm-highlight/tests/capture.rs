// SPDX-License-Identifier: GPL-3.0-or-later
//! Saving a command's output (#17), on recorded sessions: paging on and
//! off, slow output, a prompt in the middle of the output, a device that
//! never gives the prompt back, and the profiles' paging settings.
use opnterm_highlight::capture::{Capture, Ending, IDLE_LIMIT_MS, Outcome, SETTLE_MS, Step};
use opnterm_highlight::{Paging, builtin_profiles, parse_profile, to_toml};

fn profile(id: &str) -> &'static opnterm_highlight::Profile {
    builtin_profiles().iter().find(|p| p.id == id).unwrap()
}

/// Plays `chunks` into a capture, ticking between them, and answers what it
/// sends with `replies` in order. Returns what it sent and the outcome.
struct Run {
    cap: Capture,
    now: u64,
    sent: Vec<String>,
}

impl Run {
    fn new(prompt: &str, command: &str, profile: Option<&str>) -> Run {
        let mut cap = Capture::new(prompt, command, profile.map(self::profile), 0);
        let first = cap.start(0).expect("something to send");
        Run {
            cap,
            now: 0,
            sent: vec![String::from_utf8(first).unwrap()],
        }
    }

    /// Bytes arrive `gap` ms after the last event.
    fn recv(&mut self, bytes: &[u8], gap: u64) {
        self.now += gap;
        assert_eq!(self.cap.tick(self.now), None, "done before {bytes:?}");
        if let Some(step) = self.cap.feed(bytes, self.now) {
            match step {
                Step::Send(b) => self.sent.push(String::from_utf8(b).unwrap()),
                Step::Done(o) => panic!("done on feed: {o:?}"),
            }
        }
    }

    /// Time passes; returns the next step, if any.
    fn wait(&mut self, ms: u64) -> Option<Step> {
        self.now += ms;
        let s = self.cap.tick(self.now);
        if let Some(Step::Send(b)) = &s {
            self.sent.push(String::from_utf8(b.clone()).unwrap());
        }
        s
    }

    fn done(&mut self) -> Outcome {
        match self.wait(SETTLE_MS) {
            Some(Step::Done(o)) => o,
            other => panic!("not done: {other:?}"),
        }
    }
}

const RUNNING_CONFIG: &str = "Building configuration...\n\nCurrent configuration : 1234 bytes\n!\nversion 15.2\nhostname core-1\n!\ninterface GigabitEthernet1/0/1\n description uplink\n!\nend\n";

#[test]
fn cisco_with_paging_turned_off_first() {
    let mut r = Run::new("core-1#", "show running-config", Some("cisco-ios"));
    assert_eq!(r.sent, ["terminal length 0\r"]);
    r.recv(b"terminal length 0\r\ncore-1#", 30);
    // The prompt is back: the command goes next, the off command's output
    // is dropped.
    assert_eq!(
        r.wait(SETTLE_MS),
        Some(Step::Send(b"show running-config\r".to_vec()))
    );
    r.recv(
        b"show running-config\r\nBuilding configuration...\r\n\r\n",
        20,
    );
    r.recv(
        b"Current configuration : 1234 bytes\r\n!\r\nversion 15.2\r\nhostname core-1\r\n",
        200,
    );
    r.recv(
        b"!\r\ninterface GigabitEthernet1/0/1\r\n description uplink\r\n!\r\nend\r\n\r\ncore-1#",
        50,
    );
    let o = r.done();
    assert_eq!(o.ending, Ending::Prompt);
    assert_eq!(o.text, RUNNING_CONFIG);
}

#[test]
fn cisco_more_prompts_are_answered_and_erased() {
    // A profile without the off command, so the pager shows.
    let mut p = profile("cisco-ios").clone();
    p.paging.as_mut().unwrap().off_command = None;
    let mut cap = Capture::new("core-1#", "show running-config", Some(&p), 0);
    assert_eq!(cap.start(0).unwrap(), b"show running-config\r");
    let feed = |cap: &mut Capture, b: &[u8], t| cap.feed(b, t);
    assert_eq!(
        feed(
            &mut cap,
            b"show running-config\r\nBuilding configuration...\r\n\r\nCurrent configuration : 1234 bytes\r\n!\r\nversion 15.2\r\n --More-- ",
            10
        ),
        Some(Step::Send(b" ".to_vec()))
    );
    // IOS erases the prompt with backspaces and spaces, then goes on.
    let erase = [&[8u8; 10][..], b"          ", &[8u8; 10][..]].concat();
    let mut next = erase.clone();
    next.extend_from_slice(b"hostname core-1\r\n!\r\ninterface GigabitEthernet1/0/1\r\n --More-- ");
    assert_eq!(feed(&mut cap, &next, 20), Some(Step::Send(b" ".to_vec())));
    let mut last = erase;
    last.extend_from_slice(b" description uplink\r\n!\r\nend\r\n\r\ncore-1#");
    assert_eq!(feed(&mut cap, &last, 30), None);
    let Some(Step::Done(o)) = cap.tick(30 + SETTLE_MS) else {
        panic!("not done");
    };
    assert_eq!(o.text, RUNNING_CONFIG);
    assert!(!o.text.contains("More"));
}

#[test]
fn junos_more_prompt_erased_with_carriage_returns() {
    let mut p = profile("junos").clone();
    p.paging.as_mut().unwrap().off_command = None;
    let mut cap = Capture::new("ops@mx1>", "show configuration | display set", Some(&p), 0);
    cap.start(0);
    assert_eq!(
        cap.feed(
            b"show configuration | display set \r\nset version 21.4R3\r\nset system host-name mx1\r\n---(more 45%)---",
            5
        ),
        Some(Step::Send(b" ".to_vec()))
    );
    assert_eq!(
        cap.feed(
            b"\r                                        \rset interfaces ge-0/0/0 unit 0\r\n\r\n{master}\r\nops@mx1> ",
            10
        ),
        None
    );
    let Some(Step::Done(o)) = cap.tick(10 + SETTLE_MS) else {
        panic!("not done");
    };
    assert_eq!(
        o.text,
        "set version 21.4R3\nset system host-name mx1\nset interfaces ge-0/0/0 unit 0\n\n{master}\n"
    );
}

#[test]
fn slow_linux_output_with_a_coloured_prompt() {
    // The prompt as the screen shows it: plain text.
    let mut r = Run::new("steve@box:~$", "cat /etc/os-release", Some("linux"));
    assert_eq!(r.sent, ["cat /etc/os-release\r"]);
    let reply = b"cat /etc/os-release\r\nPRETTY_NAME=\"Ubuntu 24.04 LTS\"\r\nNAME=\"Ubuntu\"\r\nID=ubuntu\r\n\x1b[01;32msteve@box\x1b[00m:\x1b[01;34m~\x1b[00m$ ";
    // Three bytes at a time, each a little under the settle time apart.
    for chunk in reply.chunks(3) {
        r.recv(chunk, SETTLE_MS - 50);
    }
    let o = r.done();
    assert_eq!(o.ending, Ending::Prompt);
    assert_eq!(
        o.text,
        "PRETTY_NAME=\"Ubuntu 24.04 LTS\"\nNAME=\"Ubuntu\"\nID=ubuntu\n"
    );
}

#[test]
fn a_prompt_in_the_middle_of_the_output_does_not_end_it() {
    let mut r = Run::new("core-1#", "show logging", None);
    r.recv(b"show logging\r\n*Mar 1: config by console\r\ncore-1#", 10);
    // More comes before the settle time.
    r.recv(
        b"\r\n*Mar 1: %LINK-3-UPDOWN: Gi1/0/2 down\r\ncore-1#",
        SETTLE_MS - 100,
    );
    let o = r.done();
    assert_eq!(
        o.text,
        "*Mar 1: config by console\ncore-1#\n*Mar 1: %LINK-3-UPDOWN: Gi1/0/2 down\n"
    );
}

#[test]
fn no_prompt_back_ends_quietly_with_what_came() {
    let mut r = Run::new("core-1#", "show tech-support", None);
    r.recv(
        b"show tech-support\r\n------ show version ------\r\nCisco IOS Software",
        10,
    );
    assert_eq!(r.wait(IDLE_LIMIT_MS - 1), None);
    let Some(Step::Done(o)) = r.wait(1) else {
        panic!("not done");
    };
    assert_eq!(o.ending, Ending::Quiet);
    assert_eq!(o.text, "------ show version ------\nCisco IOS Software\n");
    // Nothing after it is done.
    assert_eq!(r.cap.feed(b"more", r.now), None);
    assert_eq!(r.cap.tick(r.now + IDLE_LIMIT_MS), None);
}

#[test]
fn a_snippet_with_several_lines_runs_them_in_turn() {
    let mut r = Run::new(
        "sw1#",
        "show clock\n\nshow version | include uptime\n",
        None,
    );
    assert_eq!(r.sent, ["show clock\r"]);
    r.recv(
        b"show clock\r\n*10:40:38.123 UTC Tue Dec 8 2026\r\nsw1#",
        10,
    );
    assert_eq!(
        r.wait(SETTLE_MS),
        Some(Step::Send(b"show version | include uptime\r".to_vec()))
    );
    r.recv(
        b"show version | include uptime\r\nsw1 uptime is 3 weeks\r\nsw1#",
        10,
    );
    let o = r.done();
    assert_eq!(
        o.text,
        "*10:40:38.123 UTC Tue Dec 8 2026\nsw1 uptime is 3 weeks\n"
    );
}

#[test]
fn line_endings_tabs_and_utf8_split_across_reads() {
    let mut r = Run::new("$", "printf", None);
    let text = "printf\r\nA\tB\r\ncaf\u{e9} \u{2713}\r\n$ ";
    let bytes = text.as_bytes();
    // Split inside the two-byte é.
    let cut = text.find('\u{e9}').unwrap() + 1;
    r.recv(&bytes[..cut], 5);
    r.recv(&bytes[cut..], 5);
    let o = r.done();
    assert_eq!(o.text, "A       B\ncaf\u{e9} \u{2713}\n");
}

#[test]
fn profiles_know_their_paging_and_keep_it_through_toml() {
    let cisco = profile("cisco-ios").paging.clone().unwrap();
    assert_eq!(cisco.off_command.as_deref(), Some("terminal length 0"));
    let junos = profile("junos").paging.clone().unwrap();
    assert_eq!(
        junos.off_command.as_deref(),
        Some("set cli screen-length 0")
    );
    assert_eq!(profile("linux").paging, None);
    for p in builtin_profiles() {
        assert_eq!(&parse_profile(&to_toml(p)).unwrap(), p, "{}", p.id);
    }
    // A bad off command or pattern is refused.
    let mut bad = profile("cisco-ios").clone();
    bad.paging = Some(Paging {
        off_command: Some("terminal length 0\nreload".into()),
        more_pattern: None,
    });
    assert!(parse_profile(&to_toml(&bad)).is_err());
    bad.paging = Some(Paging {
        off_command: None,
        more_pattern: Some("(".into()),
    });
    assert!(parse_profile(&to_toml(&bad)).is_err());
    // An older profile file without [paging] still reads.
    let old = to_toml(profile("linux"));
    assert!(!old.contains("paging"));
    assert!(parse_profile(&old).is_ok());
}

#[test]
fn prompt_stems() {
    use opnterm_highlight::capture::prompt_stem;
    assert_eq!(prompt_stem("core-1#"), "core-1");
    assert_eq!(prompt_stem("core-1(config-if)#"), "core-1");
    assert_eq!(prompt_stem("steve@box:~$ "), "steve@box");
    assert_eq!(prompt_stem("[admin@MikroTik] >"), "[admin@MikroTik]");
}

#[test]
fn a_changed_prompt_ends_the_output_when_allowed() {
    use opnterm_highlight::capture::{Capture, Ending, Step};
    let mut c = Capture::new("sw1#", "configure terminal", None, 0).prompt_may_change();
    assert_eq!(c.start(0).unwrap(), b"configure terminal\r");
    assert_eq!(
        c.feed(b"configure terminal\r\nEnter commands.\r\nsw1(config)#", 10),
        None
    );
    match c.tick(500) {
        Some(Step::Done(o)) => {
            assert_eq!(o.ending, Ending::Prompt);
            assert_eq!(o.text, "Enter commands.\n");
        }
        other => panic!("{other:?}"),
    }
    assert_eq!(c.current_line(), "sw1(config)#");
    // Without it, the changed prompt is just output.
    let mut c = Capture::new("sw1#", "configure terminal", None, 0);
    c.start(0);
    c.feed(b"configure terminal\r\nsw1(config)#", 10);
    assert_eq!(c.tick(500), None);
}
