// SPDX-License-Identifier: GPL-3.0-or-later
//! File names for saved command output (#17): a pattern such as
//! `{host}-{date}-{time}.txt` or `{folder}/{host}/{date}.cfg`, made safe to
//! write inside the folder the user chose.
//!
//! - `{host}` is the host's name, `{folder}` the folders it is in within
//!   OpnTerm (`Switches/Core`, nothing for a host at the top), `{date}`
//!   `2026-12-08` and `{time}` `10-40-38` (no colons, which Windows refuses).
//! - `{job}` is what saved it (the snippet's or the script's name) and
//!   `{file}` the file's own name (what a device script called it;
//!   `output.txt` for a command's output), for backup destinations (#21).
//! - `/` (or `\`) in the pattern makes folders. Each part is cleaned of
//!   characters file systems refuse, and `.` and `..` are dropped, so the
//!   result never leaves the chosen folder.

/// The pattern a snippet starts with.
pub const DEFAULT_PATTERN: &str = "{host}-{date}-{time}.txt";
/// The longest part of a path, in characters.
pub const MAX_PART: usize = 120;
/// The most folders deep a pattern may go.
pub const MAX_DEPTH: usize = 16;

/// What the placeholders stand for.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct NameVars {
    pub host: String,
    /// The host's folders, outermost first.
    pub folder: Vec<String>,
    /// `2026-12-08`.
    pub date: String,
    /// `10-40-38`.
    pub time: String,
    /// What saved it: the snippet's or the script's name.
    pub job: String,
    /// The file's own name.
    pub file: String,
}

/// Stands for `{date}` in [`expand`]'s result when [`NameVars::date`] is
/// this: to find a file's older copies (see `destinations`).
pub const DATE_MARK: &str = "\u{e000}";
/// The same for `{time}`.
pub const TIME_MARK: &str = "\u{e001}";

/// The relative path `pattern` gives for `vars`, as its parts (folders,
/// then the file name). The error is in plain words.
pub fn expand(pattern: &str, vars: &NameVars) -> Result<Vec<String>, String> {
    let one = |s: &str| s.replace(['/', '\\'], "-");
    let mut text = String::new();
    let mut rest = pattern.trim();
    while let Some(start) = rest.find('{') {
        text.push_str(&rest[..start]);
        let after = &rest[start + 1..];
        let Some(end) = after.find('}') else {
            return Err("A { has no closing }.".into());
        };
        let value = match &after[..end] {
            "host" => one(&vars.host),
            "folder" => vars
                .folder
                .iter()
                .map(|f| one(f))
                .collect::<Vec<_>>()
                .join("/"),
            "date" => vars.date.clone(),
            "time" => vars.time.clone(),
            "job" => one(&vars.job),
            "file" => one(&vars.file),
            other => {
                return Err(format!(
                    "{{{other}}} is not known: use {{host}}, {{folder}}, {{job}}, {{file}}, \
                     {{date}} or {{time}}."
                ));
            }
        };
        text.push_str(&value);
        rest = &after[end + 1..];
    }
    text.push_str(rest);
    let parts: Vec<String> = text
        .split(['/', '\\'])
        .map(clean_part)
        .filter(|p| !p.is_empty() && p != "." && p != "..")
        .collect();
    if parts.is_empty() {
        return Err("The file name is empty.".into());
    }
    if parts.len() > MAX_DEPTH + 1 {
        return Err(format!("At most {MAX_DEPTH} folders deep."));
    }
    if text.trim_end().ends_with(['/', '\\']) {
        return Err("The pattern ends with a folder: add a file name.".into());
    }
    Ok(parts)
}

/// One part of a path: characters file systems refuse become `-`, and
/// spaces and dots at the ends are dropped (Windows refuses a trailing
/// dot).
fn clean_part(p: &str) -> String {
    let s: String = p
        .chars()
        .map(|c| {
            if c.is_control() || matches!(c, '<' | '>' | ':' | '"' | '|' | '?' | '*') {
                '-'
            } else {
                c
            }
        })
        .take(MAX_PART)
        .collect();
    let s = s.trim();
    if s == "." || s == ".." {
        return s.to_string();
    }
    s.trim_end_matches(['.', ' ']).trim_start().to_string()
}

/// One file name for a browser download, which cannot make folders:
/// the parts joined with `_`.
pub fn download_name(parts: &[String]) -> String {
    parts.join("_")
}

/// The name with `-2`, `-3`... before the extension, for a file that
/// exists already.
pub fn numbered(name: &str, n: u32) -> String {
    match name.rsplit_once('.') {
        Some((stem, ext)) if !stem.is_empty() => format!("{stem}-{n}.{ext}"),
        _ => format!("{name}-{n}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars() -> NameVars {
        NameVars {
            host: "core-1".into(),
            folder: vec!["Switches".into(), "Building A".into()],
            date: "2026-12-08".into(),
            time: "10-40-38".into(),
            job: "backup: running".into(),
            file: "show run.txt".into(),
        }
    }

    #[test]
    fn the_default_and_folders() {
        assert_eq!(
            expand(DEFAULT_PATTERN, &vars()).unwrap(),
            ["core-1-2026-12-08-10-40-38.txt"]
        );
        assert_eq!(
            expand("{folder}/{host}/{date}.cfg", &vars()).unwrap(),
            ["Switches", "Building A", "core-1", "2026-12-08.cfg"]
        );
        // A host at the top: {folder} is nothing.
        let top = NameVars {
            folder: vec![],
            ..vars()
        };
        assert_eq!(expand("{folder}/{host}.cfg", &top).unwrap(), ["core-1.cfg"]);
        assert_eq!(
            expand("{job}/{host}/{date}_{time}-{file}", &vars()).unwrap(),
            [
                "backup- running",
                "core-1",
                "2026-12-08_10-40-38-show run.txt"
            ]
        );
    }

    #[test]
    fn nothing_leaves_the_chosen_folder() {
        let evil = NameVars {
            host: "../../etc/passwd".into(),
            folder: vec!["..".into(), "a/../../b".into()],
            ..vars()
        };
        let parts = expand("{folder}/{host}", &evil).unwrap();
        assert!(
            parts.iter().all(|p| p != ".." && !p.contains('/')),
            "{parts:?}"
        );
        assert_eq!(expand("../../{host}.txt", &vars()).unwrap(), ["core-1.txt"]);
        assert_eq!(expand("/abs/{host}", &vars()).unwrap(), ["abs", "core-1"]);
        assert_eq!(
            expand(r"C:\Windows\{host}", &vars()).unwrap(),
            ["C-", "Windows", "core-1"]
        );
    }

    #[test]
    fn refused_characters_and_bad_patterns() {
        let odd = NameVars {
            host: "sw:1 <lab>?.".into(),
            ..vars()
        };
        assert_eq!(expand("{host}", &odd).unwrap(), ["sw-1 -lab--"]);
        assert!(
            expand("{hostname}.txt", &vars())
                .unwrap_err()
                .contains("{hostname}")
        );
        assert!(expand("{host.txt", &vars()).is_err());
        assert!(expand("  ", &vars()).is_err());
        assert!(expand("{host}/", &vars()).is_err());
        let deep = "a/".repeat(20) + "f.txt";
        assert!(expand(&deep, &vars()).is_err());
        let long = "x".repeat(500);
        assert_eq!(expand(&long, &vars()).unwrap()[0].chars().count(), MAX_PART);
    }

    #[test]
    fn downloads_and_numbering() {
        let parts = expand("{folder}/{host}/{date}.cfg", &vars()).unwrap();
        assert_eq!(
            download_name(&parts),
            "Switches_Building A_core-1_2026-12-08.cfg"
        );
        assert_eq!(numbered("core-1.cfg", 2), "core-1-2.cfg");
        assert_eq!(numbered("notes", 3), "notes-3");
        assert_eq!(numbered(".hidden", 2), ".hidden-2");
    }
}
