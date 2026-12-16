// SPDX-License-Identifier: GPL-3.0-or-later
use serde::{Deserialize, Deserializer};

/// Reads a variant value, leniently: a value this version does not know (a
/// removed variant, or one from a newer OpnTerm) becomes the type's
/// `Default`, so a skin that names it still loads, with that part plain.
pub(crate) fn lenient<'de, D, T>(d: D) -> Result<T, D::Error>
where
    D: Deserializer<'de>,
    T: Deserialize<'de> + Default,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Maybe<T> {
        Known(T),
        Unknown(String),
        Other(serde::de::IgnoredAny),
    }
    Ok(match Maybe::<T>::deserialize(d)? {
        Maybe::Known(v) => v,
        Maybe::Unknown(s) => {
            log::debug!("skin: unknown variant value {s:?}, using the plain one");
            T::default()
        }
        Maybe::Other(_) => {
            log::debug!("skin: variant value is not a string, using the plain one");
            T::default()
        }
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TabShape {
    #[default]
    Rect,
    Arched,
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
    pub const ALL: [StatusBarStyle; 6] = [
        StatusBarStyle::Plain,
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
    Seal,
    /// Gold-plated like a connector finger (Copper Circuit).
    Connector,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SectionHeaderStyle {
    #[default]
    Label,
    Blackletter,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(default)]
pub struct Variants {
    #[serde(deserialize_with = "lenient")]
    pub tab: TabShape,
    #[serde(deserialize_with = "lenient")]
    pub status_bar: StatusBarStyle,
    #[serde(deserialize_with = "lenient")]
    pub button: ButtonStyle,
    #[serde(deserialize_with = "lenient")]
    pub section_header: SectionHeaderStyle,
    #[serde(deserialize_with = "lenient")]
    pub frame: FrameStyle,
    #[serde(deserialize_with = "lenient")]
    pub title: TitleStyle,
    #[serde(deserialize_with = "lenient")]
    pub status_dot: DotStyle,
    #[serde(deserialize_with = "lenient")]
    pub terminal_frame: TerminalFrame,
    #[serde(deserialize_with = "lenient")]
    pub card: CardStyle,
    /// The unlock animation "Match skin" plays (`None`: none, the skin
    /// unlocks straight to the Dashboard).
    #[serde(deserialize_with = "lenient")]
    pub unlock: Option<crate::unlock::UnlockStyle>,
}

/// The frame drawn around the window.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FrameStyle {
    #[default]
    None,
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
    /// Dark stone.
    Slab,
}
