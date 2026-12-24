// SPDX-License-Identifier: GPL-3.0-or-later
use std::time::Instant;

use opnterm_highlight::*;

fn cisco() -> Highlighter {
    Highlighter::new(&builtin_profiles()[0]).unwrap()
}

fn covered<'a>(line: &'a str, spans: &[Span]) -> Vec<(&'a str, Option<ColorRef>, bool)> {
    spans
        .iter()
        .map(|s| (&line[s.range.clone()], s.fg, s.bold))
        .collect()
}

#[test]
fn cisco_interface_up_down_ip() {
    let line = "GigabitEthernet1/0/2   unassigned  YES unset  down  down";
    let spans = cisco().spans(line);
    assert_eq!(
        covered(line, &spans),
        [
            (
                "GigabitEthernet1/0/2",
                Some(ColorRef::Slot(Slot::Interface)),
                false
            ),
            ("down", Some(ColorRef::Slot(Slot::Down)), true),
            ("down", Some(ColorRef::Slot(Slot::Down)), true),
        ]
    );
    let line = "Vlan10  10.10.10.1  YES manual up  up";
    let got = covered(line, &cisco().spans(line));
    assert_eq!(got[0].0, "Vlan10");
    assert_eq!(
        got[1],
        ("10.10.10.1", Some(ColorRef::Slot(Slot::Ip)), false)
    );
}

#[test]
fn later_rule_wins_overlap() {
    let mut p = Profile {
        id: "t".into(),
        name: "T".into(),
        detect: vec![],
        rules: vec![Rule::new("all", "abcdef"), Rule::new("mid", "cd")],

        paging: None,
        enable: None,
        config: None,
    };
    p.rules[0].fg = Some(ColorRef::Hex([1, 1, 1]));
    p.rules[0].bold = true;
    p.rules[1].fg = Some(ColorRef::Hex([2, 2, 2]));
    let spans = Highlighter::new(&p).unwrap().spans("abcdef");
    let ranges: Vec<_> = spans
        .iter()
        .map(|s| (s.range.clone(), s.fg, s.bold))
        .collect();
    assert_eq!(
        ranges,
        [
            (0..2, Some(ColorRef::Hex([1, 1, 1])), true),
            (2..4, Some(ColorRef::Hex([2, 2, 2])), true),
            (4..6, Some(ColorRef::Hex([1, 1, 1])), true),
        ]
    );
}

#[test]
fn line_scope_whole_line() {
    let line = "*Mar  1 00:01:02: %LINK-3-UPDOWN: Interface Gi1/0/1, changed state to up";
    let spans = cisco().spans(line);
    // The log rule is last, so its colour wins on every byte of the line.
    assert_eq!(spans.first().unwrap().range.start, 0);
    assert_eq!(spans.last().unwrap().range.end, line.len());
    assert!(
        spans
            .iter()
            .all(|s| s.fg == Some(ColorRef::Slot(Slot::Log)))
    );
}

#[test]
fn multibyte_line_ranges_on_char_boundaries() {
    let line = "日本 Gi1/0/1 up";
    let spans = cisco().spans(line);
    for s in &spans {
        assert!(line.is_char_boundary(s.range.start) && line.is_char_boundary(s.range.end));
    }
    let got = covered(line, &spans);
    assert_eq!(got[0].0, "Gi1/0/1");
    assert_eq!(got[1].0, "up");
}

#[test]
fn detects_cisco_from_prompt() {
    let p = detect(builtin_profiles(), &["", "Switch#"]).unwrap();
    assert_eq!(p.id, "cisco-ios");
    let p = detect(builtin_profiles(), &["core-sw1(config-if)#"]).unwrap();
    assert_eq!(p.id, "cisco-ios");
}

#[test]
fn detects_junos_and_linux() {
    let p = detect(builtin_profiles(), &["admin@mx1>"]).unwrap();
    assert_eq!(p.id, "junos");
    let p = detect(builtin_profiles(), &["Welcome", "steve@box:~$"]).unwrap();
    assert_eq!(p.id, "linux");
    let p = detect(builtin_profiles(), &["root@box:/opt/stacks# "]).unwrap();
    assert_eq!(p.id, "linux");
}

#[test]
fn none_when_no_match() {
    assert!(detect(builtin_profiles(), &["hello world", "login:"]).is_none());
    // Only the first DETECT_LINES lines count.
    let mut lines = vec!["noise"; DETECT_LINES];
    lines.push("Switch#");
    assert!(detect(builtin_profiles(), &lines).is_none());
}

#[test]
fn long_line_bounded() {
    let rules: Vec<Rule> = (0..50)
        .map(|i| {
            let mut r = Rule::new(format!("r{i}"), r"(a|b)+c?\d*|\w+\s+\w+");
            r.fg = Some(ColorRef::Hex([i as u8, 0, 0]));
            r
        })
        .collect();
    let p = Profile {
        id: "slow".into(),
        name: "Slow".into(),
        detect: vec![],
        rules,

        paging: None,
        enable: None,
        config: None,
    };
    let hl = Highlighter::new(&p).unwrap();
    let line = "ab ".repeat(7000);
    let start = Instant::now();
    let spans = hl.spans(&line);
    assert!(start.elapsed().as_millis() < 500, "{:?}", start.elapsed());
    assert!(spans.iter().all(|s| s.range.end <= MAX_MATCH_BYTES));
}
