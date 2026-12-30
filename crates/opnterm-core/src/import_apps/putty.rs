// SPDX-License-Identifier: GPL-3.0-or-later
//! PuTTY's saved sessions: a `.reg` file from regedit (`reg export
//! HKCU\Software\SimonTatham\PuTTY\Sessions`), also KiTTY's, or one session
//! file of PuTTY for Linux (`~/.putty/sessions/<name>`). PuTTY never saves
//! passwords, so there are none to read.

use std::collections::HashMap;
use std::path::PathBuf;

use super::{Entry, Found, LoginSecret, add_forwards, split_host_port};
use crate::forward::PortForward;
use crate::model::{Inheritable, Protocol};
use crate::serial::{SerialDevice, SerialLine};

type Values = HashMap<String, String>;

pub(super) fn read(file_name: &str, text: &str) -> Option<Found> {
    let first = text.lines().find(|l| !l.trim().is_empty())?.trim();
    let sessions = if first.starts_with("Windows Registry Editor") || first == "REGEDIT4" {
        registry_sessions(text)?
    } else {
        let v = session_file(text)?;
        vec![(unescape_name(file_name), v)]
    };
    Some(entries(sessions))
}

/// The session keys of a `.reg` file; `None` when it has none.
fn registry_sessions(text: &str) -> Option<Vec<(String, Values)>> {
    let mut out: Vec<(String, Values)> = Vec::new();
    let mut in_session = false;
    for line in text.lines() {
        let line = line.trim();
        if let Some(key) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            in_session = false;
            let lower = key.to_ascii_lowercase();
            if key.starts_with('-') || !(lower.contains("\\putty\\") || lower.contains("\\kitty\\"))
            {
                continue;
            }
            if let Some(at) = lower.find("\\sessions\\") {
                let name = &key[at + "\\sessions\\".len()..];
                out.push((unescape_name(name), Values::new()));
                in_session = true;
            }
        } else if in_session
            && let Some((name, value)) = registry_value(line)
            && let Some((_, v)) = out.last_mut()
        {
            v.insert(name, value);
        }
    }
    (!out.is_empty()).then_some(out)
}

/// `"Name"="text"` or `"Name"=dword:0000001f` (as decimal text).
fn registry_value(line: &str) -> Option<(String, String)> {
    let (name, rest) = quoted(line)?;
    let value = rest.trim_start().strip_prefix('=')?.trim_start();
    if let Some(hex) = value.strip_prefix("dword:") {
        let n = u32::from_str_radix(hex.trim(), 16).ok()?;
        return Some((name, n.to_string()));
    }
    Some((name, quoted(value)?.0))
}

/// A quoted string (`\\` and `\"` inside) and what follows it.
fn quoted(s: &str) -> Option<(String, &str)> {
    let s = s.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '"' => return Some((out, &s[i + 1..])),
            '\\' => out.push(chars.next()?.1),
            c => out.push(c),
        }
    }
    None
}

/// `HostName=...` lines; `None` when it is not a PuTTY session.
fn session_file(text: &str) -> Option<Values> {
    let v: Values = text
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    (v.contains_key("HostName") && v.contains_key("Protocol")).then_some(v)
}

/// PuTTY writes odd characters of a session's name as `%20`.
fn unescape_name(name: &str) -> String {
    let b = name.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let hex = (b[i] == b'%')
            .then(|| b.get(i + 1..i + 3))
            .flatten()
            .and_then(|h| std::str::from_utf8(h).ok())
            .and_then(|h| u8::from_str_radix(h, 16).ok());
        match hex {
            Some(x) => {
                out.push(x);
                i += 3;
            }
            None => {
                out.push(b[i]);
                i += 1;
            }
        }
    }
    match String::from_utf8(out) {
        Ok(s) => s,
        // Windows writes its own code page: close enough to Latin-1.
        Err(e) => e.into_bytes().into_iter().map(char::from).collect(),
    }
}

fn entries(sessions: Vec<(String, Values)>) -> Found {
    let mut found = Found::new("PuTTY");
    let (mut proxies, mut left_out) = (0, 0);
    for (name, v) in &sessions {
        let get = |k: &str| v.get(k).map_or("", |s| s.trim());
        let serial = get("Protocol") == "serial";
        // "Default Settings", and sessions that only keep a look.
        if name == "Default Settings" || (get("HostName").is_empty() && !serial) {
            continue;
        }
        let protocol = match get("Protocol") {
            "ssh" | "" => Protocol::Ssh,
            "telnet" => Protocol::Telnet,
            "serial" => Protocol::Serial,
            other => {
                found.skip(other);
                continue;
            }
        };
        let mut e;
        if serial {
            e = Entry::new(name.clone(), name, protocol, "");
            if !get("SerialLine").is_empty() {
                e.settings.serial_device = SerialDevice::Path(get("SerialLine").into());
            }
            if let Ok(speed) = crate::serial::parse_speed(get("SerialSpeed")) {
                e.settings.serial_line = Inheritable::Value(SerialLine {
                    speed,
                    ..SerialLine::default()
                });
            }
        } else {
            // "user@host" is allowed where the host goes.
            let (user, host) = match get("HostName").rsplit_once('@') {
                Some((u, h)) => (u, h),
                None => ("", get("HostName")),
            };
            let host = host.trim_start_matches('[').trim_end_matches(']');
            e = Entry::new(name.clone(), name, protocol, host);
            e.port = get("PortNumber").parse().ok().filter(|p| *p != 0);
            e.login.user = if user.is_empty() {
                get("UserName").into()
            } else {
                user.into()
            };
        }
        // KiTTY's folders.
        if !matches!(get("Folder"), "" | "Default") {
            e.folder = vec![unescape_name(get("Folder"))];
        }
        if protocol == Protocol::Ssh {
            if !get("PublicKeyFile").is_empty() {
                e.login.secret = LoginSecret::KeyFile(PathBuf::from(get("PublicKeyFile")));
            }
            let (forwards, bad) = forwards(
                get("PortForwardings"),
                get("LocalPortAcceptAll") == "1",
                get("RemotePortAcceptAll") == "1",
            );
            left_out += bad + add_forwards(&mut e.settings, forwards);
        }
        match get("ProxyMethod") {
            "" | "0" => {}
            // "SSH to proxy and use port forwarding": a jump host.
            "6" if protocol == Protocol::Ssh => {
                e.jumps = vec![jump_key(&sessions, get("ProxyHost"), get("ProxyPort"))];
            }
            _ => proxies += 1,
        }
        found.entries.push(e);
    }
    found.note_count(
        proxies,
        "uses a proxy in PuTTY, which was not brought over.",
        "use a proxy in PuTTY, which was not brought over.",
    );
    match left_out {
        0 => {}
        1 => found.notes.push("1 port forward could not be used.".into()),
        n => found
            .notes
            .push(format!("{n} port forwards could not be used.")),
    }
    found
}

/// The session a proxy host means: by its name, else by its address.
fn jump_key(sessions: &[(String, Values)], host: &str, port: &str) -> String {
    let get = |v: &Values, k: &str| v.get(k).cloned().unwrap_or_default();
    sessions
        .iter()
        .find(|(n, _)| n == host)
        .or_else(|| {
            sessions.iter().find(|(_, v)| {
                let h = get(v, "HostName");
                let h = h.rsplit_once('@').map_or(h.as_str(), |(_, h)| h);
                h.eq_ignore_ascii_case(host) && get(v, "PortNumber") == port
            })
        })
        .map_or_else(|| format!("\0{host}"), |(n, _)| n.clone())
}

/// `L8080=localhost:80,D1080=,R2222=localhost:22`: what each one is, and how
/// many could not be read. A `4` or `6` in front picks the IP version.
fn forwards(text: &str, local_all: bool, remote_all: bool) -> (Vec<PortForward>, usize) {
    let mut out = Vec::new();
    let mut bad = 0;
    for item in text.split(',').filter(|i| !i.trim().is_empty()) {
        match forward(
            item.trim().trim_start_matches(['4', '6']),
            local_all,
            remote_all,
        ) {
            Some(f) => out.push(f),
            None => bad += 1,
        }
    }
    (out, bad)
}

fn forward(item: &str, local_all: bool, remote_all: bool) -> Option<PortForward> {
    let (from, to) = item.split_once('=').unwrap_or((item, ""));
    let mut from = from.chars();
    let kind = from.next()?;
    let from = from.as_str();
    let (on, port) = match from.rsplit_once(':') {
        Some((a, p)) => (a, p.parse().ok()?),
        None => ("", from.parse().ok()?),
    };
    let everywhere = matches!(on, "0.0.0.0" | "*" | "[::]" | "::");
    if kind == 'D' {
        return Some(PortForward::socks(port));
    }
    let (host, to_port) = split_host_port(to);
    let mut f = match kind {
        'L' => PortForward::local(port, host, to_port?),
        'R' => PortForward::remote(port, host, to_port?),
        _ => return None,
    };
    f.allow_others =
        everywhere || (on.is_empty() && if kind == 'L' { local_all } else { remote_all });
    Some(f)
}
