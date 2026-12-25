// SPDX-License-Identifier: GPL-3.0-or-later
//! Opening and saving a file only root may read or change (#157): the
//! shell commands around SFTP. The bytes go through a new folder in /tmp
//! that only the signed-in user can enter; root copies between it and the
//! file, writing the file in place so its owner, permissions and links
//! stay. The host's sudo password goes in as for Services
//! ([`crate::services`]).

use crate::services::{as_root, needs_password, sh};
use crate::tmux::shell_quote;

/// Shown when root is needed and no sudo password is saved.
pub const NEEDS_SUDO_TEXT: &str = "Only root can use this file. Save the host's sudo password in \
     the host editor (Sudo password), or sign in as a user that may use sudo without one.";
/// Shown when sudo refused the saved password.
pub const WRONG_SUDO_TEXT: &str = "sudo did not accept the host's saved sudo password. Check it in \
     the host editor (Sudo password).";

/// Shown when root is needed and the host has no sudo.
pub const NO_SUDO_TEXT: &str =
    "Only root can use this file, and this host has no sudo. Sign in as root to use it.";

/// Whether `error` says nothing was done, for want of permission: the file
/// is as it was.
pub fn is_refused(error: &str) -> bool {
    is_denied(error) || [NEEDS_SUDO_TEXT, WRONG_SUDO_TEXT, NO_SUDO_TEXT].contains(&error)
}

/// The folder of one read or save; `id` must be new each time.
pub fn folder(id: uuid::Uuid) -> String {
    format!("/tmp/.opnterm-edit-{}", id.simple())
}

/// The bytes' place in [`folder`].
pub fn copy_in(folder: &str) -> String {
    format!("{folder}/file")
}

/// Makes the folder; fails when it is there already.
pub fn make_folder(folder: &str) -> String {
    sh(&format!("mkdir -m 700 {} 2>&1", shell_quote(folder)))
}

pub fn remove_folder(folder: &str) -> String {
    sh(&format!("rm -rf {}", shell_quote(folder)))
}

/// Copies at most `max` bytes of the file `path` into the folder, as root.
/// The copy belongs to the signed-in user.
pub fn read_command(path: &str, folder: &str, max: u64, password: Option<&str>) -> String {
    let p = shell_quote(path);
    let read = sh(&format!(
        "[ -f {p} ] || {{ echo \"it is not a file\" >&2; exit 1; }}; head -c {max} {p}"
    ));
    // The errors go to the output, not into the copy.
    sh(&format!(
        "{{ {}; }} 2>&1 >{}",
        as_root(&read, password),
        shell_quote(&copy_in(folder))
    ))
}

/// Writes the folder's copy into the file `path`, as root.
pub fn write_command(path: &str, folder: &str, password: Option<&str>) -> String {
    let write = sh(&format!(
        "cat {} > {}",
        shell_quote(&copy_in(folder)),
        shell_quote(path)
    ));
    sh(&format!("{{ {}; }} 2>&1", as_root(&write, password)))
}

/// What a failed command printed, as one line for the user. `password`:
/// whether one was given to sudo.
pub fn error_text(out: &str, password: bool) -> String {
    if needs_password(out) {
        return if password {
            WRONG_SUDO_TEXT
        } else {
            NEEDS_SUDO_TEXT
        }
        .into();
    }
    // "sh: sudo: not found", "bash: line 1: sudo: command not found".
    if out
        .lines()
        .any(|l| l.contains("sudo: ") && l.trim_end().ends_with("not found"))
    {
        return NO_SUDO_TEXT.into();
    }
    let last = out
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty())
        .unwrap_or("it failed with no message");
    last.chars().take(300).collect()
}

/// Whether an SFTP error says the user may not read or write the file.
pub fn is_denied(error: &str) -> bool {
    error.to_ascii_lowercase().contains("permission denied")
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::process::{Command, Output};

    fn run(cmd: &str, path: &str) -> Output {
        Command::new("sh")
            .args(["-c", cmd])
            .env("PATH", path)
            .output()
            .unwrap()
    }

    /// A folder with a `sudo` that wants the password "pa'ss" and an `id`
    /// that is not root, and the PATH with them first.
    fn fake_sudo(name: &str) -> (std::path::PathBuf, String) {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("opnterm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (file, body) in [
            ("id", "#!/bin/sh\necho 1000\n"),
            (
                "sudo",
                "#!/bin/sh\nif [ \"$1\" = -n ]; then echo 'sudo: a password is required' >&2; \
                 exit 1; fi\nread -r p\n[ \"$p\" = \"pa'ss\" ] || { echo 'sudo: 1 incorrect \
                 password attempt' >&2; exit 1; }\nshift 3\nexec \"$@\"\n",
            ),
        ] {
            let p = dir.join(file);
            std::fs::write(&p, body).unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let path = format!("{}:{}", dir.display(), std::env::var("PATH").unwrap());
        (dir, path)
    }

    #[test]
    fn a_host_without_sudo_says_so() {
        for out in [
            "sh: sudo: not found\n",
            "bash: line 1: sudo: command not found",
        ] {
            assert_eq!(error_text(out, false), NO_SUDO_TEXT);
        }
        assert_eq!(
            error_text("head: x: not found", false),
            "head: x: not found"
        );
        assert!(is_refused(NO_SUDO_TEXT) && is_refused("Permission denied"));
        assert!(!is_refused("No space left on device"));
    }

    #[test]
    fn read_and_write_through_sudo() {
        let (dir, path) = fake_sudo("root-file");
        let file = dir.join("it's a $file.conf");
        let name = file.to_str().unwrap();
        std::fs::write(&file, "old\ntext\n").unwrap();
        let tmp = folder(uuid::Uuid::new_v4());
        assert!(run(&make_folder(&tmp), &path).status.success());
        // Someone else's folder of that name is never used.
        assert!(!run(&make_folder(&tmp), &path).status.success());

        let out = run(&read_command(name, &tmp, 100, Some("pa'ss")), &path);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(std::fs::read(copy_in(&tmp)).unwrap(), b"old\ntext\n");
        run(&read_command(name, &tmp, 3, Some("pa'ss")), &path);
        assert_eq!(std::fs::read(copy_in(&tmp)).unwrap(), b"old");

        std::fs::write(copy_in(&tmp), "new").unwrap();
        let out = run(&write_command(name, &tmp, Some("pa'ss")), &path);
        assert!(out.status.success(), "{out:?}");
        assert_eq!(std::fs::read(&file).unwrap(), b"new");

        for (pw, want) in [(None, NEEDS_SUDO_TEXT), (Some("no"), WRONG_SUDO_TEXT)] {
            for cmd in [
                write_command(name, &tmp, pw),
                read_command(name, &tmp, 100, pw),
            ] {
                let out = run(&cmd, &path);
                assert!(!out.status.success());
                let said = String::from_utf8_lossy(&out.stdout);
                assert_eq!(error_text(&said, pw.is_some()), want, "{said}");
            }
        }
        assert_eq!(std::fs::read(&file).unwrap(), b"new");

        let out = run(
            &read_command(dir.to_str().unwrap(), &tmp, 100, Some("pa'ss")),
            &path,
        );
        assert_eq!(
            error_text(&String::from_utf8_lossy(&out.stdout), true),
            "it is not a file"
        );
        assert!(run(&remove_folder(&tmp), &path).status.success());
        assert!(!std::path::Path::new(&tmp).exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn denied() {
        assert!(is_denied("Could not create /etc/x: permission denied"));
        assert!(!is_denied("Could not open /etc/x: it does not exist"));
    }
}
