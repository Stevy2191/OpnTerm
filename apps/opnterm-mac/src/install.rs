// SPDX-License-Identifier: GPL-3.0-or-later
//! "Update now": checks the release's signed `SHA256SUMS` (minisign, with
//! the release key built into the app), downloads the release dmg, checks it
//! against those checksums, copies the new app next to the running one and
//! swaps the two, then restarts OpnTerm once this process has quit.
//!
//! The old app is only moved aside after the new one is fully copied and
//! verified, and is moved back if the swap fails, so a failed update never
//! leaves the user without a working app. Everything happens in a hidden
//! staging folder next to the app (same volume, so the swap is a rename).

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use opnterm_state::{ReleaseFile, UpdateInfo, app_bundle_of, checksum_for, verify_checksums};
use sha2::{Digest, Sha256};

use crate::update::user_agent;

/// Staging folders start with this, next to the app.
const STAGING_PREFIX: &str = ".opnterm-update-";

/// Progress reported to the banner.
#[derive(Clone, Copy, Debug)]
pub enum Progress {
    Downloading(Option<f32>),
    Installing,
}

/// The app bundle this process runs from, or why updating in place is not
/// possible.
pub fn current_bundle() -> Result<PathBuf, String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let exe = exe.canonicalize().unwrap_or(exe);
    app_bundle_of(&exe).ok_or_else(|| "updating works only from the installed app".to_string())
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

/// Downloads, verifies and installs `info`, replacing the app at `bundle`
/// (the running one, from [`current_bundle`]). Returns the path of the
/// installed app to restart.
pub async fn download_and_install(
    info: UpdateInfo,
    bundle: PathBuf,
    progress: async_channel::Sender<Progress>,
) -> Result<PathBuf, String> {
    install_checked(info, bundle, progress, SigCheck::Release).await
}

async fn install_checked(
    info: UpdateInfo,
    bundle: PathBuf,
    progress: async_channel::Sender<Progress>,
    sig_check: SigCheck,
) -> Result<PathBuf, String> {
    let (Some(dmg), Some(sums)) = (info.dmg.clone(), info.checksums.clone()) else {
        return Err("this release has no installer".into());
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
    let staging = Staging::create(&bundle)?;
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
    let expected = checksum_for(&sums_text, &dmg.name)
        .ok_or_else(|| format!("{} does not list {}", sums.name, dmg.name))?;
    let dmg_path = staging.path().join(&dmg.name);
    let actual = download(&client, &dmg, &dmg_path, &progress).await?;
    if actual != expected {
        return Err("the download is damaged (checksum mismatch); nothing was changed".into());
    }

    let _ = progress.send(Progress::Installing).await;
    let version = info.version.trim_start_matches('v').to_string();
    tokio::task::spawn_blocking(move || install_from_dmg(&dmg_path, &staging, &bundle, &version))
        .await
        .map_err(|e| e.to_string())?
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
        // Dropped updates are fine: the banner shows the latest one it gets.
        let _ = progress.try_send(Progress::Downloading(frac));
    }
    out.sync_all().map_err(|e| err(&e))?;
    Ok(format!("{:x}", hasher.finalize()))
}

/// Mounts the dmg, copies and checks the new app, and swaps it in.
fn install_from_dmg(
    dmg: &Path,
    staging: &Staging,
    bundle: &Path,
    version: &str,
) -> Result<PathBuf, String> {
    let mount = staging.path().join("mnt");
    std::fs::create_dir(&mount).map_err(|e| e.to_string())?;
    let new_app = staging.path().join("OpnTerm.app");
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

    // Swap: old app aside, new app in, old app back if that fails.
    let old_app = staging.path().join("OpnTerm-old.app");
    std::fs::rename(bundle, &old_app)
        .map_err(|e| format!("could not move the current app aside: {e}"))?;
    if let Err(e) = std::fs::rename(&new_app, bundle) {
        let _ = std::fs::rename(&old_app, bundle);
        return Err(format!("could not put the new app in place: {e}"));
    }
    Ok(bundle.to_path_buf())
}

/// Starts `app` once this process has exited (a detached shell waits for
/// our PID to disappear, then runs `open`).
pub fn restart_after_exit(app: &Path) -> Result<(), String> {
    Command::new("/bin/sh")
        .arg("-c")
        .arg(r#"while kill -0 "$1" 2>/dev/null; do sleep 0.2; done; open "$2""#)
        .arg("opnterm-restart")
        .arg(std::process::id().to_string())
        .arg(app)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| format!("could not restart OpnTerm: {e}"))
}

/// A hidden folder next to the app, removed when dropped (with whatever an
/// update left in it, including the old app after a successful swap).
struct Staging(PathBuf);

impl Staging {
    fn create(bundle: &Path) -> Result<Staging, String> {
        let parent = bundle
            .parent()
            .ok_or_else(|| "the app has no parent folder".to_string())?;
        // Leftovers of an update that was interrupted.
        if let Ok(entries) = std::fs::read_dir(parent) {
            for e in entries.flatten() {
                if e.file_name().to_string_lossy().starts_with(STAGING_PREFIX) {
                    let _ = std::fs::remove_dir_all(e.path());
                }
            }
        }
        let dir = parent.join(format!("{STAGING_PREFIX}{}", std::process::id()));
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
    fn staging_is_created_and_removed() {
        let tmp = std::env::temp_dir().join(format!("opnterm-staging-test-{}", std::process::id()));
        let bundle = tmp.join("OpnTerm.app");
        std::fs::create_dir_all(&bundle).unwrap();
        // A leftover from an interrupted update is cleaned up.
        let stale = tmp.join(format!("{STAGING_PREFIX}1"));
        std::fs::create_dir_all(&stale).unwrap();
        let path = {
            let s = Staging::create(&bundle).unwrap();
            assert!(s.path().is_dir());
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
            url: String::new(),
            notes: String::new(),
            dmg: Some(file("OpnTerm_0.1.1_aarch64.dmg")),
            apk: None,
            checksums: Some(file("SHA256SUMS")),
            checksums_sig: None,
        };
        let tmp = std::env::temp_dir().join(format!("opnterm-install-test-{}", std::process::id()));
        let bundle = tmp.join("OpnTerm.app");
        std::fs::create_dir_all(bundle.join("Contents")).unwrap();
        std::fs::write(bundle.join("Contents/old-marker"), b"old").unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (tx, rx) = async_channel::unbounded();
        // v0.1.1 predates signed checksums; the rest of the path is real.
        let installed = rt
            .block_on(install_checked(
                info,
                bundle.clone(),
                tx,
                SigCheck::SkipForUnsignedTestRelease,
            ))
            .unwrap();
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
            url: String::new(),
            notes: String::new(),
            // v0.1.0's checksum file does not list the v0.1.1 dmg.
            dmg: Some(ReleaseFile {
                name: "OpnTerm_0.1.1_aarch64.dmg".into(),
                url: format!("{base}/v0.1.1/OpnTerm_0.1.1_aarch64.dmg"),
            }),
            apk: None,
            checksums: Some(ReleaseFile {
                name: "SHA256SUMS".into(),
                url: format!("{base}/v0.1.0/SHA256SUMS"),
            }),
            checksums_sig: None,
        };
        let tmp = std::env::temp_dir().join(format!("opnterm-install-bad-{}", std::process::id()));
        let bundle = tmp.join("OpnTerm.app");
        std::fs::create_dir_all(&bundle).unwrap();
        std::fs::write(bundle.join("old-marker"), b"old").unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (tx, _rx) = async_channel::unbounded();
        let err = rt
            .block_on(install_checked(
                info,
                bundle.clone(),
                tx,
                SigCheck::SkipForUnsignedTestRelease,
            ))
            .unwrap_err();
        assert!(err.contains("does not list"), "{err}");
        assert!(bundle.join("old-marker").exists());
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    /// The app refuses a release without a signed checksum file before it
    /// downloads or writes anything (no network needed).
    #[test]
    fn unsigned_release_is_refused() {
        let file = |name: &str| ReleaseFile {
            name: name.into(),
            url: "https://example.invalid/never-fetched".into(),
        };
        let info = UpdateInfo {
            version: "v9.9.9".into(),
            url: String::new(),
            notes: String::new(),
            dmg: Some(file("OpnTerm_9.9.9_aarch64.dmg")),
            apk: None,
            checksums: Some(file("SHA256SUMS")),
            checksums_sig: None,
        };
        let tmp = std::env::temp_dir().join(format!("opnterm-unsigned-{}", std::process::id()));
        let bundle = tmp.join("OpnTerm.app");
        std::fs::create_dir_all(&bundle).unwrap();
        let rt = tokio::runtime::Runtime::new().unwrap();
        let (tx, rx) = async_channel::unbounded();
        let err = rt
            .block_on(download_and_install(info, bundle.clone(), tx))
            .unwrap_err();
        assert!(err.contains("not signed"), "{err}");
        assert!(rx.is_empty());
        // No staging folder was made next to the app.
        let entries: Vec<_> = std::fs::read_dir(&tmp).unwrap().flatten().collect();
        assert_eq!(entries.len(), 1);
        std::fs::remove_dir_all(&tmp).unwrap();
    }

    #[test]
    fn command_errors_carry_stderr() {
        let e = output("sh", &["-c".as_ref(), "echo boom >&2; exit 3".as_ref()]).unwrap_err();
        assert_eq!(e, "sh: boom");
        assert_eq!(
            output("sh", &["-c".as_ref(), "echo ok".as_ref()]).unwrap(),
            "ok\n"
        );
    }
}
