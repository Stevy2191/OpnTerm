// SPDX-License-Identifier: GPL-3.0-or-later
//! Where each snippet's saved output goes (#17): the folder and file name
//! pattern last used, kept on this computer only (a folder means nothing
//! on another machine), in the settings file.

use std::collections::BTreeMap;

use opnterm_core::ids::SnippetId;
use opnterm_core::output_name::DEFAULT_PATTERN;
use serde_json::{Value, json};

/// Snippets remembered, at most (the oldest go first).
pub const MAX_SNIPPETS: usize = 500;
/// The longest folder path or pattern kept.
pub const MAX_TEXT: usize = 4096;

/// One snippet's save place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SavePlace {
    pub folder: String,
    pub pattern: String,
    /// A backup destination (#21) instead of the folder and pattern.
    pub destination: Option<opnterm_core::ids::DestinationId>,
}

impl Default for SavePlace {
    fn default() -> Self {
        SavePlace {
            folder: String::new(),
            pattern: DEFAULT_PATTERN.to_string(),
            destination: None,
        }
    }
}

/// Every snippet's save place, by snippet, with the order last used.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct OutputPrefs {
    places: BTreeMap<String, (u64, SavePlace)>,
    next: u64,
}

impl OutputPrefs {
    /// The snippet's place, or the default pattern with no folder.
    pub fn place(&self, id: SnippetId) -> SavePlace {
        self.places
            .get(&id.0.to_string())
            .map(|(_, p)| p.clone())
            .unwrap_or_default()
    }

    /// Remembers `place` for the snippet.
    pub fn remember(&mut self, id: SnippetId, place: SavePlace) {
        self.next += 1;
        self.places.insert(id.0.to_string(), (self.next, place));
        while self.places.len() > MAX_SNIPPETS {
            let oldest = self
                .places
                .iter()
                .min_by_key(|(_, (n, _))| *n)
                .map(|(k, _)| k.clone());
            match oldest {
                Some(k) => self.places.remove(&k),
                None => break,
            };
        }
    }

    pub fn from_json(v: Option<&Value>) -> OutputPrefs {
        let mut out = OutputPrefs::default();
        let Some(list) = v.and_then(Value::as_array) else {
            return out;
        };
        for e in list.iter().take(MAX_SNIPPETS) {
            let text = |k: &str| {
                e.get(k)
                    .and_then(Value::as_str)
                    .filter(|s| s.len() <= MAX_TEXT)
                    .map(str::to_string)
            };
            let Some(id) = text("snippet").filter(|s| uuid::Uuid::parse_str(s).is_ok()) else {
                continue;
            };
            out.next += 1;
            let place = SavePlace {
                folder: text("folder").unwrap_or_default(),
                pattern: text("pattern")
                    .filter(|p| !p.trim().is_empty())
                    .unwrap_or_else(|| DEFAULT_PATTERN.to_string()),
                destination: text("destination")
                    .and_then(|d| uuid::Uuid::parse_str(&d).ok())
                    .map(opnterm_core::ids::DestinationId),
            };
            out.places.insert(id, (out.next, place));
        }
        out
    }

    /// Oldest first, so reading keeps the order.
    pub fn to_json(&self) -> Value {
        let mut v: Vec<(&String, &(u64, SavePlace))> = self.places.iter().collect();
        v.sort_by_key(|(_, (n, _))| *n);
        Value::Array(
            v.into_iter()
                .map(|(id, (_, p))| {
                    json!({
                        "snippet": id,
                        "folder": p.folder,
                        "pattern": p.pattern,
                        "destination": p.destination.map(|d| d.0.to_string()),
                    })
                })
                .collect(),
        )
    }
}

/// Numbered names tried before giving up.
const MAX_NUMBERED: u32 = 1000;

/// Writes `text` at `parts` (from [`opnterm_core::output_name::expand`])
/// inside `folder`, making the folders. An existing file is never
/// replaced: `-2`, `-3`... is added instead. Returns the path written.
pub fn write_output(
    folder: &std::path::Path,
    parts: &[String],
    text: &str,
) -> std::io::Result<std::path::PathBuf> {
    use std::io::Write;
    let Some((name, dirs)) = parts.split_last() else {
        return Err(std::io::Error::other("no file name"));
    };
    let mut dir = folder.to_path_buf();
    dir.extend(dirs);
    std::fs::create_dir_all(&dir)?;
    for n in 1..=MAX_NUMBERED {
        let file = if n == 1 {
            name.clone()
        } else {
            opnterm_core::output_name::numbered(name, n)
        };
        let path = dir.join(file);
        match std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut f) => {
                f.write_all(text.as_bytes())?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(std::io::Error::other("too many files with that name"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use uuid::Uuid;

    #[test]
    fn remembered_per_snippet_and_round_trips() {
        let a = SnippetId(Uuid::from_u128(1));
        let b = SnippetId(Uuid::from_u128(2));
        let mut p = OutputPrefs::default();
        assert_eq!(p.place(a).pattern, DEFAULT_PATTERN);
        p.remember(
            a,
            SavePlace {
                folder: "/Users/me/Backups".into(),
                pattern: "{folder}/{host}/{date}.cfg".into(),
                destination: None,
            },
        );
        let nas = opnterm_core::ids::DestinationId(Uuid::from_u128(9));
        p.remember(
            b,
            SavePlace {
                destination: Some(nas),
                ..SavePlace::default()
            },
        );
        let back = OutputPrefs::from_json(Some(&p.to_json()));
        assert_eq!(back.place(a), p.place(a));
        assert_eq!(back.place(a).folder, "/Users/me/Backups");
        assert_eq!(back.place(b).destination, Some(nas));
        // Bad entries are skipped.
        let wild =
            json!([{"snippet": "not a uuid"}, {"snippet": a.0.to_string(), "pattern": " "}, 7]);
        let r = OutputPrefs::from_json(Some(&wild));
        assert_eq!(r.place(a).pattern, DEFAULT_PATTERN);
    }

    #[test]
    fn writes_make_folders_and_never_replace() {
        let dir = tempfile::tempdir().unwrap();
        let parts = vec!["Switches".to_string(), "core-1.cfg".to_string()];
        let a = write_output(dir.path(), &parts, "one").unwrap();
        let b = write_output(dir.path(), &parts, "two").unwrap();
        assert_eq!(a, dir.path().join("Switches/core-1.cfg"));
        assert_eq!(b, dir.path().join("Switches/core-1-2.cfg"));
        assert_eq!(std::fs::read_to_string(a).unwrap(), "one");
        assert_eq!(std::fs::read_to_string(b).unwrap(), "two");
    }

    #[test]
    fn the_oldest_go_past_the_cap() {
        let mut p = OutputPrefs::default();
        for i in 0..(MAX_SNIPPETS as u128 + 3) {
            p.remember(
                SnippetId(Uuid::from_u128(i)),
                SavePlace {
                    folder: format!("/f{i}"),
                    pattern: "x".into(),
                    destination: None,
                },
            );
        }
        assert_eq!(p.places.len(), MAX_SNIPPETS);
        assert_eq!(p.place(SnippetId(Uuid::from_u128(0))).folder, "");
        assert_eq!(
            p.place(SnippetId(Uuid::from_u128(MAX_SNIPPETS as u128 + 2)))
                .folder,
            "/f502"
        );
    }
}
