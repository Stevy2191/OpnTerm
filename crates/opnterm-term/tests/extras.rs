// SPDX-License-Identifier: GPL-3.0-or-later
use chrono::TimeZone;
use opnterm_core::session::TermSize;
use opnterm_term::{
    Key, KeyInput, SessionLog, TermMode, TerminalModel, bracket_paste, encode_key, find_urls,
    paste_needs_warning,
};

fn k(key: Key) -> KeyInput {
    KeyInput {
        key,
        ctrl: false,
        alt: false,
        shift: false,
        cmd: false,
    }
}

fn enc(key: &KeyInput, mode: TermMode, meta: bool) -> Option<Vec<u8>> {
    encode_key(key, mode, meta)
}

#[test]
fn keys_normal_and_app_cursor() {
    assert_eq!(
        enc(&k(Key::Up), TermMode::empty(), false),
        Some(b"\x1b[A".to_vec())
    );
    assert_eq!(
        enc(&k(Key::Up), TermMode::APP_CURSOR, false),
        Some(b"\x1bOA".to_vec())
    );
    assert_eq!(
        enc(&k(Key::F(1)), TermMode::empty(), false),
        Some(b"\x1bOP".to_vec())
    );
    assert_eq!(
        enc(&k(Key::F(5)), TermMode::empty(), false),
        Some(b"\x1b[15~".to_vec())
    );
    let mut st = k(Key::Tab);
    st.shift = true;
    assert_eq!(enc(&st, TermMode::empty(), false), Some(b"\x1b[Z".to_vec()));
}

#[test]
fn ctrl_c_is_etx() {
    let mut c = k(Key::Char('c'));
    c.ctrl = true;
    assert_eq!(enc(&c, TermMode::empty(), false), Some(vec![0x03]));
    let mut b = k(Key::Char('['));
    b.ctrl = true;
    assert_eq!(enc(&b, TermMode::empty(), false), Some(vec![0x1b]));
}

#[test]
fn alt_b_meta() {
    let mut a = k(Key::Char('b'));
    a.alt = true;
    assert_eq!(enc(&a, TermMode::empty(), true), Some(b"\x1bb".to_vec()));
    let mut o = k(Key::Char('\u{222b}'));
    o.alt = true;
    assert_eq!(
        enc(&o, TermMode::empty(), false),
        Some("\u{222b}".as_bytes().to_vec())
    );
}

#[test]
fn enter_cr() {
    assert_eq!(
        enc(&k(Key::Enter), TermMode::empty(), false),
        Some(vec![b'\r'])
    );
}

#[test]
fn backspace_del() {
    assert_eq!(
        enc(&k(Key::Backspace), TermMode::empty(), false),
        Some(vec![0x7f])
    );
}

#[test]
fn cmd_returns_none() {
    let mut c = k(Key::Char('c'));
    c.cmd = true;
    assert_eq!(enc(&c, TermMode::empty(), false), None);
}

#[test]
fn search_finds_in_scrollback() {
    let mut m = TerminalModel::new(
        TermSize {
            cols: 20,
            rows: 3,
            px_width: 0,
            px_height: 0,
        },
        100,
    );
    m.feed(b"needle one\r\nfiller\r\nfiller\r\nfiller\r\nNeedle two\r\n");
    assert!(m.history_size() > 0);
    let cs = m.search("needle", true);
    assert_eq!(cs.len(), 1);
    assert!(cs[0].line < 0);
    assert_eq!(cs[0].cols, 0..6);
    let ci = m.search("needle", false);
    assert_eq!(ci.len(), 2);
    assert!(ci[0].line < ci[1].line);
    assert_eq!(ci[1].cols, 0..6);
    assert!(m.search("", false).is_empty());
}

#[test]
fn selection_joins_wrapped() {
    let mut m = TerminalModel::new(
        TermSize {
            cols: 5,
            rows: 4,
            px_width: 0,
            px_height: 0,
        },
        10,
    );
    m.feed(b"abcdefgh\r\nxy  \r\nz");
    // "abcdefgh" wraps over rows 0 and 1 and stays joined.
    assert_eq!(m.selection_text((0, 0), (1, 4)), "abcdefgh");
    // Hard line break, trailing spaces trimmed.
    assert_eq!(m.selection_text((0, 0), (3, 4)), "abcdefgh\nxy\nz");
    // Reversed endpoints and partial columns.
    assert_eq!(m.selection_text((0, 3), (0, 1)), "bcd");
}

#[test]
fn paste_warning_cases() {
    assert!(!paste_needs_warning("ls\n"));
    assert!(!paste_needs_warning("ls"));
    assert!(paste_needs_warning("a\nb"));
    assert!(paste_needs_warning("a\r\nb\r\n"));
}

#[test]
fn bracketed_paste_wraps() {
    assert_eq!(bracket_paste("hi", TermMode::empty()), b"hi".to_vec());
    assert_eq!(
        bracket_paste("hi", TermMode::BRACKETED_PASTE),
        b"\x1b[200~hi\x1b[201~".to_vec()
    );
    // An embedded end marker is stripped so the paste can't escape the bracket.
    assert_eq!(
        bracket_paste("a\x1b[201~b", TermMode::BRACKETED_PASTE),
        b"\x1b[200~a[201~b\x1b[201~".to_vec()
    );
}

#[test]
fn urls_detected() {
    let s = "see https://example.com/a?b=1. and (http://x.org/p_(q)) ssh://h:22, file:///tmp/a.txt";
    let r: Vec<&str> = find_urls(s).into_iter().map(|r| &s[r]).collect();
    assert_eq!(
        r,
        vec![
            "https://example.com/a?b=1",
            "http://x.org/p_(q)",
            "ssh://h:22",
            "file:///tmp/a.txt"
        ]
    );
}

#[test]
fn log_strips_ansi_and_names_file() {
    let dir = std::env::temp_dir().join(format!("opnterm-log-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let now = chrono::Local
        .with_ymd_and_hms(2026, 11, 29, 14, 5, 9)
        .unwrap();
    let mut l = SessionLog::create(&dir, "a/b host", now).unwrap();
    assert_eq!(
        l.path().file_name().unwrap().to_str().unwrap(),
        "a_b host-2026-11-29_140509.log"
    );
    l.write(b"\x1b[31mred\x1b[0m line\r\n");
    l.write(b"\x1b]0;title\x07ok\x1b");
    l.write(b"[1mbold\r\x1b]0;t\x1b\\x\x1bM!\r\n");
    drop(l);
    let got = std::fs::read_to_string(dir.join("a_b host-2026-11-29_140509.log")).unwrap();
    assert_eq!(got, "red line\nokboldx!\n");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn bracketed_paste_nested_marker_cannot_escape() {
    let out = bracket_paste("\x1b[2\x1b[201~01~; rm -rf x", TermMode::BRACKETED_PASTE);
    let s = String::from_utf8(out).unwrap();
    assert_eq!(s.matches("\x1b[201~").count(), 1);
    assert!(s.ends_with("\x1b[201~"));
    let inner = &s["\x1b[200~".len()..s.len() - "\x1b[201~".len()];
    assert!(!inner.contains('\x1b'));
}

#[cfg(unix)]
#[test]
fn log_file_is_private() {
    use std::os::unix::fs::PermissionsExt;
    let dir = std::env::temp_dir().join(format!("opnterm-logperm-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let now = chrono::Local.with_ymd_and_hms(2026, 1, 2, 3, 4, 5).unwrap();
    let l = SessionLog::create(&dir, "h", now).unwrap();
    let mode = std::fs::metadata(l.path()).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o600);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn log_writer_writes_on_its_thread_in_order() {
    let dir = std::env::temp_dir().join(format!("opnterm-logw-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let now = chrono::Local.with_ymd_and_hms(2026, 1, 2, 3, 4, 5).unwrap();
    let w = opnterm_term::LogWriter::spawn(SessionLog::create(&dir, "h", now).unwrap()).unwrap();
    let path = w.path().to_path_buf();
    for i in 0..200 {
        w.write(format!("\x1b[1mline {i}\x1b[0m\r\n").as_bytes());
    }
    w.write(b"");
    w.close();
    let got = std::fs::read_to_string(&path).unwrap();
    let expected: String = (0..200).map(|i| format!("line {i}\n")).collect();
    assert_eq!(got, expected);
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn log_timestamps_start_each_line() {
    let dir = std::env::temp_dir().join(format!("opnterm-logts-{}", std::process::id()));
    let now = chrono::Local
        .with_ymd_and_hms(2026, 11, 29, 14, 5, 9)
        .unwrap();
    let mut l = SessionLog::create(&dir, "sw", now)
        .unwrap()
        .with_timestamps(true);
    let path = l.path().to_path_buf();
    l.write(b"one\r\n\r\ntw");
    l.write(b"o\r\n");
    drop(l);
    let got = std::fs::read_to_string(&path).unwrap();
    let lines: Vec<&str> = got.lines().collect();
    assert_eq!(lines.len(), 3);
    // "[YYYY-MM-DD HH:MM:SS] " is 22 characters.
    assert!(
        lines[0].starts_with('[') && &lines[0][22..] == "one",
        "{got}"
    );
    assert_eq!(lines[1], "", "empty lines stay empty");
    assert_eq!(
        &lines[2][22..],
        "two",
        "a line split across writes gets one stamp"
    );
    let _ = std::fs::remove_file(&path);
}

#[test]
fn all_text_joins_wraps_and_includes_history() {
    let mut m = TerminalModel::new(
        TermSize {
            cols: 10,
            rows: 3,
            px_width: 0,
            px_height: 0,
        },
        100,
    );
    m.feed(b"first\r\nsecond\r\nabcdefghijklmno\r\nlast   \r\n");
    assert_eq!(m.all_text(), "first\nsecond\nabcdefghijklmno\nlast\n");
    m.clear_history();
    assert_eq!(m.history_size(), 0);
    assert!(!m.all_text().contains("first"));
}

#[test]
fn cursor_line_is_the_prompt_up_to_the_cursor() {
    let size = TermSize {
        cols: 40,
        rows: 5,
        px_width: 0,
        px_height: 0,
    };
    let mut m = TerminalModel::new(size, 100);
    m.feed(b"alice@box:~$ sudo ls\r\n[sudo] password for alice: ");
    assert_eq!(m.cursor_line(), "[sudo] password for alice: ");
    assert!(opnterm_term::sudo::is_sudo_prompt(&m.cursor_line()));
    m.feed(b"\r\nfile1  file2\r\nalice@box:~$ ");
    assert!(!opnterm_term::sudo::is_sudo_prompt(&m.cursor_line()));
}
