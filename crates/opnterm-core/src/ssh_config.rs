// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads the hosts out of an OpenSSH client config (`~/.ssh/config`), for
//! "Import SSH config". Follows OpenSSH's rules where they matter here:
//!
//! - Keywords are case-insensitive, written `Keyword value` or
//!   `Keyword=value`; arguments may be double-quoted.
//! - For each setting the first value found wins, reading the file top to
//!   bottom, including values from wildcard blocks such as `Host *`.
//!   `IdentityFile`, `LocalForward`, `RemoteForward` and `DynamicForward`
//!   are the exceptions: every matching one is kept, in order.
//! - `Host` takes several patterns (`*`, `?`, and `!` to exclude).
//! - `Include` reads other files in place (relative paths are under
//!   `~/.ssh`, `*` and `?` work in the file name). After an included file,
//!   the including file's current `Host` block applies again, and an
//!   `Include` inside a `Host` block only applies to the hosts that block
//!   matches (its own `Host` lines included).
//!
//! The web page reads only the file picked ([`read_ssh_config_text`]): its
//! `Include` lines are listed in the notes, not followed.
//!
//! Each alias named on a `Host` line without wildcards becomes one host.
//! `Match` blocks are skipped (their conditions need a live connection),
//! and the result says so.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use crate::forward::{PortForward, validate_forwards};

/// Includes nested deeper than this are not read (OpenSSH uses 16 too).
const MAX_INCLUDE_DEPTH: usize = 16;
/// A config file larger than this is not read.
const MAX_FILE_BYTES: u64 = 1024 * 1024;

/// One host from the config, with its settings resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SshConfigHost {
    /// The name on the `Host` line.
    pub alias: String,
    /// `HostName`, or the alias.
    pub address: String,
    pub port: Option<u16>,
    pub user: Option<String>,
    /// `IdentityFile`s, with `~` and `%` tokens expanded, in order.
    pub identity_files: Vec<PathBuf>,
    /// Its `ProxyJump` (`[user@]host[:port]`, or several, comma-separated).
    pub proxy_jump: Option<String>,
    /// Its `ProxyCommand`, as written (the rest of the line).
    pub proxy_command: Option<String>,
    /// Its `LocalForward`, `DynamicForward` and `RemoteForward` lines that
    /// OpnTerm can run, in order (the others are in the notes).
    pub forwards: Vec<PortForward>,
}

/// The hosts found, and what was skipped.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SshConfig {
    pub hosts: Vec<SshConfigHost>,
    /// Plain-language notes: skipped `Match` blocks, unreadable includes,
    /// settings that could not be used.
    pub notes: Vec<String>,
}

/// Where a block's settings apply.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Cond {
    /// Before the first `Host` or `Match` line: every host.
    All,
    /// A `Host` line's patterns.
    Host(Vec<String>),
    /// A `Match` block: skipped.
    Match,
}

#[derive(Clone, Debug)]
struct Block {
    cond: Cond,
    /// The conditions of the `Host` blocks this one was included from; all
    /// of them must apply too.
    guards: Vec<Cond>,
    /// Lower-cased keyword, its arguments, and the rest of the line as
    /// written.
    entries: Vec<(String, Vec<String>, String)>,
}

struct Reader<'a> {
    home: &'a Path,
    blocks: Vec<Block>,
    /// Each alias with the guards of the `Host` line that named it.
    aliases: Vec<(String, Vec<Cond>)>,
    /// The conditions of the `Host` blocks the current file is included from.
    guards: Vec<Cond>,
    notes: Vec<String>,
    match_blocks: usize,
    /// Files being read (to stop include loops).
    open: Vec<PathBuf>,
    /// Whether `Include` reads files (not in a browser).
    files: bool,
}

/// Reads `path` (normally `~/.ssh/config`) and the files it includes.
/// `home` is the user's home folder (for `~`, `%d` and relative includes).
pub fn read_ssh_config(path: &Path, home: &Path, local_user: &str) -> std::io::Result<SshConfig> {
    let text = read_limited(path)?;
    Ok(read(&text, Some(path), home, local_user))
}

/// Reads a config from its text alone, as the web page does with the file
/// someone picked: `Include` lines are not followed, and the notes name
/// them.
pub fn read_ssh_config_text(text: &str, home: &Path, local_user: &str) -> SshConfig {
    read(text, None, home, local_user)
}

fn read(text: &str, path: Option<&Path>, home: &Path, local_user: &str) -> SshConfig {
    let mut r = Reader {
        home,
        blocks: vec![Block {
            cond: Cond::All,
            guards: Vec::new(),
            entries: Vec::new(),
        }],
        aliases: Vec::new(),
        guards: Vec::new(),
        notes: Vec::new(),
        match_blocks: 0,
        open: path.map(Path::to_path_buf).into_iter().collect(),
        files: path.is_some(),
    };
    r.read_text(text, 0);
    if r.match_blocks > 0 {
        r.notes.push(format!(
            "{} skipped: their conditions can only be checked while connecting.",
            plural(r.match_blocks, "Match block was", "Match blocks were")
        ));
    }
    let mut notes = r.notes;
    // An alias named inside an include that cannot apply to it (an Include
    // in another host's block) is not a host of its own, as in OpenSSH.
    let hosts = r
        .aliases
        .iter()
        .filter(|(a, guards)| guards.iter().all(|g| applies(g, a)))
        .filter_map(|(a, _)| resolve(&r.blocks, a, home, local_user, &mut notes))
        .collect();
    SshConfig { hosts, notes }
}

fn read_limited(path: &Path) -> std::io::Result<String> {
    let meta = std::fs::metadata(path)?;
    if meta.len() > MAX_FILE_BYTES {
        return Err(std::io::Error::other("the file is larger than 1 MB"));
    }
    std::fs::read_to_string(path)
}

impl Reader<'_> {
    fn current(&mut self) -> &mut Block {
        self.blocks.last_mut().expect("there is always a block")
    }

    fn read_text(&mut self, text: &str, depth: usize) {
        for line in text.lines() {
            let Some((keyword, args, raw)) = split_line(line) else {
                continue;
            };
            match keyword.as_str() {
                "host" => {
                    for a in &args {
                        let new = !a.starts_with('!')
                            && !a.contains(['*', '?'])
                            && !self.aliases.iter().any(|(x, _)| x.eq_ignore_ascii_case(a));
                        if new {
                            self.aliases.push((a.clone(), self.guards.clone()));
                        }
                    }
                    self.blocks.push(Block {
                        cond: Cond::Host(args),
                        guards: self.guards.clone(),
                        entries: Vec::new(),
                    });
                }
                "match" => {
                    self.match_blocks += 1;
                    self.blocks.push(Block {
                        cond: Cond::Match,
                        guards: self.guards.clone(),
                        entries: Vec::new(),
                    });
                }
                "include" => {
                    if self.current().cond != Cond::Match {
                        self.include(&args, depth);
                    }
                }
                _ => self.current().entries.push((keyword, args, raw)),
            }
        }
    }

    fn include(&mut self, patterns: &[String], depth: usize) {
        if !self.files {
            self.notes.push(format!(
                "Include {} was not read: the web page reads only the file you picked. \
                 Import that file on its own to add its hosts.",
                patterns.join(" ")
            ));
            return;
        }
        if depth + 1 > MAX_INCLUDE_DEPTH {
            self.notes
                .push("Includes nested too deeply were not read.".to_string());
            return;
        }
        // The including block applies again after each included file.
        let outer = self.current().cond.clone();
        for pattern in patterns {
            for file in self.expand_include(pattern) {
                if self.open.contains(&file) {
                    self.notes.push(format!(
                        "{} includes itself; it was read once.",
                        file.display()
                    ));
                    continue;
                }
                match read_limited(&file) {
                    Ok(text) => {
                        // The included file starts inside the including block
                        // and stays limited to the hosts it matches.
                        let guarded = outer != Cond::All;
                        if guarded {
                            self.guards.push(outer.clone());
                        }
                        self.blocks.push(Block {
                            cond: Cond::All,
                            guards: self.guards.clone(),
                            entries: Vec::new(),
                        });
                        self.open.push(file);
                        self.read_text(&text, depth + 1);
                        self.open.pop();
                        if guarded {
                            self.guards.pop();
                        }
                        self.blocks.push(Block {
                            cond: outer.clone(),
                            guards: self.guards.clone(),
                            entries: Vec::new(),
                        });
                    }
                    Err(e) => self
                        .notes
                        .push(format!("Could not read {}: {e}", file.display())),
                }
            }
        }
    }

    /// The files an `Include` argument names, sorted. Wildcards work in the
    /// file name only.
    fn expand_include(&mut self, pattern: &str) -> Vec<PathBuf> {
        let path = expand_tilde(pattern, self.home);
        let path = if path.is_absolute() {
            path
        } else {
            self.home.join(".ssh").join(path)
        };
        let name = path
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if !name.contains(['*', '?']) {
            return vec![path];
        }
        let Some(dir) = path.parent() else {
            return Vec::new();
        };
        if dir.to_string_lossy().contains(['*', '?']) {
            self.notes.push(format!(
                "Include {pattern} was not read: wildcards only work in the file name."
            ));
            return Vec::new();
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return Vec::new();
        };
        let mut files: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
            .filter(|e| glob_match(&name, &e.file_name().to_string_lossy(), false))
            .map(|e| e.path())
            .collect();
        files.sort();
        files
    }
}

/// Splits a config line into its lower-cased keyword, its arguments and the
/// rest of the line as written; `None` for blank lines and comments.
fn split_line(line: &str) -> Option<(String, Vec<String>, String)> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let end = line
        .find(|c: char| c.is_whitespace() || c == '=')
        .unwrap_or(line.len());
    let keyword = line[..end].to_ascii_lowercase();
    let mut rest = line[end..].trim_start();
    if let Some(r) = rest.strip_prefix('=') {
        rest = r.trim_start();
    }
    Some((keyword, split_args(rest), rest.trim_end().to_string()))
}

/// Whitespace-separated arguments; double quotes group words.
fn split_args(s: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut quoted = false;
    let mut any = false;
    for c in s.chars() {
        match c {
            '"' => {
                quoted = !quoted;
                any = true;
            }
            c if c.is_whitespace() && !quoted => {
                if any {
                    out.push(std::mem::take(&mut cur));
                    any = false;
                }
            }
            c => {
                cur.push(c);
                any = true;
            }
        }
    }
    if any {
        out.push(cur);
    }
    out
}

/// `*` and `?` wildcards; host names compare without regard to case.
fn glob_match(pattern: &str, text: &str, ignore_case: bool) -> bool {
    let (p, t): (Vec<char>, Vec<char>) = if ignore_case {
        (
            pattern.to_lowercase().chars().collect(),
            text.to_lowercase().chars().collect(),
        )
    } else {
        (pattern.chars().collect(), text.chars().collect())
    };
    let (mut pi, mut ti) = (0, 0);
    let mut star: Option<(usize, usize)> = None;
    while ti < t.len() {
        if pi < p.len() && (p[pi] == '?' || p[pi] == t[ti]) {
            pi += 1;
            ti += 1;
        } else if pi < p.len() && p[pi] == '*' {
            star = Some((pi, ti));
            pi += 1;
        } else if let Some((sp, st)) = star {
            pi = sp + 1;
            ti = st + 1;
            star = Some((sp, st + 1));
        } else {
            return false;
        }
    }
    p[pi..].iter().all(|c| *c == '*')
}

/// Whether a `Host` line's patterns select `alias`: one positive pattern
/// matches and no `!` pattern does.
fn host_matches(patterns: &[String], alias: &str) -> bool {
    let mut any = false;
    for p in patterns {
        match p.strip_prefix('!') {
            Some(neg) if glob_match(neg, alias, true) => return false,
            Some(_) => {}
            None => any |= glob_match(p, alias, true),
        }
    }
    any
}

fn applies(cond: &Cond, alias: &str) -> bool {
    match cond {
        Cond::All => true,
        Cond::Host(p) => host_matches(p, alias),
        Cond::Match => false,
    }
}

fn expand_tilde(s: &str, home: &Path) -> PathBuf {
    if s == "~" {
        home.to_path_buf()
    } else if let Some(rest) = s.strip_prefix("~/") {
        home.join(rest)
    } else {
        PathBuf::from(s)
    }
}

/// Expands `%` tokens; `None` if one is not in `tokens` (or `%` ends the
/// text).
fn expand_tokens(s: &str, tokens: &[(char, &str)]) -> Option<String> {
    let mut out = String::new();
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let t = chars.next()?;
        if t == '%' {
            out.push('%');
        } else {
            out.push_str(tokens.iter().find(|(k, _)| *k == t)?.1);
        }
    }
    Some(out)
}

fn resolve(
    blocks: &[Block],
    alias: &str,
    home: &Path,
    local_user: &str,
    notes: &mut Vec<String>,
) -> Option<SshConfigHost> {
    let mut first = std::collections::HashMap::<&str, (&[String], &str)>::new();
    let mut identities: Vec<&str> = Vec::new();
    let mut forward_lines: Vec<(&str, &[String])> = Vec::new();
    for b in blocks
        .iter()
        .filter(|b| applies(&b.cond, alias) && b.guards.iter().all(|g| applies(g, alias)))
    {
        for (k, args, raw) in &b.entries {
            if args.is_empty() {
                continue;
            }
            match k.as_str() {
                "identityfile" => identities.push(&args[0]),
                "localforward" | "remoteforward" | "dynamicforward" => {
                    forward_lines.push((k.as_str(), args.as_slice()));
                }
                _ => {
                    first
                        .entry(k.as_str())
                        .or_insert((args.as_slice(), raw.as_str()));
                }
            }
        }
    }
    let get = |k: &str| first.get(k).map(|(a, _)| a[0].as_str());

    let address = match get("hostname") {
        None => alias.to_string(),
        Some(h) => match expand_tokens(h, &[('h', alias)]) {
            Some(a) if !a.trim().is_empty() => a,
            _ => {
                notes.push(format!(
                    "{alias} was skipped: its HostName ({h}) uses a token OpnTerm cannot fill in."
                ));
                return None;
            }
        },
    };
    let port = match get("port") {
        None => None,
        Some(p) => match p.parse::<u16>() {
            Ok(p) if p > 0 => Some(p),
            _ => {
                notes.push(format!(
                    "{alias}: the port \u{201c}{p}\u{201d} is not a number; 22 is used."
                ));
                None
            }
        },
    };
    let user = get("user").map(str::to_string);
    let remote_user = user.as_deref().unwrap_or(local_user);
    let home_str = home.to_string_lossy();
    let tokens = [
        ('d', home_str.as_ref()),
        ('h', address.as_str()),
        ('r', remote_user),
        ('u', local_user),
    ];
    let mut identity_files = Vec::new();
    let mut seen = HashSet::new();
    for raw in identities {
        let Some(expanded) = expand_tokens(raw, &tokens) else {
            notes.push(format!(
                "{alias}: the key {raw} uses a token OpnTerm cannot fill in; it was left out."
            ));
            continue;
        };
        let path = expand_tilde(&expanded, home);
        // Relative paths are read as if ssh were run from the home folder.
        let path = if path.is_absolute() {
            path
        } else {
            home.join(path)
        };
        if seen.insert(path.clone()) {
            identity_files.push(path);
        }
    }
    let proxy_jump = get("proxyjump")
        .filter(|v| !v.eq_ignore_ascii_case("none"))
        .map(str::to_string);
    let proxy_command = first
        .get("proxycommand")
        .map(|(_, raw)| raw.to_string())
        .filter(|v| !v.eq_ignore_ascii_case("none"));
    let gateway_ports = get("gatewayports").is_some_and(|v| v.eq_ignore_ascii_case("yes"));
    let forwards = config_forwards(alias, &forward_lines, gateway_ports, notes);
    Some(SshConfigHost {
        alias: alias.to_string(),
        address,
        port,
        user,
        identity_files,
        proxy_jump,
        proxy_command,
        forwards,
    })
}

/// Splits a forward spec at `:`, keeping `[...]` (IPv6) together and
/// dropping the brackets.
fn forward_fields(spec: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut cur = String::new();
    let mut bracket = false;
    for c in spec.chars() {
        match c {
            '[' if cur.is_empty() => bracket = true,
            ']' if bracket => bracket = false,
            ':' if !bracket => out.push(std::mem::take(&mut cur)),
            c => cur.push(c),
        }
    }
    out.push(cur);
    out
}

/// How a forward's bind address maps to OpnTerm's two choices: `Some(true)`
/// for every address, `Some(false)` for loopback, `None` for a specific
/// address (not supported).
fn bind_for_others(bind: Option<&str>, default_others: bool) -> Option<bool> {
    match bind {
        None => Some(default_others),
        Some("" | "*" | "0.0.0.0" | "::") => Some(true),
        Some(b) if b.eq_ignore_ascii_case("localhost") || b == "127.0.0.1" || b == "::1" => {
            Some(false)
        }
        Some(_) => None,
    }
}

fn parse_port(s: &str) -> Option<u16> {
    s.parse::<u16>().ok().filter(|p| *p != 0)
}

/// One `LocalForward`, `RemoteForward` or `DynamicForward` line as a
/// forward, or why it is left out.
fn config_forward(
    keyword: &str,
    args: &[String],
    gateway_ports: bool,
) -> Result<PortForward, String> {
    let line = || format!("{keyword} {}", args.join(" "));
    let name = match keyword {
        "localforward" => "LocalForward",
        "remoteforward" => "RemoteForward",
        _ => "DynamicForward",
    };
    let shown = || line().replacen(keyword, name, 1);
    if args.iter().any(|a| a.contains('/')) {
        return Err(format!(
            "{} was left out: Unix socket forwards are not supported.",
            shown()
        ));
    }
    let spec = args.join(":");
    let fields = forward_fields(&spec);
    let bad = || format!("{} was left out: it could not be read.", shown());
    match keyword {
        "dynamicforward" => {
            let (bind, port) = match fields.as_slice() {
                [p] => (None, p),
                [b, p] => (Some(b.as_str()), p),
                _ => return Err(bad()),
            };
            let port = parse_port(port).ok_or_else(bad)?;
            // OpnTerm's SOCKS forwards only listen on this computer (see
            // `config_forwards`, which notes it).
            let _ = bind;
            Ok(PortForward::socks(port))
        }
        "remoteforward" if args.len() < 2 => Err(format!(
            "{} was left out: a remote SOCKS forward is not supported.",
            shown()
        )),
        _ => {
            let remote = keyword == "remoteforward";
            let (bind, listen, host, port) = match fields.as_slice() {
                [l, h, p] => (None, l, h, p),
                [b, l, h, p] => (Some(b.as_str()), l, h, p),
                _ => return Err(bad()),
            };
            let listen = parse_port(listen).ok_or_else(|| {
                if remote && listen == "0" {
                    format!(
                        "{} was left out: a port picked by the server is not supported.",
                        shown()
                    )
                } else {
                    bad()
                }
            })?;
            let port = parse_port(port).ok_or_else(bad)?;
            // A remote bind address is the server's; GatewayPorts is local.
            let default_others = !remote && gateway_ports;
            let others = bind_for_others(bind, default_others).ok_or_else(|| {
                format!(
                    "{} was left out: listening on one chosen address is not supported.",
                    shown()
                )
            })?;
            let mut f = if remote {
                PortForward::remote(listen, host.as_str(), port)
            } else {
                PortForward::local(listen, host.as_str(), port)
            };
            f.allow_others = others;
            f.validate()
                .map_err(|e| format!("{} was left out: {e}", shown()))?;
            Ok(f)
        }
    }
}

/// A `DynamicForward` line that asked to listen beyond this computer.
fn socks_wanted_others(args: &[String], gateway_ports: bool) -> bool {
    let fields = forward_fields(&args.join(":"));
    let bind = match fields.as_slice() {
        [b, _] => Some(b.as_str()),
        _ => None,
    };
    bind_for_others(bind, gateway_ports) != Some(false)
}

/// The forward lines of a host that OpnTerm can run; the others are noted.
fn config_forwards(
    alias: &str,
    lines: &[(&str, &[String])],
    gateway_ports: bool,
    notes: &mut Vec<String>,
) -> Vec<PortForward> {
    let mut out: Vec<PortForward> = Vec::new();
    for (keyword, args) in lines {
        match config_forward(keyword, args, gateway_ports) {
            Ok(f) => {
                if *keyword == "dynamicforward" && socks_wanted_others(args, gateway_ports) {
                    notes.push(format!(
                        "{alias}: {} listens on this computer only (OpnTerm never opens a SOCKS port to other computers).",
                        f.describe()
                    ));
                }
                let mut with = out.clone();
                with.push(f.clone());
                match validate_forwards(&with) {
                    Ok(()) => out.push(f),
                    Err(e) => notes.push(format!("{alias}: {} was left out: {e}", f.describe())),
                }
            }
            Err(why) => notes.push(format!("{alias}: {why}")),
        }
    }
    out
}

fn plural(n: usize, one: &str, many: &str) -> String {
    if n == 1 {
        format!("1 {one}")
    } else {
        format!("{n} {many}")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_and_patterns() {
        assert_eq!(
            split_line("  HostName=example.com "),
            Some((
                "hostname".into(),
                vec!["example.com".into()],
                "example.com".into()
            ))
        );
        assert_eq!(
            split_line("IdentityFile \"~/my keys/id\" x"),
            Some((
                "identityfile".into(),
                vec!["~/my keys/id".into(), "x".into()],
                "\"~/my keys/id\" x".into()
            ))
        );
        assert_eq!(split_line("# comment"), None);
        assert_eq!(split_line("   "), None);
        assert!(glob_match("*.example.com", "A.Example.com", true));
        assert!(glob_match("web-??", "web-01", true));
        assert!(!glob_match("web-??", "web-1", true));
        assert!(host_matches(&["*".into(), "!bastion".into()], "db"));
        assert!(!host_matches(&["*".into(), "!bastion".into()], "bastion"));
        assert_eq!(
            expand_tokens("%h.lan", &[('h', "nas")]).as_deref(),
            Some("nas.lan")
        );
        assert_eq!(expand_tokens("100%%", &[]).as_deref(), Some("100%"));
        assert_eq!(expand_tokens("%z", &[]), None);
    }

    fn fwd(keyword: &str, line: &str, gw: bool) -> Result<PortForward, String> {
        let args: Vec<String> = line.split_whitespace().map(str::to_string).collect();
        config_forward(keyword, &args, gw)
    }

    #[test]
    fn forward_lines() {
        assert_eq!(
            fwd("localforward", "5433 db.internal:5432", false),
            Ok(PortForward::local(5433, "db.internal", 5432))
        );
        let open = PortForward {
            allow_others: true,
            ..PortForward::local(8080, "web", 80)
        };
        assert_eq!(
            fwd("localforward", "*:8080 web:80", false),
            Ok(open.clone())
        );
        assert_eq!(fwd("localforward", "8080 web:80", true), Ok(open));
        assert_eq!(
            fwd("localforward", "localhost:8080 web:80", true),
            Ok(PortForward::local(8080, "web", 80))
        );
        assert_eq!(
            fwd("localforward", "8080 [fd00::5]:80", false),
            Ok(PortForward::local(8080, "fd00::5", 80))
        );
        assert_eq!(
            fwd("dynamicforward", "1080", false),
            Ok(PortForward::socks(1080))
        );
        assert_eq!(
            fwd("dynamicforward", "localhost:1080", false),
            Ok(PortForward::socks(1080))
        );
        // A SOCKS forward that would listen for others listens here only.
        assert_eq!(
            fwd("dynamicforward", "*:1080", false),
            Ok(PortForward::socks(1080))
        );
        assert_eq!(
            fwd("remoteforward", "8080 localhost:3000", false),
            Ok(PortForward::remote(8080, "localhost", 3000))
        );
        // GatewayPorts is this computer's; it does not open a remote port.
        assert_eq!(
            fwd("remoteforward", "8080 localhost:3000", true),
            Ok(PortForward::remote(8080, "localhost", 3000))
        );
        let shared = PortForward {
            allow_others: true,
            ..PortForward::remote(8080, "nas", 443)
        };
        assert_eq!(fwd("remoteforward", "*:8080 nas:443", false), Ok(shared));
        assert_eq!(
            fwd("remoteforward", "1080", false),
            Err("RemoteForward 1080 was left out: a remote SOCKS forward is not supported.".into())
        );
        assert_eq!(
            fwd("remoteforward", "0 localhost:22", false),
            Err("RemoteForward 0 localhost:22 was left out: a port picked by the server is not supported.".into())
        );
        assert_eq!(
            fwd("localforward", "10.0.0.5:8080 web:80", false),
            Err("LocalForward 10.0.0.5:8080 web:80 was left out: listening on one chosen address is not supported.".into())
        );
        assert_eq!(
            fwd("localforward", "/tmp/s web:80", false),
            Err(
                "LocalForward /tmp/s web:80 was left out: Unix socket forwards are not supported."
                    .into()
            )
        );
        assert_eq!(
            fwd("localforward", "8080", false),
            Err("LocalForward 8080 was left out: it could not be read.".into())
        );
    }
}
