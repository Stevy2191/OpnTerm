// SPDX-License-Identifier: GPL-3.0-or-later
//! Output highlighting profiles (per device type), device detection and
//! per-line span matching. Pure logic: the terminal layout applies the
//! spans when it draws, so copied text and logs never change.
#![forbid(unsafe_code)]

mod builtin;
pub mod capture;
pub mod config;
pub mod engine;

#[cfg(not(any(feature = "full", feature = "lite")))]
compile_error!("opnterm-highlight needs the `full` or the `lite` feature (a regex engine)");

/// The regex engine in use (see the crate's features).
#[cfg(feature = "full")]
pub use regex::Regex;
#[cfg(all(feature = "lite", not(feature = "full")))]
pub use regex_lite::Regex;

use serde::{Deserialize, Serialize};

pub use builtin::builtin_profiles;
pub use engine::{DETECT_LINES, Highlighter, MAX_MATCH_BYTES, Span, detect};

/// The profile file format this build reads and writes.
pub const PROFILE_FORMAT: u16 = 1;

/// Compiled-size limits for every pattern, so a hostile profile cannot make
/// the regex engine use unbounded memory.
const REGEX_SIZE_LIMIT: usize = 1 << 20;

/// A highlighting profile for one kind of device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    /// Slug matching `[a-z0-9-]{1,40}`.
    pub id: String,
    pub name: String,
    pub detect: Vec<DetectRule>,
    pub rules: Vec<Rule>,
    /// How the device pages long output, for saving a command's output
    /// (#17). None: it does not page, or OpnTerm does not know how.
    pub paging: Option<Paging>,
    /// How to get from the `>` prompt to `#` (#161).
    pub enable: Option<Enable>,
    /// What prints the device's whole config (#161). None: OpnTerm can't
    /// save the config of this device.
    pub config: Option<ConfigCommand>,
}

/// Getting from the `>` prompt to `#`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Enable {
    pub command: String,
    /// The line that asks for the password.
    pub password_pattern: String,
}

/// What prints a device's whole config.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigCommand {
    pub command: String,
    /// Lines that change on their own (a clock, an uptime): left out, so
    /// that a config that was not changed compares equal ([`config::clean`]).
    pub drop: Vec<String>,
}

/// The most `drop` patterns of a [`ConfigCommand`].
pub const MAX_DROP: usize = 32;

/// How a device pages long output, and how to stop it (#17).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Paging {
    /// Sent before the command to turn paging off for the session
    /// (`terminal length 0`).
    pub off_command: Option<String>,
    /// A pager prompt (`--More--`); it is answered with a space.
    pub more_pattern: Option<String>,
}

/// The longest paging-off command.
pub const MAX_PAGING_COMMAND: usize = 120;

/// A pattern that, when it matches an early output line, picks this profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectRule {
    pub pattern: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rule {
    pub name: String,
    pub pattern: String,
    pub fg: Option<ColorRef>,
    pub bg: Option<ColorRef>,
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub scope: Scope,
}

impl Rule {
    /// An empty rule with no pattern and no style.
    pub fn new(name: impl Into<String>, pattern: impl Into<String>) -> Rule {
        Rule {
            name: name.into(),
            pattern: pattern.into(),
            fg: None,
            bg: None,
            bold: false,
            italic: false,
            underline: false,
            scope: Scope::Match,
        }
    }
}

/// What a matching rule colours.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Scope {
    /// Only the matched text.
    #[default]
    Match,
    /// The whole line the match is on.
    Line,
}

impl Scope {
    pub fn key(self) -> &'static str {
        match self {
            Scope::Match => "match",
            Scope::Line => "line",
        }
    }
}

/// A rule colour: fixed, or a semantic slot the skin fills in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ColorRef {
    Hex([u8; 3]),
    Slot(Slot),
}

impl ColorRef {
    /// Parses `#rrggbb` or `slot:<name>`.
    pub fn parse(s: &str) -> Option<ColorRef> {
        let s = s.trim();
        if let Some(name) = s.strip_prefix("slot:") {
            return Slot::from_key(name).map(ColorRef::Slot);
        }
        let hex = s.strip_prefix('#')?;
        if hex.len() != 6 || !hex.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        let byte = |i: usize| u8::from_str_radix(&hex[i..i + 2], 16).ok();
        Some(ColorRef::Hex([byte(0)?, byte(2)?, byte(4)?]))
    }

    pub fn key(&self) -> String {
        match self {
            ColorRef::Hex([r, g, b]) => format!("#{r:02x}{g:02x}{b:02x}"),
            ColorRef::Slot(s) => format!("slot:{}", s.key()),
        }
    }
}

/// Semantic highlight colours; each skin gives every slot a colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Slot {
    Interface,
    Up,
    Down,
    Ip,
    Mac,
    Vlan,
    Log,
    Prompt,
    Error,
    Warning,
}

impl Slot {
    pub const ALL: [Slot; 10] = [
        Slot::Interface,
        Slot::Up,
        Slot::Down,
        Slot::Ip,
        Slot::Mac,
        Slot::Vlan,
        Slot::Log,
        Slot::Prompt,
        Slot::Error,
        Slot::Warning,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Slot::Interface => "interface",
            Slot::Up => "up",
            Slot::Down => "down",
            Slot::Ip => "ip",
            Slot::Mac => "mac",
            Slot::Vlan => "vlan",
            Slot::Log => "log",
            Slot::Prompt => "prompt",
            Slot::Error => "error",
            Slot::Warning => "warning",
        }
    }

    pub fn from_key(key: &str) -> Option<Slot> {
        Slot::ALL.into_iter().find(|s| s.key() == key)
    }

    /// The name shown in the editor.
    pub fn label(self) -> &'static str {
        match self {
            Slot::Interface => "Interface",
            Slot::Up => "Up",
            Slot::Down => "Down",
            Slot::Ip => "IP address",
            Slot::Mac => "MAC address",
            Slot::Vlan => "VLAN",
            Slot::Log => "Log",
            Slot::Prompt => "Prompt",
            Slot::Error => "Error",
            Slot::Warning => "Warning",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileError {
    Toml(String),
    NewerFormat { found: u16, supported: u16 },
    BadId(String),
    BadPattern { rule: String, error: String },
    BadColor(String),
}

impl std::fmt::Display for ProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProfileError::Toml(e) => write!(f, "Not a valid profile file: {e}"),
            ProfileError::NewerFormat { found, supported } => write!(
                f,
                "This profile needs a newer OpnTerm (format {found}, this version reads {supported})"
            ),
            ProfileError::BadId(id) => write!(
                f,
                "Profile id \"{id}\" must be 1 to 40 lowercase letters, digits or dashes"
            ),
            ProfileError::BadPattern { rule, error } => {
                write!(f, "Rule \"{rule}\" has an invalid pattern: {error}")
            }
            ProfileError::BadColor(c) => {
                write!(f, "\"{c}\" is not a colour (use #rrggbb or slot:<name>)")
            }
        }
    }
}

impl std::error::Error for ProfileError {}

/// True when `id` is a valid profile slug.
pub fn valid_id(id: &str) -> bool {
    (1..=40).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// Turns a name into a profile slug ("My Switch" → "my-switch").
pub fn slugify(name: &str) -> String {
    let mut out = String::new();
    for c in name.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let mut out: String = out.trim_end_matches('-').chars().take(40).collect();
    while out.ends_with('-') {
        out.pop();
    }
    if out.is_empty() {
        out.push_str("profile");
    }
    out
}

/// Compiles a pattern with the size limits every profile pattern gets.
#[cfg(feature = "full")]
pub fn compile(pattern: &str) -> Result<Regex, String> {
    regex::RegexBuilder::new(pattern)
        .size_limit(REGEX_SIZE_LIMIT)
        .dfa_size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|e| match e {
            regex::Error::CompiledTooBig(_) => "pattern is too large".to_string(),
            e => last_line(&e.to_string()),
        })
}

/// Compiles a pattern with the size limits every profile pattern gets.
#[cfg(all(feature = "lite", not(feature = "full")))]
pub fn compile(pattern: &str) -> Result<Regex, String> {
    regex_lite::RegexBuilder::new(pattern)
        .size_limit(REGEX_SIZE_LIMIT)
        .build()
        .map_err(|e| last_line(&e.to_string()))
}

fn last_line(e: &str) -> String {
    e.lines().last().unwrap_or("invalid").trim().to_string()
}

#[derive(Serialize, Deserialize)]
struct RawProfile {
    version: u16,
    id: String,
    name: String,
    #[serde(default)]
    detect: Vec<RawDetect>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    paging: Option<RawPaging>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    enable: Option<RawEnable>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    config: Option<RawConfig>,
    #[serde(default)]
    rule: Vec<RawRule>,
}

#[derive(Serialize, Deserialize)]
struct RawPaging {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    off: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    more: Option<String>,
}

#[derive(Serialize, Deserialize)]
struct RawEnable {
    command: String,
    password: String,
}

#[derive(Serialize, Deserialize)]
struct RawConfig {
    command: String,
    #[serde(default)]
    drop: Vec<String>,
}

#[derive(Serialize, Deserialize)]
struct RawDetect {
    pattern: String,
}

#[derive(Serialize, Deserialize)]
struct RawRule {
    name: String,
    pattern: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    fg: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    bg: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    bold: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    italic: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    underline: bool,
    #[serde(default = "match_scope")]
    scope: String,
}

fn is_false(b: &bool) -> bool {
    !*b
}

fn match_scope() -> String {
    "match".into()
}

/// Checks ids and compiles every pattern.
pub fn validate(p: &Profile) -> Result<(), ProfileError> {
    if !valid_id(&p.id) {
        return Err(ProfileError::BadId(p.id.clone()));
    }
    for d in &p.detect {
        compile(&d.pattern).map_err(|error| ProfileError::BadPattern {
            rule: "detect".into(),
            error,
        })?;
    }
    for r in &p.rules {
        compile(&r.pattern).map_err(|error| ProfileError::BadPattern {
            rule: r.name.clone(),
            error,
        })?;
    }
    if let Some(pg) = &p.paging {
        if let Some(m) = &pg.more_pattern {
            compile(m).map_err(|error| ProfileError::BadPattern {
                rule: "paging".into(),
                error,
            })?;
        }
        if let Some(c) = &pg.off_command {
            one_line("paging: the off command", c)?;
        }
    }
    if let Some(en) = &p.enable {
        one_line("enable: the command", &en.command)?;
        compile(&en.password_pattern).map_err(|error| ProfileError::BadPattern {
            rule: "enable".into(),
            error,
        })?;
    }
    if let Some(c) = &p.config {
        one_line("config: the command", &c.command)?;
        if c.drop.len() > MAX_DROP {
            return Err(ProfileError::Toml(format!(
                "config: drop takes at most {MAX_DROP} patterns"
            )));
        }
        for d in &c.drop {
            compile(d).map_err(|error| ProfileError::BadPattern {
                rule: "config".into(),
                error,
            })?;
        }
    }
    Ok(())
}

/// A command a profile sends: one line, not too long.
fn one_line(what: &str, command: &str) -> Result<(), ProfileError> {
    if command.trim().is_empty()
        || command.chars().count() > MAX_PAGING_COMMAND
        || command.chars().any(char::is_control)
    {
        return Err(ProfileError::Toml(format!(
            "{what} must be one line of at most {MAX_PAGING_COMMAND} characters"
        )));
    }
    Ok(())
}

/// Parses and validates a profile file.
pub fn parse_profile(text: &str) -> Result<Profile, ProfileError> {
    // Read the version first so a newer file with new fields gets a clear
    // message rather than a parse error.
    let value: toml::Value = toml::from_str(text).map_err(|e| ProfileError::Toml(e.to_string()))?;
    let found = value
        .get("version")
        .and_then(|v| v.as_integer())
        .ok_or_else(|| ProfileError::Toml("missing version".into()))?;
    if found > i64::from(PROFILE_FORMAT) {
        return Err(ProfileError::NewerFormat {
            found: u16::try_from(found).unwrap_or(u16::MAX),
            supported: PROFILE_FORMAT,
        });
    }
    let raw: RawProfile = toml::from_str(text).map_err(|e| ProfileError::Toml(e.to_string()))?;
    let color = |s: &Option<String>| -> Result<Option<ColorRef>, ProfileError> {
        match s {
            None => Ok(None),
            Some(s) => ColorRef::parse(s)
                .map(Some)
                .ok_or_else(|| ProfileError::BadColor(s.clone())),
        }
    };
    let mut rules = Vec::with_capacity(raw.rule.len());
    for r in &raw.rule {
        let scope = match r.scope.as_str() {
            "match" => Scope::Match,
            "line" => Scope::Line,
            other => {
                return Err(ProfileError::Toml(format!(
                    "rule \"{}\": scope must be \"match\" or \"line\", not \"{other}\"",
                    r.name
                )));
            }
        };
        rules.push(Rule {
            name: r.name.clone(),
            pattern: r.pattern.clone(),
            fg: color(&r.fg)?,
            bg: color(&r.bg)?,
            bold: r.bold,
            italic: r.italic,
            underline: r.underline,
            scope,
        });
    }
    let p = Profile {
        id: raw.id,
        name: raw.name,
        detect: raw
            .detect
            .into_iter()
            .map(|d| DetectRule { pattern: d.pattern })
            .collect(),
        rules,
        paging: raw.paging.map(|pg| Paging {
            off_command: pg.off,
            more_pattern: pg.more,
        }),
        enable: raw.enable.map(|e| Enable {
            command: e.command,
            password_pattern: e.password,
        }),
        config: raw.config.map(|c| ConfigCommand {
            command: c.command,
            drop: c.drop,
        }),
    };
    validate(&p)?;
    Ok(p)
}

/// Writes a profile as TOML; `parse_profile` reads it back unchanged.
pub fn to_toml(p: &Profile) -> String {
    let raw = RawProfile {
        version: PROFILE_FORMAT,
        id: p.id.clone(),
        name: p.name.clone(),
        detect: p
            .detect
            .iter()
            .map(|d| RawDetect {
                pattern: d.pattern.clone(),
            })
            .collect(),
        paging: p.paging.as_ref().map(|pg| RawPaging {
            off: pg.off_command.clone(),
            more: pg.more_pattern.clone(),
        }),
        enable: p.enable.as_ref().map(|e| RawEnable {
            command: e.command.clone(),
            password: e.password_pattern.clone(),
        }),
        config: p.config.as_ref().map(|c| RawConfig {
            command: c.command.clone(),
            drop: c.drop.clone(),
        }),
        rule: p
            .rules
            .iter()
            .map(|r| RawRule {
                name: r.name.clone(),
                pattern: r.pattern.clone(),
                fg: r.fg.map(|c| c.key()),
                bg: r.bg.map(|c| c.key()),
                bold: r.bold,
                italic: r.italic,
                underline: r.underline,
                scope: r.scope.key().into(),
            })
            .collect(),
    };
    toml::to_string(&raw).unwrap_or_default()
}
