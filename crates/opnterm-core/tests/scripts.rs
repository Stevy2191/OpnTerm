// SPDX-License-Identifier: GPL-3.0-or-later
//! The script library (#18): import, edit and export byte-for-byte,
//! kinds, parameters, limits and colouring.

use opnterm_core::ids::WorkspaceId;
use opnterm_core::scripts::*;

const SH: &[u8] = b"#!/bin/bash\n# @description Update the packages\n# @param pkg The package to pin\nset -euo pipefail\napt-get install -y {pkg}  # pinned\necho \"done ${HOME} $1\"\n";

/// A PowerShell file as Windows saves it: UTF-16 LE with a byte order
/// mark and CRLF line ends.
fn ps1() -> Vec<u8> {
    let text = "<#\r\n@description Restart a service\r\n#>\r\nparam([string]$Name)\r\nRestart-Service -Name {service}\r\nWrite-Host \"ok $Name\"\r\n";
    let mut b = vec![0xFF, 0xFE];
    b.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
    b
}

const RHAI: &[u8] = b"// @description Back up a switch\n// @param host The switch\nlet out = capture(\"show run\");\nwrite_file(`${host}.txt`, out); // {not_a_param}\n";

#[test]
fn import_edit_export_byte_for_byte() {
    let ws = WorkspaceId::new();
    for (file, bytes, kind, enc) in [
        (
            "update.sh",
            SH.to_vec(),
            ScriptKind::Bash,
            ScriptEncoding::Utf8,
        ),
        (
            "restart.ps1",
            ps1(),
            ScriptKind::PowerShell,
            ScriptEncoding::Utf16Le,
        ),
        (
            "backup.rhai",
            RHAI.to_vec(),
            ScriptKind::Rhai,
            ScriptEncoding::Utf8,
        ),
    ] {
        let s = import(ws, file, &bytes).unwrap();
        assert_eq!((s.kind, s.encoding), (kind, enc), "{file}");
        assert_eq!(export_name(&s), file);
        assert_eq!(encode(&s), bytes, "{file} exports as imported");
        // Through JSON (the vault record) and back.
        let back: Script = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(encode(&back), bytes);
        // Edited, it keeps its encoding.
        let mut e = s.clone();
        e.body.push_str("# more\n");
        let out = encode(&e);
        assert_eq!(decode(&out).unwrap(), (e.body.clone(), enc));
    }
    let s = import(ws, "update.sh", SH).unwrap();
    assert_eq!(s.name, "update");
    assert_eq!(s.description, "Update the packages");
    // A UTF-8 file with a byte order mark keeps it.
    let bom = [&[0xEF, 0xBB, 0xBF][..], b"Get-Date\n"].concat();
    let s = import(ws, "C:\\scripts\\d.ps1", &bom).unwrap();
    assert_eq!(
        (s.file_name.as_str(), s.encoding),
        ("d.ps1", ScriptEncoding::Utf8Bom)
    );
    assert_eq!(s.body, "Get-Date\n");
    assert_eq!(encode(&s), bom);
}

#[test]
fn parameters_are_listed() {
    let ws = WorkspaceId::new();
    let names = |b: &[u8], f: &str| {
        parameters(&import(ws, f, b).unwrap())
            .into_iter()
            .map(|p| (p.name, p.description))
            .collect::<Vec<_>>()
    };
    // Declared first, then {name} placeholders; not ${HOME}.
    assert_eq!(
        names(SH, "u.sh"),
        [("pkg".into(), "The package to pin".into())]
    );
    assert_eq!(
        names(&ps1(), "r.ps1"),
        [("service".to_string(), String::new())]
    );
    // Rhai's own braces are not parameters: only @param lines.
    assert_eq!(
        names(RHAI, "b.rhai"),
        [("host".into(), "The switch".into())]
    );
    let py = b"#!/usr/bin/env python3\n# @param user Who\nprint(f\"hi {user} {other}\")\n";
    assert_eq!(names(py, "x.py"), [("user".into(), "Who".into())]);
}

#[test]
fn refused_files() {
    let ws = WorkspaceId::new();
    let big = vec![b'#'; MAX_SCRIPT_BYTES + 1];
    assert!(matches!(
        import(ws, "a.sh", &big),
        Err(ScriptError::TooLarge { .. })
    ));
    assert_eq!(
        import(ws, "a.sh", &[0xFF, 0x00, 0x01]),
        Err(ScriptError::NotText)
    );
    assert_eq!(import(ws, "a.sh", b"ab\0cd"), Err(ScriptError::NotText));
    assert_eq!(
        import(ws, "notes.txt", b"hello"),
        Err(ScriptError::UnknownKind)
    );
    // A file named by its shebang alone.
    let s = import(ws, "deploy", b"#!/usr/bin/env python3\nprint(1)\n").unwrap();
    assert_eq!(
        (s.kind, export_name(&s).as_str()),
        (ScriptKind::Python, "deploy")
    );
    // Checked before saving: a name, and the size.
    let mut s = new_script(ws, "  ", ScriptKind::Shell);
    assert_eq!(check(&s), Err(ScriptError::NoName));
    s.name = "big".into();
    s.body = "\"".repeat(MAX_SCRIPT_BYTES - 10);
    // Fits as a file, but its quotes double as JSON: too large to sync.
    assert!(matches!(check(&s), Err(ScriptError::TooLarge { .. })));
}

#[test]
fn new_duplicate_and_names() {
    let ws = WorkspaceId::new();
    let s = new_script(ws, "Back up etc", ScriptKind::Bash);
    assert_eq!(s.file_name, "Back-up-etc.sh");
    assert_eq!(parameters(&s)[0].name, "name");
    let d = duplicate(&s);
    assert_ne!(d.id, s.id);
    assert_eq!(
        (d.name.as_str(), d.file_name.as_str()),
        ("Back up etc copy", "Back-up-etc-copy.sh")
    );
    // The kind changed: exported with the new extension.
    let mut p = s.clone();
    p.kind = ScriptKind::Python;
    assert_eq!(export_name(&p), "Back-up-etc.py");
    let list = vec![d.clone(), s.clone()];
    assert_eq!(sorted(&list)[0].id, s.id);
}

#[test]
fn colouring() {
    let text = "# @param x X\nif [ \"$1\" = 'a' ]; then echo {x} ${HOME} 42; fi\n";
    let spans = highlight(ScriptKind::Bash, text);
    let of = |t: Token| -> Vec<&str> {
        spans
            .iter()
            .filter(|(_, k)| *k == t)
            .map(|(r, _)| &text[r.clone()])
            .collect()
    };
    assert_eq!(of(Token::Param), ["@param", "{x}"]);
    // Variables inside double quotes show as variables.
    assert_eq!(of(Token::String), ["\"", "\"", "'a'"]);
    assert_eq!(of(Token::Variable), ["$1", "${HOME}"]);
    let q = "echo \"to {host}: $USER \\$x\" '{raw} $y'\n";
    let spans = highlight(ScriptKind::Bash, q);
    let got: Vec<(&str, Token)> = spans.iter().map(|(r, t)| (&q[r.clone()], *t)).collect();
    assert_eq!(
        got,
        [
            ("echo", Token::Keyword),
            ("\"to ", Token::String),
            ("{host}", Token::Param),
            (": ", Token::String),
            ("$USER", Token::Variable),
            (" \\$x\"", Token::String),
            ("'{raw} $y'", Token::String),
        ]
    );
    assert_eq!(of(Token::Keyword), ["if", "then", "echo", "fi"]);
    assert_eq!(of(Token::Number), ["42"]);
    // In order, not overlapping, on character boundaries.
    for w in spans.windows(2) {
        assert!(w[0].0.end <= w[1].0.start);
    }
    let ps = "<# note #>\nGet-Item $env:PATH # é\n";
    let spans = highlight(ScriptKind::PowerShell, ps);
    assert_eq!(&ps[spans[0].0.clone()], "<# note #>");
    assert!(
        spans
            .iter()
            .any(|(r, t)| *t == Token::Variable && &ps[r.clone()] == "$env:PATH")
    );
    let py = "s = '''a\nb'''\nx = 1 # c\n";
    let spans = highlight(ScriptKind::Python, py);
    assert_eq!(&py[spans[0].0.clone()], "'''a\nb'''");
    let rh = "let a = `x${b}`; /* c */ // d\n";
    let k: Vec<Token> = highlight(ScriptKind::Rhai, rh)
        .into_iter()
        .map(|(_, t)| t)
        .collect();
    assert_eq!(
        k,
        [
            Token::Keyword,
            Token::String,
            Token::Comment,
            Token::Comment
        ]
    );
}

#[test]
fn editors_keep_line_ends() {
    let crlf = "a\r\nb\r\n";
    assert_eq!(editor_text(crlf), "a\nb\n");
    // Unchanged: the original, byte-for-byte.
    assert_eq!(from_editor(crlf, "a\nb\n"), crlf);
    // Changed: CRLF again.
    assert_eq!(from_editor(crlf, "a\nc\n"), "a\r\nc\r\n");
    assert_eq!(from_editor("a\nb\n", "a\nc\r\n"), "a\nc\n");
    // A mostly-LF file stays LF.
    assert_eq!(from_editor("a\nb\nc\r\n", "x\n"), "x\n");
}

#[test]
fn kind_keys_match_the_record() {
    for k in ScriptKind::ALL {
        assert_eq!(
            serde_json::to_string(&k).unwrap(),
            format!("\"{}\"", k.key())
        );
        assert_eq!(ScriptKind::from_key(k.key()), Some(k));
    }
}
