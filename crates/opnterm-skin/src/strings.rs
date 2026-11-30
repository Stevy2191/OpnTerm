// SPDX-License-Identifier: GPL-3.0-or-later
use std::collections::BTreeMap;
use std::sync::OnceLock;

const DEFAULTS: &[(&str, &str)] = &[
    ("new_host", "New host"),
    ("new_folder", "New folder"),
    ("search_hosts", "Search hosts"),
    ("vault_locked", "Vault locked"),
    ("unlock", "Unlock"),
    ("lock", "Lock"),
    ("settings", "Settings"),
    ("connect", "Connect"),
    ("disconnect", "Disconnect"),
    ("reconnect", "Reconnect"),
    ("test_connection", "Test connection"),
    ("save", "Save"),
    ("cancel", "Cancel"),
    ("delete", "Delete"),
    ("rename", "Rename"),
    ("export", "Export"),
    ("import", "Import"),
    ("folder_settings", "Folder settings"),
    ("credentials", "Credentials"),
    ("local_workspace", "Local workspace"),
    ("coming_later", "Coming in a later release"),
    ("needs_server", "Needs a server"),
    ("not_supported_yet", "Not supported yet"),
    ("snippets", "Snippets"),
    ("send", "Send"),
    ("script", "Script"),
];

pub fn default_strings() -> &'static BTreeMap<String, String> {
    static M: OnceLock<BTreeMap<String, String>> = OnceLock::new();
    M.get_or_init(|| {
        DEFAULTS
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    })
}

#[derive(Debug, Clone, Default)]
pub struct Strings {
    overrides: BTreeMap<String, String>,
}

impl Strings {
    pub fn new(overrides: BTreeMap<String, String>) -> Self {
        Strings { overrides }
    }

    /// Skin override (unless `plain`), then the English default, then the key itself.
    pub fn get<'a>(&'a self, key: &'a str, plain: bool) -> &'a str {
        if !plain && let Some(v) = self.overrides.get(key) {
            return v;
        }
        default_strings().get(key).map_or(key, String::as_str)
    }
}
