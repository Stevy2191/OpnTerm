// SPDX-License-Identifier: GPL-3.0-or-later
//! Compiled profiles: per-line style spans and device detection.

use std::ops::Range;

use regex::Regex;

use crate::{ColorRef, Profile, ProfileError, Scope, compile};

/// Only this many bytes of a line are scanned, so a huge line costs a
/// bounded amount per frame.
pub const MAX_MATCH_BYTES: usize = 4096;

/// Detection looks at this many lines from the start of a session.
pub const DETECT_LINES: usize = 50;

/// A styled byte range of one line. Ranges never overlap and are sorted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub fg: Option<ColorRef>,
    pub bg: Option<ColorRef>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Style {
    fg: Option<ColorRef>,
    bg: Option<ColorRef>,
    bold: bool,
    italic: bool,
    underline: bool,
}

impl Style {
    fn is_plain(&self) -> bool {
        *self == Style::default()
    }
}

struct Compiled {
    re: Regex,
    style: Style,
    scope: Scope,
}

/// A profile with its patterns compiled.
pub struct Highlighter {
    rules: Vec<Compiled>,
}

impl Highlighter {
    pub fn new(p: &Profile) -> Result<Highlighter, ProfileError> {
        let rules = p
            .rules
            .iter()
            .map(|r| {
                let re = compile(&r.pattern).map_err(|error| ProfileError::BadPattern {
                    rule: r.name.clone(),
                    error,
                })?;
                Ok(Compiled {
                    re,
                    style: Style {
                        fg: r.fg,
                        bg: r.bg,
                        bold: r.bold,
                        italic: r.italic,
                        underline: r.underline,
                    },
                    scope: r.scope,
                })
            })
            .collect::<Result<_, ProfileError>>()?;
        Ok(Highlighter { rules })
    }

    /// Like `new`, but skips rules whose pattern does not compile (the
    /// editor preview shows those as errors).
    pub fn lenient(p: &Profile) -> Highlighter {
        let mut p = p.clone();
        p.rules.retain(|r| compile(&r.pattern).is_ok());
        Highlighter::new(&p).unwrap_or(Highlighter { rules: Vec::new() })
    }

    /// The styled ranges of `line`. Rules apply in order; a later rule
    /// overrides an earlier one for every attribute it sets.
    pub fn spans(&self, line: &str) -> Vec<Span> {
        let window = &line[..floor_char_boundary(line, MAX_MATCH_BYTES)];
        if window.is_empty() || self.rules.is_empty() {
            return Vec::new();
        }
        let mut styles = vec![Style::default(); window.len()];
        let mut paint = |range: Range<usize>, s: &Style| {
            for b in &mut styles[range] {
                if s.fg.is_some() {
                    b.fg = s.fg;
                }
                if s.bg.is_some() {
                    b.bg = s.bg;
                }
                b.bold |= s.bold;
                b.italic |= s.italic;
                b.underline |= s.underline;
            }
        };
        for rule in &self.rules {
            match rule.scope {
                Scope::Line => {
                    if rule.re.is_match(window) {
                        paint(0..window.len(), &rule.style);
                    }
                }
                Scope::Match => {
                    for m in rule.re.find_iter(window) {
                        if !m.is_empty() {
                            paint(m.range(), &rule.style);
                        }
                    }
                }
            }
        }
        let mut out: Vec<Span> = Vec::new();
        let mut start = 0;
        for i in 1..=styles.len() {
            if i < styles.len() && styles[i] == styles[start] {
                continue;
            }
            let s = styles[start];
            if !s.is_plain() {
                out.push(Span {
                    range: start..i,
                    fg: s.fg,
                    bg: s.bg,
                    bold: s.bold,
                    italic: s.italic,
                    underline: s.underline,
                });
            }
            start = i;
        }
        out
    }
}

fn floor_char_boundary(s: &str, max: usize) -> usize {
    if s.len() <= max {
        return s.len();
    }
    let mut i = max;
    while !s.is_char_boundary(i) {
        i -= 1;
    }
    i
}

/// The first profile (in slice order) whose detect pattern matches any of
/// the first `DETECT_LINES` lines.
pub fn detect<'a>(profiles: &'a [Profile], lines: &[&str]) -> Option<&'a Profile> {
    let lines = &lines[..lines.len().min(DETECT_LINES)];
    profiles.iter().find(|p| {
        p.detect.iter().any(|d| {
            compile(&d.pattern).is_ok_and(|re| {
                lines
                    .iter()
                    .any(|l| re.is_match(&l[..floor_char_boundary(l, MAX_MATCH_BYTES)]))
            })
        })
    })
}
