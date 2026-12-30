// SPDX-License-Identifier: GPL-3.0-or-later
//! Hosts from other apps: the files PuTTY, Termix and Remote Desktop
//! Manager export, read into the same [`ExportBundle`] an `.opnterm` file
//! holds. The import dialog then shows and applies them like any other
//! import. Shared by the apps and the web page.
//!
//! Each reader turns its file into [`Entry`]s; [`build`] turns those into
//! folders, hosts and credentials. Entries that sign in alike share one
//! credential. Nothing in a file is run or started, and what could not be
//! brought over is said in the notes.

mod putty;
mod rdm;
mod termix;

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::export::{ExportBundle, FORMAT_VERSION};
use crate::forward::PortForward;
use crate::ids::{CredentialId, FolderId, HostId, WorkspaceId};
use crate::model::{
    Credential, CredentialChoice, CredentialKind, Folder, Host, HostSettings, Inheritable,
    Protocol, SortMode,
};
use crate::order::OrderKey;
use crate::secret::Secret;
use crate::ssh_config_import::KeyCheck;

/// Which files Import… takes, for its first step.
pub const IMPORT_FILES_TEXT: &str = "Choose a file exported from OpnTerm (.opnterm), PuTTY \
     (.reg), Termix (.json) or Remote Desktop Manager (.rdm, .xml, .json or .csv).";

/// Shown for a file no reader knows.
pub const UNKNOWN_FILE_TEXT: &str = "OpnTerm can\u{2019}t read this file. Choose an .opnterm \
     file, or an export from PuTTY (.reg), Termix (.json) or Remote Desktop Manager (.rdm, .xml, \
     .json or .csv). A Remote Desktop Manager file with a master key can\u{2019}t be read: \
     export it again without one.";

const ZIP_TEXT: &str = "This is a zip file. Unzip it, then choose the file inside.";

/// The hosts of another app's export.
#[derive(Clone, Debug)]
pub struct AppImport {
    /// "PuTTY", "Termix", "Remote Desktop Manager".
    pub app: &'static str,
    pub bundle: ExportBundle,
    /// What was left out or needs doing, for the preview.
    pub notes: Vec<String>,
}

/// Reads a private key file of this computer that an export names: its text
/// and what it is. `None` when it is missing or can't be read (always, on
/// the web page).
pub type ReadKey<'a> = &'a dyn Fn(&Path) -> Option<(String, KeyCheck)>;

/// Reads another app's export. `None`: not a file any reader knows.
/// `file_name` names the session of a PuTTY for Linux session file.
pub fn read_app_export(
    file_name: &str,
    bytes: &[u8],
    read_key: ReadKey,
) -> Option<Result<AppImport, String>> {
    if bytes.starts_with(b"PK\x03\x04") {
        return Some(Err(ZIP_TEXT.into()));
    }
    let text = decode(bytes);
    let text = text.expose();
    let start = text.trim_start();
    let found = if start.starts_with('{') || start.starts_with('[') {
        let v: Value = serde_json::from_str(start).ok()?;
        let found = termix::read(&v).or_else(|| rdm::read_json(&v));
        crate::json::wipe(v);
        found
    } else if start.starts_with('<') {
        rdm::read_xml(start)
    } else {
        putty::read(file_name, text).or_else(|| rdm::read_csv(text))
    };
    Some(build(found?, read_key))
}

/// A file's text: UTF-16 with a byte order mark (what regedit writes) or
/// UTF-8.
fn decode(bytes: &[u8]) -> Secret {
    let utf16 = |rest: &[u8], unit: fn([u8; 2]) -> u16| {
        let units = rest.as_chunks::<2>().0.iter().map(|c| unit(*c));
        char::decode_utf16(units)
            .map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER))
            .collect::<String>()
    };
    Secret::from(match bytes {
        [0xff, 0xfe, rest @ ..] => utf16(rest, u16::from_le_bytes),
        [0xfe, 0xff, rest @ ..] => utf16(rest, u16::from_be_bytes),
        [0xef, 0xbb, 0xbf, rest @ ..] => String::from_utf8_lossy(rest).into_owned(),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    })
}

/// What a reader found.
struct Found {
    app: &'static str,
    entries: Vec<Entry>,
    /// Entries OpnTerm has no use for, by kind.
    skipped: BTreeMap<String, usize>,
    notes: Vec<String>,
}

impl Found {
    fn new(app: &'static str) -> Found {
        Found {
            app,
            entries: Vec::new(),
            skipped: BTreeMap::new(),
            notes: Vec::new(),
        }
    }

    fn skip(&mut self, kind: &str) {
        *self.skipped.entry(kind.to_string()).or_default() += 1;
    }

    /// A note about `n` hosts: `one` for 1, else `many` after the number.
    fn note_count(&mut self, n: usize, one: &str, many: &str) {
        match n {
            0 => {}
            1 => self.notes.push(format!("1 host {one}")),
            n => self.notes.push(format!("{n} hosts {many}")),
        }
    }
}

/// One host of a file.
struct Entry {
    /// What other entries call it in `jumps` and `parent`.
    key: String,
    name: String,
    folder: Vec<String>,
    protocol: Protocol,
    address: String,
    port: Option<u16>,
    login: Login,
    /// Jump hosts in the order they are connected through.
    jumps: Vec<String>,
    parent: Option<String>,
    /// Further settings: forwards, notes, tags.
    settings: HostSettings,
}

impl Entry {
    fn new(key: String, name: &str, protocol: Protocol, address: &str) -> Entry {
        Entry {
            key,
            name: name.to_string(),
            folder: Vec::new(),
            protocol,
            address: address.to_string(),
            port: None,
            login: Login::default(),
            jumps: Vec::new(),
            parent: None,
            settings: HostSettings::default(),
        }
    }
}

#[derive(Clone, Default, PartialEq)]
struct Login {
    /// The saved credential's name in the other app, if it had one.
    name: Option<String>,
    user: String,
    domain: String,
    secret: LoginSecret,
}

#[derive(Clone, Default, PartialEq)]
enum LoginSecret {
    #[default]
    Ask,
    Agent,
    Password(Secret),
    Key {
        text: Secret,
        passphrase: Option<Secret>,
    },
    /// A key file on the computer the export came from.
    KeyFile(PathBuf),
    /// A saved credential whose password or key is not in the file.
    MissingPassword,
    MissingKey,
}

fn some_secret(text: &str) -> Option<Secret> {
    (!text.is_empty()).then(|| Secret::from(text))
}

/// `host`, `host:port`, `[v6]:port` or a bare IPv6 address.
fn split_host_port(text: &str) -> (String, Option<u16>) {
    let text = text.trim();
    if let Some(rest) = text.strip_prefix('[') {
        let (host, after) = rest.split_once(']').unwrap_or((rest, ""));
        let port = after.strip_prefix(':').and_then(|p| p.parse().ok());
        return (host.to_string(), port);
    }
    match text.split_once(':') {
        Some((h, p)) if !p.contains(':') => match p.parse() {
            Ok(p) => (h.to_string(), Some(p)),
            Err(_) => (text.to_string(), None),
        },
        _ => (text.to_string(), None),
    }
}

fn usable_address(a: &str) -> bool {
    !a.is_empty() && a.len() <= 255 && !a.contains(|c: char| c.is_whitespace() || c.is_control())
}

/// A name on one line.
fn clean_name(name: &str) -> String {
    let s: String = name
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    s.trim().to_string()
}

/// A path that is on this computer. Reading `\\server\share` would make
/// Windows sign in to a server the file chose.
fn local_path(p: &Path) -> bool {
    let s = p.to_string_lossy();
    let slash = |c: char| c == '/' || c == '\\';
    !(s.starts_with(slash) && s[1..].starts_with(slash))
}

/// The last part of a Windows or Unix path.
fn file_part(p: &Path) -> String {
    let s = p.to_string_lossy();
    s.rsplit(['/', '\\']).next().unwrap_or(&s).to_string()
}

/// `a, b, c and 4 more`
fn list_some(names: &[String]) -> String {
    const MOST: usize = 5;
    if names.len() <= MOST {
        names.join(", ")
    } else {
        format!(
            "{} and {} more",
            names[..MOST].join(", "),
            names.len() - MOST
        )
    }
}

fn skipped_text(skipped: &BTreeMap<String, usize>) -> Option<String> {
    if skipped.is_empty() {
        return None;
    }
    let kinds: Vec<String> = skipped.iter().map(|(k, n)| format!("{k} ({n})")).collect();
    Some(format!(
        "Left out what OpnTerm can\u{2019}t open: {}.",
        kinds.join(", ")
    ))
}

/// The bundle for what a reader found.
fn build(found: Found, read_key: ReadKey) -> Result<AppImport, String> {
    let Found {
        app,
        entries,
        mut skipped,
        notes: mut last_notes,
    } = found;
    let mut b = Builder {
        ws: WorkspaceId::new(),
        read_key,
        folders: Vec::new(),
        folder_ids: HashMap::new(),
        last_folder: None,
        credentials: Vec::new(),
        logins: Vec::new(),
        needs_secret: Vec::new(),
        unread_keys: Vec::new(),
        agent_keys: Vec::new(),
    };
    let all = entries.len();
    let entries: Vec<Entry> = entries
        .into_iter()
        .filter(|e| e.protocol == Protocol::Serial || usable_address(&e.address))
        .collect();
    if entries.len() < all {
        skipped.insert("entry with no usable address".into(), all - entries.len());
    }
    if entries.is_empty() {
        let mut e = format!("There are no SSH, Telnet or serial hosts in this {app} file.");
        if let Some(s) = skipped_text(&skipped) {
            e.push(' ');
            e.push_str(&s);
        }
        return Err(e);
    }

    let ids: Vec<HostId> = entries.iter().map(|_| HostId::new()).collect();
    // The first entry of a name wins, as in the file.
    let mut by_key: HashMap<String, HostId> = HashMap::new();
    for (e, id) in entries.iter().zip(&ids) {
        by_key.entry(e.key.clone()).or_insert(*id);
    }
    let mut lost_jumps = 0;
    let mut hosts: Vec<Host> = Vec::new();
    let mut last: Option<OrderKey> = None;
    for (e, id) in entries.into_iter().zip(ids) {
        let mut settings = e.settings;
        settings.credential = b.credential(&e.login, &e.name);
        let wanted = e.jumps.len();
        let mut jumps = e.jumps.iter().filter_map(|k| by_key.get(k).copied());
        if let Some(first) = jumps.next() {
            settings.jump_host = Inheritable::Value(Some(first));
            settings.about.then_through = jumps.collect();
        }
        let kept = match settings.jump_host {
            Inheritable::Value(_) => 1 + settings.about.then_through.len(),
            Inheritable::Inherit => 0,
        };
        // Part of the way would connect somewhere else: all or nothing.
        if kept < wanted || (kept > 0 && e.jumps.iter().any(|k| by_key.get(k) == Some(&id))) {
            settings.jump_host = Inheritable::Inherit;
            settings.about.then_through.clear();
            lost_jumps += 1;
        }
        settings.about.parent = e
            .parent
            .and_then(|k| by_key.get(&k).copied())
            .filter(|p| *p != id);
        let folder = b.folder(&e.folder);
        let name = clean_name(&e.name);
        let order_key = OrderKey::between(last.as_ref(), None);
        last = Some(order_key.clone());
        hosts.push(Host {
            id,
            workspace: b.ws,
            folder,
            name: if name.is_empty() {
                e.address.clone()
            } else {
                name
            },
            protocol: e.protocol,
            address: e.address,
            port: e.port.filter(|p| Some(*p) != e.protocol.default_port()),
            order_key,
            settings,
        });
    }

    let mut notes = vec![format!("From {app}.")];
    notes.extend(skipped_text(&skipped));
    notes.append(&mut last_notes);
    match lost_jumps {
        0 => {}
        1 => notes.push(
            "1 host connects through another that isn\u{2019}t in the file: set \
             \u{201c}Connect through\u{201d} after importing."
                .into(),
        ),
        n => notes.push(format!(
            "{n} hosts connect through others that aren\u{2019}t in the file: set \
             \u{201c}Connect through\u{201d} after importing."
        )),
    }
    if !b.agent_keys.is_empty() {
        notes.push(format!(
            "Keys with a passphrase are used through the SSH agent, so load them there first: {}.",
            list_some(&b.agent_keys)
        ));
    }
    if !b.unread_keys.is_empty() {
        notes.push(format!(
            "These key files could not be read here, so their hosts ask for a password: {}. Add \
             the keys under Credentials.",
            list_some(&b.unread_keys)
        ));
    }
    let has_secret =
        |s: &LoginSecret| matches!(s, LoginSecret::Password(_) | LoginSecret::Key { .. });
    if b.logins.iter().any(|(l, _)| has_secret(&l.secret))
        || hosts
            .iter()
            .any(|h| h.settings.about.sudo_password.is_some())
    {
        notes.push(
            "This file has passwords or keys that anyone can read. OpnTerm keeps them encrypted: \
             delete the file once the import is done."
                .into(),
        );
    }
    Ok(AppImport {
        app,
        bundle: ExportBundle {
            format: FORMAT_VERSION,
            app_version: crate::VERSION.to_owned(),
            folders: b.folders,
            hosts,
            credentials: b.credentials,
            known_hosts: Vec::new(),
            needs_secret: b.needs_secret,
            snippets: Vec::new(),
            networks: Vec::new(),
            scripts: Vec::new(),
        },
        notes,
    })
}

struct Builder<'a> {
    ws: WorkspaceId,
    read_key: ReadKey<'a>,
    folders: Vec<Folder>,
    folder_ids: HashMap<Vec<String>, FolderId>,
    last_folder: Option<OrderKey>,
    credentials: Vec<Credential>,
    /// Logins already turned into a credential.
    logins: Vec<(Login, CredentialChoice)>,
    needs_secret: Vec<CredentialId>,
    unread_keys: Vec<String>,
    agent_keys: Vec<String>,
}

impl Builder<'_> {
    /// The folder at `path`, made with its parents when new.
    fn folder(&mut self, path: &[String]) -> Option<FolderId> {
        let mut parent = None;
        for depth in 1..=path.len() {
            let here = &path[..depth];
            if let Some(id) = self.folder_ids.get(here) {
                parent = Some(*id);
                continue;
            }
            let order_key = OrderKey::between(self.last_folder.as_ref(), None);
            self.last_folder = Some(order_key.clone());
            let id = FolderId::new();
            self.folders.push(Folder {
                id,
                workspace: self.ws,
                parent,
                name: clean_name(&here[depth - 1]),
                sort_mode: SortMode::Custom,
                order_key,
                defaults: HostSettings::default(),
            });
            self.folder_ids.insert(here.to_vec(), id);
            parent = Some(id);
        }
        parent
    }

    fn credential(&mut self, login: &Login, host: &str) -> CredentialChoice {
        if login.name.is_none() && login.user.is_empty() && login.secret == LoginSecret::Ask {
            return CredentialChoice::Inherit;
        }
        if let Some((_, c)) = self.logins.iter().find(|(l, _)| l == login) {
            return c.clone();
        }
        let mut missing = false;
        let mut how = "password".to_string();
        let kind = match &login.secret {
            LoginSecret::Ask => CredentialKind::AskEveryTime,
            LoginSecret::Agent => {
                how = "SSH agent".into();
                CredentialKind::Agent {
                    socket: None,
                    key_hint: None,
                }
            }
            LoginSecret::Password(p) => CredentialKind::VaultPassword {
                password: p.clone(),
            },
            LoginSecret::Key { text, passphrase } => {
                how = "key".into();
                CredentialKind::VaultKey {
                    private_key: text.clone(),
                    passphrase: passphrase.clone(),
                }
            }
            LoginSecret::KeyFile(p) => {
                let file = file_part(p);
                let read = if local_path(p) {
                    (self.read_key)(p)
                } else {
                    None
                };
                match read {
                    Some((text, KeyCheck::NoPassphrase)) => {
                        how = file;
                        CredentialKind::VaultKey {
                            private_key: Secret::from(text),
                            passphrase: None,
                        }
                    }
                    Some((_, KeyCheck::NeedsPassphrase)) => {
                        how = "SSH agent".into();
                        if !self.agent_keys.contains(&file) {
                            self.agent_keys.push(file.clone());
                        }
                        CredentialKind::Agent {
                            socket: None,
                            key_hint: Some(file),
                        }
                    }
                    Some((_, KeyCheck::NotAKey)) | None => {
                        if !self.unread_keys.contains(&file) {
                            self.unread_keys.push(file);
                        }
                        CredentialKind::AskEveryTime
                    }
                }
            }
            LoginSecret::MissingPassword => {
                missing = true;
                CredentialKind::VaultPassword {
                    password: Secret::from(""),
                }
            }
            LoginSecret::MissingKey => {
                missing = true;
                CredentialKind::VaultKey {
                    private_key: Secret::from(""),
                    passphrase: None,
                }
            }
        };
        // "admin (password)", and "admin (web-1)" for a second password.
        let who = if login.user.is_empty() {
            "No user name"
        } else {
            &login.user
        };
        let base = match &login.name {
            Some(n) => clean_name(n),
            None => format!("{who} ({how})"),
        };
        let taken = |n: &str| self.credentials.iter().any(|c| c.name == n);
        let name = if !taken(&base) {
            base
        } else {
            let mine = match &login.name {
                Some(n) => format!("{} ({who})", clean_name(n)),
                None => format!("{who} ({})", clean_name(host)),
            };
            std::iter::once(mine.clone())
                .chain((2..).map(|i| format!("{mine} {i}")))
                .find(|n| !taken(n))
                .unwrap_or(mine)
        };
        let id = CredentialId::new();
        if missing {
            self.needs_secret.push(id);
        }
        self.credentials.push(Credential {
            id,
            workspace: self.ws,
            name,
            username: login.user.clone(),
            domain: some_text(&login.domain),
            kind,
            notes: String::new(),
        });
        let choice = CredentialChoice::Saved(id);
        self.logins.push((login.clone(), choice.clone()));
        choice
    }
}

fn some_text(s: &str) -> Option<String> {
    (!s.is_empty()).then(|| s.to_string())
}

/// Adds the forwards OpnTerm can run; returns how many it left out.
fn add_forwards(settings: &mut HostSettings, forwards: Vec<PortForward>) -> usize {
    let mut left_out = 0;
    for f in forwards {
        settings.forwards.push(f);
        if crate::forward::validate_forwards(&settings.forwards).is_err() {
            settings.forwards.pop();
            left_out += 1;
        }
    }
    left_out
}
