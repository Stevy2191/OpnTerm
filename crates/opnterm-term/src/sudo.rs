// SPDX-License-Identifier: GPL-3.0-or-later
//! Spotting a sudo (or doas) password prompt on the cursor line, so the
//! terminal can offer to fill the host's password.

/// Whether `line` (the cursor line, up to the cursor) is a password prompt
/// from sudo, doas or a bare `Password:` (sudo on macOS and the BSDs).
///
/// Prompts that ask for someone else's password are left alone: SSH to
/// another machine (`user@host's password:`), `su` (`Password:` is shared,
/// so it is offered; the user still has to press Enter), passphrases.
pub fn is_sudo_prompt(line: &str) -> bool {
    let l = line.trim().to_lowercase();
    if l == "password:" {
        return true;
    }
    if !l.ends_with(':') {
        return false;
    }
    // "[sudo] password for alice:", "[sudo: authenticate] Password:",
    // "doas (alice@box) password:", "Sorry, try again.\n[sudo] ..." (the
    // cursor line holds only the prompt).
    let tool = l.starts_with("[sudo") || l.starts_with("doas ") || l.starts_with("sudo ");
    let asks = l.ends_with("password:") || (l.contains("password for ") && !l.contains('@'));
    tool && asks && !l.contains("'s password")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sudo_prompts() {
        for p in [
            "[sudo] password for alice: ",
            "[sudo] password for alice:",
            "Password:",
            "Password: ",
            "[sudo: authenticate] Password:",
            "doas (alice@box) password:",
            "sudo password for alice:",
        ] {
            assert!(is_sudo_prompt(p), "{p:?}");
        }
    }

    #[test]
    fn not_sudo_prompts() {
        for p in [
            "",
            "alice@box:~$ ",
            "alice@db1's password:",
            "Enter passphrase for key '/home/alice/.ssh/id_ed25519':",
            "root@box:~# echo password:",
            "Password for 'https://alice@github.com':",
            "[sudo] password for alice: typed",
            "New password:",
        ] {
            assert!(!is_sudo_prompt(p), "{p:?}");
        }
    }
}
