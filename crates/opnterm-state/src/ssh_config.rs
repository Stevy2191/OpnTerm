// SPDX-License-Identifier: GPL-3.0-or-later
//! Reads the hosts out of an OpenSSH client config (`~/.ssh/config`), for
//! "Import SSH config". Follows OpenSSH's rules where they matter here:
//!
//! - Keywords are case-insensitive, written `Keyword value` or
//!   `Keyword=value`; arguments may be double-quoted.
//! - For each setting the first value found wins, reading the file top to
//!   bottom, including values from wildcard blocks such as `Host *`.
//!   `IdentityFile` is the exception: every matching one is kept, in order.
//! - `Host` takes several patterns (`*`, `?`, and `!` to exclude).
//! - `Include` reads other files in place (relative paths are under
//!   `~/.ssh`, `*` and `?` work in the file name). After an included file,
//!   the including file's current `Host` block applies again, and an
//!   `Include` inside a `Host` block only applies to the hosts that block
//!   matches (its own `Host` lines included).
//!
//! Each alias named on a `Host` line without wildcards becomes one host.
//! `Match` blocks are skipped (their conditions need a live connection),
//! and the result says so.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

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
    /// It uses `ProxyCommand`, which OpnTerm does not support: it is
    /// imported as a direct connection.
    pub proxy_command: bool,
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
    /// Lower-cased keyword and its arguments.
    entries: Vec<(String, Vec<String>)>,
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
}

/// Reads `path` (normally `~/.ssh/config`) and the files it includes.
/// `home` is the user's home folder (for `~`, `%d` and relative includes).
pub fn read_ssh_config(path: &Path, home: &Path, local_user: &str) -> std::io::Result<SshConfig> {
    let text = read_limited(path)?;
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
        open: vec![path.to_path_buf()],
    };
    r.read_text(&text, 0);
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
    Ok(SshConfig { hosts, notes })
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
            let Some((keyword, args)) = split_line(line) else {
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
                _ => self.current().entries.push((keyword, args)),
            }
        }
    }

    fn include(&mut self, patterns: &[String], depth: usize) {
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

/// Splits a config line into its lower-cased keyword and arguments; `None`
/// for blank lines and comments.
fn split_line(line: &str) -> Option<(String, Vec<String>)> {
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
    Some((keyword, split_args(rest)))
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
    let mut first = std::collections::HashMap::<&str, &[String]>::new();
    let mut identities: Vec<&str> = Vec::new();
    for b in blocks
        .iter()
        .filter(|b| applies(&b.cond, alias) && b.guards.iter().all(|g| applies(g, alias)))
    {
        for (k, args) in &b.entries {
            if args.is_empty() {
                continue;
            }
            if k == "identityfile" {
                identities.push(&args[0]);
            } else {
                first.entry(k.as_str()).or_insert(args.as_slice());
            }
        }
    }
    let get = |k: &str| first.get(k).map(|a| a[0].as_str());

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
    let proxy = |k: &str| get(k).filter(|v| !v.eq_ignore_ascii_case("none"));
    Some(SshConfigHost {
        alias: alias.to_string(),
        address,
        port,
        user,
        identity_files,
        proxy_jump: proxy("proxyjump").map(|v| v.to_string()),
        proxy_command: proxy("proxycommand").is_some(),
    })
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
            Some(("hostname".into(), vec!["example.com".into()]))
        );
        assert_eq!(
            split_line("IdentityFile \"~/my keys/id\" x"),
            Some((
                "identityfile".into(),
                vec!["~/my keys/id".into(), "x".into()]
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
}
