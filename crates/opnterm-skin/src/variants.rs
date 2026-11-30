// SPDX-License-Identifier: GPL-3.0-or-later
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabShape {
    #[default]
    Rect,
    Arched,
    Tag,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusBarStyle {
    #[default]
    Plain,
    Instruments,
    Heartbeat,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonStyle {
    #[default]
    Flat,
    Pill,
    Seal,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionHeaderStyle {
    #[default]
    Label,
    Plaque,
    Blackletter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Variants {
    pub tab: TabShape,
    pub status_bar: StatusBarStyle,
    pub button: ButtonStyle,
    pub section_header: SectionHeaderStyle,
    pub frame: FrameStyle,
    pub title: TitleStyle,
    pub status_dot: DotStyle,
    pub terminal_frame: TerminalFrame,
    pub card: CardStyle,
}

/// The frame drawn around the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameStyle {
    #[default]
    None,
    /// A brass gradient border (Steampunk).
    Brass,
    /// A blood line with drips under the title bar (Cursed).
    Drips,
}

/// How the app name in the title bar is drawn.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TitleStyle {
    #[default]
    Plain,
    /// Spaced capitals on an engraved plate, with gears.
    Nameplate,
    /// The display font, between two skulls.
    Blackletter,
}

/// A connection-status dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum DotStyle {
    #[default]
    Dot,
    /// An amber glow.
    Bulb,
    /// A small flame.
    Candle,
}

/// The border around the terminal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalFrame {
    #[default]
    None,
    /// A riveted brass bezel.
    Porthole,
    /// A dark mirror with a red inner glow.
    Mirror,
}

/// Snippet cards.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CardStyle {
    #[default]
    Card,
    /// Ruled parchment.
    IndexCard,
    /// Dark stone.
    Slab,
}
