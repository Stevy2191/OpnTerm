// SPDX-License-Identifier: GPL-3.0-or-later
//! What a file open in the editor is written in, and its colours (#157),
//! one line at a time: only the lines in view are coloured.

use std::ops::Range;

use crate::scripts::{ScriptKind, Token, highlight};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CodeLang {
    Script(ScriptKind),
    /// `key = value` with `[sections]`: ini, systemd units, toml, .env.
    Ini,
    Yaml,
    Json,
    /// `keyword value …`: nginx, sshd_config, Apache, HAProxy, crontabs.
    Conf,
    Plain,
}

impl CodeLang {
    /// From the file's name, else its first line.
    pub fn detect(path: &str, text: &str) -> CodeLang {
        let name = path.rsplit('/').next().unwrap_or(path).to_lowercase();
        let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
        match ext {
            "yml" | "yaml" => return CodeLang::Yaml,
            "json" | "jsonc" => return CodeLang::Json,
            "ini" | "toml" | "env" | "service" | "timer" | "socket" | "mount" | "target"
            | "network" | "netdev" | "link" | "desktop" | "properties" | "repo" | "cnf" => {
                return CodeLang::Ini;
            }
            "txt" | "md" | "log" | "csv" => return CodeLang::Plain,
            _ => {}
        }
        if name.starts_with(".env") {
            return CodeLang::Ini;
        }
        if matches!(
            name.as_str(),
            ".bashrc" | ".bash_profile" | ".bash_aliases" | ".profile" | ".zshrc" | ".zprofile"
        ) {
            return CodeLang::Script(ScriptKind::Bash);
        }
        if let Some(k) = ScriptKind::detect(&name, text) {
            return CodeLang::Script(k);
        }
        let conf = matches!(ext, "conf" | "cfg" | "config" | "rules")
            || name.ends_with("_config")
            || path.starts_with("/etc/")
            || matches!(name.as_str(), "dockerfile" | "caddyfile" | "makefile");
        if !conf {
            return CodeLang::Plain;
        }
        // Many .conf files are `key = value`: the first line that says.
        for l in text.lines().take(200).map(str::trim) {
            if l.is_empty() || l.starts_with(['#', ';']) {
                continue;
            }
            if l.starts_with('[') && l.ends_with(']') {
                return CodeLang::Ini;
            }
            let key = l.split(['=', ' ', '\t']).next().unwrap_or("");
            return if l[key.len()..].trim_start().starts_with('=') {
                CodeLang::Ini
            } else {
                CodeLang::Conf
            };
        }
        CodeLang::Conf
    }

    pub fn label(self) -> &'static str {
        match self {
            CodeLang::Script(k) => k.label(),
            CodeLang::Ini => "INI",
            CodeLang::Yaml => "YAML",
            CodeLang::Json => "JSON",
            CodeLang::Conf => "Config",
            CodeLang::Plain => "Plain text",
        }
    }

    /// The coloured parts of one line, in bytes, in order.
    pub fn colour(self, line: &str) -> Vec<(Range<usize>, Token)> {
        match self {
            CodeLang::Plain => Vec::new(),
            CodeLang::Script(k) => highlight(k, line),
            _ => self.colour_config(line),
        }
    }

    fn colour_config(self, line: &str) -> Vec<(Range<usize>, Token)> {
        let b = line.as_bytes();
        let n = b.len();
        let mut out = Vec::new();
        let start = n - line.trim_start().len();
        let rest = line[start..].trim_end();
        let comment = match self {
            CodeLang::Json => rest.starts_with("//"),
            CodeLang::Ini => rest.starts_with(['#', ';']),
            _ => rest.starts_with('#'),
        };
        if comment {
            return vec![(start..n, Token::Comment)];
        }
        let section = self == CodeLang::Ini && rest.starts_with('[') && rest.ends_with(']');
        if section || (self == CodeLang::Yaml && rest == "---") {
            return vec![(start..start + rest.len(), Token::Variable)];
        }
        let mut i = start;
        if let Some(key) = self.key(line, start) {
            i = key.end;
            out.push((key, Token::Keyword));
        }
        let word = |c: u8| c.is_ascii_alphanumeric() || c == b'_';
        while i < n {
            let c = b[i];
            let spaced = i == 0 || b[i - 1].is_ascii_whitespace();
            if c == b'#' && spaced && self != CodeLang::Json {
                out.push((i..n, Token::Comment));
                break;
            }
            // An apostrophe inside a word is not a quote.
            let quote =
                c == b'"' || (c == b'\'' && self != CodeLang::Json && !(i > 0 && word(b[i - 1])));
            if quote {
                let mut j = i + 1;
                while j < n && b[j] != c {
                    j += if b[j] == b'\\' && c == b'"' { 2 } else { 1 };
                }
                let end = (j + 1).min(n);
                let is_key = self == CodeLang::Json && line[end..].trim_start().starts_with(':');
                out.push((
                    i..end,
                    if is_key {
                        Token::Keyword
                    } else {
                        Token::String
                    },
                ));
                i = end;
                continue;
            }
            if c == b'$' && i + 1 < n && (word(b[i + 1]) || b[i + 1] == b'{') {
                let end = if b[i + 1] == b'{' {
                    line[i..].find('}').map_or(n, |p| i + p + 1)
                } else {
                    (i + 1..n).find(|j| !word(b[*j])).unwrap_or(n)
                };
                out.push((i..end, Token::Variable));
                i = end;
                continue;
            }
            if word(c) || !c.is_ascii() || matches!(c, b'.' | b'/' | b':' | b'-') {
                // A run that is all digits is a number; addresses, paths
                // and versions are left alone.
                let mut j = i;
                while j < n
                    && (word(b[j]) || !b[j].is_ascii() || matches!(b[j], b'.' | b'/' | b':' | b'-'))
                {
                    j += 1;
                }
                let w = line[i..j].trim_end_matches(':');
                let number = !w.is_empty() && w.bytes().all(|c| c.is_ascii_digit());
                let value = self != CodeLang::Conf && matches!(w, "true" | "false" | "null");
                if number || value {
                    out.push((i..i + w.len(), Token::Number));
                }
                i = j;
                continue;
            }
            i += 1;
        }
        out
    }

    /// The key a line sets, if it does.
    fn key(self, line: &str, start: usize) -> Option<Range<usize>> {
        match self {
            CodeLang::Ini => {
                let eq = line.find('=')?;
                let end = start + line.get(start..eq)?.trim_end().len();
                (end > start && !line[start..end].contains(['"', '\''])).then_some(start..end)
            }
            CodeLang::Yaml => {
                let mut from = start;
                while let Some(rest) = line[from..].strip_prefix("- ") {
                    from = line.len() - rest.trim_start().len();
                }
                let rest = &line[from..];
                let colon = rest
                    .match_indices(':')
                    .map(|(i, _)| i)
                    .find(|i| rest[i + 1..].is_empty() || rest[i + 1..].starts_with([' ', '\t']))?;
                let key = &rest[..colon];
                (!key.is_empty()
                    && !key.starts_with(['"', '\'', '#', '{', '['])
                    && !key.contains(" #"))
                .then_some(from..from + colon)
            }
            CodeLang::Conf => {
                let end = line[start..]
                    .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.')))
                    .map_or(line.len(), |i| start + i);
                let first = line[start..].chars().next()?;
                let ends_well = line[end..]
                    .chars()
                    .next()
                    .is_none_or(|c| c.is_whitespace() || matches!(c, ';' | '=' | '{' | ':'));
                (first.is_ascii_alphabetic() && ends_well).then_some(start..end)
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parts(lang: CodeLang, line: &str) -> Vec<(&str, Token)> {
        lang.colour(line)
            .into_iter()
            .map(|(r, t)| (&line[r], t))
            .collect()
    }

    #[test]
    fn languages() {
        for (path, text, want) in [
            ("/etc/nginx/nginx.conf", "user www;\n", CodeLang::Conf),
            ("/etc/ssh/sshd_config", "# x\nPort 22", CodeLang::Conf),
            ("/etc/sysctl.conf", "#a\nnet.x = 1", CodeLang::Ini),
            ("/etc/wireguard/wg0.conf", "[Interface]\n", CodeLang::Ini),
            ("/srv/compose.yml", "", CodeLang::Yaml),
            ("/srv/.env", "A=1", CodeLang::Ini),
            ("a.json", "{", CodeLang::Json),
            ("x.sh", "", CodeLang::Script(ScriptKind::Shell)),
            (
                "/usr/local/bin/x",
                "#!/bin/bash\n",
                CodeLang::Script(ScriptKind::Bash),
            ),
            ("notes.txt", "", CodeLang::Plain),
            ("/home/a/thing", "hello", CodeLang::Plain),
        ] {
            assert_eq!(CodeLang::detect(path, text), want, "{path}");
        }
    }

    #[test]
    fn colours() {
        use Token::*;
        assert_eq!(
            parts(CodeLang::Conf, "    listen 80; # web"),
            [("listen", Keyword), ("80", Number), ("# web", Comment)]
        );
        assert_eq!(
            parts(CodeLang::Conf, "proxy_pass http://127.0.0.1:8080;"),
            [("proxy_pass", Keyword)]
        );
        assert_eq!(parts(CodeLang::Conf, "}"), []);
        assert_eq!(
            parts(CodeLang::Yaml, "  - image: \"nginx:1\" # \u{e9}"),
            [
                ("image", Keyword),
                ("\"nginx:1\"", String),
                ("# \u{e9}", Comment)
            ]
        );
        assert_eq!(parts(CodeLang::Yaml, "url: http://x"), [("url", Keyword)]);
        assert_eq!(
            parts(CodeLang::Ini, "Key = $HOME/x"),
            [("Key", Keyword), ("$HOME", Variable)]
        );
        assert_eq!(parts(CodeLang::Ini, "[Unit]"), [("[Unit]", Variable)]);
        assert_eq!(
            parts(CodeLang::Json, "\"a\": [1, \"b\", true]"),
            [
                ("\"a\"", Keyword),
                ("1", Number),
                ("\"b\"", String),
                ("true", Number)
            ]
        );
        assert_eq!(parts(CodeLang::Plain, "# x"), []);
    }

    #[test]
    fn odd_lines_never_panic() {
        for lang in [
            CodeLang::Ini,
            CodeLang::Yaml,
            CodeLang::Json,
            CodeLang::Conf,
            CodeLang::Script(ScriptKind::Bash),
            CodeLang::Script(ScriptKind::Python),
        ] {
            for l in [
                "",
                " ",
                "=",
                " = x",
                ":",
                "- ",
                "- - ",
                "\"",
                "\"\\",
                "'",
                "$",
                "${",
                "\u{e9}=\u{e9}",
                "\"\u{e9}\\\u{e9}",
                "\u{a0}key: \u{a0}#",
                "\u{4f60}: 1",
                "a\u{e9}'b'",
                "[\u{e9}]",
                "\r",
            ] {
                for (r, _) in lang.colour(l) {
                    assert!(
                        l.is_char_boundary(r.start) && l.is_char_boundary(r.end),
                        "{lang:?} {l:?} {r:?}"
                    );
                }
            }
        }
    }
}
