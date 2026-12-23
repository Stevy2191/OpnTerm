// SPDX-License-Identifier: GPL-3.0-or-later
//! "Update now": checks the release's signed `SHA256SUMS` (minisign, with
//! the release key built into the app), downloads the file for this kind of
//! install, checks it against those checksums and stages it ([`prepare`]),
//! then puts it in place ([`apply`]) and restarts OpnTerm once this process
//! has quit. The two steps are apart so an automatic update can download in
//! the background and install later.
//!
//! - macOS: the dmg's app is copied next to the running one and checked
//!   (version, code signature); applying swaps the two, moving the old app
//!   back if that fails, so a failed update never leaves the user without a
//!   working app.
//! - Linux, from a package (.deb, .rpm, Arch): the package manager installs
//!   the release's package, through `pkexec` (the system asks for the
//!   administrator password).
//! - Linux, from the AUR `opnterm-bin` package: an `opnterm-bin` package is
//!   made from the release tarball (what its PKGBUILD does) and installed
//!   the same way, so the AUR helper sees the new version.
//! - Linux, from the tarball by hand: the binary is replaced (through
//!   `pkexec` when its folder is not writable).
//! - Windows, from the installer: the new installer runs silently once
//!   OpnTerm has quit (per user, so no administrator prompt) and starts the
//!   new version. A copy unpacked from the zip is updated by hand.

use std::ffi::OsStr;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use opnterm_state::{
    InstallKind, PackageTool, ReleaseFile, UpdateInfo, app_bundle_of, aur_pkginfo, checksum_for,
    install_kind_for, is_installed_linux_binary, package_owner, verify_checksums,
};
use sha2::{Digest, Sha256};

use crate::update::user_agent;

/// Staging folders start with this.
const STAGING_PREFIX: &str = ".opnterm-update-";

/// Progress reported to Settings.
#[derive(Clone, Copy, Debug)]
pub enum Progress {
    Downloading(Option<f32>),
    Installing,
}

/// The installed copy of OpnTerm an update replaces.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Target {
    pub kind: InstallKind,
    /// The app bundle (macOS) or the binary (Linux).
    pub path: PathBuf,
}

/// The installed copy this process runs from, or why updating it from
/// inside OpnTerm is not possible. On Linux this asks the package managers
/// who owns the binary, so call it off the main thread.
pub fn current_target() -> Result<Target, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.canonicalize().unwrap_or(exe);
    if cfg!(target_os = "macos") {
        return app_bundle_of(&exe)
            .map(|path| Target {
                kind: InstallKind::MacApp,
                path,
            })
            .ok_or_else(|| "updating works only from the installed app".to_string());
    }
    if cfg!(windows) {
        // The installer leaves its uninstaller next to the app; the zip
        // copy has none.
        let installed = exe
            .parent()
            .is_some_and(|d| d.join("unins000.exe").is_file());
        if !installed {
            return Err("updating works only from a copy installed with the installer".into());
        }
        return Ok(Target {
            kind: InstallKind::WindowsSetup,
            path: exe,
        });
    }
    if !is_installed_linux_binary(&exe) {
        return Err("updating works only from an installed copy of OpnTerm".into());
    }
    let queries: [(PackageTool, &str, &[&str]); 3] = [
        (PackageTool::Dpkg, "dpkg", &["-S"]),
        (PackageTool::Rpm, "rpm", &["-qf", "--qf", "%{NAME}\\n"]),
        (PackageTool::Pacman, "pacman", &["-Qqo"]),
    ];
    for (tool, cmd, args) in queries {
        let mut argv: Vec<&std::ffi::OsStr> = args.iter().map(|a| a.as_ref()).collect();
        argv.push(exe.as_os_str());
        // A missing tool, or one that owns nothing at this path, is skipped.
        let Ok(out) = output(cmd, &argv) else {
            continue;
        };
        if let Some(owner) = package_owner(tool, &out) {
            let kind = install_kind_for(tool, &owner)?;
            return Ok(Target { kind, path: exe });
        }
    }
    Ok(Target {
        kind: InstallKind::Tarball,
        path: exe,
    })
}

/// How the checksum file's signature is checked.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum SigCheck {
    /// Required, against the built-in release key. The app always uses this.
    Release,
    /// Not checked: only for the install test against v0.1.1, which was
    /// released before checksums were signed (a macOS-only test).
    #[cfg(all(test, target_os = "macos"))]
    SkipForUnsignedTestRelease,
}

/// A downloaded and verified update, ready for [`apply`]. Dropping it
/// removes what was staged.
pub struct Prepared {
    target: Target,
    staging: Staging,
    /// The new app (macOS), the package to install, or the new binary.
    staged: PathBuf,
}

impl Prepared {
    /// Whether it is applied when OpnTerm quits rather than on a click: on
    /// macOS (no password needed). On Linux the package manager asks for the
    /// administrator password, which should not pop up while quitting.
    pub fn applies_on_quit(&self) -> bool {
        self.target.kind == InstallKind::MacApp
    }
}

/// Downloads and verifies `info` for `target` and stages it.
pub async fn prepare(
    info: UpdateInfo,
    target: Target,
    progress: async_channel::Sender<Progress>,
) -> Result<Prepared, String> {
    prepare_checked(info, target, progress, SigCheck::Release).await
}

async fn prepare_checked(
    info: UpdateInfo,
    target: Target,
    progress: async_channel::Sender<Progress>,
    sig_check: SigCheck,
) -> Result<Prepared, String> {
    let (Some(file), Some(sums)) = (
        info.package_for(target.kind).cloned(),
        info.checksums.clone(),
    ) else {
        return Err("this release has no installer for this system".into());
    };
    // Refuse an unsigned release before anything is downloaded or written.
    let sig = match (sig_check, info.checksums_sig.clone()) {
        (SigCheck::Release, Some(sig)) => Some(sig),
        (SigCheck::Release, None) => {
            return Err("this release is not signed, so it cannot be installed here".into());
        }
        #[cfg(all(test, target_os = "macos"))]
        (SigCheck::SkipForUnsignedTestRelease, _) => None,
    };
    let staging = Staging::for_target(&target)?;
    let client = reqwest::Client::builder()
        .user_agent(user_agent())
        .connect_timeout(Duration::from_secs(15))
        .timeout(Duration::from_secs(15 * 60))
        .build()
        .map_err(|e| e.to_string())?;

    let sums_text = fetch_text(&client, &sums).await?;
    if let Some(sig) = sig {
        let sig_text = fetch_text(&client, &sig).await?;
        verify_checksums(sums_text.as_bytes(), &sig_text, &info.version)
            .map_err(|e| format!("{e}; nothing was changed"))?;
    }
    let expected = checksum_for(&sums_text, &file.name)
        .ok_or_else(|| format!("{} does not list {}", sums.name, file.name))?;
    let download_path = staging.path().join(&file.name);
    let actual = download(&client, &file, &download_path, &progress).await?;
    if actual != expected {
        return Err("the download is damaged (checksum mismatch); nothing was changed".into());
    }

    let _ = progress.send(Progress::Installing).await;
    let version = info.version.clone();
    tokio::task::spawn_blocking(move || {
        let staged = match target.kind {
            InstallKind::MacApp => {
                let v = version.trim_start_matches('v');
                copy_from_dmg(&download_path, staging.path(), v)?
            }
            InstallKind::Deb | InstallKind::Rpm | InstallKind::Pacman => download_path,
            InstallKind::AurBin => make_aur_package(&download_path, staging.path(), &version)?,
            InstallKind::Tarball => binary_from_tarball(&download_path, staging.path())?,
            InstallKind::WindowsSetup => download_path,
        };
        Ok(Prepared {
            target,
            staging,
            staged,
        })
    })
    .await
    .map_err(|e| e.to_string())?
}

/// How the package manager installs a package file; `older`: going back,
/// which apt and dnf do only when told so.
fn package_command(kind: InstallKind, older: bool) -> (&'static str, &'static [&'static str]) {
    match (kind, older) {
        (InstallKind::Rpm, false) => ("/usr/bin/dnf", &["install", "-y"]),
        (InstallKind::Rpm, true) => ("/usr/bin/dnf", &["downgrade", "-y"]),
        (InstallKind::Pacman | InstallKind::AurBin, _) => {
            ("/usr/bin/pacman", &["-U", "--noconfirm"])
        }
        (_, false) => ("/usr/bin/apt-get", &["install", "-y"]),
        (_, true) => ("/usr/bin/apt-get", &["install", "-y", "--allow-downgrades"]),
    }
}

/// Puts a prepared release in place (blocking: on Linux it waits for the
/// package manager and the password prompt); `older` when it is the one to
/// go back to. Returns what to restart.
pub fn apply(prepared: Prepared, older: bool) -> Result<PathBuf, String> {
    let Prepared {
        target,
        staging,
        staged,
    } = prepared;
    match target.kind {
        InstallKind::MacApp => swap_app(&staged, staging.path(), &target.path)?,
        InstallKind::Deb | InstallKind::Rpm | InstallKind::Pacman | InstallKind::AurBin => {
            let (program, args) = package_command(target.kind, older);
            as_admin(program, args, &staged)?
        }
        InstallKind::Tarball => replace_binary(&staged, staging.path(), &target.path)?,
        InstallKind::WindowsSetup => install_after_exit(&staged, staging.path(), &target.path)?,
    }
    // The staging folder (and the old app on macOS) goes now.
    drop(staging);
    Ok(target.path)
}

async fn fetch_text(client: &reqwest::Client, file: &ReleaseFile) -> Result<String, String> {
    client
        .get(&file.url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| format!("could not download {}: {e}", file.name))?
        .text()
        .await
        .map_err(|e| format!("could not download {}: {e}", file.name))
}

/// Streams `file` to `to`, reporting progress; returns its SHA-256 (hex).
async fn download(
    client: &reqwest::Client,
    file: &ReleaseFile,
    to: &Path,
    progress: &async_channel::Sender<Progress>,
) -> Result<String, String> {
    let err = |e: &dyn std::fmt::Display| format!("could not download {}: {e}", file.name);
    let mut resp = client
        .get(&file.url)
        .send()
        .await
        .and_then(|r| r.error_for_status())
        .map_err(|e| err(&e))?;
    let total = resp.content_length().filter(|n| *n > 0);
    let mut out = std::fs::File::create(to).map_err(|e| err(&e))?;
    let mut hasher = Sha256::new();
    let mut done: u64 = 0;
    let _ = progress
        .send(Progress::Downloading(total.map(|_| 0.0)))
        .await;
    while let Some(chunk) = resp.chunk().await.map_err(|e| err(&e))? {
        out.write_all(&chunk).map_err(|e| err(&e))?;
        hasher.update(&chunk);
        done += chunk.len() as u64;
        let frac = total.map(|t| done as f32 / t as f32);
        // Dropped updates are fine: Settings shows the latest one it gets.
        let _ = progress.try_send(Progress::Downloading(frac));
    }
    out.sync_all().map_err(|e| err(&e))?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// Mounts the dmg, copies the new app into `staging` and checks it.
fn copy_from_dmg(dmg: &Path, staging: &Path, version: &str) -> Result<PathBuf, String> {
    let mount = staging.join("mnt");
    std::fs::create_dir(&mount).map_err(|e| e.to_string())?;
    let new_app = staging.join("OpnTerm.app");
    {
        let _mounted = Mount::attach(dmg, &mount)?;
        let src = mount.join("OpnTerm.app");
        if !src.is_dir() {
            return Err("the installer does not contain OpnTerm.app".into());
        }
        run("ditto", &[src.as_os_str(), new_app.as_os_str()])?;
    }
    // The copy must be the version we expect and its signature intact.
    let plist = new_app.join("Contents/Info.plist");
    let got = output(
        "/usr/libexec/PlistBuddy",
        &[
            "-c".as_ref(),
            "Print :CFBundleShortVersionString".as_ref(),
            plist.as_os_str(),
        ],
    )?;
    if got.trim() != version {
        return Err(format!(
            "the installer contains version {} instead of {version}",
            got.trim()
        ));
    }
    run(
        "codesign",
        &[
            "--verify".as_ref(),
            "--deep".as_ref(),
            "--strict".as_ref(),
            new_app.as_os_str(),
        ],
    )
    .map_err(|e| format!("the new app\u{2019}s signature is not valid ({e})"))?;
    Ok(new_app)
}

/// Swap: old app aside (into `staging`), new app in, old app back if that
/// fails.
fn swap_app(new_app: &Path, staging: &Path, bundle: &Path) -> Result<(), String> {
    let old_app = staging.join("OpnTerm-old.app");
    std::fs::rename(bundle, &old_app)
        .map_err(|e| format!("could not move the current app aside: {e}"))?;
    if let Err(e) = std::fs::rename(new_app, bundle) {
        let _ = std::fs::rename(&old_app, bundle);
        return Err(format!("could not put the new app in place: {e}"));
    }
    Ok(())
}

/// Builds the `opnterm-bin` package from the release tarball, as the AUR
/// PKGBUILD does (its files under /usr, owned by root), with bsdtar, which
/// every Arch system has (pacman needs libarchive).
fn make_aur_package(tarball: &Path, staging: &Path, tag: &str) -> Result<PathBuf, String> {
    let root = staging.join("pkg");
    std::fs::create_dir(&root).map_err(|e| e.to_string())?;
    run(
        "tar",
        &[
            "-xzpf".as_ref(),
            tarball.as_os_str(),
            "-C".as_ref(),
            root.as_os_str(),
        ],
    )
    .map_err(|e| format!("could not unpack the release ({e})"))?;
    if !root.join("usr/bin/opnterm").is_file() {
        return Err("the release tarball does not contain usr/bin/opnterm".into());
    }
    let builddate = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    let info = aur_pkginfo(tag, tree_size(&root.join("usr")), builddate);
    std::fs::write(root.join(".PKGINFO"), info).map_err(|e| e.to_string())?;
    let owner: [&std::ffi::OsStr; 8] = [
        "--uid".as_ref(),
        "0".as_ref(),
        "--gid".as_ref(),
        "0".as_ref(),
        "--uname".as_ref(),
        "root".as_ref(),
        "--gname".as_ref(),
        "root".as_ref(),
    ];
    // The file list pacman checks installed files against (`pacman -Qkk`),
    // made the way makepkg makes it.
    let mtree_out = root.join(".MTREE");
    let mut mtree: Vec<&std::ffi::OsStr> = vec![
        "-C".as_ref(),
        root.as_os_str(),
        "-czf".as_ref(),
        mtree_out.as_os_str(),
        "--format=mtree".as_ref(),
        "--options=!all,use-set,type,uid,gid,mode,time,size,md5,sha256,link".as_ref(),
    ];
    mtree.extend(owner);
    mtree.extend([OsStr::new(".PKGINFO"), OsStr::new("usr")]);
    run("bsdtar", &mtree).map_err(|e| format!("could not make the package ({e})"))?;
    let version = tag.trim_start_matches('v').replace('-', "_");
    let pkg = staging.join(format!("opnterm-bin-{version}-1-x86_64.pkg.tar"));
    let mut args: Vec<&std::ffi::OsStr> = vec![
        "-C".as_ref(),
        root.as_os_str(),
        "-cf".as_ref(),
        pkg.as_os_str(),
    ];
    args.extend(owner);
    args.extend([".PKGINFO", ".MTREE", "usr"].map(OsStr::new));
    run("bsdtar", &args).map_err(|e| format!("could not make the package ({e})"))?;
    Ok(pkg)
}

/// The total size of the files under `dir`, in bytes.
fn tree_size(dir: &Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return 0;
    };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(t) if t.is_dir() => tree_size(&e.path()),
            Ok(t) if t.is_file() => e.metadata().map_or(0, |m| m.len()),
            _ => 0,
        })
        .sum()
}

/// Unpacks `usr/bin/opnterm` from the release tarball.
fn binary_from_tarball(tarball: &Path, staging: &Path) -> Result<PathBuf, String> {
    run(
        "tar",
        &[
            "-xzf".as_ref(),
            tarball.as_os_str(),
            "-C".as_ref(),
            staging.as_os_str(),
            "usr/bin/opnterm".as_ref(),
        ],
    )
    .map_err(|e| format!("could not unpack the release ({e})"))?;
    let bin = staging.join("usr/bin/opnterm");
    if !bin.is_file() {
        return Err("the release tarball does not contain usr/bin/opnterm".into());
    }
    Ok(bin)
}

/// Puts the new binary at `exe`: a rename when the staging folder is next
/// to it (its folder is writable), else `install` as administrator. The
/// running process keeps the old file, which it has open.
fn replace_binary(new: &Path, staging: &Path, exe: &Path) -> Result<(), String> {
    if staging.parent() == exe.parent() {
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(new, std::fs::Permissions::from_mode(0o755))
                .map_err(|e| e.to_string())?;
        }
        return std::fs::rename(new, exe)
            .map_err(|e| format!("could not put the new OpnTerm in place: {e}"));
    }
    as_admin_args(
        "/usr/bin/install",
        &[
            "-m".as_ref(),
            "755".as_ref(),
            new.as_os_str(),
            exe.as_os_str(),
        ],
    )
}

/// Runs `program args file` as administrator through pkexec.
fn as_admin(program: &str, args: &[&str], file: &Path) -> Result<(), String> {
    let mut argv: Vec<&std::ffi::OsStr> = args.iter().map(|a| a.as_ref()).collect();
    argv.push(file.as_os_str());
    as_admin_args(program, &argv)
}

fn as_admin_args(program: &str, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    const PKEXEC: &str = "/usr/bin/pkexec";
    if !Path::new(PKEXEC).exists() {
        return Err(
            "pkexec (polkit) is not installed, so OpnTerm cannot ask for the administrator \
             password. Download the update from the release page instead"
                .into(),
        );
    }
    if !Path::new(program).exists() {
        return Err(format!(
            "{program} is missing, so the update cannot be installed"
        ));
    }
    let out = Command::new(PKEXEC)
        .arg(program)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("pkexec: {e}"))?;
    admin_result(
        out.status.code(),
        &String::from_utf8_lossy(&out.stderr),
        program,
    )
}

/// What pkexec's exit `code` means (126: the password prompt was
/// dismissed, 127: not authorised; else the program's own).
fn admin_result(code: Option<i32>, stderr: &str, program: &str) -> Result<(), String> {
    let name = Path::new(program)
        .file_name()
        .map_or(program.into(), |n| n.to_string_lossy());
    match code {
        Some(0) => Ok(()),
        Some(126) => Err("the password prompt was closed; nothing was changed".into()),
        Some(127) => {
            Err("OpnTerm was not allowed to install the update; nothing was changed".into())
        }
        _ => {
            let last = stderr
                .lines()
                .map(str::trim)
                .rfind(|l| !l.is_empty())
                .unwrap_or("it failed");
            Err(format!("{name}: {last}"))
        }
    }
}

/// Windows: moves the verified installer out of the staging folder (which
/// goes when `apply` returns) and starts a hidden PowerShell that waits for
/// this process to exit, runs the installer silently, removes it and starts
/// `exe` again. The installer is per user, so nothing asks for a password.
fn install_after_exit(setup: &Path, staging: &Path, exe: &Path) -> Result<(), String> {
    let pending = staging
        .parent()
        .ok_or("no folder for the installer")?
        .join("OpnTerm-setup-pending.exe");
    std::fs::rename(setup, &pending).map_err(|e| e.to_string())?;
    let script = windows_install_script(std::process::id(), &pending, exe);
    Command::new("powershell.exe")
        .args([
            "-NoProfile",
            "-NonInteractive",
            "-WindowStyle",
            "Hidden",
            "-Command",
            &script,
        ])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("could not start the installer: {e}"))
}

/// The PowerShell [`install_after_exit`] runs. Paths are single-quoted
/// (a `'` in them doubled), so nothing in them is interpreted.
fn windows_install_script(pid: u32, setup: &Path, exe: &Path) -> String {
    let q = |p: &Path| format!("'{}'", p.display().to_string().replace('\'', "''"));
    format!(
        "Wait-Process -Id {pid} -ErrorAction SilentlyContinue; \
         Start-Process -Wait -FilePath {setup} -ArgumentList \
         '/VERYSILENT','/SUPPRESSMSGBOXES','/NORESTART','/NOCANCEL'; \
         Remove-Item -LiteralPath {setup} -ErrorAction SilentlyContinue; \
         Start-Process -FilePath {exe}",
        setup = q(setup),
        exe = q(exe),
    )
}

/// Starts `app` (the macOS bundle or the Linux binary) once this process
/// has exited: a detached shell waits for our PID to disappear first. On
/// Windows the installer's helper ([`install_after_exit`]) does it.
pub fn restart_after_exit(app: &Path) -> Result<(), String> {
    if cfg!(windows) {
        return Ok(());
    }
    let script = if cfg!(target_os = "macos") {
        r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; open "$2""#
    } else {
        r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; exec "$2""#
    };
    let mut cmd = Command::new("/bin/sh");
    cmd.arg("-c")
        .arg(script)
        .arg("opnterm-restart")
        .arg(std::process::id().to_string())
        .arg(app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    // Its own process group, so closing the terminal OpnTerm was started
    // from does not take the restart with it.
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        cmd.process_group(0);
    }
    cmd.spawn()
        .map(|_| ())
        .map_err(|e| format!("could not restart OpnTerm: {e}"))
}

/// This process's staging folder name.
fn staging_name() -> String {
    format!("{STAGING_PREFIX}{}", std::process::id())
}

/// A private folder for an update, removed when dropped (with whatever an
/// update left in it, including the old app after a successful swap).
struct Staging(PathBuf);

impl Staging {
    /// Next to the app on macOS (same volume, so the swap is a rename) and
    /// next to a hand-installed binary whose folder is writable; else in
    /// OpnTerm's data folder (a package manager or `install` copies from
    /// there).
    fn for_target(target: &Target) -> Result<Staging, String> {
        let parent = target
            .path
            .parent()
            .ok_or_else(|| "the app has no parent folder".to_string())?;
        match target.kind {
            InstallKind::MacApp => Staging::create_in(parent),
            InstallKind::Tarball => {
                Staging::create_in(parent).or_else(|_| Staging::create_in(&private_updates_dir()?))
            }
            _ => Staging::create_in(&private_updates_dir()?),
        }
    }

    fn create_in(parent: &Path) -> Result<Staging, String> {
        // Leftovers of an update that was interrupted.
        if let Ok(entries) = std::fs::read_dir(parent) {
            for e in entries.flatten() {
                if e.file_name().to_string_lossy().starts_with(STAGING_PREFIX) {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
        let dir = parent.join(staging_name());
        std::fs::create_dir(&dir).map_err(|e| {
            if e.kind() == std::io::ErrorKind::PermissionDenied {
                format!(
                    "OpnTerm cannot write to {}. Download the update from the release page instead",
                    parent.display()
                )
            } else {
                e.to_string()
            }
        })?;
        Ok(Staging(dir))
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for Staging {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// `<data dir>/updates`, private to the user.
fn private_updates_dir() -> Result<PathBuf, String> {
    let dir = opnterm_state::data_dir()
        .ok_or_else(|| "OpnTerm has no data folder to download the update to".to_string())?
        .join("updates");
    opnterm_state::ensure_private_dir(&dir).map_err(|e| e.to_string())?;
    Ok(dir)
}

/// A mounted dmg, detached when dropped.
struct Mount(PathBuf);

impl Mount {
    fn attach(dmg: &Path, at: &Path) -> Result<Mount, String> {
        run(
            "hdiutil",
            &[
                "attach".as_ref(),
                "-nobrowse".as_ref(),
                "-readonly".as_ref(),
                "-noautoopen".as_ref(),
                "-quiet".as_ref(),
                "-mountpoint".as_ref(),
                at.as_os_str(),
                dmg.as_os_str(),
            ],
        )
        .map_err(|e| format!("could not open the installer ({e})"))?;
        Ok(Mount(at.to_path_buf()))
    }
}

impl Drop for Mount {
    fn drop(&mut self) {
        let _ = Command::new("hdiutil")
            .args(["detach".as_ref(), "-force".as_ref(), self.0.as_os_str()])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
}

fn run(cmd: &str, args: &[&std::ffi::OsStr]) -> Result<(), String> {
    output(cmd, args).map(|_| ())
}

/// Runs `cmd`, returning its stdout, or its stderr as the error.
fn output(cmd: &str, args: &[&std::ffi::OsStr]) -> Result<String, String> {
    let out = Command::new(cmd)
        .args(args)
        .stdin(Stdio::null())
        .output()
        .map_err(|e| format!("{cmd}: {e}"))?;
    if out.status.success() {
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    } else {
        let err = String::from_utf8_lossy(&out.stderr);
        Err(format!("{cmd}: {}", err.trim()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_install_script_quotes_paths() {
        let s = windows_install_script(
            42,
            Path::new(r"C:\Users\o'neil\AppData\setup.exe"),
            Path::new(r"C:\Programs\OpnTerm\OpnTerm.exe"),
        );
        assert!(s.starts_with("Wait-Process -Id 42 "));
        assert!(s.contains(r"'C:\Users\o''neil\AppData\setup.exe'"));
        assert!(s.contains("'/VERYSILENT'"));
        assert!(s.ends_with(r"Start-Process -FilePath 'C:\Programs\OpnTerm\OpnTerm.exe'"));
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("opnterm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn mac_target(bundle: &Path) -> Target {
        Target {
            kind: InstallKind::MacApp,
            path: bundle.to_path_buf(),
        }
    }

    #[test]
    fn staging_is_created_and_removed() {
        let tmp = temp("staging-test");
        let bundle = tmp.join("OpnTerm.app");
        std::fs::create_dir_all(&bundle).unwrap();
        // A leftover from an interrupted update is cleaned up.
        let stale = tmp.join(format!("{STAGING_PREFIX}1"));
        std::fs::create_dir_all(&stale).unwrap();
        let path = {
            let s = Staging::for_target(&mac_target(&bundle)).unwrap();
            assert!(s.path().is_dir());
            assert_eq!(s.path().parent(), Some(tmp.as_path()));
            assert!(!stale.exists());
            std::fs::write(s.path().join("f"), b"x").unwrap();
            s.path().to_path_buf()
        };
        assert!(!path.exists());
        assert!(bundle.is_dir());
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    /// Installs the real v0.1.1 release over a stand-in app in a temporary
    /// folder: download, checksum, mount, copy, version and signature
    /// checks, swap. macOS only and needs the network, so it is ignored by
    /// default; CI runs it in the macOS job.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn installs_a_real_release() {
        let base = "https://github.com/Stevy2191/OpnTerm/releases/download/v0.1.1";
        let file = |name: &str| ReleaseFile {
            name: name.into(),
            url: format!("{base}/{name}"),
        };
        let info = UpdateInfo {
            version: "v0.1.1".into(),
            dmg: Some(file("OpnTerm_0.1.1_aarch64.dmg")),
            checksums: Some(file("SHA256SUMS")),
            ..UpdateInfo::default()
        };
        let tmp = temp("install-test");
        let bundle = tmp.join("OpnTerm.app");
        std::fs::create_dir_all(bundle.join("Contents")).unwrap();
        std::fs::write(bundle.join("Contents/old-marker"), b"old").unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (tx, rx) = async_channel::unbounded();
        // v0.1.1 predates signed checksums; the rest of the path is real.
        let prepared = rt
            .block_on(prepare_checked(
                info,
                mac_target(&bundle),
                tx,
                SigCheck::SkipForUnsignedTestRelease,
            ))
            .unwrap();
        assert!(prepared.applies_on_quit());
        // Nothing changes before it is applied.
        assert!(bundle.join("Contents/old-marker").exists());
        let installed = apply(prepared, false).unwrap();
        assert_eq!(installed, bundle);
        let plist = std::fs::read_to_string(bundle.join("Contents/Info.plist")).unwrap();
        assert!(plist.contains("<string>0.1.1</string>"));
        assert!(!bundle.join("Contents/old-marker").exists());
        // Progress was reported, and the staging folder is gone.
        assert!(!rx.is_empty());
        let leftovers: Vec<_> = std::fs::read_dir(&tmp)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with(STAGING_PREFIX))
            .collect();
        assert!(leftovers.is_empty());
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    /// A checksum that does not match leaves the old app untouched.
    #[cfg(target_os = "macos")]
    #[test]
    #[ignore]
    fn wrong_checksum_changes_nothing() {
        let base = "https://github.com/Stevy2191/OpnTerm/releases/download";
        let info = UpdateInfo {
            version: "v0.1.1".into(),
            // v0.1.0's checksum file does not list the v0.1.1 dmg.
            dmg: Some(ReleaseFile {
                name: "OpnTerm_0.1.1_aarch64.dmg".into(),
                url: format!("{base}/v0.1.1/OpnTerm_0.1.1_aarch64.dmg"),
            }),
            checksums: Some(ReleaseFile {
                name: "SHA256SUMS".into(),
                url: format!("{base}/v0.1.0/SHA256SUMS"),
            }),
            ..UpdateInfo::default()
        };
        let tmp = temp("install-bad");
        let bundle = tmp.join("OpnTerm.app");
        std::fs::create_dir_all(&bundle).unwrap();
        std::fs::write(bundle.join("old-marker"), b"old").unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (tx, _rx) = async_channel::unbounded();
        let err = rt
            .block_on(prepare_checked(
                info,
                mac_target(&bundle),
                tx,
                SigCheck::SkipForUnsignedTestRelease,
            ))
            .err()
            .unwrap();
        assert!(err.contains("does not list"), "{err}");
        assert!(bundle.join("old-marker").exists());
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    /// The app refuses a release without a signed checksum file before it
    /// downloads or writes anything (no network needed), whatever the kind
    /// of install.
    #[test]
    fn unsigned_release_is_refused() {
        let file = |name: &str| {
            Some(ReleaseFile {
                name: name.into(),
                url: "https://example.invalid/never-fetched".into(),
            })
        };
        let info = UpdateInfo {
            version: "v9.9.9".into(),
            dmg: file("OpnTerm_9.9.9_aarch64.dmg"),
            deb: file("opnterm_9.9.9_amd64.deb"),
            tarball: file("opnterm-9.9.9-x86_64-linux.tar.gz"),
            checksums: file("SHA256SUMS"),
            ..UpdateInfo::default()
        };
        let tmp = temp("unsigned");
        let bundle = tmp.join("OpnTerm.app");
        std::fs::create_dir_all(&bundle).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        for kind in [InstallKind::MacApp, InstallKind::Deb, InstallKind::Tarball] {
            let (tx, rx) = async_channel::unbounded();
            let target = Target {
                kind,
                path: bundle.clone(),
            };
            let err = rt
                .block_on(prepare(info.clone(), target, tx))
                .err()
                .unwrap();
            assert!(err.contains("not signed"), "{kind:?}: {err}");
            assert!(rx.is_empty());
        }
        // No staging folder was made next to the app.
        let entries: Vec<_> = std::fs::read_dir(&tmp).unwrap().flatten().collect();
        assert_eq!(entries.len(), 1);
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    /// A release without the file for this kind of install is refused too.
    #[test]
    fn missing_package_is_refused() {
        let info = UpdateInfo {
            version: "v9.9.9".into(),
            ..UpdateInfo::default()
        };
        let target = Target {
            kind: InstallKind::Rpm,
            path: PathBuf::from("/nonexistent/opnterm"),
        };
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (tx, _rx) = async_channel::unbounded();
        let err = rt.block_on(prepare(info, target, tx)).err().unwrap();
        assert!(err.contains("no installer"), "{err}");
    }

    /// A tarball shaped like the release's (files under usr/, made by
    /// build-packages.sh).
    #[cfg(target_os = "linux")]
    fn fake_release_tarball(dir: &Path) -> PathBuf {
        let tree = dir.join("tree");
        std::fs::create_dir_all(tree.join("usr/bin")).unwrap();
        std::fs::create_dir_all(tree.join("usr/share/applications")).unwrap();
        std::fs::write(tree.join("usr/bin/opnterm"), b"#!/bin/sh\necho new\n").unwrap();
        std::fs::write(
            tree.join("usr/share/applications/opnterm.desktop"),
            b"[Desktop Entry]\n",
        )
        .unwrap();
        let tarball = dir.join("opnterm-9.9.9-x86_64-linux.tar.gz");
        run(
            "tar",
            &[
                "-C".as_ref(),
                tree.as_os_str(),
                "-czf".as_ref(),
                tarball.as_os_str(),
                "usr".as_ref(),
            ],
        )
        .unwrap();
        tarball
    }

    /// The hand-installed binary is replaced by a rename when its folder is
    /// writable, with no administrator prompt.
    #[cfg(target_os = "linux")]
    #[test]
    fn tarball_install_replaces_the_binary() {
        let tmp = temp("tarball-update");
        let tarball = fake_release_tarball(&tmp);
        let bin_dir = tmp.join("bin");
        std::fs::create_dir_all(&bin_dir).unwrap();
        let exe = bin_dir.join("opnterm");
        std::fs::write(&exe, b"old").unwrap();
        let target = Target {
            kind: InstallKind::Tarball,
            path: exe.clone(),
        };
        let staging = Staging::for_target(&target).unwrap();
        assert_eq!(staging.path().parent(), Some(bin_dir.as_path()));
        let staged = binary_from_tarball(&tarball, staging.path()).unwrap();
        let restart = apply(
            Prepared {
                target,
                staging,
                staged,
            },
            false,
        )
        .unwrap();
        assert_eq!(restart, exe);
        assert_eq!(std::fs::read(&exe).unwrap(), b"#!/bin/sh\necho new\n");
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(
            std::fs::metadata(&exe).unwrap().permissions().mode() & 0o777,
            0o755
        );
        // Only the binary is left in its folder.
        let names: Vec<_> = std::fs::read_dir(&bin_dir)
            .unwrap()
            .flatten()
            .map(|e| e.file_name())
            .collect();
        assert_eq!(names, vec![std::ffi::OsString::from("opnterm")]);
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    /// The opnterm-bin package made from the tarball has the files under
    /// /usr owned by root, a .PKGINFO first and an .MTREE. Needs bsdtar
    /// (always there on Arch; skipped where it is missing).
    #[cfg(target_os = "linux")]
    #[test]
    fn aur_package_is_made_from_the_tarball() {
        if Command::new("bsdtar").arg("--version").output().is_err() {
            eprintln!("bsdtar is not installed; skipped");
            return;
        }
        let tmp = temp("aur-package");
        let tarball = fake_release_tarball(&tmp);
        let staging = tmp.join("staging");
        std::fs::create_dir_all(&staging).unwrap();
        let pkg = make_aur_package(&tarball, &staging, "v9.9.9").unwrap();
        assert!(pkg.ends_with("opnterm-bin-9.9.9-1-x86_64.pkg.tar"));
        let listing = output("bsdtar", &["-tvf".as_ref(), pkg.as_os_str()]).unwrap();
        let lines: Vec<&str> = listing.lines().collect();
        assert!(lines[0].ends_with(".PKGINFO"), "{listing}");
        assert!(listing.contains(".MTREE"), "{listing}");
        assert!(listing.contains("usr/bin/opnterm"), "{listing}");
        assert!(
            lines
                .iter()
                .all(|l| l.contains("root") && l.contains("root")),
            "{listing}"
        );
        let info = output(
            "bsdtar",
            &["-xOf".as_ref(), pkg.as_os_str(), ".PKGINFO".as_ref()],
        )
        .unwrap();
        assert!(info.contains("pkgname = opnterm-bin\n"), "{info}");
        assert!(info.contains("pkgver = 9.9.9-1\n"), "{info}");
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    /// Downloads the latest real release for a hand-installed binary,
    /// checking its signed checksums with the built-in release key, then
    /// makes the AUR package from its tarball (left in
    /// `$OPNTERM_TEST_PKG_OUT` when set, to try with pacman). Needs the
    /// network and bsdtar, so it is ignored by default.
    #[cfg(target_os = "linux")]
    #[test]
    #[ignore]
    fn prepares_the_latest_linux_release() {
        let rt = tokio::runtime::Runtime::new().unwrap();
        let info = match rt.block_on(crate::update::fetch_latest()) {
            Ok(info) => info,
            // GitHub limits API calls without a token per address, and CI
            // runners share theirs: that says nothing about OpnTerm.
            Err(e) if e.contains("403") || e.contains("429") => {
                eprintln!("skipped: GitHub refused the release lookup ({e})");
                return;
            }
            Err(e) => panic!("{e}"),
        };
        let tmp = temp("latest-linux");
        let exe = tmp.join("opnterm");
        std::fs::write(&exe, b"old").unwrap();
        let target = Target {
            kind: InstallKind::Tarball,
            path: exe.clone(),
        };
        let (tx, rx) = async_channel::unbounded();
        let prepared = rt.block_on(prepare(info.clone(), target, tx)).unwrap();
        assert!(!rx.is_empty());
        assert!(!prepared.applies_on_quit());
        let elf = std::fs::read(&prepared.staged).unwrap();
        assert_eq!(&elf[..4], b"\x7fELF");
        let tarball = prepared
            .staging
            .path()
            .join(&info.tarball.as_ref().unwrap().name);
        let out = std::env::var_os("OPNTERM_TEST_PKG_OUT").map_or(tmp.join("out"), PathBuf::from);
        std::fs::create_dir_all(&out).unwrap();
        let pkg = make_aur_package(&tarball, &out, &info.version).unwrap();
        assert!(pkg.is_file());
        // Not applied: the old file is still there.
        drop(prepared);
        assert_eq!(std::fs::read(&exe).unwrap(), b"old");
    }

    #[test]
    fn going_back_tells_the_package_manager() {
        for (kind, back) in [
            (InstallKind::Deb, "--allow-downgrades"),
            (InstallKind::Rpm, "downgrade"),
        ] {
            assert!(package_command(kind, true).1.contains(&back));
            assert!(!package_command(kind, false).1.contains(&back));
        }
        let pacman = package_command(InstallKind::Pacman, true);
        assert_eq!(pacman, package_command(InstallKind::AurBin, false));
    }

    #[test]
    fn pkexec_exit_codes() {
        assert_eq!(admin_result(Some(0), "", "/usr/bin/pacman"), Ok(()));
        let e = admin_result(Some(126), "", "/usr/bin/pacman").unwrap_err();
        assert!(e.contains("password prompt was closed"), "{e}");
        let e = admin_result(Some(127), "", "/usr/bin/pacman").unwrap_err();
        assert!(e.contains("not allowed"), "{e}");
        let e = admin_result(
            Some(1),
            "error: failed to commit transaction\nerror: disk full\n\n",
            "/usr/bin/pacman",
        )
        .unwrap_err();
        assert_eq!(e, "pacman: error: disk full");
        assert_eq!(
            admin_result(None, "", "/usr/bin/dnf").unwrap_err(),
            "dnf: it failed"
        );
    }

    #[test]
    #[cfg(unix)]
    fn command_errors_carry_stderr() {
        let e = output("sh", &["-c".as_ref(), "echo boom >&2; exit 3".as_ref()]).unwrap_err();
        assert_eq!(e, "sh: boom");
        assert_eq!(
            output("sh", &["-c".as_ref(), "echo ok".as_ref()]).unwrap(),
            "ok\n"
        );
    }
}
