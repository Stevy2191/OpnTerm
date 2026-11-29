// SPDX-License-Identifier: GPL-3.0-or-later
//! URL detection in a line of terminal text.

use std::ops::Range;

const SCHEMES: [&str; 4] = ["https://", "http://", "ssh://", "file://"];

fn balanced(s: &str, open: char, close: char) -> bool {
    s.matches(open).count() >= s.matches(close).count()
}

/// Byte ranges of http(s), ssh:// and file:// URLs in `line`. Trailing
/// punctuation (`.,;:)]}'"`) is trimmed unless it closes an opener inside the URL.
pub fn find_urls(line: &str) -> Vec<Range<usize>> {
    let mut out = Vec::new();
    let mut pos = 0;
    while pos < line.len() {
        let rest = &line[pos..];
        let Some((off, scheme)) = SCHEMES
            .iter()
            .filter_map(|s| rest.find(s).map(|i| (i, *s)))
            .min_by_key(|(i, s)| (*i, std::cmp::Reverse(s.len())))
        else {
            break;
        };
        let start = pos + off;
        let end = line[start..]
            .find(|c: char| c.is_whitespace() || c.is_control() || matches!(c, '<' | '>' | '"'))
            .map_or(line.len(), |i| start + i);
        let mut end2 = end;
        loop {
            let cur = &line[start..end2];
            let Some(last) = cur.chars().next_back() else {
                break;
            };
            let trim = match last {
                '.' | ',' | ';' | ':' | '\'' | '"' => true,
                ')' => !balanced(cur, '(', ')'),
                ']' => !balanced(cur, '[', ']'),
                '}' => !balanced(cur, '{', '}'),
                _ => false,
            };
            if !trim {
                break;
            }
            end2 -= last.len_utf8();
        }
        if end2 > start + scheme.len() {
            out.push(start..end2);
        }
        pos = end.max(start + scheme.len());
    }
    out
}
