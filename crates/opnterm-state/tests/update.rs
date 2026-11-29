// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_state::*;
use std::time::{Duration, SystemTime};

#[test]
fn is_newer_cases() {
    assert!(is_newer("0.1.0", "v0.2.0"));
    assert!(!is_newer("0.1.0", "v0.1.0"));
    assert!(!is_newer("0.1.0", "v0.2.0-rc.1"));
    assert!(!is_newer("0.1.0", "garbage"));
    assert!(is_newer("0.1.0-rc.1", "v0.1.0"));
    assert!(is_newer("0.1.0", "0.1.1"));
    assert!(!is_newer("0.3.0", "v0.2.0"));
}

#[test]
fn parse_release_fixture() {
    let j = r#"{"tag_name":"v0.2.0","html_url":"https://github.com/x/y/releases/tag/v0.2.0","body":"Notes","id":1}"#;
    let u = parse_latest_release(j).unwrap();
    assert_eq!(u.version, "v0.2.0");
    assert_eq!(u.url, "https://github.com/x/y/releases/tag/v0.2.0");
    assert_eq!(u.notes, "Notes");
    let j = r#"{"tag_name":"v0.2.0","html_url":"u","body":null}"#;
    assert_eq!(parse_latest_release(j).unwrap().notes, "");
    assert!(parse_latest_release("{").is_err());
    assert!(parse_latest_release("{}").is_err());
}

#[test]
fn check_once_per_day() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000_000);
    let h = |n: u64| Duration::from_secs(n * 3600);
    assert!(should_check(None, now, true));
    assert!(!should_check(None, now, false));
    assert!(!should_check(Some(now - h(23)), now, true));
    assert!(should_check(Some(now - h(24)), now, true));
    assert!(should_check(Some(now + h(1)), now, true));
    assert!(!should_check(Some(now - h(48)), now, false));
}
