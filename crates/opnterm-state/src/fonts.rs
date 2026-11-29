// SPDX-License-Identifier: GPL-3.0-or-later
//! Font choices for Settings. The UI measures each installed family; the
//! decisions live here.

/// Whether a font is monospaced, from the advance widths of `i` and `W`
/// (equal within 2%).
pub fn is_monospace(advance_i: f32, advance_w: f32) -> bool {
    if !(advance_i > 0.0 && advance_w > 0.0) || !advance_i.is_finite() || !advance_w.is_finite() {
        return false;
    }
    (advance_i - advance_w).abs() <= 0.02 * advance_i.max(advance_w)
}

/// The monospaced families among `fonts` (name, advances of `i` and `W`;
/// `None` when a font could not be measured), sorted and without
/// duplicates.
pub fn mono_families(fonts: impl IntoIterator<Item = (String, Option<(f32, f32)>)>) -> Vec<String> {
    let mut out: Vec<String> = fonts
        .into_iter()
        .filter(|(_, adv)| adv.is_some_and(|(i, w)| is_monospace(i, w)))
        .map(|(n, _)| n)
        .collect();
    sort_families(&mut out);
    out
}

/// Sorts family names case-insensitively and drops duplicates and hidden
/// system families (names starting with `.`).
pub fn sort_families(names: &mut Vec<String>) {
    names.retain(|n| !n.trim().is_empty() && !n.starts_with('.'));
    names.sort_by_key(|n| n.to_lowercase());
    names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
}

/// "JetBrains Mono" for a chosen family, "Skin default (Inter)" otherwise.
pub fn font_choice_label(choice: Option<&str>, skin_default: &str) -> String {
    match choice {
        Some(f) => f.to_string(),
        None => format!("Skin default ({skin_default})"),
    }
}
