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

/// Whether `command` (a line entered at the shell) starts `su`: `su`,
/// `su -`, `su - bob`, `sudo su` or `sudo -i su`.
pub fn is_su_command(command: &str) -> bool {
    let mut words = command.split_whitespace();
    match words.next() {
        Some("su") => true,
        Some("sudo") => words.any(|w| w == "su"),
        _ => false,
    }
}

/// Whether the cursor `line` is the password prompt `su` shows: a bare
/// `Password:` after `last_command` started `su`. (sudo asks for the same
/// word, which is why the command matters.)
pub fn is_su_prompt(line: &str, last_command: Option<&str>) -> bool {
    line.trim().eq_ignore_ascii_case("password:") && last_command.is_some_and(is_su_command)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn su_fill_offers_password_at_su_prompt() {
        assert!(is_su_prompt("Password: ", Some("su -")));
        assert!(is_su_prompt("Password:", Some("su")));
        assert!(!is_su_prompt("Password:", Some("ls")));
        assert!(!is_su_prompt("Password:", None));
        assert!(!is_su_prompt("[sudo] password for alice:", Some("su")));
        assert!(!is_su_prompt("alice@box:~$", Some("su")));
    }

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
