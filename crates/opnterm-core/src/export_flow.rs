// SPDX-License-Identifier: GPL-3.0-or-later
//! Export and import dialogs: options, error texts, and the import steps
//! (file → passphrase if needed → preview → conflict policy → apply).
//! Shared by the app and the web page.

use crate::export::{
    ConflictPolicy, ExportBundle, ExportError, ExportOptions, ImportPreview, MIN_PASSPHRASE_CHARS,
    read_export,
};
use crate::import_apps::{ReadKey, UNKNOWN_FILE_TEXT, read_app_export};
use crate::repo::WorkspaceSnapshot;
use crate::secret::Secret;

/// Shown for an export file from a newer OpnTerm.
pub const NEWER_FORMAT_TEXT: &str =
    "This file was made by a newer version of OpnTerm. Update OpnTerm to import it.";

/// Clear text for an import error.
pub fn import_error_text(e: &ExportError) -> String {
    match e {
        ExportError::NewerFormat { .. } => NEWER_FORMAT_TEXT.into(),
        ExportError::NotAnOpntermFile => "This is not an OpnTerm export file.".into(),
        ExportError::PassphraseRequired => "This file is protected. Enter its passphrase.".into(),
        ExportError::WrongPassphrase => {
            "Wrong passphrase, or the file is damaged. Try again.".into()
        }
        ExportError::PassphraseTooShort => e.to_string(),
        ExportError::Json(_) => "The file is damaged and cannot be imported.".into(),
        ExportError::Store(e) => format!("Could not save the imported hosts: {e}"),
    }
}

/// Export options from the dialog. Without "Include passwords and keys"
/// the passphrase fields are ignored and secrets are left out.
pub fn export_options(
    include_secrets: bool,
    passphrase: &str,
    confirm: &str,
) -> Result<ExportOptions, String> {
    if !include_secrets {
        return Ok(ExportOptions::default());
    }
    if passphrase.chars().count() < MIN_PASSPHRASE_CHARS {
        return Err(format!(
            "The passphrase needs at least {MIN_PASSPHRASE_CHARS} characters."
        ));
    }
    if passphrase != confirm {
        return Err("The passphrases do not match.".into());
    }
    Ok(ExportOptions {
        include_secrets: true,
        passphrase: Some(Secret::from(passphrase.to_string())),
    })
}

/// A file name for an export of `name`: unsafe characters replaced, with
/// the `.opnterm` extension.
pub fn export_file_name(name: &str) -> String {
    let safe: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ') {
                c
            } else {
                '_'
            }
        })
        .collect();
    let safe = safe.trim_matches('.').trim();
    let safe = if safe.is_empty() { "export" } else { safe };
    format!("{safe}.opnterm")
}

/// Whether to ask before writing over `path`. The native save panel asks
/// on its own, so only a typed path (the fallback when no panel is
/// available) is confirmed here.
pub fn needs_overwrite_confirm(exists: bool, chosen_in_panel: bool) -> bool {
    exists && !chosen_in_panel
}

pub fn policy_label(p: ConflictPolicy) -> &'static str {
    match p {
        ConflictPolicy::Skip => "Skip",
        ConflictPolicy::Replace => "Replace",
        ConflictPolicy::KeepBoth => "Keep both",
    }
}

pub const POLICIES: [ConflictPolicy; 3] = [
    ConflictPolicy::KeepBoth,
    ConflictPolicy::Skip,
    ConflictPolicy::Replace,
];

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

/// "3 hosts, 1 folder, 2 credentials".
pub fn preview_counts(p: &ImportPreview) -> String {
    let mut parts = vec![
        plural(p.hosts, "host", "hosts"),
        plural(p.folders, "folder", "folders"),
        plural(p.credentials, "credential", "credentials"),
    ];
    // WireGuard networks: only new ones, and only when there are any.
    let networks = p.networks.saturating_sub(p.network_duplicates);
    if networks > 0 {
        parts.push(plural(networks, "network", "networks"));
    }
    parts.join(", ")
}

/// Notes under the counts: conflicts, stripped secrets, skipped pins.
pub fn preview_notes(p: &ImportPreview) -> Vec<String> {
    let mut out = Vec::new();
    if !p.conflicts.is_empty() {
        out.push(format!(
            "{} the same name and address as one you have.",
            match p.conflicts.len() {
                1 => "1 host has".to_string(),
                n => format!("{n} hosts have"),
            }
        ));
    }
    if p.needs_secret > 0 {
        out.push(format!(
            "{} exported without its password or key (needs secret). You will \
             be asked when connecting, or can add it under Credentials.",
            match p.needs_secret {
                1 => "1 credential was".to_string(),
                n => format!("{n} credentials were"),
            }
        ));
    }
    out
}

/// A warning for known-host keys that differ from the ones you trust.
pub fn mismatch_warning(p: &ImportPreview) -> Option<String> {
    (p.known_host_mismatches_skipped > 0).then(|| {
        format!(
            "{} in the file {} from the one you trust. Your saved {} kept; \
             the file\u{2019}s {} not imported.",
            plural(p.known_host_mismatches_skipped, "host key", "host keys"),
            if p.known_host_mismatches_skipped == 1 {
                "differs"
            } else {
                "differ"
            },
            if p.known_host_mismatches_skipped == 1 {
                "key is"
            } else {
                "keys are"
            },
            if p.known_host_mismatches_skipped == 1 {
                "is"
            } else {
                "are"
            },
        )
    })
}

/// The checkbox label for trusting the file's host keys, when it has any
/// new ones: "Trust the 3 host keys in this file".
pub fn trust_host_keys_label(p: &ImportPreview) -> Option<String> {
    match p.new_host_keys {
        0 => None,
        1 => Some("Trust the host key in this file".into()),
        n => Some(format!("Trust the {n} host keys in this file")),
    }
}

/// Explains the host key checkbox.
pub const TRUST_HOST_KEYS_NOTE: &str = "Only tick this if the file came from you or someone you \
     trust: OpnTerm then connects to those hosts without asking. Otherwise it shows each \
     host's fingerprint the first time you connect.";

/// After applying: "Imported 3 hosts, 1 folder, 2 credentials."
pub fn import_summary(p: &ImportPreview, policy: ConflictPolicy) -> String {
    let skipped = if policy == ConflictPolicy::Skip {
        p.conflicts.len()
    } else {
        0
    };
    let mut s = format!(
        "Imported {}.",
        preview_counts(&ImportPreview {
            hosts: p.hosts - skipped.min(p.hosts),
            ..p.clone()
        })
    );
    if skipped > 0 {
        s.push_str(&format!(
            " Skipped {}.",
            plural(skipped, "existing host", "existing hosts")
        ));
    }
    s
}

#[derive(Clone, Debug, PartialEq)]
pub enum ImportStep {
    /// Choose the file.
    PickFile,
    /// The file is encrypted; ask for its passphrase.
    Passphrase,
    /// Counts and conflicts; choose the policy, then apply.
    Preview,
    /// Imported; the summary text.
    Done(String),
}

/// The import dialog's state.
#[derive(Clone, Debug)]
pub struct ImportFlow {
    pub step: ImportStep,
    pub error: Option<String>,
    pub busy: bool,
    pub policy: ConflictPolicy,
    /// Save the file's host keys as trusted. Off unless the user ticks it.
    pub trust_host_keys: bool,
    bytes: Vec<u8>,
    bundle: Option<ExportBundle>,
    preview: Option<ImportPreview>,
    /// What to know about another app's file, for the preview.
    pub notes: Vec<String>,
}

impl Default for ImportFlow {
    fn default() -> Self {
        ImportFlow {
            step: ImportStep::PickFile,
            error: None,
            busy: false,
            policy: ConflictPolicy::KeepBoth,
            trust_host_keys: false,
            bytes: Vec::new(),
            bundle: None,
            preview: None,
            notes: Vec::new(),
        }
    }
}

impl ImportFlow {
    /// A file was read (or reading it failed): OpnTerm's own, or another
    /// app's (`crate::import_apps`, which says what `file_name` and
    /// `read_key` are for).
    pub fn file_read(
        &mut self,
        file_name: &str,
        bytes: std::io::Result<Vec<u8>>,
        existing: &WorkspaceSnapshot,
        read_key: ReadKey,
    ) {
        self.notes.clear();
        let bytes = match bytes {
            Ok(b) => b,
            Err(e) => {
                self.error = Some(format!("Could not read the file: {e}"));
                return;
            }
        };
        // Without a passphrase nothing expensive runs: an encrypted file
        // stops at PassphraseRequired.
        match read_export(&bytes, None) {
            Err(ExportError::PassphraseRequired) => {
                self.bytes = bytes;
                self.error = None;
                self.step = ImportStep::Passphrase;
            }
            Err(ExportError::NotAnOpntermFile) => {
                match read_app_export(file_name, &bytes, read_key) {
                    Some(Ok(i)) => {
                        self.notes = i.notes;
                        self.bundle_read(Ok(i.bundle), existing);
                    }
                    Some(Err(e)) => self.error = Some(e),
                    None => self.error = Some(UNKNOWN_FILE_TEXT.into()),
                }
                zeroize::Zeroize::zeroize(&mut { bytes });
            }
            r => self.bundle_read(r, existing),
        }
    }

    /// The encrypted file's bytes, to decrypt with a passphrase.
    pub fn bytes(&self) -> &[u8] {
        &self.bytes
    }

    /// `true`: decrypt with `passphrase` now (off the UI thread).
    pub fn submit_passphrase(&mut self, passphrase: &str) -> bool {
        if self.busy || self.step != ImportStep::Passphrase {
            return false;
        }
        if passphrase.is_empty() {
            self.error = Some("Enter the file\u{2019}s passphrase.".into());
            return false;
        }
        self.error = None;
        self.busy = true;
        true
    }

    /// The result of reading the file (with or without a passphrase).
    pub fn bundle_read(
        &mut self,
        result: Result<ExportBundle, ExportError>,
        existing: &WorkspaceSnapshot,
    ) {
        self.busy = false;
        match result {
            Ok(bundle) => {
                self.preview = Some(crate::export::preview_import(&bundle, existing));
                self.bundle = Some(bundle);
                self.bytes.clear();
                self.error = None;
                self.step = ImportStep::Preview;
            }
            Err(e) => self.error = Some(import_error_text(&e)),
        }
    }

    pub fn preview(&self) -> Option<&ImportPreview> {
        self.preview.as_ref()
    }

    /// Whether the conflict policy matters (some hosts conflict).
    pub fn has_conflicts(&self) -> bool {
        self.preview
            .as_ref()
            .is_some_and(|p| !p.conflicts.is_empty())
    }

    /// The bundle to apply; `None` unless previewing.
    pub fn take_bundle(&mut self) -> Option<ExportBundle> {
        if self.busy || self.step != ImportStep::Preview {
            return None;
        }
        let b = self.bundle.take();
        self.busy = b.is_some();
        b
    }

    pub fn applied(&mut self, result: Result<ImportPreview, String>) {
        self.busy = false;
        match result {
            Ok(p) => {
                let mut summary = import_summary(&p, self.policy);
                if self.trust_host_keys && p.new_host_keys > 0 {
                    summary.push_str(&format!(
                        " Trusted {}.",
                        plural(p.new_host_keys, "host key", "host keys")
                    ));
                }
                self.step = ImportStep::Done(summary);
            }
            Err(e) => {
                self.error = Some(format!("Could not import: {e}"));
                self.step = ImportStep::PickFile;
            }
        }
    }
}
