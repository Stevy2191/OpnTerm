// SPDX-License-Identifier: GPL-3.0-or-later
//! Snippets: saved commands sent to terminals, with `{name}` placeholders
//! asked for at send time. Same rules as the desktop (opnterm-state).

use std::collections::{BTreeMap, HashMap};

use opnterm_core::ids::SnippetId;
use opnterm_core::model::Snippet;
use opnterm_core::order::OrderKey;
use opnterm_state::{placeholders, render, to_wire};
use uuid::Uuid;

use crate::core::Core;
use crate::error::MobileError;
use crate::session::Session;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SnippetInfo {
    pub id: String,
    pub name: String,
    pub body: String,
    /// The `{name}` placeholders to ask for, in order.
    pub placeholders: Vec<String>,
    /// Only for this highlighting profile on the desktop; `None`: all.
    pub profile: Option<String>,
}

/// A new snippet (`id` empty) or changes to one.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SnippetInput {
    pub id: Option<String>,
    pub name: String,
    pub body: String,
}

fn info(s: &Snippet) -> SnippetInfo {
    SnippetInfo {
        id: s.id.0.to_string(),
        name: s.name.clone(),
        body: s.body.clone(),
        placeholders: placeholders(&s.body),
        profile: s.profile.clone(),
    }
}

/// The text a snippet types: placeholders filled in, each line ending in
/// Enter.
pub(crate) fn snippet_bytes(
    body: &str,
    values: HashMap<String, String>,
) -> Result<Vec<u8>, MobileError> {
    let values: BTreeMap<String, String> = values.into_iter().collect();
    let text =
        render(body, &values).map_err(|m| MobileError::Invalid(format!("Fill in {{{}}}", m.0)))?;
    Ok(to_wire(&text))
}

#[uniffi::export]
impl Core {
    /// The Local workspace's snippets, in their saved order.
    pub fn snippets(&self) -> Result<Vec<SnippetInfo>, MobileError> {
        let data = self.data();
        let ws = Self::unlocked_local(&data)?;
        Ok(data.snippets(ws).iter().map(info).collect())
    }

    /// Saves a snippet; returns its id.
    pub fn save_snippet(&self, input: SnippetInput) -> Result<String, MobileError> {
        let name = input.name.trim().to_string();
        if name.is_empty() {
            return Err(MobileError::Invalid("Give the snippet a name".into()));
        }
        if input.body.trim().is_empty() {
            return Err(MobileError::Invalid("The snippet is empty".into()));
        }
        let mut data = self.data();
        let ws = Self::unlocked_local(&data)?;
        let list = data.snippets(ws);
        let mut snippet = match &input.id {
            Some(id) => {
                let uuid = Uuid::parse_str(id).map_err(|_| MobileError::NotFound)?;
                list.iter()
                    .find(|s| s.id.0 == uuid)
                    .cloned()
                    .ok_or(MobileError::NotFound)?
            }
            None => Snippet {
                id: SnippetId::new(),
                workspace: ws,
                name: String::new(),
                body: String::new(),
                profile: None,
                order_key: OrderKey::between(list.iter().map(|s| &s.order_key).max(), None),
            },
        };
        snippet.name = name;
        snippet.body = input.body;
        data.save_snippet(&snippet)?;
        Ok(snippet.id.0.to_string())
    }

    pub fn delete_snippet(&self, id: String) -> Result<(), MobileError> {
        let uuid = Uuid::parse_str(&id).map_err(|_| MobileError::NotFound)?;
        let mut data = self.data();
        let ws = Self::unlocked_local(&data)?;
        data.delete_snippet(ws, SnippetId(uuid))?;
        Ok(())
    }
}

#[uniffi::export]
impl Session {
    /// Types a snippet into this session. `values` fills its placeholders.
    pub fn send_snippet(
        &self,
        body: String,
        values: HashMap<String, String>,
    ) -> Result<(), MobileError> {
        let bytes = snippet_bytes(&body, values)?;
        self.send_bytes(bytes);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;

    fn core() -> (tempfile::TempDir, Arc<Core>) {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
        core.create_vault("correct horse".into()).unwrap();
        (dir, core)
    }

    #[test]
    fn save_list_edit_delete() {
        let (_d, core) = core();
        let id = core
            .save_snippet(SnippetInput {
                id: None,
                name: "Bounce port".into(),
                body: "conf t\nint {port}\nshut\nno shut\nend".into(),
            })
            .unwrap();
        core.save_snippet(SnippetInput {
            id: None,
            name: "Uptime".into(),
            body: "uptime".into(),
        })
        .unwrap();
        let list = core.snippets().unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].name, "Bounce port");
        assert_eq!(list[0].placeholders, vec!["port"]);
        core.save_snippet(SnippetInput {
            id: Some(id.clone()),
            name: "Bounce".into(),
            body: "int {port} {vlan}".into(),
        })
        .unwrap();
        let edited = core
            .snippets()
            .unwrap()
            .into_iter()
            .find(|s| s.id == id)
            .unwrap();
        assert_eq!(
            (edited.name.as_str(), edited.placeholders.len()),
            ("Bounce", 2)
        );
        core.delete_snippet(id).unwrap();
        assert_eq!(core.snippets().unwrap().len(), 1);
        assert!(
            core.save_snippet(SnippetInput {
                id: None,
                name: " ".into(),
                body: "x".into()
            })
            .is_err()
        );
        core.lock();
        assert_eq!(core.snippets(), Err(MobileError::Locked));
    }

    #[test]
    fn bytes_fill_placeholders_and_end_lines_with_enter() {
        let vals = HashMap::from([("port".to_string(), "Gi1/0/5".to_string())]);
        assert_eq!(
            snippet_bytes("int {port}\nshut", vals.clone()).unwrap(),
            b"int Gi1/0/5\rshut\r"
        );
        // Shell variables and doubled braces are text.
        assert_eq!(
            snippet_bytes("echo ${HOME} {{port}}", HashMap::new()).unwrap(),
            b"echo ${HOME} {port}\r"
        );
        assert!(
            matches!(snippet_bytes("int {port}", HashMap::new()), Err(MobileError::Invalid(m)) if m.contains("{port}"))
        );
    }
}
