// SPDX-License-Identifier: GPL-3.0-or-later
use crate::tokens::{Rgba, Tokens};

#[derive(Debug, Clone, PartialEq)]
pub struct SkinWarning {
    pub fg: String,
    pub bg: String,
    pub ratio: f32,
}

fn lin(c: u8) -> f32 {
    let c = c as f32 / 255.0;
    if c <= 0.03928 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

fn luminance(c: Rgba) -> f32 {
    0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b)
}

/// WCAG 2.1 contrast ratio. Uses RGB only; alpha is ignored.
pub fn contrast_ratio(a: Rgba, b: Rgba) -> f32 {
    let (la, lb) = (luminance(a), luminance(b));
    let (hi, lo) = if la >= lb { (la, lb) } else { (lb, la) };
    (hi + 0.05) / (lo + 0.05)
}

const PAIRS: &[(&str, &str)] = &[
    ("text", "bg"),
    ("text.muted", "bg"),
    ("text", "bg.sidebar"),
    ("text.muted", "bg.sidebar"),
    ("accent.text", "accent"),
    ("text", "bg.panel"),
];

pub(crate) fn check(t: &Tokens) -> Vec<SkinWarning> {
    PAIRS
        .iter()
        .filter_map(|(f, b)| {
            let ratio = contrast_ratio(*t.colors.get(*f)?, *t.colors.get(*b)?);
            (ratio < 4.5).then(|| SkinWarning {
                fg: (*f).into(),
                bg: (*b).into(),
                ratio,
            })
        })
        .collect()
}
