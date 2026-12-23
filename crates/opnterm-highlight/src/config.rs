// SPDX-License-Identifier: GPL-3.0-or-later
//! A device's config as it is saved (#161).

use crate::{ConfigCommand, compile};

/// `output` of the config command, ready to save: without the lines that
/// change on their own, with `\n` line endings, no trailing spaces and one
/// newline at the end. Two saves of an unchanged config are equal. Empty
/// when nothing is left.
pub fn clean(config: &ConfigCommand, output: &str) -> String {
    let drop: Vec<_> = config.drop.iter().filter_map(|d| compile(d).ok()).collect();
    let text = output.replace("\r\n", "\n").replace('\r', "\n");
    let lines: Vec<&str> = text
        .split('\n')
        .map(str::trim_end)
        .filter(|l| !drop.iter().any(|d| d.is_match(l)))
        .collect();
    let kept = |l: &&str| !l.is_empty();
    let Some(first) = lines.iter().position(&kept) else {
        return String::new();
    };
    let last = lines.iter().rposition(kept).unwrap_or(first);
    let mut out = lines[first..=last].join("\n");
    out.push('\n');
    out
}
