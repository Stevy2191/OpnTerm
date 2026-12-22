// SPDX-License-Identifier: GPL-3.0-or-later
//! The Nmap page's rules: options, library, checks and the command line.
//! Nothing here runs nmap or scans anything.

use std::collections::HashSet;

use opnterm_core::nmap::{LIBRARY, OPTIONS, Scan, clashes, option};

fn scan(ids: &[(&str, &str)]) -> Scan {
    let mut s = Scan::default();
    for (id, v) in ids {
        s.set(id, v);
    }
    s
}

#[test]
fn option_ids_and_flags_are_unique() {
    let ids: HashSet<_> = OPTIONS.iter().map(|o| o.id).collect();
    let flags: HashSet<_> = OPTIONS.iter().map(|o| o.flag).collect();
    assert_eq!(ids.len(), OPTIONS.len());
    assert_eq!(flags.len(), OPTIONS.len());
    for o in OPTIONS {
        assert!(!o.label.is_empty() && !o.words.is_empty(), "{}", o.id);
        assert!(o.flag.starts_with('-'), "{}", o.id);
        for x in o.excludes {
            assert!(option(x).is_some(), "{} excludes {x}", o.id);
            assert_ne!(*x, o.id);
        }
    }
}

#[test]
fn library_has_no_clashes() {
    assert_eq!(LIBRARY.len(), 10);
    for e in &LIBRARY {
        let s = (e.scan)();
        assert_eq!(clashes(&s), Vec::<String>::new(), "{}", e.name);
        for id in s.options.keys() {
            assert!(option(id).is_some(), "{} uses {id}", e.name);
        }
    }
}

#[test]
fn clashes_work_both_ways() {
    for ids in [["ports", "top_ports"], ["top_ports", "ports"]] {
        let c = clashes(&scan(&[(ids[0], "80"), (ids[1], "80")]));
        assert_eq!(c, ["Choose either Ports or Top ports, not both."]);
    }
    for ids in [["find_only", "udp"], ["udp", "find_only"]] {
        assert_eq!(clashes(&scan(&[(ids[0], ""), (ids[1], "")])).len(), 1);
    }
    // Both list each other: still said once.
    assert_eq!(
        clashes(&scan(&[("find_only", ""), ("list_only", "")])).len(),
        1
    );
}
