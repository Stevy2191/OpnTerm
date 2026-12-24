// SPDX-License-Identifier: GPL-3.0-or-later
//! Backup destinations (#21): where saved command output and the files a
//! script run makes go.
//!
//! - **Folder**: a folder on this computer (a NAS share mounted in Finder
//!   included). Kept in this device's settings, not the vault: a path means
//!   nothing on another device.
//! - **SFTP**: a folder on a saved host, reached with that host's
//!   credential, jump hosts, route and trusted host key.
//! - **SMB**: a share on a server (`smb://nas/backups`), signed in to with
//!   a saved credential.
//!
//! SFTP and SMB destinations live in the workspace vault and sync.
//!
//! [`save`] writes one file to a destination through [`DestFs`], whatever
//! carries it:
//!
//! - The path comes from the destination's pattern
//!   (`{job}/{host}/{date}_{time}.cfg`, see [`crate::output_name`]);
//!   folders are made as needed.
//! - The file is written under a temporary name and then renamed, so a
//!   half-written file never replaces a good one. A file of the same name
//!   is replaced.
//! - "Only when changed" compares with the newest copy of the file in its
//!   folder (the same name, any date and time) and writes nothing when it
//!   is the same.
//! - Retention removes older copies: all but the last N, or those older
//!   than N days. It only ever looks at the file's own folder and at names
//!   the pattern could have made for the same job and host, so nothing
//!   else there is touched. Without `{date}` or `{time}` in the file name
//!   there is one copy, replaced each time.

use serde::{Deserialize, Serialize};

use crate::ids::{CredentialId, DestinationId, HostId, WorkspaceId};
use crate::model::ConfigSave;
use crate::output_name::{DATE_MARK, NameVars, TIME_MARK, expand};

/// The pattern a new destination starts with.
pub const DEFAULT_PATTERN: &str = "{job}/{host}/{date}_{time}-{file}";
/// The longest name, path, server or share kept.
pub const MAX_FIELD: usize = 512;
/// The most copies "keep the last N" keeps, and days "newer than N days".
pub const MAX_KEEP: u32 = 10_000;
/// Added to a file's name while it is being written.
pub const PART_SUFFIX: &str = ".opnterm-part";

/// One destination.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Destination {
    pub id: DestinationId,
    pub workspace: WorkspaceId,
    pub name: String,
    pub place: Place,
    /// The path of each file inside [`Place`]'s folder.
    pub pattern: String,
    #[serde(default)]
    pub keep: Keep,
    /// Write nothing when the file is the same as its newest copy.
    #[serde(default)]
    pub only_changed: bool,
}

/// Where a destination's folder is.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Place {
    /// A folder on this computer (absolute path).
    Folder { path: String },
    /// A folder on a saved host: absolute, or inside the home folder.
    Sftp { host: HostId, path: String },
    /// A folder in a share: `server` is a name or address, with `:port`
    /// when it is not 445; `path` is inside the share (empty: its top).
    Smb {
        server: String,
        share: String,
        #[serde(default)]
        path: String,
        /// A saved credential with a password; none signs in as a guest.
        #[serde(default)]
        credential: Option<CredentialId>,
    },
}

impl Place {
    /// "Folder", "SFTP" or "SMB".
    pub fn kind_label(&self) -> &'static str {
        match self {
            Place::Folder { .. } => "Folder",
            Place::Sftp { .. } => "SFTP",
            Place::Smb { .. } => "SMB",
        }
    }
}

/// Which older copies stay.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", content = "n", rename_all = "snake_case")]
pub enum Keep {
    /// Every copy.
    #[default]
    All,
    /// The newest N copies (of each job and host).
    Last(u32),
    /// Copies newer than N days.
    Days(u32),
}

impl Keep {
    /// "Keep every copy", "Keep the last 30", "Keep 90 days".
    pub fn label(self) -> String {
        match self {
            Keep::All => "Keep every copy".into(),
            Keep::Last(1) => "Keep the last one".into(),
            Keep::Last(n) => format!("Keep the last {n}"),
            Keep::Days(1) => "Keep 1 day".into(),
            Keep::Days(n) => format!("Keep {n} days"),
        }
    }
}

/// A new destination for `workspace`, with the default pattern.
pub fn new_destination(workspace: WorkspaceId, name: &str, place: Place) -> Destination {
    Destination {
        id: DestinationId::new(),
        workspace,
        name: name.trim().to_string(),
        place,
        pattern: DEFAULT_PATTERN.to_string(),
        keep: Keep::All,
        only_changed: false,
    }
}

/// Example values, to check a pattern and show what it gives.
pub fn sample_vars() -> NameVars {
    NameVars {
        host: "core-1".into(),
        folder: vec!["Switches".into()],
        date: "2026-12-09".into(),
        time: "10-40-38".into(),
        job: "Backup config".into(),
        file: "running-config.txt".into(),
    }
}

/// Why a destination cannot be saved, in plain words.
pub fn check(d: &Destination) -> Result<(), String> {
    let long = |s: &str| s.chars().count() > MAX_FIELD;
    if d.name.trim().is_empty() {
        return Err("Give the destination a name.".into());
    }
    if long(&d.name) || long(&d.pattern) {
        return Err("That is too long.".into());
    }
    expand(&d.pattern, &sample_vars())?;
    match d.keep {
        Keep::Last(0) | Keep::Days(0) => return Err("Keep at least 1.".into()),
        Keep::Last(n) | Keep::Days(n) if n > MAX_KEEP => {
            return Err(format!("Keep at most {MAX_KEEP}."));
        }
        _ => {}
    }
    match &d.place {
        Place::Folder { path } => {
            let p = path.trim();
            if p.is_empty() {
                return Err("Choose the folder.".into());
            }
            if long(p) {
                return Err("That is too long.".into());
            }
            if !(p.starts_with('/') || p.starts_with('\\') || p.get(1..3) == Some(":\\")) {
                return Err("Give the folder's full path.".into());
            }
        }
        Place::Sftp { path, .. } => {
            if long(path) {
                return Err("That is too long.".into());
            }
        }
        Place::Smb {
            server,
            share,
            path,
            ..
        } => {
            let server = server.trim();
            if server.is_empty() {
                return Err("Give the server's name or address.".into());
            }
            if share.trim().is_empty() {
                return Err("Give the share's name.".into());
            }
            if share.contains(['/', '\\']) {
                return Err("The share is one name: put folders in the path.".into());
            }
            if server.contains(['/', '\\', ' ']) {
                return Err("The server is a name or address, like nas.local.".into());
            }
            if long(server) || long(share) || long(path) {
                return Err("That is too long.".into());
            }
        }
    }
    Ok(())
}

/// The folder of a [`ConfigSave`] as it is kept: trimmed, with `/` between
/// its parts. It stays inside the destination.
pub fn check_config_folder(folder: &str) -> Result<String, String> {
    let f = folder.trim().replace('\\', "/");
    if f.is_empty() {
        return Ok(f);
    }
    let bad = f.contains(['{', '}'])
        || f.chars().any(char::is_control)
        || f.chars().count() > MAX_FIELD
        || f.split('/').any(|p| matches!(p.trim(), "" | "." | ".."));
    if bad {
        return Err("Give a folder inside the destination, like Switch Configs/ATS.".into());
    }
    Ok(f)
}

/// The file name of a [`ConfigSave`] as it is kept: one name, with
/// `{host}` in it, so that two switches never write the same file.
pub fn check_config_name(name: &str) -> Result<String, String> {
    let n = name.trim();
    if n.is_empty() {
        return Err("Give the files a name.".into());
    }
    if n.contains(['/', '\\']) || n.contains("..") {
        return Err("The file name is one name: put folders in the folder field.".into());
    }
    if n.chars().count() > MAX_FIELD {
        return Err("That is too long.".into());
    }
    if n.contains("{job}") || n.contains("{file}") {
        return Err("Use {host}, {folder}, {date} or {time} in the file name.".into());
    }
    expand(n, &sample_vars())?;
    if !n.contains("{host}") {
        return Err("The file name needs {host}, so each switch gets its own file.".into());
    }
    Ok(n.to_string())
}

/// What `name` gives for an example switch, for under the field.
pub fn config_name_example(name: &str) -> Result<String, String> {
    let name = check_config_name(name)?;
    let vars = NameVars {
        host: "core-sw-01".into(),
        ..sample_vars()
    };
    Ok(expand(&name, &vars)?.join("/"))
}

/// `d` for saving configs as `save` says: in its folder, under its name,
/// and only when the config changed.
pub fn config_destination(d: &Destination, save: &ConfigSave) -> Result<Destination, String> {
    let folder = check_config_folder(&save.folder)?;
    let name = check_config_name(&save.name)?;
    Ok(Destination {
        pattern: match folder.as_str() {
            "" => name,
            f => format!("{f}/{name}"),
        },
        only_changed: true,
        ..d.clone()
    })
}

/// `smb://nas/backups/switches` (`nas:4445` for another port) from what a
/// person may paste: the server, the share and the path in it.
pub fn parse_smb_url(text: &str) -> Option<(String, String, String)> {
    let t = text.trim();
    let rest = t
        .strip_prefix("smb://")
        .or_else(|| t.strip_prefix("\\\\"))
        .or_else(|| t.strip_prefix("//"))?;
    let rest = rest.replace('\\', "/");
    let mut parts = rest.split('/').filter(|p| !p.is_empty());
    let server = parts.next()?.to_string();
    // A user name in the URL (`smb://me@nas/...`) is not kept here.
    let server = server.rsplit('@').next().unwrap_or_default().to_string();
    let share = parts.next()?.to_string();
    let path = parts.collect::<Vec<_>>().join("/");
    (!server.is_empty()).then_some((server, share, path))
}

/// The folders of a path given as text (`/` or `\`), without empty parts.
pub fn path_parts(path: &str) -> Vec<String> {
    path.split(['/', '\\'])
        .filter(|p| !p.is_empty() && *p != ".")
        .map(str::to_string)
        .collect()
}

/// A file in a destination folder, as a listing shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    /// Seconds since 1970 (0 when the server does not say).
    pub modified: u64,
    pub folder: bool,
}

/// Reads and writes a destination's files. Paths are parts below the
/// destination's own folder; implementations add that folder.
///
/// Called with concrete types (the apps' SFTP, SMB and folder writers),
/// so whether a future can move between threads is known there.
#[allow(async_fn_in_trait)]
pub trait DestFs {
    /// The entries of a folder; an empty list when it does not exist.
    async fn list(&mut self, dir: &[String]) -> Result<Vec<Listed>, String>;
    /// Makes the folder and those above it, as far as missing.
    async fn make_dirs(&mut self, dir: &[String]) -> Result<(), String>;
    async fn read(&mut self, path: &[String]) -> Result<Vec<u8>, String>;
    /// Writes a new file (replacing a leftover of the same name).
    async fn write(&mut self, path: &[String], bytes: &[u8]) -> Result<(), String>;
    /// Renames `from` to `to`, replacing `to` if it exists, so that `to`
    /// is never left half-written.
    async fn replace(&mut self, from: &[String], to: &[String]) -> Result<(), String>;
    async fn remove(&mut self, path: &[String]) -> Result<(), String>;
}

/// What [`save`] did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Saved {
    /// Written at `path` (inside the destination's folder); `removed`:
    /// older copies retention deleted.
    Written { path: String, removed: Vec<String> },
    /// Nothing written: the newest copy, `same_as`, is the same.
    Unchanged { same_as: String },
}

impl Saved {
    /// For a log line: "saved switches/core-1/....cfg (2 older removed)".
    pub fn describe(&self) -> String {
        match self {
            Saved::Written { path, removed } => match removed.len() {
                0 => format!("saved {path}"),
                1 => format!("saved {path} (1 older copy removed)"),
                n => format!("saved {path} ({n} older copies removed)"),
            },
            Saved::Unchanged { same_as } => format!("unchanged since {same_as}, not saved again"),
        }
    }

    /// [`Saved::describe`] as a line of its own: "Saved switches/....cfg".
    pub fn line(&self) -> String {
        let s = self.describe();
        let mut c = s.chars();
        c.next()
            .map(|f| f.to_uppercase().chain(c).collect())
            .unwrap_or_default()
    }
}

/// One piece of a file name the pattern makes.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Piece {
    Text(String),
    /// `2026-12-09`.
    Date,
    /// `10-40-38`.
    Time,
}

/// The names `pattern` makes in a folder for `vars`, whatever the date and
/// time: what counts as a copy of the same file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copies {
    pieces: Vec<Piece>,
}

impl Copies {
    /// For the file `pattern` gives with `vars`; `None` when the pattern
    /// does not expand.
    pub fn of(pattern: &str, vars: &NameVars) -> Option<Copies> {
        let marked = NameVars {
            date: DATE_MARK.into(),
            time: TIME_MARK.into(),
            ..vars.clone()
        };
        let name = expand(pattern, &marked).ok()?.pop()?;
        let mut pieces = Vec::new();
        let mut text = String::new();
        for c in name.chars() {
            let mark = match c.to_string().as_str() {
                DATE_MARK => Some(Piece::Date),
                TIME_MARK => Some(Piece::Time),
                _ => None,
            };
            match mark {
                Some(p) => {
                    if !text.is_empty() {
                        pieces.push(Piece::Text(std::mem::take(&mut text)));
                    }
                    pieces.push(p);
                }
                None => text.push(c),
            }
        }
        if !text.is_empty() {
            pieces.push(Piece::Text(text));
        }
        Some(Copies { pieces })
    }

    /// Whether `name` is one of these copies.
    pub fn matches(&self, name: &str) -> bool {
        let mut rest = name;
        for p in &self.pieces {
            let (len, ok): (usize, fn(&str) -> bool) = match p {
                Piece::Text(t) => match rest.strip_prefix(t.as_str()) {
                    Some(r) => {
                        rest = r;
                        continue;
                    }
                    None => return false,
                },
                Piece::Date => (10, |s| shape(s, "dddd-dd-dd")),
                Piece::Time => (8, |s| shape(s, "dd-dd-dd")),
            };
            match rest.get(..len) {
                Some(head) if ok(head) => rest = &rest[len..],
                _ => return false,
            }
        }
        rest.is_empty()
    }
}

/// `s` has the shape `want`: `d` a digit, anything else itself.
fn shape(s: &str, want: &str) -> bool {
    s.len() == want.len()
        && s.bytes().zip(want.bytes()).all(|(c, w)| {
            if w == b'd' {
                c.is_ascii_digit()
            } else {
                c == w
            }
        })
}

/// The copies in `listing` (files only), newest first: by time, then by
/// name (a date in the name sorts the same).
fn copies_newest_first<'a>(listing: &'a [Listed], copies: &Copies) -> Vec<&'a Listed> {
    let mut v: Vec<&Listed> = listing
        .iter()
        .filter(|l| !l.folder && copies.matches(&l.name))
        .collect();
    v.sort_by(|a, b| (b.modified, &b.name).cmp(&(a.modified, &a.name)));
    v
}

/// The copies retention removes once `written` is there: never `written`
/// itself.
pub fn to_remove(
    keep: Keep,
    listing: &[Listed],
    copies: &Copies,
    written: &str,
    now: u64,
) -> Vec<String> {
    let older: Vec<&Listed> = copies_newest_first(listing, copies)
        .into_iter()
        .filter(|l| l.name != written)
        .collect();
    match keep {
        Keep::All => Vec::new(),
        // The new file is one of the N.
        Keep::Last(n) => older
            .iter()
            .skip((n as usize).saturating_sub(1))
            .map(|l| l.name.clone())
            .collect(),
        Keep::Days(n) => {
            let cutoff = now.saturating_sub(u64::from(n) * 86_400);
            older
                .iter()
                .filter(|l| l.modified < cutoff)
                .map(|l| l.name.clone())
                .collect()
        }
    }
}

/// Writes `bytes` to `d` at the path its pattern gives for `vars`. `now`:
/// seconds since 1970, for retention by days.
pub async fn save<F: DestFs>(
    fs: &mut F,
    d: &Destination,
    vars: &NameVars,
    bytes: &[u8],
    now: u64,
) -> Result<Saved, String> {
    let parts = expand(&d.pattern, vars)?;
    let (name, dir) = parts.split_last().ok_or("The file name is empty.")?;
    let path_text = parts.join("/");
    let copies = Copies::of(&d.pattern, vars).ok_or("The file name is empty.")?;
    fs.make_dirs(dir).await?;
    let listing = fs.list(dir).await?;
    let at = |n: &str| {
        let mut p = dir.to_vec();
        p.push(n.to_string());
        p
    };
    if d.only_changed
        && let Some(newest) = copies_newest_first(&listing, &copies).first()
        && fs.read(&at(&newest.name)).await? == bytes
    {
        let mut same = dir.to_vec();
        same.push(newest.name.clone());
        return Ok(Saved::Unchanged {
            same_as: same.join("/"),
        });
    }
    let part = at(&format!(".{name}{PART_SUFFIX}"));
    if let Err(e) = fs.write(&part, bytes).await {
        let _ = fs.remove(&part).await;
        return Err(e);
    }
    if let Err(e) = fs.replace(&part, &at(name)).await {
        let _ = fs.remove(&part).await;
        return Err(e);
    }
    let mut removed = Vec::new();
    for old in to_remove(d.keep, &listing, &copies, name, now) {
        // A copy that cannot be removed stays; the new file is written.
        if fs.remove(&at(&old)).await.is_ok() {
            removed.push(old);
        }
    }
    Ok(Saved::Written {
        path: path_text,
        removed,
    })
}

/// A failure's text, made plain: the server's code for a full disk, a
/// refused sign-in or a missing share becomes a sentence.
pub fn plain_error(e: &str) -> String {
    let l = e.to_ascii_lowercase();
    if l.contains("disk_full")
        || l.contains("disk full")
        || l.contains("no space")
        || l.contains("quota")
        || l.contains("insufficient")
    {
        "The destination is full; the earlier files are kept.".into()
    } else if l.contains("logon_failure")
        || l.contains("logon failure")
        || l.contains("wrong password")
        || l.contains("account_restriction")
    {
        "The server refused the user name or password.".into()
    } else if l.contains("bad_network_name") {
        "The server has no share by that name.".into()
    } else if l.contains("access_denied") || l.contains("permission denied") {
        format!("Permission denied ({}).", e.trim())
    } else {
        e.trim().to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    /// Files in memory; `full` makes writes fail.
    #[derive(Default)]
    struct Mem {
        files: BTreeMap<String, (Vec<u8>, u64)>,
        dirs: Vec<String>,
        full: bool,
        clock: u64,
    }

    impl DestFs for Mem {
        async fn list(&mut self, dir: &[String]) -> Result<Vec<Listed>, String> {
            let pre = if dir.is_empty() {
                String::new()
            } else {
                format!("{}/", dir.join("/"))
            };
            Ok(self
                .files
                .iter()
                .filter_map(|(k, (_, m))| {
                    let n = k.strip_prefix(&pre)?;
                    (!n.contains('/')).then(|| Listed {
                        name: n.to_string(),
                        modified: *m,
                        folder: false,
                    })
                })
                .collect())
        }
        async fn make_dirs(&mut self, dir: &[String]) -> Result<(), String> {
            self.dirs.push(dir.join("/"));
            Ok(())
        }
        async fn read(&mut self, path: &[String]) -> Result<Vec<u8>, String> {
            self.files
                .get(&path.join("/"))
                .map(|f| f.0.clone())
                .ok_or_else(|| "missing".into())
        }
        async fn write(&mut self, path: &[String], bytes: &[u8]) -> Result<(), String> {
            // Half a file, then the failure.
            self.files
                .insert(path.join("/"), (bytes[..bytes.len() / 2].to_vec(), 0));
            if self.full {
                return Err("STATUS_DISK_FULL".into());
            }
            self.files.insert(path.join("/"), (bytes.to_vec(), 0));
            Ok(())
        }
        async fn replace(&mut self, from: &[String], to: &[String]) -> Result<(), String> {
            let (b, _) = self.files.remove(&from.join("/")).ok_or("missing")?;
            self.clock += 1;
            self.files.insert(to.join("/"), (b, self.clock));
            Ok(())
        }
        async fn remove(&mut self, path: &[String]) -> Result<(), String> {
            self.files.remove(&path.join("/"));
            Ok(())
        }
    }

    fn run<T>(f: impl std::future::Future<Output = T>) -> T {
        let mut f = std::pin::pin!(f);
        let mut cx = std::task::Context::from_waker(std::task::Waker::noop());
        loop {
            if let std::task::Poll::Ready(v) = f.as_mut().poll(&mut cx) {
                return v;
            }
        }
    }

    fn dest(pattern: &str, keep: Keep, only_changed: bool) -> Destination {
        Destination {
            pattern: pattern.into(),
            keep,
            only_changed,
            ..new_destination(
                WorkspaceId(uuid::Uuid::nil()),
                "NAS",
                Place::Folder { path: "/b".into() },
            )
        }
    }

    fn at(host: &str, day: u32) -> NameVars {
        NameVars {
            host: host.into(),
            date: format!("2026-12-{day:02}"),
            time: "10-00-00".into(),
            job: "Backup".into(),
            file: "output.txt".into(),
            ..Default::default()
        }
    }

    #[test]
    fn writes_through_a_part_file_and_makes_the_folders() {
        let mut fs = Mem::default();
        let d = dest("{job}/{host}/{date}.cfg", Keep::All, false);
        let s = run(save(&mut fs, &d, &at("sw1", 1), b"conf", 0)).unwrap();
        assert_eq!(
            s,
            Saved::Written {
                path: "Backup/sw1/2026-12-01.cfg".into(),
                removed: vec![]
            }
        );
        assert_eq!(fs.dirs, ["Backup/sw1"]);
        assert_eq!(
            fs.files.keys().collect::<Vec<_>>(),
            ["Backup/sw1/2026-12-01.cfg"]
        );
    }

    #[test]
    fn a_full_disk_keeps_the_good_file_and_leaves_no_part() {
        let mut fs = Mem::default();
        let d = dest("{host}.cfg", Keep::All, false);
        run(save(&mut fs, &d, &at("sw1", 1), b"good", 0)).unwrap();
        fs.full = true;
        let e = run(save(&mut fs, &d, &at("sw1", 2), b"newer", 0)).unwrap_err();
        assert_eq!(
            plain_error(&e),
            "The destination is full; the earlier files are kept."
        );
        assert_eq!(fs.files.len(), 1);
        assert_eq!(fs.files["sw1.cfg"].0, b"good");
    }

    #[test]
    fn keep_the_last_n_of_each_host() {
        let mut fs = Mem::default();
        let d = dest("{host}/{date}_{time}.cfg", Keep::Last(2), false);
        // Something else in the folder is never touched.
        fs.files
            .insert("sw1/notes.txt".into(), (b"mine".to_vec(), 0));
        for day in 1..=4 {
            run(save(&mut fs, &d, &at("sw1", day), b"x", 0)).unwrap();
        }
        let last = run(save(&mut fs, &d, &at("sw1", 5), b"x", 0)).unwrap();
        assert_eq!(
            last,
            Saved::Written {
                path: "sw1/2026-12-05_10-00-00.cfg".into(),
                removed: vec!["2026-12-03_10-00-00.cfg".into()],
            }
        );
        // The newest two copies, and the other file.
        assert_eq!(
            fs.files.keys().collect::<Vec<_>>(),
            [
                "sw1/2026-12-04_10-00-00.cfg",
                "sw1/2026-12-05_10-00-00.cfg",
                "sw1/notes.txt"
            ]
        );

        // Another host in the same folder keeps its own copies.
        let flat = dest("{host}_{date}.cfg", Keep::Last(1), false);
        let mut fs = Mem::default();
        run(save(&mut fs, &flat, &at("sw1", 1), b"a", 0)).unwrap();
        run(save(&mut fs, &flat, &at("sw2", 1), b"b", 0)).unwrap();
        run(save(&mut fs, &flat, &at("sw1", 2), b"c", 0)).unwrap();
        assert_eq!(
            fs.files.keys().collect::<Vec<_>>(),
            ["sw1_2026-12-02.cfg", "sw2_2026-12-01.cfg"]
        );
    }

    #[test]
    fn keep_days_by_the_files_time() {
        let copies = Copies::of("{date}.cfg", &at("sw1", 1)).unwrap();
        let day = 86_400;
        let listing = vec![
            Listed {
                name: "2026-12-01.cfg".into(),
                modified: 100 * day,
                folder: false,
            },
            Listed {
                name: "2026-11-01.cfg".into(),
                modified: 70 * day,
                folder: false,
            },
            Listed {
                name: "2026-10-01.cfg".into(),
                modified: 40 * day,
                folder: false,
            },
        ];
        assert_eq!(
            to_remove(
                Keep::Days(45),
                &listing,
                &copies,
                "2026-12-01.cfg",
                100 * day
            ),
            ["2026-10-01.cfg"]
        );
        assert!(to_remove(Keep::All, &listing, &copies, "x", 100 * day).is_empty());
    }

    #[test]
    fn only_when_changed_skips_the_same_config() {
        let mut fs = Mem::default();
        let d = dest("{host}/{date}_{time}.cfg", Keep::All, true);
        run(save(&mut fs, &d, &at("sw1", 1), b"hostname sw1\n", 0)).unwrap();
        let s = run(save(&mut fs, &d, &at("sw1", 2), b"hostname sw1\n", 0)).unwrap();
        assert_eq!(
            s,
            Saved::Unchanged {
                same_as: "sw1/2026-12-01_10-00-00.cfg".into()
            }
        );
        let s = run(save(&mut fs, &d, &at("sw1", 3), b"hostname core\n", 0)).unwrap();
        assert!(matches!(s, Saved::Written { .. }), "{s:?}");
        assert_eq!(fs.files.len(), 2);
    }

    #[test]
    fn copies_match_only_dates_and_times_in_their_place() {
        let c = Copies::of("{host}-{date}_{time}.txt", &at("sw1", 1)).unwrap();
        assert!(c.matches("sw1-2026-12-09_23-59-01.txt"));
        assert!(!c.matches("sw1-2026-12-09_23-59-01.txt.bak"));
        assert!(!c.matches("sw10-2026-12-09_23-59-01.txt"));
        assert!(!c.matches("sw1-2026-1x-09_23-59-01.txt"));
        assert!(!c.matches(".sw1-2026-12-09_23-59-01.txt.opnterm-part"));
    }

    #[test]
    fn checks_and_urls() {
        let ws = WorkspaceId(uuid::Uuid::nil());
        let mut d = new_destination(
            ws,
            "NAS",
            Place::Smb {
                server: "nas.local".into(),
                share: "backups".into(),
                path: "switches".into(),
                credential: None,
            },
        );
        assert_eq!(check(&d), Ok(()));
        d.pattern = "{nope}".into();
        assert!(check(&d).unwrap_err().contains("{nope}"));
        d.pattern = DEFAULT_PATTERN.into();
        d.keep = Keep::Last(0);
        assert!(check(&d).is_err());
        d.keep = Keep::Days(30);
        d.place = Place::Smb {
            server: "nas".into(),
            share: "a/b".into(),
            path: String::new(),
            credential: None,
        };
        assert!(check(&d).is_err());
        d.place = Place::Folder {
            path: "relative".into(),
        };
        assert!(check(&d).is_err());
        d.place = Place::Folder {
            path: "/Volumes/backups".into(),
        };
        assert_eq!(check(&d), Ok(()));

        assert_eq!(
            parse_smb_url("smb://me@nas.local/backups/switches/core"),
            Some(("nas.local".into(), "backups".into(), "switches/core".into()))
        );
        assert_eq!(
            parse_smb_url(r"\\NAS\backups"),
            Some(("NAS".into(), "backups".into(), String::new()))
        );
        assert_eq!(parse_smb_url("smb://nas"), None);
        assert_eq!(path_parts("/srv//backups/./x"), ["srv", "backups", "x"]);
    }

    #[test]
    fn serialized_form_is_stable() {
        let d = new_destination(
            WorkspaceId(uuid::Uuid::nil()),
            "NAS",
            Place::Smb {
                server: "nas".into(),
                share: "b".into(),
                path: String::new(),
                credential: None,
            },
        );
        let v = serde_json::to_value(&d).unwrap();
        assert_eq!(v["place"]["type"], "smb");
        assert_eq!(v["keep"]["type"], "all");
        let back: Destination = serde_json::from_value(v).unwrap();
        assert_eq!(back, d);
        let keep: Keep = serde_json::from_str(r#"{"type":"last","n":30}"#).unwrap();
        assert_eq!(keep, Keep::Last(30));
    }
}
