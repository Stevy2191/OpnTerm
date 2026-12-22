// SPDX-License-Identifier: GPL-3.0-or-later
//! Checks what was typed and writes the command line. Everything from a
//! box is checked, then quoted for the shell it is typed into, so it can
//! only ever reach nmap as an argument.

use std::net::Ipv6Addr;
use std::path::Path;

use super::options::{OPTIONS, SPEEDS, Scan, ValueKind, clashes};
use crate::tmux::shell_quote;

/// The shell the command is typed into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ShellKind {
    Posix,
    PowerShell,
}

impl ShellKind {
    pub fn of(shell: &Path) -> ShellKind {
        let name = shell.file_stem().and_then(|n| n.to_str()).unwrap_or("");
        if name.eq_ignore_ascii_case("pwsh") || name.eq_ignore_ascii_case("powershell") {
            ShellKind::PowerShell
        } else {
            ShellKind::Posix
        }
    }

    /// `word` as one argument, quoted only when it has to be.
    pub(super) fn quote(self, word: &str) -> String {
        // zsh reads a leading `=` as a command's path.
        let plain = !word.is_empty()
            && !word.starts_with('=')
            && word.chars().all(|c| {
                c.is_ascii_alphanumeric()
                    || "_./:=+-".contains(c)
                    // PowerShell reads commas as a list.
                    || (c == ',' && self == ShellKind::Posix)
            });
        match self {
            _ if plain => word.to_string(),
            ShellKind::Posix => shell_quote(word),
            // Curly single quotes end a PowerShell string as well.
            ShellKind::PowerShell => {
                let mut out = String::from("'");
                for c in word.chars() {
                    if matches!(c, '\'' | '\u{2018}'..='\u{201b}') {
                        out.push(c);
                    }
                    out.push(c);
                }
                out.push('\'');
                out
            }
        }
    }
}

/// How the command is run.
#[derive(Clone, Copy, Debug)]
pub struct RunAs<'a> {
    pub shell: ShellKind,
    /// Write `sudo` when an option needs admin rights.
    pub sudo: bool,
    pub program: &'a str,
}

const MAX_TARGETS: usize = 64;
const MAX_TARGET: usize = 255;
/// The longest command typed by hand.
pub(super) const MAX_TYPED: usize = 4096;

/// Some choice, or a flag in the extra box, needs admin rights.
pub fn needs_admin(scan: &Scan) -> bool {
    let known = |flag: &str| OPTIONS.iter().any(|o| o.admin && o.flag == flag);
    OPTIONS.iter().any(|o| o.admin && scan.has(o.id))
        || split_words(&scan.extra).is_ok_and(|words| {
            words.iter().any(|w| {
                known(w)
                    // Scan types can be joined, as in -sUV.
                    || w.strip_prefix("-s")
                        .is_some_and(|t| t.contains(|c| "SUAFNXYOWMZ".contains(c)))
            })
        })
}

/// What to scan, as separate addresses, names, ranges and networks.
pub fn parse_targets(text: &str) -> Result<Vec<String>, String> {
    if text.contains("://") {
        return Err("Leave out https:// and type only the name or address.".into());
    }
    let targets: Vec<String> = text.split_whitespace().map(str::to_string).collect();
    if targets.is_empty() {
        return Err("Type what to scan.".into());
    }
    if targets.len() > MAX_TARGETS {
        return Err(format!("Scan at most {MAX_TARGETS} targets at a time."));
    }
    for t in &targets {
        let fits = |c: char| c.is_ascii_alphanumeric() || ".:_-/,*%".contains(c);
        if t.len() > MAX_TARGET || t.starts_with('-') || !t.chars().all(fits) {
            let shown: String = t.chars().filter(|c| !c.is_control()).take(40).collect();
            return Err(format!(
                "\u{201c}{shown}\u{201d} is not an address, name or network."
            ));
        }
    }
    Ok(targets)
}

fn is_ipv6(target: &str) -> bool {
    let addr = target.split(['/', '%']).next().unwrap_or("");
    addr.parse::<Ipv6Addr>().is_ok()
}

/// Whether `text` (a command or flags) has an IP address in it. A name is not
/// told from any other word.
pub fn names_address(text: &str) -> bool {
    text.split(|c: char| c.is_whitespace() || "=,'\"".contains(c))
        .map(|w| w.trim_start_matches("-D").trim_start_matches("-S"))
        .any(|w| is_ipv4(w) || is_ipv6(w))
}

/// An IPv4 address, range or network (nmap's `192.0.2.1-20,50` too).
fn is_ipv4(target: &str) -> bool {
    let digits = |c: char| c.is_ascii_digit() || ".,-*/".contains(c);
    target.matches('.').count() == 3 && target.chars().all(digits)
}

/// The command line, or the first thing to put right.
pub fn command(scan: &Scan, targets: &str, run: &RunAs) -> Result<String, String> {
    if let Some(clash) = clashes(scan).into_iter().next() {
        return Err(clash);
    }
    // The values first: the port is what a ready-made scan asks for.
    let mut args: Vec<(&str, Vec<String>)> = Vec::new();
    for o in OPTIONS {
        let Some(value) = scan.value(o.id) else {
            continue;
        };
        // nmap scans TCP by itself unless another type is named.
        if o.id == "tcp" && !scan.has("udp") {
            continue;
        }
        let words = match o.value {
            ValueKind::None => vec![o.flag.to_string()],
            ValueKind::Ports => match ports(value)?.as_str() {
                "-" => vec![format!("{}-", o.flag)],
                p => vec![o.flag.to_string(), p.to_string()],
            },
            ValueKind::Number { min, max } => match value.trim().parse::<u32>() {
                Ok(n) if (min..=max).contains(&n) => vec![o.flag.to_string(), n.to_string()],
                _ => {
                    return Err(format!(
                        "{} has to be a number from {min} to {max}.",
                        o.label
                    ));
                }
            },
            ValueKind::Speed => match SPEEDS.iter().find(|(n, _)| *n == value) {
                Some(("3", _)) => continue,
                Some((n, _)) => vec![format!("{}{n}", o.flag)],
                None => return Err("Choose a speed.".into()),
            },
            ValueKind::ScriptList => vec![o.flag.to_string(), scripts(value)?],
            ValueKind::Text => {
                let v = value.trim();
                if v.is_empty() || v.starts_with('-') || v.contains(char::is_control) {
                    return Err(format!("Fill in {}, or turn it off.", o.label));
                }
                vec![o.flag.to_string(), v.to_string()]
            }
        };
        args.push((o.id, words));
    }
    let extra = split_words(&scan.extra)?;

    let targets = parse_targets(targets)?;
    if targets.iter().any(|t| is_ipv6(t)) {
        if targets.iter().any(|t| is_ipv4(t)) {
            return Err("Scan IPv4 and IPv6 addresses separately.".into());
        }
        if !scan.has("ipv6") && !extra.iter().any(|w| w == "-6") {
            let place = |id: &str| OPTIONS.iter().position(|o| o.id == id);
            let at = args.partition_point(|(id, _)| place(id) < place("ipv6"));
            args.insert(at, ("ipv6", vec!["-6".into()]));
        }
    }

    let mut out = Vec::new();
    if run.sudo && needs_admin(scan) {
        out.push("sudo".to_string());
    }
    let program = run.shell.quote(run.program);
    out.push(
        if run.shell == ShellKind::PowerShell && program != run.program {
            format!("& {program}")
        } else {
            program
        },
    );
    out.extend(
        args.iter()
            .flat_map(|(_, words)| words)
            .chain(&extra)
            .chain(&targets)
            .map(|w| run.shell.quote(w)),
    );
    let line = out.join(" ");
    if line.len() > MAX_TYPED {
        return Err("The command is too long.".into());
    }
    Ok(line)
}

/// A port list without its spaces: numbers, ranges, `T:` and `U:`, or `-`
/// for every port.
fn ports(text: &str) -> Result<String, String> {
    let list: String = text.split_whitespace().collect();
    if list.is_empty() {
        return Err("Type a port.".into());
    }
    if list == "-" {
        return Ok(list);
    }
    let number = |s: &str| {
        s.chars()
            .all(|c| c.is_ascii_digit())
            .then(|| s.parse::<u16>().ok())
            .flatten()
    };
    let fits = |item: &str| {
        let item = item
            .strip_prefix("T:")
            .or_else(|| item.strip_prefix("U:"))
            .unwrap_or(item);
        match item.split_once('-') {
            Some((a, b)) => matches!((number(a), number(b)), (Some(a), Some(b)) if a <= b),
            None => number(item).is_some(),
        }
    };
    if list.split(',').all(fits) {
        Ok(list)
    } else {
        Err("Type ports as numbers from 0 to 65535, such as 161 or 80,443 or 1-1000.".into())
    }
}

fn scripts(text: &str) -> Result<String, String> {
    let items: Vec<&str> = text.split(',').map(str::trim).collect();
    let fits = |c: char| c.is_ascii_alphanumeric() || " _-.*/()".contains(c);
    if items
        .iter()
        .any(|i| i.is_empty() || i.starts_with('-') || !i.chars().all(fits))
    {
        return Err("Type script names with commas between them, such as ssl-cert.".into());
    }
    Ok(items.join(","))
}

/// Splits at spaces, keeping what is in `'` or `"` together.
fn split_words(text: &str) -> Result<Vec<String>, String> {
    if text.contains(char::is_control) {
        return Err("The extra flags have to be on one line.".into());
    }
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote = None;
    for c in text.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.get_or_insert_default().push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            None => word.get_or_insert_default().push(c),
        }
    }
    if quote.is_some() {
        return Err("A quote in the extra flags is not closed.".into());
    }
    words.extend(word);
    Ok(words)
}

/// Checks a command before it is typed into a terminal: one line, with
/// nothing that a terminal would take as a key press.
pub fn check_typed(command: &str) -> Result<(), String> {
    if command.trim().is_empty() {
        return Err("Type a command.".into());
    }
    if command.contains(char::is_control) {
        return Err("The command has to be on one line.".into());
    }
    if command.contains("{target}") {
        return Err("Type what to scan.".into());
    }
    if command.len() > MAX_TYPED {
        return Err("The command is too long.".into());
    }
    Ok(())
}

/// A warning when `command` runs scripts that can disturb a device.
pub fn script_warning(command: &str) -> Option<&'static str> {
    // The categories, then parts of the names of scripts in them.
    const RISKY: [&str; 21] = [
        "intrusive",
        "dos",
        "exploit",
        "brute",
        "vuln",
        "fuzz",
        "slowloris",
        "flood",
        "injection",
        "backdoor",
        "shellshock",
        "heartbleed",
        "poodle",
        "xss",
        "csrf",
        "psexec",
        "default-accounts",
        "zone-transfer",
        "http-enum",
        "enum-users",
        "enum-shares",
    ];
    let words = split_words(command)
        .unwrap_or_else(|_| command.split_whitespace().map(str::to_string).collect());
    let mut words = words.iter();
    while let Some(w) = words.next() {
        let value = match w.strip_prefix("--script=") {
            Some(v) => v,
            None if w == "--script" => words.next().map_or("", String::as_str),
            None => continue,
        };
        let risky = value
            .to_ascii_lowercase()
            .split([',', ' ', '(', ')'])
            .any(|i| {
                matches!(i, "all" | "and" | "or" | "not")
                    || i.contains('*')
                    || RISKY.iter().any(|r| i.contains(r))
            });
        if risky {
            return Some(
                "These scripts can disturb or attack the device. \
                 Only use them on equipment you look after.",
            );
        }
    }
    None
}
