// SPDX-License-Identifier: GPL-3.0-or-later
//! Compress and Extract in the Files tabs: the shell commands that make or
//! open an archive on the host, with the host's own tools (tar, gzip, zip,
//! unzip, 7z, unrar), and what their answer means.
//!
//! Every name is quoted for a POSIX shell, and names are given as
//! `./name`, so one starting with `-` is never read as an option. Nothing is
//! overwritten: compressing refuses an existing archive, "Extract to a
//! folder" refuses an existing folder, and extracting keeps files that are
//! already there. tar, unzip and 7z refuse or strip members whose paths
//! climb out of the folder (`../`).

use crate::tmux::shell_quote;

/// An archive format.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Format {
    Zip,
    TarGz,
    TarBz2,
    TarXz,
    Tar,
    /// One gzip-compressed file (not a tar).
    Gz,
    SevenZ,
    Rar,
}

/// What Compress offers, in this order.
pub const COMPRESS: [Format; 2] = [Format::Zip, Format::TarGz];

/// Put in front of what a command writes to stderr when a tool is missing
/// or the target exists.
const MISSING: &str = "opnterm-missing:";
const EXISTS: &str = "opnterm-exists:";
const EXIT_MISSING: i64 = 127;
const EXIT_EXISTS: i64 = 3;

impl Format {
    /// The file name ending it is written with.
    pub fn ext(self) -> &'static str {
        match self {
            Format::Zip => ".zip",
            Format::TarGz => ".tar.gz",
            Format::TarBz2 => ".tar.bz2",
            Format::TarXz => ".tar.xz",
            Format::Tar => ".tar",
            Format::Gz => ".gz",
            Format::SevenZ => ".7z",
            Format::Rar => ".rar",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Format::Zip => "ZIP (.zip)",
            Format::TarGz => "Gzipped tar (.tar.gz)",
            Format::TarBz2 => "Bzipped tar (.tar.bz2)",
            Format::TarXz => "XZ tar (.tar.xz)",
            Format::Tar => "Tar (.tar)",
            Format::Gz => "Gzip (.gz)",
            Format::SevenZ => "7-Zip (.7z)",
            Format::Rar => "RAR (.rar)",
        }
    }

    /// The format of a file, by its name; `None` when it is no archive this
    /// knows.
    pub fn of(name: &str) -> Option<Format> {
        Self::split(name).map(|(_, f)| f)
    }

    /// The name without its archive ending, and the format.
    fn split(name: &str) -> Option<(&str, Format)> {
        let lower = name.to_ascii_lowercase();
        const ENDINGS: [(&str, Format); 12] = [
            (".tar.gz", Format::TarGz),
            (".tgz", Format::TarGz),
            (".tar.bz2", Format::TarBz2),
            (".tbz2", Format::TarBz2),
            (".tbz", Format::TarBz2),
            (".tar.xz", Format::TarXz),
            (".txz", Format::TarXz),
            (".tar", Format::Tar),
            (".zip", Format::Zip),
            (".gz", Format::Gz),
            (".7z", Format::SevenZ),
            (".rar", Format::Rar),
        ];
        ENDINGS.iter().find_map(|(end, f)| {
            let stem = &name[..name.len().checked_sub(end.len())?];
            (lower.ends_with(end) && !stem.is_empty()).then_some((stem, *f))
        })
    }
}

/// The folder "Extract to a folder" makes: the archive's name without its
/// ending ("logs.tar.gz" is "logs").
pub fn folder_name(archive: &str) -> String {
    Format::split(archive)
        .map(|(stem, _)| stem.to_string())
        .unwrap_or_else(|| format!("{archive} (extracted)"))
}

/// The archive name Compress suggests: the item's name for one item,
/// "Archive" for several.
pub fn archive_name(names: &[String], format: Format) -> String {
    match names {
        [one] => format!("{one}{}", format.ext()),
        _ => format!("Archive{}", format.ext()),
    }
}

/// Whether `name` is one entry of a folder: not empty, no `/`, not `.` or
/// `..`, no NUL or line break.
pub fn name_ok(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0', '\n', '\r'])
}

/// Where to extract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Dest {
    /// Into the folder the archive is in.
    Here,
    /// Into a new folder next to the archive (it must not exist yet).
    Folder(String),
}

fn arg(name: &str) -> String {
    shell_quote(&format!("./{name}"))
}

fn need(tool: &str) -> String {
    format!(
        "command -v {tool} >/dev/null 2>&1 || {{ echo {} >&2; exit {EXIT_MISSING}; }}",
        shell_quote(&format!("{MISSING} {tool}"))
    )
}

fn not_there(name: &str) -> String {
    format!(
        "if [ -e {a} ] || [ -L {a} ]; then echo {} >&2; exit {EXIT_EXISTS}; fi",
        shell_quote(&format!("{EXISTS} {name}")),
        a = arg(name),
    )
}

/// Runs `script` under `sh` in folder `dir`, with Homebrew's folders on the
/// PATH (macOS hosts) whatever the login shell is.
fn in_dir(dir: &str, script: &str) -> String {
    let full = format!(
        "PATH=\"$PATH:/usr/local/bin:/opt/homebrew/bin\"; cd -- {} || exit 2; {script}",
        shell_quote(dir)
    );
    format!("sh -c {}", shell_quote(&full))
}

/// The command that packs `names` (entries of `dir`) into `dir/out`.
pub fn compress_command(
    dir: &str,
    names: &[String],
    out: &str,
    format: Format,
) -> Result<String, &'static str> {
    if names.is_empty() {
        return Err("Choose what to compress.");
    }
    if !names.iter().all(|n| name_ok(n)) {
        return Err("A name can't be compressed.");
    }
    if !name_ok(out) {
        return Err("Enter a file name for the archive, without a /.");
    }
    if names.iter().any(|n| n == out) {
        return Err("The archive can't have the name of something it contains.");
    }
    let items: Vec<String> = names.iter().map(|n| arg(n)).collect();
    let items = items.join(" ");
    let body = match format {
        Format::Zip => format!(
            "{}; {}; zip -q -r -y {} {items}",
            need("zip"),
            not_there(out),
            arg(out)
        ),
        Format::TarGz => format!(
            "{}; {}; tar -czf {} {items}",
            need("tar"),
            not_there(out),
            arg(out)
        ),
        _ => return Err("OpnTerm makes .zip and .tar.gz archives."),
    };
    Ok(in_dir(dir, &body))
}

/// The command that unpacks `dir/archive`.
pub fn extract_command(dir: &str, archive: &str, into: &Dest) -> Result<String, &'static str> {
    if !name_ok(archive) {
        return Err("That file can't be extracted.");
    }
    let Some(format) = Format::of(archive) else {
        return Err("OpnTerm doesn't know this kind of archive.");
    };
    let (prepare, dest) = match into {
        Dest::Here => (String::new(), ".".to_string()),
        Dest::Folder(f) => {
            if !name_ok(f) {
                return Err("Enter a folder name, without a /.");
            }
            (
                format!("{}; mkdir -- {} || exit 2; ", not_there(f), arg(f)),
                format!("./{f}"),
            )
        }
    };
    let a = arg(archive);
    let d = shell_quote(&dest);
    let tar = |flag: &str| format!("{}; {prepare}tar -x{flag}kf {a} -C {d}", need("tar"));
    let body = match format {
        Format::Tar => tar(""),
        Format::TarGz => tar("z"),
        Format::TarBz2 => tar("j"),
        Format::TarXz => tar("J"),
        Format::Zip => format!("{}; {prepare}unzip -q -n {a} -d {d}", need("unzip")),
        Format::Gz => {
            let out = folder_name(archive);
            let target = format!("{dest}/{out}");
            let t = shell_quote(&target);
            format!(
                "{}; {prepare}if [ -e {t} ] || [ -L {t} ]; then echo {} >&2; exit {EXIT_EXISTS}; fi; \
                 gzip -dc {a} > {t} || {{ rm -f {t}; exit 1; }}",
                need("gzip"),
                shell_quote(&format!("{EXISTS} {out}")),
            )
        }
        Format::SevenZ => format!(
            "{prepare}{}",
            seven_z(&a, &dest, "an archive tool for .7z: 7z, 7za or 7zz")
        ),
        Format::Rar => format!(
            "{prepare}if command -v unrar >/dev/null 2>&1; then unrar x -o- -idq {a} {}; else {}; fi",
            shell_quote(&format!("{dest}/")),
            seven_z(&a, &dest, "unrar, or 7z for .rar"),
        ),
    };
    Ok(in_dir(dir, &body))
}

/// 7-Zip under whichever of its names the host has.
fn seven_z(a: &str, dest: &str, missing: &str) -> String {
    let out = shell_quote(&format!("-o{dest}"));
    format!(
        "for z in 7z 7za 7zz; do if command -v \"$z\" >/dev/null 2>&1; then exec \"$z\" x -y -aos {out} {a} >/dev/null; fi; done; \
         echo {} >&2; exit {EXIT_MISSING}",
        shell_quote(&format!("{MISSING} {missing}"))
    )
}

/// Running a command in the background on the host, for a route that
/// stops waiting after a short time and returns only stdout (the OpnTerm
/// server's command route): [`background_start`] starts it and prints a
/// folder, [`background_check`] asks about it, [`read_background`] reads the
/// answer.
///
/// The command runs under `nohup` with a new temporary folder (passed as
/// `$0`); its stderr and exit status are written there.
pub fn background_start(command: &str) -> String {
    let job =
        format!("{command} 2>\"$0/err\"; echo $? >\"$0/rc.tmp\" && mv \"$0/rc.tmp\" \"$0/rc\"");
    format!(
        "d=$(mktemp -d) || exit 1; nohup sh -c {} \"$d\" </dev/null >/dev/null 2>&1 & echo \"$d\"",
        shell_quote(&job)
    )
}

/// Prints `done <status>` and the command's stderr once it has finished
/// (removing the folder), `running` while it hasn't, `gone` if the folder is.
pub fn background_check(dir: &str) -> String {
    let d = shell_quote(dir);
    format!(
        "if [ -f {d}/rc ]; then printf 'done '; cat {d}/rc; cat {d}/err 2>/dev/null; rm -rf {d}; \
         elif [ -d {d} ]; then echo running; else echo gone; fi"
    )
}

/// What a check printed: `None` while the command is still running, else
/// its exit status and stderr (for [`outcome`]).
pub fn read_background(out: &str) -> Option<Result<(Option<i64>, String), String>> {
    let (first, rest) = out.split_once('\n').unwrap_or((out, ""));
    if let Some(code) = first.trim().strip_prefix("done ") {
        return Some(Ok((code.trim().parse().ok(), rest.to_string())));
    }
    match first.trim() {
        "running" => None,
        _ => Some(Err("The command's progress was lost on the host.".into())),
    }
}

/// How a Compress or Extract command ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Done,
    /// The host has no such tool ("zip", "unrar, or 7z for .rar").
    Missing(String),
    /// The archive or folder is already there.
    Exists(String),
    /// Anything else: what the tool said (the end of it).
    Failed(String),
}

/// Reads a command's exit code and stderr.
pub fn outcome(exit: Option<i64>, stderr: &str) -> Outcome {
    let marked = |mark: &str| {
        stderr
            .lines()
            .find_map(|l| l.trim().strip_prefix(mark).map(|r| r.trim().to_string()))
    };
    match exit {
        Some(0) => Outcome::Done,
        Some(EXIT_MISSING) if marked(MISSING).is_some() => {
            Outcome::Missing(marked(MISSING).unwrap_or_default())
        }
        Some(EXIT_EXISTS) if marked(EXISTS).is_some() => {
            Outcome::Exists(marked(EXISTS).unwrap_or_default())
        }
        _ => {
            let text = stderr.trim();
            let tail: String = if text.chars().count() > 300 {
                let skip = text.chars().count() - 300;
                format!("\u{2026}{}", text.chars().skip(skip).collect::<String>())
            } else {
                text.to_string()
            };
            Outcome::Failed(if tail.is_empty() {
                match exit {
                    Some(c) => format!("It stopped with exit code {c}."),
                    None => "The connection closed before it finished.".into(),
                }
            } else {
                tail
            })
        }
    }
}

impl Outcome {
    /// What the apps show when it did not work; `None` when it did.
    pub fn message(&self) -> Option<String> {
        match self {
            Outcome::Done => None,
            Outcome::Missing(tool) => Some(format!(
                "The host doesn't have {tool}. Install it there, or use another format."
            )),
            Outcome::Exists(name) => Some(format!(
                "\u{201c}{name}\u{201d} is already there. Choose another name."
            )),
            Outcome::Failed(text) => Some(text.clone()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn names(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn formats_by_name() {
        assert_eq!(Format::of("a.TAR.GZ"), Some(Format::TarGz));
        assert_eq!(Format::of("a.tgz"), Some(Format::TarGz));
        assert_eq!(Format::of("a.tbz2"), Some(Format::TarBz2));
        assert_eq!(Format::of("a.tar.xz"), Some(Format::TarXz));
        assert_eq!(Format::of("a.tar"), Some(Format::Tar));
        assert_eq!(Format::of("log.gz"), Some(Format::Gz));
        assert_eq!(Format::of("a.7z"), Some(Format::SevenZ));
        assert_eq!(Format::of("a.RAR"), Some(Format::Rar));
        assert_eq!(Format::of("a.txt"), None);
        assert_eq!(Format::of(".zip"), None);
        assert_eq!(folder_name("logs.tar.gz"), "logs");
        assert_eq!(folder_name("x.zip"), "x");
        assert_eq!(archive_name(&names(&["site"]), Format::Zip), "site.zip");
        assert_eq!(
            archive_name(&names(&["a", "b"]), Format::TarGz),
            "Archive.tar.gz"
        );
    }

    #[test]
    fn bad_names_are_refused() {
        assert!(compress_command("/t", &names(&["../x"]), "a.zip", Format::Zip).is_err());
        assert!(compress_command("/t", &names(&["x"]), "../a.zip", Format::Zip).is_err());
        assert!(compress_command("/t", &names(&["a.zip"]), "a.zip", Format::Zip).is_err());
        assert!(compress_command("/t", &[], "a.zip", Format::Zip).is_err());
        assert!(extract_command("/t", "a.txt", &Dest::Here).is_err());
        assert!(extract_command("/t", "a.zip", &Dest::Folder("..".into())).is_err());
    }

    #[test]
    fn outcomes() {
        assert_eq!(outcome(Some(0), ""), Outcome::Done);
        assert_eq!(
            outcome(Some(127), "opnterm-missing: zip\n"),
            Outcome::Missing("zip".into())
        );
        assert_eq!(
            outcome(Some(3), "opnterm-exists: a.zip"),
            Outcome::Exists("a.zip".into())
        );
        assert_eq!(
            outcome(Some(2), "tar: x: Cannot open"),
            Outcome::Failed("tar: x: Cannot open".into())
        );
        assert!(
            outcome(Some(127), "sh: zip: not found")
                .message()
                .unwrap()
                .contains("not found")
        );
        assert!(outcome(None, "").message().unwrap().contains("closed"));
    }

    fn has(tool: &str) -> bool {
        Command::new("sh")
            .arg("-c")
            .arg(format!("command -v {tool}"))
            .output()
            .is_ok_and(|o| o.status.success())
    }

    /// Runs a command line as the apps send it (`sh -c '...'`).
    fn run(cmd: &str) -> (Option<i64>, String) {
        let o = Command::new("sh").arg("-c").arg(cmd).output().unwrap();
        (
            o.status.code().map(i64::from),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    }

    #[test]
    fn round_trips_on_this_machine() {
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().to_str().unwrap().to_string();
        // Awkward names: a quote, a space, a leading dash.
        std::fs::create_dir(d.path().join("it's a dir")).unwrap();
        std::fs::write(d.path().join("it's a dir/f.txt"), "hello").unwrap();
        std::fs::write(d.path().join("-dash"), "dash").unwrap();
        let items = names(&["it's a dir", "-dash"]);
        for (format, tool) in [(Format::TarGz, "tar"), (Format::Zip, "zip")] {
            if !has(tool) || (format == Format::Zip && !has("unzip")) {
                eprintln!("skipping {format:?}: no {tool}");
                continue;
            }
            let out = archive_name(&items, format);
            let cmd = compress_command(&dir, &items, &out, format).unwrap();
            assert_eq!(outcome_of(run(&cmd)), Outcome::Done, "{format:?}");
            // Not overwritten.
            assert_eq!(
                outcome_of(run(&cmd)),
                Outcome::Exists(out.clone()),
                "{format:?}"
            );
            let folder = folder_name(&out);
            let x = extract_command(&dir, &out, &Dest::Folder(folder.clone())).unwrap();
            assert_eq!(outcome_of(run(&x)), Outcome::Done, "{format:?}");
            assert_eq!(
                std::fs::read_to_string(d.path().join(&folder).join("it's a dir/f.txt")).unwrap(),
                "hello"
            );
            assert_eq!(
                std::fs::read_to_string(d.path().join(&folder).join("-dash")).unwrap(),
                "dash"
            );
            // The folder exists now: refused, nothing touched.
            assert_eq!(outcome_of(run(&x)), Outcome::Exists(folder.clone()));
            // Extracting here keeps the files already there.
            std::fs::write(d.path().join("-dash"), "changed").unwrap();
            let here = extract_command(&dir, &out, &Dest::Here).unwrap();
            let _ = run(&here);
            assert_eq!(
                std::fs::read_to_string(d.path().join("-dash")).unwrap(),
                "changed"
            );
            std::fs::write(d.path().join("-dash"), "dash").unwrap();
            std::fs::remove_dir_all(d.path().join(&folder)).unwrap();
        }
        if has("gzip") {
            std::fs::write(d.path().join("log"), "line").unwrap();
            assert!(run(&format!("gzip -k {}/log", shell_quote(&dir))).0 == Some(0));
            std::fs::remove_file(d.path().join("log")).unwrap();
            let x = extract_command(&dir, "log.gz", &Dest::Here).unwrap();
            assert_eq!(outcome_of(run(&x)), Outcome::Done);
            assert_eq!(
                std::fs::read_to_string(d.path().join("log")).unwrap(),
                "line"
            );
            assert_eq!(outcome_of(run(&x)), Outcome::Exists("log".into()));
        }
    }

    #[test]
    fn a_missing_7z_or_unrar_is_said_plainly() {
        if ["7z", "7za", "7zz", "unrar"].iter().any(|t| has(t)) {
            eprintln!("skipping: this machine has 7z or unrar");
            return;
        }
        let d = tempfile::tempdir().unwrap();
        let dir = d.path().to_str().unwrap();
        std::fs::write(d.path().join("a.7z"), "x").unwrap();
        std::fs::write(d.path().join("a.rar"), "x").unwrap();
        let x = extract_command(dir, "a.7z", &Dest::Here).unwrap();
        assert_eq!(
            outcome_of(run(&x)),
            Outcome::Missing("an archive tool for .7z: 7z, 7za or 7zz".into())
        );
        let x = extract_command(dir, "a.rar", &Dest::Folder("a".into())).unwrap();
        let o = outcome_of(run(&x));
        assert_eq!(o, Outcome::Missing("unrar, or 7z for .rar".into()));
        assert!(o.message().unwrap().contains("doesn't have unrar"));
    }

    #[test]
    fn a_background_command_reports_its_status_and_stderr() {
        let sh = |script: &str| {
            let o = Command::new("sh").arg("-c").arg(script).output().unwrap();
            String::from_utf8_lossy(&o.stdout).into_owned()
        };
        let dir = sh(&background_start("sh -c 'echo oops >&2; exit 3'"));
        let dir = dir.trim();
        assert!(dir.starts_with('/'));
        let check = background_check(dir);
        let mut result = None;
        for _ in 0..50 {
            if let Some(r) = read_background(&sh(&check)) {
                result = Some(r);
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let (status, stderr) = result.unwrap().unwrap();
        assert_eq!(status, Some(3));
        assert_eq!(stderr.trim(), "oops");
        assert!(!std::path::Path::new(dir).exists());
        assert!(read_background(&sh(&check)).unwrap().is_err());
    }

    fn outcome_of((exit, err): (Option<i64>, String)) -> Outcome {
        outcome(exit, &err)
    }
}
