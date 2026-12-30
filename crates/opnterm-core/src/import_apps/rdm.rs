// SPDX-License-Identifier: GPL-3.0-or-later
//! Devolutions Remote Desktop Manager's exports: `.rdm` and `.xml` (an
//! element per entry), `.json` (the same fields) and `.csv` (a header row,
//! `Terminal\Host` for a nested field). All three become one JSON shape,
//! read by [`entries`].
//!
//! In `.rdm` and `.json` files the passwords are encrypted
//! (`SafePassword`) in a way Devolutions doesn't publish, so they are left
//! out and said so. A CSV file has them in the clear.

use std::collections::HashMap;
use std::path::PathBuf;

use serde_json::{Map, Value};

use super::{Entry, Found, Login, LoginSecret, some_secret, split_host_port};
use crate::model::Protocol;

/// The credential "Inherited": the folder's.
const INHERITED: &str = "1310cf82-6fab-4b7a-9eea-3e2e451ca2cf";

const APP: &str = "Remote Desktop Manager";

pub(super) fn read_json(v: &Value) -> Option<Found> {
    let list = match get(v, "Connections") {
        Some(c) => c.as_array()?.as_slice(),
        None => match v {
            Value::Array(a) => a.as_slice(),
            v => std::slice::from_ref(v),
        },
    };
    list.iter()
        .any(|c| get(c, "ConnectionType").is_some())
        .then(|| entries(APP, list))
}

pub(super) fn read_xml(text: &str) -> Option<Found> {
    // A parser's error can quote the file, secrets and all: not shown.
    let doc = roxmltree::Document::parse(text).ok()?;
    let list: Vec<Value> = doc
        .descendants()
        .filter(|n| {
            n.has_tag_name("Connection")
                && n.children().any(|c| {
                    let tag = c.tag_name().name();
                    tag == "ConnectionType" || tag == "Name"
                })
        })
        .map(|n| element(n, 0))
        .collect();
    let found = (!list.is_empty()).then(|| entries(APP, &list));
    crate::json::wipe(Value::Array(list));
    found
}

/// An element as JSON: its text, or an object of its children (a list for
/// one that repeats).
fn element(n: roxmltree::Node, depth: usize) -> Value {
    const DEEPEST: usize = 32;
    let mut out = Map::new();
    if depth < DEEPEST {
        for c in n.children().filter(|c| c.is_element()) {
            let v = element(c, depth + 1);
            match out.get_mut(c.tag_name().name()) {
                Some(Value::Array(a)) => a.push(v),
                Some(first) => *first = Value::Array(vec![first.take(), v]),
                None => {
                    out.insert(c.tag_name().name().to_string(), v);
                }
            }
        }
    }
    if out.is_empty() {
        Value::String(n.text().unwrap_or("").to_string())
    } else {
        Value::Object(out)
    }
}

pub(super) fn read_csv(text: &str) -> Option<Found> {
    let mut rows = csv_rows(text).into_iter();
    let header = rows.next()?;
    let named = |want: &[&str]| {
        header.iter().any(|h| {
            let last = h.rsplit('\\').next().unwrap_or(h).trim();
            want.iter().any(|w| last.eq_ignore_ascii_case(w))
        })
    };
    if header.len() < 2 || !named(&["Host", "HostName", "Address", "Url"]) {
        return None;
    }
    let list: Vec<Value> = rows
        .filter(|r| r.iter().any(|c| !c.trim().is_empty()))
        .map(|r| {
            let mut out = Value::Object(Map::new());
            for (column, cell) in header.iter().zip(r) {
                if !cell.trim().is_empty() {
                    put(&mut out, column.trim(), cell);
                }
            }
            out
        })
        .collect();
    let app = if named(&["ConnectionType"]) {
        APP
    } else {
        "CSV"
    };
    let found = entries(app, &list);
    crate::json::wipe(Value::Array(list));
    Some(found)
}

/// Sets `Terminal\Host` inside `v`.
fn put(v: &mut Value, path: &str, cell: String) {
    let (first, rest) = match path.split_once('\\') {
        Some((f, r)) => (f, Some(r)),
        None => (path, None),
    };
    let Value::Object(m) = v else { return };
    match rest {
        None => {
            m.insert(first.to_string(), Value::String(cell));
        }
        Some(rest) => {
            let inner = m.entry(first).or_insert_with(|| Value::Object(Map::new()));
            // One level is all RDM writes; deeper names stay as they are.
            if let Value::Object(i) = inner {
                i.insert(rest.to_string(), Value::String(cell));
            }
        }
    }
}

/// A CSV file's rows, split at commas, semicolons or tabs (whichever the
/// header has most of). Quoted cells may hold any of them, and line breaks.
fn csv_rows(text: &str) -> Vec<Vec<String>> {
    let header = text.lines().next().unwrap_or("");
    let sep = [',', ';', '\t']
        .into_iter()
        .max_by_key(|s| (header.matches(*s).count(), *s == ','))
        .unwrap_or(',');
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut cell = String::new();
    let mut quoted = false;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '"' if quoted && chars.peek() == Some(&'"') => {
                chars.next();
                cell.push('"');
            }
            '"' if quoted => quoted = false,
            '"' if cell.is_empty() => quoted = true,
            '\r' if !quoted => {}
            '\n' if !quoted => {
                row.push(std::mem::take(&mut cell));
                rows.push(std::mem::take(&mut row));
            }
            c if c == sep && !quoted => row.push(std::mem::take(&mut cell)),
            c => cell.push(c),
        }
    }
    if !cell.is_empty() || !row.is_empty() {
        row.push(cell);
        rows.push(row);
    }
    rows
}

/// A field whatever its letters' case (`UserName` here is `Username`
/// there); in a list, the first item's.
fn get<'a>(v: &'a Value, key: &str) -> Option<&'a Value> {
    match v {
        Value::Object(m) => m.get(key).or_else(|| {
            m.iter()
                .find(|(k, _)| k.eq_ignore_ascii_case(key))
                .map(|(_, v)| v)
        }),
        Value::Array(a) => get(a.first()?, key),
        _ => None,
    }
}

fn raw(v: &Value, key: &str) -> String {
    match get(v, key) {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Number(n)) => n.to_string(),
        Some(Value::Bool(b)) => b.to_string(),
        _ => String::new(),
    }
}

fn text(v: &Value, key: &str) -> String {
    raw(v, key).trim().to_string()
}

/// The first of `keys` that says something.
fn first(v: &Value, keys: &[&str]) -> String {
    keys.iter()
        .map(|k| text(v, k))
        .find(|t| !t.is_empty())
        .unwrap_or_default()
}

fn is_true(v: &Value, key: &str) -> bool {
    text(v, key).eq_ignore_ascii_case("true")
}

fn port(text: &str) -> Option<u16> {
    text.parse().ok().filter(|p| *p != 0)
}

/// `Servers\Web`.
fn path(group: &str) -> Vec<String> {
    group
        .split('\\')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(String::from)
        .collect()
}

#[derive(PartialEq)]
enum Kind {
    Folder,
    Credential,
    Ssh,
    Telnet,
    Putty,
    Gateway,
    /// No type (a CSV host list).
    Unsaid,
    Other(String),
}

/// Files name the type; JSON ones number it.
fn kind(c: &Value) -> Kind {
    let t = text(c, "ConnectionType");
    let plain = t.replace(' ', "").to_ascii_lowercase();
    let numbered = t.parse::<u32>().is_ok();
    // An RDP entry can carry a gateway of its own: only its host counts.
    if (plain == "vpn" || (numbered && get(c, "Url").is_none()))
        && get(c, "Terminal").is_none()
        && get(c, "VPN").is_some_and(|v| {
            text(v, "Application").eq_ignore_ascii_case("SSHGateway") && gateway(v).is_some()
        })
    {
        return Kind::Gateway;
    }
    match plain.as_str() {
        "" => Kind::Unsaid,
        "group" | "25" => Kind::Folder,
        "credential" | "26" => Kind::Credential,
        "sshshell" | "sshtunnel" | "ssh" | "77" => Kind::Ssh,
        "telnet" | "74" => Kind::Telnet,
        "putty" | "8" => Kind::Putty,
        "rdpconfigured" | "rdp" | "microsoftrdp" | "remotedesktop" | "1" => {
            Kind::Other("RDP".into())
        }
        "vnc" => Kind::Other("VNC".into()),
        _ if numbered => Kind::Other("another type".into()),
        _ => Kind::Other(t),
    }
}

fn gateway(vpn: &Value) -> Option<&Value> {
    let g = get(vpn, "SSHGateways")?;
    let g = get(g, "SSHGateway").unwrap_or(g);
    let g = match g {
        Value::Array(a) => a.first()?,
        g => g,
    };
    (!text(g, "Host").is_empty()).then_some(g)
}

/// The passwords the file has only encrypted.
#[derive(Default)]
struct Locked(bool);

impl Locked {
    /// The login of one block of fields. `named`: a saved credential.
    fn login(&mut self, v: &Value, named: Option<String>) -> Login {
        let user = first(v, &["UserName", "CredentialUserName", "User"]);
        let mut login = Login {
            user: if user.is_empty() {
                text(v, "PrivateKeyOverrideUsername")
            } else {
                user
            },
            // "." is the computer itself.
            domain: first(v, &["Domain", "CredentialDomain"])
                .trim_matches('.')
                .into(),
            secret: LoginSecret::Ask,
            name: named,
        };
        let key = raw(v, "PrivateKeyData");
        let key_file = text(v, "PrivateKeyFileName");
        let password = match raw(v, "Password") {
            p if p.is_empty() => raw(v, "CredentialPassword"),
            p => p,
        };
        let locked_key = !text(v, "SafePrivateKeyData").is_empty();
        login.secret = if key.contains("PRIVATE KEY") || key.starts_with("PuTTY-User-Key-File") {
            LoginSecret::Key {
                text: key.into(),
                passphrase: some_secret(&raw(v, "PrivateKeyPassPhrase")),
            }
        } else if !password.is_empty() {
            LoginSecret::Password(password.into())
        } else if !key_file.is_empty() {
            LoginSecret::KeyFile(PathBuf::from(key_file))
        } else {
            self.0 |= locked_key || !text(v, "SafePassword").is_empty();
            let is_key = text(v, "CredentialType").eq_ignore_ascii_case("PrivateKey");
            match login.name {
                Some(_) if locked_key || is_key => LoginSecret::MissingKey,
                Some(_) => LoginSecret::MissingPassword,
                None => LoginSecret::Ask,
            }
        };
        login
    }
}

fn entries(app: &'static str, list: &[Value]) -> Found {
    let mut found = Found::new(app);
    let mut locked = Locked::default();
    let id = |c: &Value, key: &str| text(c, key).to_ascii_lowercase();

    // What entries point at: credentials by id, folders by their path.
    let mut saved: HashMap<String, Login> = HashMap::new();
    let mut folders: HashMap<Vec<String>, &Value> = HashMap::new();
    for c in list {
        match kind(c) {
            Kind::Credential => {
                let block = get(c, "Credentials").unwrap_or(c);
                let login = locked.login(block, Some(text(c, "Name")));
                saved.insert(id(c, "ID"), login);
            }
            Kind::Folder => {
                // A folder's Group is its own path; some files give its
                // parent's instead.
                let mut p = path(&text(c, "Group"));
                let name = text(c, "Name");
                if p.last() != Some(&name) && !name.is_empty() && !name.contains('\\') {
                    p.push(name);
                }
                folders.insert(p, c);
            }
            _ => {}
        }
    }

    let (mut elsewhere, mut proxies, mut forwards, mut vpns, mut hops, mut guessed) =
        (0, 0, 0, 0, 0, 0);
    for (i, c) in list.iter().enumerate() {
        let empty = Value::Null;
        let terminal = get(c, "Terminal").unwrap_or(&empty);
        let putty = get(c, "Putty").unwrap_or(&empty);
        let kind = kind(c);
        let block = match kind {
            Kind::Folder | Kind::Credential => continue,
            Kind::Other(k) => {
                found.skip(&k);
                continue;
            }
            Kind::Gateway => get(c, "VPN").and_then(gateway).unwrap_or(&empty),
            Kind::Putty => putty,
            Kind::Telnet if terminal.is_null() => get(c, "Telnet").unwrap_or(&empty),
            _ => terminal,
        };
        let name = text(c, "Name");
        let host_keys = ["Host", "HostName", "Address", "IP", "Url"];
        let mut host = first(block, &host_keys);
        if host.is_empty() {
            host = first(c, &host_keys);
        }
        let (host, host_port) = split_host_port(&host.replace("$NAME$", &name));
        let port = host_port
            .or_else(|| port(&first(block, &["HostPort", "Port"])))
            .or_else(|| port(&first(c, &["HostPort", "Port"])));
        let protocol = match (&kind, port) {
            (Kind::Telnet, _) => Protocol::Telnet,
            (Kind::Putty, _) => match text(block, "ProtocolType").to_ascii_lowercase() {
                t if t.contains("telnet") => Protocol::Telnet,
                t if t.is_empty() || t.contains("ssh") => Protocol::Ssh,
                _ => {
                    found.skip("PuTTY serial or raw");
                    continue;
                }
            },
            (Kind::Unsaid, Some(3389)) => {
                found.skip("RDP");
                continue;
            }
            (Kind::Unsaid, Some(23)) => Protocol::Telnet,
            (Kind::Unsaid, _) => {
                guessed += 1;
                Protocol::Ssh
            }
            _ => Protocol::Ssh,
        };
        let key = match id(c, "ID") {
            k if k.is_empty() => format!("#{i}"),
            k => k,
        };
        let mut e = Entry::new(key, &name, protocol, &host);
        e.port = port;
        e.folder = path(&first(c, &["Group", "Folder"]));

        let link = id(c, "CredentialConnectionID");
        e.login = if link == INHERITED {
            inherited(&e.folder, &folders, &saved, &mut locked)
        } else if let Some(l) = saved.get(&link).filter(|_| !link.is_empty()) {
            l.clone()
        } else {
            elsewhere += usize::from(!link.is_empty());
            [block, get(c, "Credentials").unwrap_or(&empty), c]
                .into_iter()
                .map(|b| locked.login(b, None))
                .find(|l| !l.user.is_empty() || l.secret != LoginSecret::Ask)
                .unwrap_or_default()
        };
        e.login.user = e.login.user.replace("$NAME$", &name);

        let about = &mut e.settings.about;
        let words = text(c, "Description");
        // Formatted ones would show their markup.
        if !words.starts_with("{\\rtf") && !words.starts_with('<') {
            about.notes = words;
        }
        if let Some(Value::Array(a)) = get(c, "VPN")
            .filter(|_| kind == Kind::Gateway)
            .and_then(|v| get(v, "SSHGateways"))
            .map(|g| get(g, "SSHGateway").unwrap_or(g))
        {
            hops += usize::from(a.len() > 1);
        }
        if is_true(block, "UseSSHGateway") {
            e.jumps = vec![id(block, "LinkedSSHGateway")];
        }
        let proxy = text(block, "ProxyType");
        proxies += usize::from(!proxy.is_empty() && !proxy.eq_ignore_ascii_case("None"));
        forwards += usize::from(match get(block, "PortForwards") {
            Some(Value::Array(a)) => !a.is_empty(),
            Some(Value::Object(o)) => !o.is_empty(),
            _ => false,
        });
        vpns += usize::from(
            kind != Kind::Gateway && get(c, "VPN").is_some_and(|v| is_true(v, "Enabled")),
        );
        found.entries.push(e);
    }

    if locked.0 {
        found.notes.push(
            "Remote Desktop Manager encrypts the passwords and keys in this file, so only the \
             user names came over. A CSV export has the passwords; otherwise add them under \
             Credentials."
                .into(),
        );
    }
    found.note_count(
        elsewhere,
        "uses a login that isn\u{2019}t in the file.",
        "use a login that isn\u{2019}t in the file.",
    );
    found.note_count(
        guessed,
        "has no type in the file and is added as SSH.",
        "have no type in the file and are added as SSH.",
    );
    found.note_count(
        proxies,
        "uses a proxy, which was not brought over.",
        "use a proxy, which was not brought over.",
    );
    found.note_count(
        forwards,
        "has port forwards, which were not brought over.",
        "have port forwards, which were not brought over.",
    );
    found.note_count(
        vpns,
        "opens a VPN first, which was not brought over.",
        "open a VPN first, which was not brought over.",
    );
    found.note_count(
        hops,
        "is a gateway with several hops, of which only the first came over.",
        "are gateways with several hops, of which only the first came over.",
    );
    found
}

/// The login of the nearest folder that has one.
fn inherited(
    folder: &[String],
    folders: &HashMap<Vec<String>, &Value>,
    saved: &HashMap<String, Login>,
    locked: &mut Locked,
) -> Login {
    for depth in (1..=folder.len()).rev() {
        let Some(f) = folders.get(&folder[..depth]) else {
            continue;
        };
        let link = text(f, "CredentialConnectionID").to_ascii_lowercase();
        if let Some(l) = saved.get(&link).filter(|_| !link.is_empty()) {
            return l.clone();
        }
        for block in ["GroupDetails", "Credentials"] {
            if let Some(d) = get(f, block) {
                let l = locked.login(d, None);
                if !l.user.is_empty() {
                    return l;
                }
            }
        }
    }
    Login::default()
}
