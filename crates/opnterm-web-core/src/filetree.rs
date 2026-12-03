// SPDX-License-Identifier: GPL-3.0-or-later
//! The Files tab without the page: the folder tree beside the listing,
//! checks on names typed for new folders and renames, and which uploads
//! would replace a file. Listings, paths, sizes and the transfer rows are
//! shared with the apps (`opnterm_core::files`).

use std::collections::{BTreeMap, BTreeSet};

use opnterm_core::files::{FileEntry, ancestors, remote_join};

/// One line of the folder tree.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct TreeRow {
    pub path: String,
    pub name: String,
    pub depth: usize,
    pub open: bool,
}

/// The server's folders as far as they were opened: `/` at the top, each
/// open folder's subfolders below it once listed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct FolderTree {
    /// Subfolder names of each listed folder, sorted.
    children: BTreeMap<String, Vec<String>>,
    open: BTreeSet<String>,
}

impl FolderTree {
    /// Records the subfolders of `path` from its listing.
    pub fn listed(&mut self, path: &str, entries: &[FileEntry]) {
        let mut names: Vec<String> = entries
            .iter()
            .filter(|e| e.is_folder())
            .map(|e| e.name.clone())
            .collect();
        names.sort_by_key(|n| (n.to_lowercase(), n.clone()));
        self.children.insert(path.to_string(), names);
    }

    /// Whether `path`'s subfolders are known.
    pub fn is_listed(&self, path: &str) -> bool {
        self.children.contains_key(path)
    }

    /// Opens `path` and every folder above it (the current folder is always
    /// visible in the tree). Returns the ones not listed yet, top first.
    pub fn reveal(&mut self, path: &str) -> Vec<String> {
        let mut missing = Vec::new();
        for p in ancestors(path) {
            self.open.insert(p.clone());
            if !self.is_listed(&p) {
                missing.push(p);
            }
        }
        missing
    }

    /// Opens or closes `path`; `true` when it is now open and not listed.
    pub fn toggle(&mut self, path: &str) -> bool {
        if !self.open.remove(path) {
            self.open.insert(path.to_string());
            return !self.is_listed(path);
        }
        false
    }

    /// Forgets `path` and everything below it (it was deleted or renamed).
    pub fn forget(&mut self, path: &str) {
        let below = format!("{}/", path.trim_end_matches('/'));
        self.children
            .retain(|p, _| p != path && !p.starts_with(&below));
        self.open.retain(|p| p != path && !p.starts_with(&below));
    }

    /// The tree's lines, top down; dot-folders only when `show_hidden`.
    pub fn rows(&self, show_hidden: bool) -> Vec<TreeRow> {
        let mut out = Vec::new();
        let mut stack = vec![("/".to_string(), "/".to_string(), 0usize)];
        while let Some((path, name, depth)) = stack.pop() {
            let open = self.open.contains(&path);
            if open && let Some(kids) = self.children.get(&path) {
                for k in kids.iter().rev() {
                    if show_hidden || !k.starts_with('.') {
                        stack.push((remote_join(&path, k), k.clone(), depth + 1));
                    }
                }
            }
            out.push(TreeRow {
                path,
                name,
                depth,
                open,
            });
        }
        out
    }
}

/// Checks a name typed for a new folder or a rename; the error says why.
pub fn check_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Enter a name.".into());
    }
    if n == "." || n == ".." {
        return Err("That name is taken by the folder itself.".into());
    }
    if n.contains('/') {
        return Err("A name cannot contain \u{201c}/\u{201d}.".into());
    }
    if n.contains('\0') {
        return Err("A name cannot contain a null character.".into());
    }
    Ok(n.to_string())
}

/// The names in `uploads` that already exist in the folder `listing`.
pub fn replaced(uploads: &[String], listing: &[FileEntry]) -> Vec<String> {
    uploads
        .iter()
        .filter(|u| listing.iter().any(|e| &e.name == *u))
        .cloned()
        .collect()
}

/// The question before uploads replace files on the server.
pub fn replace_question(names: &[String]) -> String {
    match names {
        [one] => format!("\u{201c}{one}\u{201d} already exists here. Replace it?"),
        many => format!("{} files already exist here. Replace them?", many.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use opnterm_core::files::FileKind;

    fn entry(name: &str, kind: FileKind) -> FileEntry {
        FileEntry {
            name: name.into(),
            kind,
            size: None,
            modified: None,
            mode: None,
            owner: None,
            link_target: None,
        }
    }

    fn folders(names: &[&str]) -> Vec<FileEntry> {
        names.iter().map(|n| entry(n, FileKind::Folder)).collect()
    }

    fn lines(t: &FolderTree, hidden: bool) -> Vec<String> {
        t.rows(hidden)
            .into_iter()
            .map(|r| format!("{}{}", "  ".repeat(r.depth), r.name))
            .collect()
    }

    #[test]
    fn reveal_opens_the_way_to_a_folder() {
        let mut t = FolderTree::default();
        assert_eq!(t.reveal("/home/opnterm"), ["/", "/home", "/home/opnterm"]);
        t.listed("/", &folders(&["home", "etc", ".snap"]));
        t.listed("/home", &folders(&["opnterm"]));
        assert_eq!(t.reveal("/home/opnterm"), ["/home/opnterm"]);
        t.listed(
            "/home/opnterm",
            &[
                entry("b", FileKind::Folder),
                entry("notes.md", FileKind::File),
            ],
        );
        assert_eq!(
            lines(&t, false),
            ["/", "  etc", "  home", "    opnterm", "      b"]
        );
        assert_eq!(
            lines(&t, true),
            ["/", "  .snap", "  etc", "  home", "    opnterm", "      b"]
        );
    }

    #[test]
    fn toggling_and_forgetting() {
        let mut t = FolderTree::default();
        t.reveal("/");
        t.listed("/", &folders(&["srv", "opt"]));
        assert!(t.toggle("/opt"), "a closed, unlisted folder needs listing");
        t.listed("/opt", &folders(&["stacks"]));
        assert_eq!(lines(&t, false), ["/", "  opt", "    stacks", "  srv"]);
        assert!(!t.toggle("/opt"));
        assert_eq!(lines(&t, false), ["/", "  opt", "  srv"]);
        assert!(!t.toggle("/opt"), "listed already");
        t.forget("/opt");
        assert!(!t.is_listed("/opt"));
        assert_eq!(lines(&t, false), ["/", "  opt", "  srv"]);
        assert!(t.toggle("/opt"));
    }

    #[test]
    fn names() {
        assert_eq!(check_name("  logs "), Ok("logs".into()));
        assert!(check_name("").is_err());
        assert!(check_name("..").is_err());
        assert!(check_name("a/b").is_err());
        let listing = [entry("a.txt", FileKind::File), entry("b", FileKind::Folder)];
        assert_eq!(
            replaced(&["a.txt".into(), "c.txt".into()], &listing),
            ["a.txt"]
        );
        assert_eq!(
            replace_question(&["a.txt".into()]),
            "\u{201c}a.txt\u{201d} already exists here. Replace it?"
        );
        assert_eq!(
            replace_question(&["a".into(), "b".into()]),
            "2 files already exist here. Replace them?"
        );
    }
}
