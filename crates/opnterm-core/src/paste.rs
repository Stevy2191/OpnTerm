// SPDX-License-Identifier: GPL-3.0-or-later
//! Pasting images into a terminal (#94): the program on the host can't read
//! this computer's clipboard, so each image is copied to a folder on the
//! host over SFTP and its path is typed at the cursor (Claude Code and most
//! command-line tools take an image path). This module has the rules the
//! apps share: where the files go, their names, which old ones are cleaned
//! up and what is typed.

/// Where pasted images go unless a setting says otherwise.
pub const DEFAULT_FOLDER: &str = "~/.cache/opnterm/paste";

/// Pasted images older than this are deleted at the next paste.
pub const KEEP_SECS: u64 = 7 * 24 * 60 * 60;

/// The largest image pasted (bigger ones are refused, not cut).
pub const MAX_BYTES: usize = 50 * 1024 * 1024;

/// The image types pasted, by extension.
const EXTENSIONS: &[&str] = &["png", "jpg", "gif", "webp"];

/// The extension for an image with MIME type `mime` (or, failing that, the
/// file name `name`); `None` when it isn't an image this pastes.
pub fn extension(mime: &str, name: Option<&str>) -> Option<&'static str> {
    let by_mime = match mime.trim().to_ascii_lowercase().as_str() {
        "image/png" => Some("png"),
        "image/jpeg" | "image/jpg" => Some("jpg"),
        "image/gif" => Some("gif"),
        "image/webp" => Some("webp"),
        _ => None,
    };
    by_mime.or_else(|| {
        let ext = name?.rsplit_once('.')?.1.to_ascii_lowercase();
        match ext.as_str() {
            "jpeg" => Some("jpg"),
            e => EXTENSIONS.iter().copied().find(|x| *x == e),
        }
    })
}

/// The folder setting as the folder to use: blank means the default.
pub fn folder_or_default(setting: &str) -> &str {
    match setting.trim() {
        "" => DEFAULT_FOLDER,
        f => f,
    }
}

/// `folder` as an absolute path on the host: `~` and relative paths are
/// taken from `home`. Trailing slashes are dropped.
pub fn resolve_folder(folder: &str, home: &str) -> String {
    let home = home.trim_end_matches('/');
    let f = folder_or_default(folder);
    let abs = if f == "~" {
        home.to_string()
    } else if let Some(rest) = f.strip_prefix("~/") {
        format!("{home}/{rest}")
    } else if f.starts_with('/') {
        f.to_string()
    } else {
        format!("{home}/{f}")
    };
    match abs.trim_end_matches('/') {
        "" => "/".to_string(),
        a => a.to_string(),
    }
}

/// The folders to create, outermost first, for `dir` to exist.
pub fn folder_chain(dir: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut at = String::new();
    for part in dir.split('/').filter(|p| !p.is_empty()) {
        at.push('/');
        at.push_str(part);
        out.push(at.clone());
    }
    out
}

/// "2026-12-07-215701" for `secs` since the Unix epoch (UTC).
pub fn stamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!(
        "{y:04}-{m:02}-{d:02}-{:02}{:02}{:02}",
        rem / 3600,
        rem % 3600 / 60,
        rem % 60
    )
}

/// The names for images with extensions `exts` pasted at `secs`, none of
/// them in `taken`: "2026-12-07-215701.png", then "-2", "-3"…
pub fn file_names(secs: u64, exts: &[&str], taken: &[String]) -> Vec<String> {
    let base = stamp(secs);
    let mut used: Vec<String> = taken.to_vec();
    let mut out = Vec::new();
    for ext in exts {
        let name = (1..)
            .map(|n| match n {
                1 => format!("{base}.{ext}"),
                n => format!("{base}-{n}.{ext}"),
            })
            .find(|n| !used.contains(n))
            .expect("a free name");
        used.push(name.clone());
        out.push(name);
    }
    out
}

/// Whether `name` is a file this pasted ("2026-12-07-215701.png", or with
/// "-2"): only those are ever cleaned up.
pub fn is_pasted_name(name: &str) -> bool {
    let Some((stem, ext)) = name.rsplit_once('.') else {
        return false;
    };
    if !EXTENSIONS.contains(&ext) {
        return false;
    }
    let (stamp, n) = match stem.get(17..) {
        Some("") => (stem, None),
        Some(rest) => (&stem[..17], rest.strip_prefix('-')),
        None => return false,
    };
    if n.is_some_and(|n| n.is_empty() || !n.chars().all(|c| c.is_ascii_digit())) {
        return false;
    }
    stamp.len() == 17
        && stamp.char_indices().all(|(i, c)| match i {
            4 | 7 | 10 => c == '-',
            _ => c.is_ascii_digit(),
        })
}

/// Whether a pasted file modified at `modified` is old enough to delete.
pub fn is_stale(modified: Option<u64>, now: u64) -> bool {
    modified.is_some_and(|m| now.saturating_sub(m) > KEEP_SECS)
}

/// What is typed for these paths: each quoted for the shell when it needs
/// it, separated by spaces, with a space after the last.
pub fn typed(paths: &[String]) -> String {
    let mut out = String::new();
    for p in paths {
        let plain = !p.is_empty()
            && p.chars()
                .all(|c| c.is_ascii_alphanumeric() || "/._-+,:@%".contains(c));
        if plain {
            out.push_str(p);
        } else {
            out.push_str(&crate::tmux::shell_quote(p));
        }
        out.push(' ');
    }
    out
}

/// "Image pasted as …" or "3 images pasted to …", for the toast.
pub fn pasted_note(paths: &[String]) -> String {
    match paths {
        [one] => format!("Image pasted as {one}"),
        many => {
            let dir = many
                .first()
                .and_then(|p| p.rsplit_once('/'))
                .map(|(d, _)| d)
                .unwrap_or("");
            format!("{} images pasted to {dir}", many.len())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn extensions_from_type_or_name() {
        assert_eq!(extension("image/png", None), Some("png"));
        assert_eq!(extension("IMAGE/JPEG", None), Some("jpg"));
        assert_eq!(extension("", Some("Shot.JPEG")), Some("jpg"));
        assert_eq!(
            extension("application/octet-stream", Some("a.webp")),
            Some("webp")
        );
        assert_eq!(extension("image/tiff", Some("a.tiff")), None);
        assert_eq!(extension("text/plain", None), None);
    }

    #[test]
    fn folders_resolve_against_home() {
        assert_eq!(
            resolve_folder("", "/home/me"),
            "/home/me/.cache/opnterm/paste"
        );
        assert_eq!(resolve_folder("~/shots/", "/home/me/"), "/home/me/shots");
        assert_eq!(resolve_folder("tmp", "/home/me"), "/home/me/tmp");
        assert_eq!(resolve_folder("/tmp/x", "/home/me"), "/tmp/x");
        assert_eq!(resolve_folder("~", "/home/me"), "/home/me");
        assert_eq!(
            folder_chain("/home/me/a"),
            ["/home", "/home/me", "/home/me/a"]
        );
    }

    #[test]
    fn names_are_dated_and_unique() {
        // 2026-12-07 21:57:01 UTC
        let t = 1_796_680_621;
        assert_eq!(stamp(t), "2026-12-07-215701");
        assert_eq!(stamp(0), "1970-01-01-000000");
        let taken = vec!["2026-12-07-215701.png".to_string()];
        assert_eq!(
            file_names(t, &["png", "jpg", "png"], &taken),
            [
                "2026-12-07-215701-2.png",
                "2026-12-07-215701.jpg",
                "2026-12-07-215701-3.png"
            ]
        );
    }

    #[test]
    fn only_pasted_files_are_cleaned_up() {
        assert!(is_pasted_name("2026-12-07-215701.png"));
        assert!(is_pasted_name("2026-12-07-215701-12.webp"));
        assert!(!is_pasted_name("2026-12-07-215701-.png"));
        assert!(!is_pasted_name("2026-12-07-215701.txt"));
        assert!(!is_pasted_name("notes.png"));
        assert!(!is_pasted_name("2026-12-07-215701-ab.png"));
        let now = 1_000_000_000;
        assert!(is_stale(Some(now - KEEP_SECS - 1), now));
        assert!(!is_stale(Some(now - 60), now));
        assert!(!is_stale(None, now));
    }

    #[test]
    fn typed_paths_are_quoted_when_needed() {
        assert_eq!(typed(&["/home/me/a.png".into()]), "/home/me/a.png ");
        assert_eq!(
            typed(&["/home/me/my shots/a.png".into(), "/b.png".into()]),
            "'/home/me/my shots/a.png' /b.png "
        );
        assert_eq!(
            pasted_note(&["/x/a.png".into()]),
            "Image pasted as /x/a.png"
        );
        assert_eq!(
            pasted_note(&["/x/a.png".into(), "/x/b.png".into()]),
            "2 images pasted to /x"
        );
    }
}
