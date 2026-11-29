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
}
