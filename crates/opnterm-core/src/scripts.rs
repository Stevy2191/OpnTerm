// SPDX-License-Identifier: GPL-3.0-or-later
//! The script library (#18): your own shell, PowerShell, Python and Rhai
//! files, kept per workspace in the vault and synced like snippets. A
//! script keeps the file's text encoding, so it exports byte-for-byte as
//! imported. Its kind comes from the file name or the shebang; its
//! parameters are `@param` lines at the top of the file, and for shell and
//! PowerShell also `{name}` placeholders as in snippets. [`highlight`]
//! colours a script for the editors. Running scripts is #19.

use serde::{Deserialize, Serialize};

use crate::ids::{ScriptId, WorkspaceId};

/// The largest file the library takes. Smaller than a synced item may be
/// (256 KiB), as the stored record escapes the text.
pub const MAX_SCRIPT_BYTES: usize = 128 * 1024;

/// The most a script record may take as JSON to still sync.
const MAX_RECORD_BYTES: usize = 240 * 1024;

/// Shown with host scripts.
pub const HOST_SCRIPT_WARNING: &str =
    "Host scripts run on the host with the rights of the user OpnTerm signs in as.";

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ScriptKind {
    /// POSIX `sh`.
    Shell,
    Bash,
    PowerShell,
    Python,
    /// A device script: Rhai, run inside OpnTerm against a session.
    Rhai,
}

impl ScriptKind {
    pub const ALL: [ScriptKind; 5] = [
        ScriptKind::Shell,
        ScriptKind::Bash,
        ScriptKind::PowerShell,
        ScriptKind::Python,
        ScriptKind::Rhai,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ScriptKind::Shell => "Shell (sh)",
            ScriptKind::Bash => "Bash",
            ScriptKind::PowerShell => "PowerShell",
            ScriptKind::Python => "Python",
            ScriptKind::Rhai => "Rhai (device)",
        }
    }

    /// The name kept in the vault record ("bash", "powershell"...).
    pub fn key(self) -> &'static str {
        match self {
            ScriptKind::Shell => "shell",
            ScriptKind::Bash => "bash",
            ScriptKind::PowerShell => "powershell",
            ScriptKind::Python => "python",
            ScriptKind::Rhai => "rhai",
        }
    }

    pub fn from_key(key: &str) -> Option<ScriptKind> {
        Self::ALL.into_iter().find(|k| k.key() == key)
    }

    /// The file extension, without the dot.
    pub fn extension(self) -> &'static str {
        match self {
            ScriptKind::Shell | ScriptKind::Bash => "sh",
            ScriptKind::PowerShell => "ps1",
            ScriptKind::Python => "py",
            ScriptKind::Rhai => "rhai",
        }
    }

    /// Runs on the host over SSH (not inside OpnTerm).
    pub fn on_host(self) -> bool {
        self != ScriptKind::Rhai
    }

    /// `{name}` placeholders are parameters (not the language's own braces).
    fn braces_are_params(self) -> bool {
        matches!(
            self,
            ScriptKind::Shell | ScriptKind::Bash | ScriptKind::PowerShell
        )
    }

    /// The kind of a file, from its name, then its shebang; `None` when
    /// neither says.
    pub fn detect(file_name: &str, text: &str) -> Option<ScriptKind> {
        let ext = file_name
            .rsplit_once('.')
            .map(|(_, e)| e.to_ascii_lowercase())
            .unwrap_or_default();
        let by_ext = match ext.as_str() {
            "ps1" | "psm1" => Some(ScriptKind::PowerShell),
            "py" => Some(ScriptKind::Python),
            "rhai" => Some(ScriptKind::Rhai),
            "bash" => Some(ScriptKind::Bash),
            _ => None,
        };
        if by_ext.is_some() {
            return by_ext;
        }
        let first = text
            .trim_start_matches('\u{feff}')
            .lines()
            .next()
            .unwrap_or("");
        if let Some(bang) = first.strip_prefix("#!") {
            // `#!/usr/bin/env -S python3 -u` names the interpreter last of
            // the words before its options.
            let words: Vec<&str> = bang.split_whitespace().collect();
            let prog = match words.first() {
                Some(w) if w.ends_with("/env") => {
                    words.iter().skip(1).find(|w| !w.starts_with('-')).copied()
                }
                w => w.copied(),
            }
            .unwrap_or("");
            let prog = prog.rsplit('/').next().unwrap_or(prog);
            if prog == "bash" {
                return Some(ScriptKind::Bash);
            }
            if prog.starts_with("python") {
                return Some(ScriptKind::Python);
            }
            if prog == "pwsh" || prog.starts_with("powershell") {
                return Some(ScriptKind::PowerShell);
            }
            if matches!(prog, "sh" | "dash" | "ash" | "ksh" | "zsh") {
                return Some(ScriptKind::Shell);
            }
        }
        (ext == "sh").then_some(ScriptKind::Shell)
    }
}

/// How the file's text was encoded; export writes it back the same way.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ScriptEncoding {
    #[default]
    Utf8,
    /// UTF-8 starting with a byte order mark (common for `.ps1`).
    Utf8Bom,
    Utf16Le,
    Utf16Be,
}

/// The built-in script that saves a switch's config (#161). It is not in
/// anyone's library; runs of it are found again by this id.
pub const SAVE_CONFIG_ID: ScriptId = ScriptId(uuid::Uuid::from_u128(
    0x6f70_6e74_6572_6d00_8000_0000_0000_0161,
));

/// A script in the library.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Script {
    pub id: ScriptId,
    pub workspace: WorkspaceId,
    pub name: String,
    #[serde(default)]
    pub description: String,
    pub kind: ScriptKind,
    /// The file name it was imported from (or will export as).
    pub file_name: String,
    /// The text, without a byte order mark.
    pub body: String,
    #[serde(default)]
    pub encoding: ScriptEncoding,
    /// For devices of this highlighting profile ("Show for", as snippets;
    /// `None`: any device).
    #[serde(default)]
    pub profile: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ScriptError {
    TooLarge { bytes: usize },
    NotText,
    UnknownKind,
    NoName,
}

impl std::fmt::Display for ScriptError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ScriptError::TooLarge { bytes } => write!(
                f,
                "This script is {} KiB; the library takes scripts up to {} KiB.",
                bytes.div_ceil(1024),
                MAX_SCRIPT_BYTES / 1024
            ),
            ScriptError::NotText => f.write_str(
                "This file is not text (UTF-8, or UTF-16 with a byte order mark), so it is not a script the library takes.",
            ),
            ScriptError::UnknownKind => f.write_str(
                "OpnTerm takes .sh, .bash, .ps1, .py and .rhai files, or a file whose first line names sh, bash, python or pwsh.",
            ),
            ScriptError::NoName => f.write_str("Give the script a name."),
        }
    }
}

impl std::error::Error for ScriptError {}

/// The text of a file and how it was encoded.
pub fn decode(bytes: &[u8]) -> Result<(String, ScriptEncoding), ScriptError> {
    if let Some(rest) = bytes.strip_prefix(&[0xEF, 0xBB, 0xBF]) {
        let s = std::str::from_utf8(rest).map_err(|_| ScriptError::NotText)?;
        return Ok((s.to_string(), ScriptEncoding::Utf8Bom));
    }
    let utf16 = |rest: &[u8], le: bool| -> Result<String, ScriptError> {
        if !rest.len().is_multiple_of(2) {
            return Err(ScriptError::NotText);
        }
        let units = rest.as_chunks::<2>().0.iter().map(|c| {
            if le {
                u16::from_le_bytes(*c)
            } else {
                u16::from_be_bytes(*c)
            }
        });
        char::decode_utf16(units)
            .collect::<Result<String, _>>()
            .map_err(|_| ScriptError::NotText)
    };
    if let Some(rest) = bytes.strip_prefix(&[0xFF, 0xFE]) {
        return Ok((utf16(rest, true)?, ScriptEncoding::Utf16Le));
    }
    if let Some(rest) = bytes.strip_prefix(&[0xFE, 0xFF]) {
        return Ok((utf16(rest, false)?, ScriptEncoding::Utf16Be));
    }
    let s = std::str::from_utf8(bytes).map_err(|_| ScriptError::NotText)?;
    // NUL bytes: a binary file that happens to be valid UTF-8.
    if s.contains('\0') {
        return Err(ScriptError::NotText);
    }
    Ok((s.to_string(), ScriptEncoding::Utf8))
}

/// The file's bytes, encoded as it was imported.
pub fn encode(s: &Script) -> Vec<u8> {
    encode_text(&s.body, s.encoding)
}

/// `text` as a file's bytes (what [`decode`] read).
pub fn encode_text(text: &str, encoding: ScriptEncoding) -> Vec<u8> {
    match encoding {
        ScriptEncoding::Utf8 => text.as_bytes().to_vec(),
        ScriptEncoding::Utf8Bom => [&[0xEF, 0xBB, 0xBF][..], text.as_bytes()].concat(),
        ScriptEncoding::Utf16Le => {
            let mut out = vec![0xFF, 0xFE];
            out.extend(text.encode_utf16().flat_map(u16::to_le_bytes));
            out
        }
        ScriptEncoding::Utf16Be => {
            let mut out = vec![0xFE, 0xFF];
            out.extend(text.encode_utf16().flat_map(u16::to_be_bytes));
            out
        }
    }
}

/// A script made from an imported file, named after it; its description
/// from an `@description` line.
pub fn import(ws: WorkspaceId, file_name: &str, bytes: &[u8]) -> Result<Script, ScriptError> {
    if bytes.len() > MAX_SCRIPT_BYTES {
        return Err(ScriptError::TooLarge { bytes: bytes.len() });
    }
    let (body, encoding) = decode(bytes)?;
    let kind = ScriptKind::detect(file_name, &body).ok_or(ScriptError::UnknownKind)?;
    let file_name = file_name
        .rsplit(['/', '\\'])
        .next()
        .unwrap_or(file_name)
        .to_string();
    let name = file_name
        .rsplit_once('.')
        .map_or(file_name.as_str(), |(stem, _)| stem)
        .to_string();
    let mut s = Script {
        id: ScriptId::new(),
        workspace: ws,
        name: if name.is_empty() {
            file_name.clone()
        } else {
            name
        },
        description: String::new(),
        kind,
        file_name,
        body,
        encoding,
        profile: None,
    };
    s.description = header(&s).description.unwrap_or_default();
    Ok(s)
}

/// A new, empty script of `kind`.
pub fn new_script(ws: WorkspaceId, name: &str, kind: ScriptKind) -> Script {
    let body = match kind {
        ScriptKind::Shell => {
            "#!/bin/sh\n# @description \n# @param name What to ask for\nset -eu\n\n"
        }
        ScriptKind::Bash => {
            "#!/bin/bash\n# @description \n# @param name What to ask for\nset -euo pipefail\n\n"
        }
        ScriptKind::PowerShell => "# @description \n# @param name What to ask for\n\n",
        ScriptKind::Python => {
            "#!/usr/bin/env python3\n# @description \n# @param name What to ask for\n\n"
        }
        ScriptKind::Rhai => "// @description \n// @param name What to ask for\n\n",
    };
    Script {
        id: ScriptId::new(),
        workspace: ws,
        name: name.to_string(),
        description: String::new(),
        kind,
        file_name: file_name_for(name, kind),
        body: body.to_string(),
        encoding: ScriptEncoding::Utf8,
        profile: None,
    }
}

/// A copy of `s` under a new id, named "… copy".
pub fn duplicate(s: &Script) -> Script {
    let name = format!("{} copy", s.name);
    Script {
        id: ScriptId::new(),
        file_name: file_name_for(&name, s.kind),
        name,
        ..s.clone()
    }
}

/// `name` as a file name with `kind`'s extension.
pub fn file_name_for(name: &str, kind: ScriptKind) -> String {
    let stem: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '-'
            }
        })
        .collect();
    let stem = stem.trim_matches(['-', '.']);
    format!(
        "{}.{}",
        if stem.is_empty() { "script" } else { stem },
        kind.extension()
    )
}

/// The file name to export as: the imported one (with the kind's
/// extension if the kind changed).
pub fn export_name(s: &Script) -> String {
    let ext = s
        .file_name
        .rsplit_once('.')
        .map(|(_, e)| e.to_ascii_lowercase());
    let fits = match (ext.as_deref(), s.kind) {
        (Some("sh" | "bash"), ScriptKind::Shell | ScriptKind::Bash) => true,
        (Some("ps1" | "psm1"), ScriptKind::PowerShell) => true,
        (Some(e), k) => e == k.extension(),
        // A file without an extension that its shebang named.
        (None, k) => ScriptKind::detect(&s.file_name, &s.body) == Some(k),
    };
    if fits {
        s.file_name.clone()
    } else {
        file_name_for(&s.name, s.kind)
    }
}

/// The text an editor shows: line ends as `\n` (editors and browsers
/// turn `\r\n` into `\n`).
pub fn editor_text(body: &str) -> String {
    body.replace("\r\n", "\n")
}

/// The body to save from an editor's text: the original when nothing
/// changed (so it stays byte-for-byte), else the text with the original's
/// `\r\n` line ends back when it used them.
pub fn from_editor(original: &str, edited: &str) -> String {
    let edited = edited.replace("\r\n", "\n");
    if edited == editor_text(original) {
        return original.to_string();
    }
    let crlf = original.matches("\r\n").count();
    if crlf > 0 && crlf * 2 >= original.matches('\n').count() {
        edited.replace('\n', "\r\n")
    } else {
        edited
    }
}

/// Checks a script before it is saved: a name, and small enough to sync.
pub fn check(s: &Script) -> Result<(), ScriptError> {
    if s.name.trim().is_empty() {
        return Err(ScriptError::NoName);
    }
    let bytes = encode(s).len();
    if bytes > MAX_SCRIPT_BYTES {
        return Err(ScriptError::TooLarge { bytes });
    }
    let json = serde_json::to_vec(s).map_or(usize::MAX, |j| j.len());
    if json > MAX_RECORD_BYTES {
        return Err(ScriptError::TooLarge {
            bytes: bytes.max(MAX_SCRIPT_BYTES + 1),
        });
    }
    Ok(())
}

/// A parameter a script asks for when it runs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    pub description: String,
}

#[derive(Default)]
struct Header {
    description: Option<String>,
    params: Vec<Param>,
}

/// The comment lines at the top of the file (after a shebang), without
/// their comment marks.
fn top_comments(s: &Script) -> Vec<&str> {
    let mark: &[&str] = if s.kind == ScriptKind::Rhai {
        &["//"]
    } else {
        &["#"]
    };
    let mut out = Vec::new();
    for (i, line) in s.body.lines().enumerate() {
        let t = line.trim();
        if i == 0 && t.starts_with("#!") {
            continue;
        }
        if t.is_empty() {
            if out.is_empty() {
                continue;
            }
            break;
        }
        // PowerShell's block comment markers and `param(` end nothing yet.
        if s.kind == ScriptKind::PowerShell && (t == "<#" || t == "#>") {
            continue;
        }
        match mark.iter().find_map(|m| t.strip_prefix(m)) {
            Some(rest) => out.push(rest.trim_start_matches(['#', '/']).trim()),
            None if s.kind == ScriptKind::PowerShell && t.starts_with('@') => out.push(t),
            None => break,
        }
    }
    out
}

fn header(s: &Script) -> Header {
    let mut h = Header::default();
    for line in top_comments(s) {
        if let Some(rest) = line.strip_prefix("@description") {
            let d = rest.trim();
            if !d.is_empty() {
                h.description = Some(d.to_string());
            }
        } else if let Some(rest) = line.strip_prefix("@param") {
            let rest = rest.trim();
            let (name, description) = rest.split_once(char::is_whitespace).unwrap_or((rest, ""));
            let ok = name
                .chars()
                .next()
                .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
                && name
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
            if ok && !h.params.iter().any(|p| p.name == name) {
                h.params.push(Param {
                    name: name.to_string(),
                    description: description.trim().to_string(),
                });
            }
        }
    }
    h
}

/// The parameters `s` asks for: its `@param` lines, then (shell and
/// PowerShell) the `{name}` placeholders not declared.
pub fn parameters(s: &Script) -> Vec<Param> {
    let mut params = header(s).params;
    if s.kind.braces_are_params() {
        for n in crate::snippets::placeholders(&s.body) {
            if !params.iter().any(|p| p.name == n) {
                params.push(Param {
                    name: n,
                    description: String::new(),
                });
            }
        }
    }
    params
}

/// The library's scripts in order: by name.
pub fn sorted(scripts: &[Script]) -> Vec<&Script> {
    let mut v: Vec<&Script> = scripts.iter().collect();
    v.sort_by(|a, b| crate::order::natural_cmp(&a.name, &b.name));
    v
}

/// "12.3 KiB": a script's size as exported.
pub fn size_text(s: &Script) -> String {
    let b = encode(s).len();
    if b < 1024 {
        format!("{b} bytes")
    } else {
        format!("{:.1} KiB", b as f64 / 1024.0)
    }
}

// ----- syntax colouring -----

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Token {
    Comment,
    String,
    Keyword,
    Variable,
    Number,
    /// A `{name}` parameter, or an `@param`/`@description` tag.
    Param,
}

impl Token {
    /// The class name the web page styles.
    pub fn class(self) -> &'static str {
        match self {
            Token::Comment => "comment",
            Token::String => "string",
            Token::Keyword => "keyword",
            Token::Variable => "variable",
            Token::Number => "number",
            Token::Param => "param",
        }
    }
}

const SH_WORDS: &[&str] = &[
    "if", "then", "else", "elif", "fi", "for", "while", "until", "do", "done", "case", "esac",
    "in", "function", "return", "exit", "local", "export", "readonly", "set", "unset", "shift",
    "break", "continue", "echo", "printf", "read", "source", "trap", "eval", "exec", "test",
];
const PS_WORDS: &[&str] = &[
    "if", "else", "elseif", "foreach", "for", "while", "do", "until", "switch", "function",
    "param", "return", "exit", "break", "continue", "try", "catch", "finally", "throw", "begin",
    "process", "end", "filter", "in", "trap", "class", "enum",
];
const PY_WORDS: &[&str] = &[
    "def", "class", "if", "elif", "else", "for", "while", "in", "not", "and", "or", "is", "return",
    "import", "from", "as", "with", "try", "except", "finally", "raise", "pass", "break",
    "continue", "lambda", "yield", "None", "True", "False", "global", "nonlocal", "async", "await",
    "assert", "del",
];
const RHAI_WORDS: &[&str] = &[
    "let", "const", "fn", "if", "else", "while", "loop", "for", "in", "do", "until", "return",
    "break", "continue", "throw", "try", "catch", "switch", "true", "false", "import", "export",
    "as", "private", "this",
];

/// Coloured spans of `text` as byte ranges, in order and not overlapping.
pub fn highlight(kind: ScriptKind, text: &str) -> Vec<(std::ops::Range<usize>, Token)> {
    let b = text.as_bytes();
    let words: &[&str] = match kind {
        ScriptKind::Shell | ScriptKind::Bash => SH_WORDS,
        ScriptKind::PowerShell => PS_WORDS,
        ScriptKind::Python => PY_WORDS,
        ScriptKind::Rhai => RHAI_WORDS,
    };
    let hash_comments = kind != ScriptKind::Rhai;
    let dollar_vars = matches!(
        kind,
        ScriptKind::Shell | ScriptKind::Bash | ScriptKind::PowerShell
    );
    let mut out = Vec::new();
    let mut i = 0;
    let n = b.len();
    let word_char = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
    // The end of the line starting at `from`.
    let eol = |from: usize| {
        b[from..]
            .iter()
            .position(|&c| c == b'\n')
            .map_or(n, |p| from + p)
    };
    // {name} parameters (shell and PowerShell), not ${VAR}: their end.
    let param_at = |i: usize| -> Option<usize> {
        if b[i] != b'{' || !kind.braces_are_params() || (i > 0 && b[i - 1] == b'$') {
            return None;
        }
        let close = text[i + 1..].find('}')?;
        let name = &text[i + 1..i + 1 + close];
        let ok = name
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic() || c == '_')
            && name
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
        ok.then_some(i + close + 2)
    };
    // $variables and ${...}: their end.
    let var_at = |i: usize| -> Option<usize> {
        if b[i] != b'$' || !dollar_vars || i + 1 >= n {
            return None;
        }
        let end = if b[i + 1] == b'{' {
            text[i..].find('}').map_or(n, |p| i + p + 1)
        } else {
            let mut j = i + 1;
            while j < n && (word_char(b[j]) || (kind == ScriptKind::PowerShell && b[j] == b':')) {
                j += 1;
            }
            if j == i + 1 && matches!(b[j], b'?' | b'#' | b'@' | b'*' | b'!' | b'$' | b'-') {
                j += 1;
            }
            j
        };
        (end > i + 1).then_some(end)
    };
    while i < n {
        let c = b[i];
        // Comments (with @param / @description tags marked inside).
        let line_comment = (hash_comments && c == b'#' && !(i > 0 && b[i - 1] == b'$'))
            || (kind == ScriptKind::Rhai && text[i..].starts_with("//"));
        if kind == ScriptKind::PowerShell && text[i..].starts_with("<#") {
            let end = text[i + 2..].find("#>").map_or(n, |p| i + 2 + p + 2);
            out.push((i..end, Token::Comment));
            i = end;
            continue;
        }
        if kind == ScriptKind::Rhai && text[i..].starts_with("/*") {
            let end = text[i + 2..].find("*/").map_or(n, |p| i + 2 + p + 2);
            out.push((i..end, Token::Comment));
            i = end;
            continue;
        }
        if line_comment {
            let end = eol(i);
            let line = &text[i..end];
            match ["@param", "@description"]
                .iter()
                .find_map(|t| line.find(t).map(|p| (p, t.len())))
            {
                Some((p, len)) => {
                    out.push((i..i + p, Token::Comment));
                    out.push((i + p..i + p + len, Token::Param));
                    out.push((i + p + len..end, Token::Comment));
                }
                None => out.push((i..end, Token::Comment)),
            }
            i = end;
            continue;
        }
        // Strings (Python's triple quotes; shell's single quotes are raw).
        if c == b'"' || c == b'\'' || (kind == ScriptKind::Rhai && c == b'`') {
            let triple = kind == ScriptKind::Python && b[i..].starts_with(&[c, c, c]);
            let end = if triple {
                let q = [c, c, c];
                b[i + 3..]
                    .windows(3)
                    .position(|w| w == q)
                    .map_or(n, |p| i + 3 + p + 3)
            } else {
                let mut j = i + 1;
                let raw = c == b'\'' && dollar_vars;
                while j < n && b[j] != c && b[j] != b'\n' {
                    if b[j] == b'\\' && !raw {
                        j += 1;
                    }
                    j += 1;
                }
                (j + 1).min(n)
            };
            // Shell and PowerShell put parameters and variables in double
            // quotes: those show as themselves.
            if c == b'"' && dollar_vars {
                let (mut from, mut j) = (i, i + 1);
                while j < end {
                    let inner = param_at(j)
                        .map(|e| (e, Token::Param))
                        .or_else(|| var_at(j).map(|e| (e, Token::Variable)))
                        .filter(|(e, _)| *e <= end);
                    match inner {
                        Some((e, tok)) => {
                            if from < j {
                                out.push((from..j, Token::String));
                            }
                            out.push((j..e, tok));
                            (from, j) = (e, e);
                        }
                        None => j += if b[j] == b'\\' { 2 } else { 1 },
                    }
                }
                if from < end {
                    out.push((from..end, Token::String));
                }
            } else {
                out.push((i..end, Token::String));
            }
            i = end;
            continue;
        }
        if let Some(end) = param_at(i) {
            out.push((i..end, Token::Param));
            i = end;
            continue;
        }
        if let Some(end) = var_at(i) {
            out.push((i..end, Token::Variable));
            i = end;
            continue;
        }
        // Words: keywords and numbers.
        if word_char(c) && !(i > 0 && (word_char(b[i - 1]) || b[i - 1] == b'-')) {
            let mut j = i;
            while j < n && (word_char(b[j]) || b[j] == b'.' && c.is_ascii_digit()) {
                j += 1;
            }
            let w = &text[i..j];
            let followed_by_dash = j < n && b[j] == b'-';
            if c.is_ascii_digit() {
                out.push((i..j, Token::Number));
            } else if !followed_by_dash
                && (words.contains(&w)
                    || (kind == ScriptKind::PowerShell
                        && words.iter().any(|k| k.eq_ignore_ascii_case(w))))
            {
                out.push((i..j, Token::Keyword));
            }
            i = j;
            continue;
        }
        // Step one whole character.
        i += text[i..].chars().next().map_or(1, char::len_utf8);
    }
    out.retain(|(r, _)| !r.is_empty());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn kinds() {
        let k = |f: &str, t: &str| ScriptKind::detect(f, t);
        assert_eq!(k("a.ps1", ""), Some(ScriptKind::PowerShell));
        assert_eq!(k("a.PY", ""), Some(ScriptKind::Python));
        assert_eq!(k("a.sh", "#!/bin/bash\n"), Some(ScriptKind::Bash));
        assert_eq!(k("a.sh", "echo hi\n"), Some(ScriptKind::Shell));
        assert_eq!(
            k("update", "#!/usr/bin/env -S python3 -u\n"),
            Some(ScriptKind::Python)
        );
        assert_eq!(
            k("x", "#!/usr/bin/env pwsh\n"),
            Some(ScriptKind::PowerShell)
        );
        assert_eq!(k("x.txt", "hello"), None);
    }

    #[test]
    fn file_names() {
        assert_eq!(
            file_name_for("Back up /etc", ScriptKind::Bash),
            "Back-up--etc.sh"
        );
        assert_eq!(file_name_for("  ", ScriptKind::Rhai), "script.rhai");
    }
}
