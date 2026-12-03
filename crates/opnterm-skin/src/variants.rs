// SPDX-License-Identifier: GPL-3.0-or-later
use serde::Deserialize;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabShape {
    #[default]
    Rect,
    Arched,
    Tag,
    /// A gold-plated edge-connector finger: the active tab is gold with
    /// dark text (Copper Circuit).
    Connector,
}

/// The status bar, and how it shows the active tab's traffic ("flow
/// rates").
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StatusBarStyle {
    /// A small bar sparkline and "↓ … ↑ …".
    #[default]
    Plain,
    /// Round brass gauges for traffic in and out (Steampunk).
    Instruments,
    /// An ECG line drawn from the last minute of traffic (Cursed).
    Heartbeat,
    /// Heat bars that glow from iron through copper to ember (Default Dark).
    Forge,
    /// A soft filled waveform: in above the axis, out below (Default Light).
    Waveform,
    /// RX and TX activity lights, like a modem's (Classic).
    Lights,
    /// A small analog ammeter for the total (Copper).
    Current,
}

impl StatusBarStyle {
    /// Every style, in the order the docs list them.
    pub const ALL: [StatusBarStyle; 7] = [
        StatusBarStyle::Plain,
        StatusBarStyle::Instruments,
        StatusBarStyle::Heartbeat,
        StatusBarStyle::Forge,
        StatusBarStyle::Waveform,
        StatusBarStyle::Lights,
        StatusBarStyle::Current,
    ];

    /// The value written in `skin.toml`.
    pub fn key(self) -> &'static str {
        match self {
            StatusBarStyle::Plain => "plain",
            StatusBarStyle::Instruments => "instruments",
            StatusBarStyle::Heartbeat => "heartbeat",
            StatusBarStyle::Forge => "forge",
            StatusBarStyle::Waveform => "waveform",
            StatusBarStyle::Lights => "lights",
            StatusBarStyle::Current => "current",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ButtonStyle {
    #[default]
    Flat,
    Pill,
    Seal,
    /// Gold-plated like a connector finger (Copper Circuit).
    Connector,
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
    /// The unlock animation "Match skin" plays (`None`: Molten pour).
    pub unlock: Option<crate::unlock::UnlockStyle>,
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
    /// A circuit board: faint gold traces and solder points behind the
    /// panels' content, and gold lines under the title bar and above the
    /// status bar (Copper Circuit).
    Circuit,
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
    /// A silkscreened board label: "OPNTERM · <SKIN NAME>" in small
    /// mono capitals (Copper Circuit).
    Silkscreen,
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
    /// A square solder pad with a ring.
    Pad,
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
    /// A gold-bordered component outline with a solder point in each
    /// corner.
    Component,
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
