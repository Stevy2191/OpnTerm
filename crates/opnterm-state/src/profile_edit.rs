// SPDX-License-Identifier: GPL-3.0-or-later
//! The highlighting editor's model: a profile being edited, with per-rule
//! validation. Editing a built-in saves as a user override with its id.

use opnterm_highlight::{ColorRef, DetectRule, Profile, Rule, Scope, compile, slugify, valid_id};

/// The preview lines of mockup 9.
pub const PREVIEW_SAMPLE: &str = "Switch#show ip interface brief
Interface              IP-Address      OK? Method Status                Protocol
Gi1/0/1                unassigned      YES unset  up                    up
Gi1/0/2                unassigned      YES unset  down                  down
Vlan10                 10.10.10.1      YES manual up                    up
*Mar  1 00:01:02: %LINK-3-UPDOWN: Interface Gi1/0/2, changed state to down";

/// A style attribute a rule can switch on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Attr {
    Bold,
    Italic,
    Underline,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProfileDraft {
    pub id: String,
    pub name: String,
    pub detect: Vec<DetectRule>,
    pub rules: Vec<Rule>,
    /// Kept as it was (the editor has no fields for it yet).
    pub paging: Option<opnterm_highlight::Paging>,
    /// Kept as they are: the editor does not show them (#161).
    pub enable: Option<opnterm_highlight::Enable>,
    pub config: Option<opnterm_highlight::ConfigCommand>,
}

impl ProfileDraft {
    pub fn from_profile(p: &Profile) -> ProfileDraft {
        ProfileDraft {
            id: p.id.clone(),
            name: p.name.clone(),
            detect: p.detect.clone(),
            rules: p.rules.clone(),
            paging: p.paging.clone(),
            enable: p.enable.clone(),
            config: p.config.clone(),
        }
    }

    /// A new, empty profile whose id is not in `taken`.
    pub fn new_named(name: &str, taken: &[&str]) -> ProfileDraft {
        ProfileDraft {
            id: unique_id(name, taken),
            name: name.to_string(),
            detect: Vec::new(),
            rules: Vec::new(),
            paging: None,
            enable: None,
            config: None,
        }
    }

    /// A copy under a new name and an id not in `taken`.
    pub fn duplicate_as(&self, name: &str, taken: &[&str]) -> ProfileDraft {
        ProfileDraft {
            id: unique_id(name, taken),
            name: name.to_string(),
            ..self.clone()
        }
    }

    pub fn add_rule(&mut self) -> usize {
        let mut r = Rule::new("New rule", "");
        r.fg = Some(ColorRef::Slot(opnterm_highlight::Slot::Interface));
        self.rules.push(r);
        self.rules.len() - 1
    }

    pub fn remove_rule(&mut self, i: usize) {
        if i < self.rules.len() {
            self.rules.remove(i);
        }
    }

    /// Moves rule `i` to position `j`; later rules win where they overlap.
    pub fn move_rule(&mut self, i: usize, j: usize) {
        if i < self.rules.len() && j < self.rules.len() && i != j {
            let r = self.rules.remove(i);
            self.rules.insert(j, r);
        }
    }

    pub fn set_name(&mut self, i: usize, s: &str) {
        if let Some(r) = self.rules.get_mut(i) {
            r.name = s.to_string();
        }
    }

    pub fn set_pattern(&mut self, i: usize, s: &str) {
        if let Some(r) = self.rules.get_mut(i) {
            r.pattern = s.to_string();
        }
    }

    pub fn set_color(&mut self, i: usize, c: Option<ColorRef>) {
        if let Some(r) = self.rules.get_mut(i) {
            r.fg = c;
        }
    }

    pub fn set_scope(&mut self, i: usize, scope: Scope) {
        if let Some(r) = self.rules.get_mut(i) {
            r.scope = scope;
        }
    }

    pub fn toggle(&mut self, i: usize, a: Attr) {
        if let Some(r) = self.rules.get_mut(i) {
            match a {
                Attr::Bold => r.bold = !r.bold,
                Attr::Italic => r.italic = !r.italic,
                Attr::Underline => r.underline = !r.underline,
            }
        }
    }

    /// Problems by rule index (patterns that do not compile, empty
    /// patterns). Index `usize::MAX` is a profile-level problem.
    pub fn validate(&self) -> Vec<(usize, String)> {
        let mut out = Vec::new();
        if self.name.trim().is_empty() {
            out.push((usize::MAX, "Give the profile a name".to_string()));
        }
        if !valid_id(&self.id) {
            out.push((usize::MAX, format!("Invalid profile id \"{}\"", self.id)));
        }
        for (i, r) in self.rules.iter().enumerate() {
            if r.pattern.is_empty() {
                out.push((i, "Enter a pattern".to_string()));
            } else if let Err(e) = compile(&r.pattern) {
                out.push((i, e));
            }
        }
        out
    }

    /// The profile, or the problems that stop it saving.
    pub fn to_profile(&self) -> Result<Profile, Vec<(usize, String)>> {
        let problems = self.validate();
        if !problems.is_empty() {
            return Err(problems);
        }
        Ok(self.preview_profile())
    }

    /// The profile as it is, valid or not (the preview skips bad rules).
    pub fn preview_profile(&self) -> Profile {
        Profile {
            id: self.id.clone(),
            name: self.name.trim().to_string(),
            detect: self.detect.clone(),
            rules: self.rules.clone(),
            paging: self.paging.clone(),
            enable: self.enable.clone(),
            config: self.config.clone(),
        }
    }
}

/// A slug of `name` that is not in `taken` ("my-switch", "my-switch-2").
pub fn unique_id(name: &str, taken: &[&str]) -> String {
    let base = slugify(name);
    if !taken.contains(&base.as_str()) {
        return base;
    }
    (2..)
        .map(|n| {
            let suffix = format!("-{n}");
            let keep = 40usize.saturating_sub(suffix.len()).min(base.len());
            format!("{}{suffix}", base[..keep].trim_end_matches('-'))
        })
        .find(|id| !taken.contains(&id.as_str()))
        .unwrap_or(base)
}
