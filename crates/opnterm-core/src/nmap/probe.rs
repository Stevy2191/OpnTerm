// SPDX-License-Identifier: GPL-3.0-or-later
//! Whether nmap is installed where a scan is about to run, and how to
//! install it there. OpnTerm never installs it itself.

use std::ffi::OsStr;
use std::path::{Path, PathBuf};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Os {
    Mac,
    Debian,
    Fedora,
    Arch,
    Suse,
    Alpine,
    Windows,
    Other,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Probe {
    Found,
    Missing(Os),
    /// No normal shell answered (a switch, say).
    NoShell,
}

/// Run on an SSH host before a scan: only looks. Under `sh`, so it works
/// whatever the login shell is, with Homebrew's folders on the PATH.
pub const PROBE_COMMAND: &str = "sh -c 'PATH=\"$PATH:/usr/local/bin:/opt/homebrew/bin:/opt/local/bin:/snap/bin\"; \
     if command -v nmap >/dev/null 2>&1; then echo opnterm-nmap=yes; \
     else echo opnterm-nmap=no; fi; \
     echo \"os=$(uname -s 2>/dev/null)\"; \
     if [ -r /etc/os-release ]; then . /etc/os-release; echo \"id=$ID $ID_LIKE\"; fi'";

/// Folders to look in besides the PATH, which an app started from the
/// Dock or the Start menu may not have.
pub const LOCAL_FOLDERS: &[&str] = if cfg!(windows) {
    &[r"C:\Program Files (x86)\Nmap", r"C:\Program Files\Nmap"]
} else {
    &[
        "/usr/local/bin",
        "/opt/homebrew/bin",
        "/opt/local/bin",
        "/home/linuxbrew/.linuxbrew/bin",
        "/snap/bin",
        "/run/current-system/sw/bin",
    ]
};

/// The system named by os-release's `ID` and `ID_LIKE`.
fn linux(ids: &str) -> Os {
    let has = |names: &[&str]| {
        ids.split_whitespace()
            .any(|i| names.contains(&i.trim_matches('"')))
    };
    if has(&["debian", "ubuntu"]) {
        Os::Debian
    } else if has(&["fedora", "rhel", "centos"]) {
        Os::Fedora
    } else if has(&["arch"]) {
        Os::Arch
    } else if has(&["suse", "opensuse"]) {
        Os::Suse
    } else if has(&["alpine"]) {
        Os::Alpine
    } else {
        Os::Other
    }
}

pub fn parse_probe(stdout: &str) -> Probe {
    let line = |key: &str| {
        stdout
            .lines()
            .find_map(|l| l.trim().strip_prefix(key)?.strip_prefix('='))
    };
    match line("opnterm-nmap") {
        Some("yes") => Probe::Found,
        Some(_) => Probe::Missing(match line("os") {
            Some("Darwin") => Os::Mac,
            _ => linux(line("id").unwrap_or("")),
        }),
        None => Probe::NoShell,
    }
}

/// This computer's system.
pub fn local_os() -> Os {
    if cfg!(target_os = "macos") {
        return Os::Mac;
    }
    if cfg!(windows) {
        return Os::Windows;
    }
    let text = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let ids: Vec<&str> = text
        .lines()
        .filter_map(|l| l.strip_prefix("ID=").or_else(|| l.strip_prefix("ID_LIKE=")))
        .map(|v| v.trim_matches(['"', '\'']))
        .collect();
    linux(&ids.join(" "))
}

/// This computer's nmap, on `path` or in one of the `extra` folders.
pub fn find_local(path: Option<&OsStr>, extra: &[&Path]) -> Option<PathBuf> {
    let name = if cfg!(windows) { "nmap.exe" } else { "nmap" };
    path.map(std::env::split_paths)
        .into_iter()
        .flatten()
        .filter(|d| !d.as_os_str().is_empty())
        .chain(extra.iter().map(|d| d.to_path_buf()))
        .map(|d| d.join(name))
        .find(|f| is_program(f))
}

#[cfg(unix)]
fn is_program(file: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    std::fs::metadata(file).is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

#[cfg(not(unix))]
fn is_program(file: &Path) -> bool {
    file.is_file()
}

/// The command that installs nmap, for the user to run. `None`: see
/// <https://nmap.org/download>.
pub fn install_command(os: Os) -> Option<&'static str> {
    Some(match os {
        Os::Mac => "brew install nmap",
        Os::Debian => "sudo apt install nmap",
        Os::Fedora => "sudo dnf install nmap",
        Os::Arch => "sudo pacman -S nmap",
        Os::Suse => "sudo zypper install nmap",
        Os::Alpine => "sudo apk add nmap nmap-scripts",
        Os::Windows => "winget install Insecure.Nmap",
        Os::Other => return None,
    })
}
