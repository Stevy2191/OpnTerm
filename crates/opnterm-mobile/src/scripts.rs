// SPDX-License-Identifier: GPL-3.0-or-later
//! The script library (#18) on the phone: list, import, new, edit,
//! duplicate, export and delete, with the same rules as the desktop
//! (`opnterm_core::scripts`). Colour ranges and nothing else count UTF-16
//! units, as Kotlin strings do.

use opnterm_core::ids::{ScriptId, WorkspaceId};
use opnterm_core::scripts::{self, Script, ScriptKind};
use opnterm_state::AppData;
use uuid::Uuid;

use crate::core::Core;
use crate::error::MobileError;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScriptParam {
    pub name: String,
    pub description: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScriptKindChoice {
    /// The key to save ("bash", "powershell"...).
    pub key: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScriptInfo {
    pub id: String,
    pub name: String,
    pub description: String,
    /// The kind's key and its label.
    pub kind: String,
    pub kind_label: String,
    /// The text to edit (`\n` line ends; saving puts the file's own back).
    pub body: String,
    /// Only for this device type; `None`: every device.
    pub profile: Option<String>,
    /// The name Export gives the file.
    pub export_name: String,
    /// "12.3 KB" and so on.
    pub size: String,
    pub params: Vec<ScriptParam>,
    /// The warning for scripts that run on a host, else `None`.
    pub warning: Option<String>,
    pub workspace_id: String,
    pub workspace: String,
    /// The workspace syncs with a server.
    pub synced: bool,
}

/// A new script (`id` empty) or changes to one.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScriptInput {
    pub id: Option<String>,
    /// Where a new script goes (`None`: the phone's own workspace).
    pub workspace_id: Option<String>,
    pub name: String,
    pub description: String,
    pub kind: String,
    pub body: String,
    pub profile: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ScriptFile {
    pub name: String,
    pub bytes: Vec<u8>,
}

/// A coloured part of the text, in UTF-16 units; `token` is comment,
/// string, keyword, variable, number or param.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ColourSpan {
    pub start: u32,
    pub end: u32,
    pub token: String,
}

fn kind_of(key: &str) -> Result<ScriptKind, MobileError> {
    ScriptKind::from_key(key).ok_or_else(|| MobileError::Invalid(format!("Unknown kind {key}")))
}

fn params(s: &Script) -> Vec<ScriptParam> {
    scripts::parameters(s)
        .into_iter()
        .map(|p| ScriptParam {
            name: p.name,
            description: p.description,
        })
        .collect()
}

fn info(s: &Script, workspace: &str, synced: bool) -> ScriptInfo {
    ScriptInfo {
        id: s.id.0.to_string(),
        name: s.name.clone(),
        description: s.description.clone(),
        kind: s.kind.key().to_string(),
        kind_label: s.kind.label().to_string(),
        body: scripts::editor_text(&s.body),
        profile: s.profile.clone(),
        export_name: scripts::export_name(s),
        size: scripts::size_text(s),
        params: params(s),
        warning: s
            .kind
            .on_host()
            .then(|| scripts::HOST_SCRIPT_WARNING.to_string()),
        workspace_id: s.workspace.0.to_string(),
        workspace: workspace.to_string(),
        synced,
    }
}

fn invalid(e: scripts::ScriptError) -> MobileError {
    MobileError::Invalid(e.to_string())
}

/// The script `id` and the unlocked workspace holding it.
fn find(data: &AppData, id: &str) -> Result<Script, MobileError> {
    let uuid = Uuid::parse_str(id).map_err(|_| MobileError::NotFound)?;
    data.workspaces()
        .iter()
        .filter(|w| data.is_unlocked(w.id))
        .find_map(|w| data.scripts(w.id).iter().find(|s| s.id.0 == uuid).cloned())
        .ok_or(MobileError::NotFound)
}

/// The workspace a new script goes in.
fn target(data: &AppData, workspace_id: Option<&str>) -> Result<WorkspaceId, MobileError> {
    match workspace_id {
        Some(w) => {
            let ws = WorkspaceId(Uuid::parse_str(w).map_err(|_| MobileError::NotFound)?);
            if !data.is_unlocked(ws) {
                return Err(MobileError::Locked);
            }
            Ok(ws)
        }
        None => Core::unlocked_local(data),
    }
}

/// The kinds a script can be, in order.
#[uniffi::export]
pub fn script_kinds() -> Vec<ScriptKindChoice> {
    ScriptKind::ALL
        .into_iter()
        .map(|k| ScriptKindChoice {
            key: k.key().to_string(),
            label: k.label().to_string(),
        })
        .collect()
}

/// The colours of `text` as a script of kind `kind`.
#[uniffi::export]
pub fn script_colours(kind: String, text: String) -> Vec<ColourSpan> {
    let Some(kind) = ScriptKind::from_key(&kind) else {
        return Vec::new();
    };
    // Byte offsets to UTF-16 ones, in one pass (the ranges are in order).
    let spans = scripts::highlight(kind, &text);
    let mut out = Vec::with_capacity(spans.len());
    let (mut byte, mut unit) = (0usize, 0u32);
    let mut to_unit = |to: usize| {
        unit += text[byte..to].encode_utf16().count() as u32;
        byte = to;
        unit
    };
    for (r, tok) in spans {
        let start = to_unit(r.start);
        let end = to_unit(r.end);
        out.push(ColourSpan {
            start,
            end,
            token: tok.class().to_string(),
        });
    }
    out
}

/// The warning for a script of kind `kind`: host scripts run with the
/// rights of the user OpnTerm signs in as; `None` for device scripts.
#[uniffi::export]
pub fn script_warning(kind: String) -> Option<String> {
    ScriptKind::from_key(&kind)
        .filter(|k| k.on_host())
        .map(|_| scripts::HOST_SCRIPT_WARNING.to_string())
}

/// The parameters `body` asks for as a script of kind `kind` (while it is
/// edited).
#[uniffi::export]
pub fn script_params(kind: String, body: String) -> Vec<ScriptParam> {
    let Some(kind) = ScriptKind::from_key(&kind) else {
        return Vec::new();
    };
    let mut s = scripts::new_script(WorkspaceId(Uuid::nil()), "x", kind);
    s.body = body;
    params(&s)
}

#[uniffi::export]
impl Core {
    /// The scripts of every unlocked workspace: the phone's own first,
    /// then each server's, each by name.
    pub fn scripts(&self) -> Result<Vec<ScriptInfo>, MobileError> {
        let data = self.data();
        Self::unlocked_local(&data)?;
        let mut spaces: Vec<_> = data
            .workspaces()
            .iter()
            .filter(|w| data.is_unlocked(w.id))
            .map(|w| (data.account_of(w.id).is_some(), w.name.clone(), w.id))
            .collect();
        spaces.sort_by_key(|(synced, name, _)| (*synced, name.to_lowercase()));
        Ok(spaces
            .iter()
            .flat_map(|(synced, name, ws)| {
                data.scripts(*ws)
                    .iter()
                    .map(|s| info(s, name, *synced))
                    .collect::<Vec<_>>()
            })
            .collect())
    }

    /// Imports a file's bytes as a script; returns its id.
    pub fn import_script(
        &self,
        workspace_id: Option<String>,
        file_name: String,
        bytes: Vec<u8>,
    ) -> Result<String, MobileError> {
        let mut data = self.data();
        let ws = target(&data, workspace_id.as_deref())?;
        let s = scripts::import(ws, &file_name, &bytes).map_err(invalid)?;
        data.save_script(&s)?;
        Ok(s.id.0.to_string())
    }

    /// Makes and saves a new script from the kind's template; returns its
    /// id.
    pub fn new_script(
        &self,
        workspace_id: Option<String>,
        name: String,
        kind: String,
    ) -> Result<String, MobileError> {
        let mut data = self.data();
        let ws = target(&data, workspace_id.as_deref())?;
        let s = scripts::new_script(ws, name.trim(), kind_of(&kind)?);
        data.save_script(&s)?;
        Ok(s.id.0.to_string())
    }

    /// Saves changes to a script, or a new one; returns its id.
    pub fn save_script(&self, input: ScriptInput) -> Result<String, MobileError> {
        let mut data = self.data();
        let kind = kind_of(&input.kind)?;
        let mut s = match &input.id {
            Some(id) => find(&data, id)?,
            None => {
                let ws = target(&data, input.workspace_id.as_deref())?;
                let mut s = scripts::new_script(ws, &input.name, kind);
                s.body = String::new();
                s
            }
        };
        s.name = input.name.trim().to_string();
        s.description = input.description.trim().to_string();
        s.body = scripts::from_editor(&s.body, &input.body);
        s.kind = kind;
        s.profile = input.profile.filter(|p| !p.is_empty());
        data.save_script(&s)?;
        Ok(s.id.0.to_string())
    }

    /// Saves a copy of a script ("... copy"); returns its id.
    pub fn duplicate_script(&self, id: String) -> Result<String, MobileError> {
        let mut data = self.data();
        let copy = scripts::duplicate(&find(&data, &id)?);
        data.save_script(&copy)?;
        Ok(copy.id.0.to_string())
    }

    /// The file Export writes: the script's name and its bytes, in the
    /// encoding and line ends it was imported with.
    pub fn export_script(&self, id: String) -> Result<ScriptFile, MobileError> {
        let data = self.data();
        let s = find(&data, &id)?;
        Ok(ScriptFile {
            name: scripts::export_name(&s),
            bytes: scripts::encode(&s),
        })
    }

    pub fn delete_script(&self, id: String) -> Result<(), MobileError> {
        let mut data = self.data();
        let s = find(&data, &id)?;
        data.delete_script(s.workspace, ScriptId(s.id.0))?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colours_count_utf16_units() {
        // "é" is 2 bytes and 1 unit; "😀" 4 bytes and 2 units.
        let spans = script_colours("bash".into(), "# é😀\necho {x}\n".into());
        let got: Vec<(u32, u32, &str)> = spans
            .iter()
            .map(|s| (s.start, s.end, s.token.as_str()))
            .collect();
        assert_eq!(
            got,
            [(0, 5, "comment"), (6, 10, "keyword"), (11, 14, "param")]
        );
        assert!(script_colours("cobol".into(), "x".into()).is_empty());
    }

    #[test]
    fn import_edit_export_and_delete() {
        let dir = tempfile::tempdir().unwrap();
        let core = Core::open(dir.path().to_string_lossy().into_owned()).unwrap();
        core.create_vault("correct horse".into()).unwrap();
        // A UTF-16 PowerShell file with CRLF line ends.
        let mut ps: Vec<u8> = vec![0xFF, 0xFE];
        ps.extend(
            "Restart-Service {svc}\r\n"
                .encode_utf16()
                .flat_map(u16::to_le_bytes),
        );
        let id = core
            .import_script(None, "restart.ps1".into(), ps.clone())
            .unwrap();
        let list = core.scripts().unwrap();
        assert_eq!(list.len(), 1);
        let s = &list[0];
        assert_eq!(
            (s.kind.as_str(), s.body.as_str()),
            ("powershell", "Restart-Service {svc}\n")
        );
        assert_eq!(s.params[0].name, "svc");
        assert!(s.warning.is_some());
        let file = core.export_script(id.clone()).unwrap();
        assert_eq!((file.name.as_str(), &file.bytes), ("restart.ps1", &ps));
        // Saved unchanged: still the same bytes. Edited: CRLF and UTF-16.
        let mut input = ScriptInput {
            id: Some(id.clone()),
            workspace_id: None,
            name: s.name.clone(),
            description: "Restart it".into(),
            kind: s.kind.clone(),
            body: s.body.clone(),
            profile: Some(String::new()),
        };
        core.save_script(input.clone()).unwrap();
        assert_eq!(core.export_script(id.clone()).unwrap().bytes, ps);
        input.body.push_str("Get-Date\n");
        core.save_script(input).unwrap();
        let mut want = ps.clone();
        want.extend("Get-Date\r\n".encode_utf16().flat_map(u16::to_le_bytes));
        assert_eq!(core.export_script(id.clone()).unwrap().bytes, want);
        let copy = core.duplicate_script(id.clone()).unwrap();
        assert_eq!(core.scripts().unwrap().len(), 2);
        core.delete_script(copy).unwrap();
        assert!(matches!(
            core.import_script(None, "notes.txt".into(), b"hi".to_vec()),
            Err(MobileError::Invalid(_))
        ));
        let n = core.new_script(None, "Tidy".into(), "rhai".into()).unwrap();
        assert_eq!(core.export_script(n).unwrap().name, "Tidy.rhai");
    }

    #[test]
    fn params_while_editing() {
        let p = script_params("powershell".into(), "Restart-Service {svc}\n".into());
        assert_eq!(p[0].name, "svc");
        assert_eq!(script_kinds().len(), 5);
    }
}
