// SPDX-License-Identifier: GPL-3.0-or-later
//! Termix's host export (Hosts > Import / Export). With credentials it is
//! `{"hosts": [...]}`, each host with its password or key in the clear.
//! Without ("share") the hosts name an entry of `credentials` by
//! `credentialAlias`, and no secret is in the file. The older hand-written
//! import format is a bare list of the same hosts.

use serde_json::Value;

use super::{Entry, Found, Login, LoginSecret, some_secret};
use crate::about::clean_tags;
use crate::model::Protocol;

pub(super) fn read(v: &Value) -> Option<Found> {
    let hosts = v.get("hosts").unwrap_or(v).as_array()?;
    if !hosts.iter().any(|h| h.get("ip").is_some()) {
        return None;
    }
    let credentials = v
        .get("credentials")
        .and_then(Value::as_array)
        .map_or(&[][..], Vec::as_slice);
    let mut found = Found::new("Termix");
    let (mut proxies, mut knocks, mut tunnels, mut no_secret) = (0, 0, 0, 0);
    for (i, h) in hosts.iter().enumerate() {
        let kind = match text(h, "connectionType").to_ascii_lowercase() {
            k if k.is_empty() => "ssh".to_string(),
            k => k,
        };
        let port = number(h, "port");
        let (protocol, port) = match kind.as_str() {
            "ssh" => (Protocol::Ssh, port),
            "telnet" => (Protocol::Telnet, port),
            // A remote desktop that is reached over SSH too.
            _ if truthy(h, "enableSsh") => (Protocol::Ssh, number(h, "sshPort")),
            other => {
                found.skip(&other.to_uppercase());
                continue;
            }
        };
        let key = id(h.get("exportId").or_else(|| h.get("id"))).unwrap_or(format!("#{i}"));
        let mut e = Entry::new(key, text(h, "name"), protocol, text(h, "ip"));
        e.port = port;
        // Folders nest as "Production / Web".
        e.folder = text(h, "folder")
            .split('/')
            .map(str::trim)
            .filter(|f| !f.is_empty())
            .map(String::from)
            .collect();
        e.parent = id(h.get("parentHostId"));
        let about = &mut e.settings.about;
        about.notes = text(h, "notes").to_string();
        about.tags = match h.get("tags") {
            Some(Value::Array(t)) => clean_tags(t.iter().filter_map(Value::as_str)),
            Some(Value::String(t)) => clean_tags(t.split(',')),
            _ => Vec::new(),
        };
        if protocol == Protocol::Ssh {
            about.sudo_password = some_secret(raw(h, "sudoPassword"));
        }
        let own = h
            .get("protocolAuth")
            .and_then(|p| p.get(&kind))
            .filter(|l| kind == "telnet" && l.is_object());
        e.login = login(own.unwrap_or(h), credentials);
        if e.login.secret == LoginSecret::Ask
            && matches!(text(h, "authType"), "password" | "key" | "credential")
        {
            no_secret += 1;
        }
        if let Some(j) = h.get("jumpHosts").and_then(Value::as_array) {
            e.jumps = j
                .iter()
                .map(|j| id(Some(j.get("hostId").unwrap_or(j))).unwrap_or_else(|| "\0".into()))
                .collect();
        }
        proxies += usize::from(truthy(h, "useSocks5"));
        knocks += usize::from(filled(h.get("portKnockSequence")));
        let plugins = h.get("pluginSettings").and_then(Value::as_object);
        tunnels += usize::from(
            filled(h.get("tunnelConnections"))
                || plugins.is_some_and(|p| p.values().any(|s| filled(s.get("tunnelConnections")))),
        );
        found.entries.push(e);
    }
    if found.entries.iter().any(|e| {
        matches!(
            e.login.secret,
            LoginSecret::MissingPassword | LoginSecret::MissingKey
        )
    }) || no_secret > 0
    {
        found.notes.push(
            "Some logins have no password or key in this file. To bring those over too, export \
             from Termix again with credentials included. Otherwise OpnTerm asks when you connect."
                .into(),
        );
    }
    found.note_count(
        proxies,
        "uses a SOCKS proxy in Termix, which was not brought over.",
        "use a SOCKS proxy in Termix, which was not brought over.",
    );
    found.note_count(
        knocks,
        "uses port knocking in Termix, which was not brought over.",
        "use port knocking in Termix, which was not brought over.",
    );
    found.note_count(
        tunnels,
        "has Termix tunnels, which run between servers and were not brought over.",
        "have Termix tunnels, which run between servers and were not brought over.",
    );
    Some(found)
}

fn login(h: &Value, credentials: &[Value]) -> Login {
    let alias = text(h, "credentialAlias");
    let saved = credentials
        .iter()
        .find(|c| !alias.is_empty() && text(c, "alias") == alias);
    let user = match text(h, "username") {
        "" => saved.map_or("", |c| text(c, "username")),
        u => u,
    };
    let (password, key) = (raw(h, "password"), raw(h, "key"));
    let how = match (text(h, "authType"), saved) {
        ("credential", Some(c)) => text(c, "authType"),
        (how, _) => how,
    };
    let secret = if !key.trim().is_empty() && how != "password" {
        LoginSecret::Key {
            text: key.into(),
            passphrase: some_secret(raw(h, "keyPassword")),
        }
    } else if !password.is_empty() {
        LoginSecret::Password(password.into())
    } else {
        match how {
            "agent" => LoginSecret::Agent,
            "key" if saved.is_some() => LoginSecret::MissingKey,
            _ if saved.is_some() => LoginSecret::MissingPassword,
            _ => LoginSecret::Ask,
        }
    };
    Login {
        name: saved.map(|c| text(c, "name").to_string()),
        user: user.to_string(),
        domain: String::new(),
        secret,
    }
}

fn raw<'a>(v: &'a Value, key: &str) -> &'a str {
    v.get(key).and_then(Value::as_str).unwrap_or("")
}

fn text<'a>(v: &'a Value, key: &str) -> &'a str {
    raw(v, key).trim()
}

fn number(v: &Value, key: &str) -> Option<u16> {
    let n = match v.get(key)? {
        Value::Number(n) => u16::try_from(n.as_u64()?).ok()?,
        Value::String(s) => s.trim().parse().ok()?,
        _ => return None,
    };
    (n != 0).then_some(n)
}

fn truthy(v: &Value, key: &str) -> bool {
    match v.get(key) {
        Some(Value::Bool(b)) => *b,
        Some(Value::Number(n)) => n.as_u64() == Some(1),
        _ => false,
    }
}

fn filled(v: Option<&Value>) -> bool {
    v.and_then(Value::as_array).is_some_and(|a| !a.is_empty())
}

/// A host's id in the file, as a number or text.
fn id(v: Option<&Value>) -> Option<String> {
    match v? {
        Value::Number(n) => Some(n.to_string()),
        Value::String(s) if !s.is_empty() => Some(s.clone()),
        _ => None,
    }
}
