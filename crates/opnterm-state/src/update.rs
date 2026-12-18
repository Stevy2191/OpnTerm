// SPDX-License-Identifier: GPL-3.0-or-later
//! The update check (is there a newer release?) and the pure parts of
//! installing one: which release files to fetch, the checksum to expect,
//! where the running app bundle lives, and what the banner says.
use semver::Version;
use serde::Deserialize;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// The checksum file every release carries next to the dmg.
pub const CHECKSUMS_FILE: &str = "SHA256SUMS";

/// The minisign signature of [`CHECKSUMS_FILE`], made by the release
/// workflow with the release signing key.
pub const CHECKSUMS_SIG_FILE: &str = "SHA256SUMS.minisig";

/// The public half of the release signing key (minisign format). An update
/// is installed only if its `SHA256SUMS` carries a valid signature from it,
/// so a release published by anyone without the secret key (a stolen
/// GitHub token, for example) cannot reach users through "Update now".
pub const RELEASE_PUBLIC_KEY: &str = include_str!("../../../packaging/release-signing.pub");

/// The trusted (signed) comment the release workflow puts on the signature
/// of release `tag`. Checking it ties the signature to that release, so an
/// older release's signed checksums cannot be served as a newer one.
pub fn release_trusted_comment(tag: &str) -> String {
    format!("opnterm-release v{}", tag.trim_start_matches('v'))
}

/// Checks that `sums` (a `SHA256SUMS` file) is signed by the release key for
/// release `tag`. `sig` is the text of `SHA256SUMS.minisig`.
pub fn verify_checksums(sums: &[u8], sig: &str, tag: &str) -> Result<(), String> {
    verify_checksums_with(RELEASE_PUBLIC_KEY, sums, sig, tag)
}

/// [`verify_checksums`] with another public key (for tests).
pub fn verify_checksums_with(
    public_key: &str,
    sums: &[u8],
    sig: &str,
    tag: &str,
) -> Result<(), String> {
    const NOT_SIGNED: &str = "the release is not signed with OpnTerm's release key";
    let key = minisign_verify::PublicKey::decode(public_key.trim())
        .map_err(|e| format!("the built-in release key is unreadable: {e}"))?;
    let sig = minisign_verify::Signature::decode(sig.trim()).map_err(|_| NOT_SIGNED.to_string())?;
    // Legacy (non-prehashed) signatures are refused: rsign and minisign
    // always prehash.
    key.verify(sums, &sig, false)
        .map_err(|_| NOT_SIGNED.to_string())?;
    // `verify` covers the trusted comment, so it can be relied on now.
    if sig.trusted_comment() != release_trusted_comment(tag) {
        return Err(format!(
            "the signature is for another release (\u{201c}{}\u{201d})",
            sig.trusted_comment()
        ));
    }
    Ok(())
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UpdateInfo {
    pub version: String,
    pub url: String,
    pub notes: String,
    /// The release's Apple Silicon dmg, when it has one.
    pub dmg: Option<ReleaseFile>,
    /// The release's Android app (`OpnTerm-<version>.apk`), when it has one.
    pub apk: Option<ReleaseFile>,
    /// The Debian/Ubuntu package (`opnterm_<version>_amd64.deb`).
    pub deb: Option<ReleaseFile>,
    /// The Fedora package (`opnterm-<version>-1.x86_64.rpm`).
    pub rpm: Option<ReleaseFile>,
    /// The Arch package (`opnterm-<version>-1-x86_64.pkg.tar.zst`).
    pub arch_pkg: Option<ReleaseFile>,
    /// The files under /usr (`opnterm-<version>-x86_64-linux.tar.gz`),
    /// which the AUR `opnterm-bin` package is made from.
    pub tarball: Option<ReleaseFile>,
    /// The Windows installer (`OpnTerm-<version>-x64-setup.exe`).
    pub windows_setup: Option<ReleaseFile>,
    /// The release's `SHA256SUMS`, when it has one.
    pub checksums: Option<ReleaseFile>,
    /// The signature of `SHA256SUMS`, when the release has one.
    pub checksums_sig: Option<ReleaseFile>,
}

impl UpdateInfo {
    /// The release file "Update now" installs for `kind`.
    pub fn package_for(&self, kind: InstallKind) -> Option<&ReleaseFile> {
        match kind {
            InstallKind::MacApp => self.dmg.as_ref(),
            InstallKind::Deb => self.deb.as_ref(),
            InstallKind::Rpm => self.rpm.as_ref(),
            InstallKind::Pacman => self.arch_pkg.as_ref(),
            InstallKind::AurBin | InstallKind::Tarball => self.tarball.as_ref(),
            InstallKind::WindowsSetup => self.windows_setup.as_ref(),
        }
    }

    /// Whether "Update now" can install this release on a copy installed as
    /// `kind` (it has that file, a checksum file and its signature);
    /// otherwise only "View release" is offered.
    pub fn installable(&self, kind: InstallKind) -> bool {
        self.package_for(kind).is_some() && self.checksums.is_some() && self.checksums_sig.is_some()
    }
}

/// How the running copy of OpnTerm was installed, which decides the file
/// "Update now" downloads and how it puts it in place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InstallKind {
    /// `OpnTerm.app` from the dmg (macOS).
    MacApp,
    /// The `opnterm` .deb, installed again with apt.
    Deb,
    /// The `opnterm` .rpm, installed again with dnf.
    Rpm,
    /// The `opnterm` Arch package, installed again with pacman.
    Pacman,
    /// The AUR `opnterm-bin` package: a new `opnterm-bin` package is made
    /// from the release tarball and installed with pacman, so the AUR
    /// helper sees the new version.
    AurBin,
    /// The binary from the tarball, put somewhere by hand and owned by no
    /// package: only the binary is replaced.
    Tarball,
    /// Installed per user by the Windows installer: the new installer runs
    /// silently once OpnTerm has quit.
    WindowsSetup,
}

/// The package manager that was asked who owns the running binary.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PackageTool {
    Dpkg,
    Rpm,
    Pacman,
}

/// The package that owns a file, from the output of `dpkg -S <file>`,
/// `rpm -qf --qf '%{NAME}\n' <file>` or `pacman -Qqo <file>` (each run only
/// when it succeeded).
pub fn package_owner(tool: PackageTool, output: &str) -> Option<String> {
    let line = output.lines().map(str::trim).find(|l| !l.is_empty())?;
    let name = match tool {
        // "opnterm: /usr/bin/opnterm", or "opnterm:amd64: /usr/bin/opnterm".
        PackageTool::Dpkg => line.split(": ").next()?.split(':').next()?,
        PackageTool::Rpm | PackageTool::Pacman => line,
    };
    let ok = !name.is_empty()
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"+-._@".contains(&b));
    ok.then(|| name.to_string())
}

/// The install kind for a binary that package `owner` installed with
/// `tool`, or why OpnTerm cannot update it itself (another package, from a
/// distribution's own repository for example, that the package manager
/// updates).
pub fn install_kind_for(tool: PackageTool, owner: &str) -> Result<InstallKind, String> {
    match (tool, owner) {
        (PackageTool::Dpkg, "opnterm") => Ok(InstallKind::Deb),
        (PackageTool::Rpm, "opnterm") => Ok(InstallKind::Rpm),
        (PackageTool::Pacman, "opnterm") => Ok(InstallKind::Pacman),
        (PackageTool::Pacman, "opnterm-bin") => Ok(InstallKind::AurBin),
        _ => Err(format!(
            "OpnTerm was installed by the {owner} package; update it with your package manager"
        )),
    }
}

/// Whether `exe` is an installed Linux binary (`opnterm`), not a
/// development build (`opnterm-mac`), which updating in place must not
/// overwrite.
pub fn is_installed_linux_binary(exe: &Path) -> bool {
    exe.file_name().is_some_and(|n| n == "opnterm")
}

/// What the AUR `opnterm-bin` package depends on. Keep in step with
/// `packaging/aur/opnterm-bin/PKGBUILD.in` (a test checks it).
pub const AUR_DEPENDS: &[&str] = &[
    "glibc",
    "gcc-libs",
    "libxcb",
    "libxkbcommon",
    "libxkbcommon-x11",
    "vulkan-icd-loader",
    "wayland",
];

/// The `.PKGINFO` of the `opnterm-bin` package made for release `tag`
/// (installed size `size` bytes, built at Unix time `builddate`).
pub fn aur_pkginfo(tag: &str, size: u64, builddate: u64) -> String {
    // pkgver may not contain '-', as in PKGBUILD.in.
    let ver = tag.trim_start_matches('v').replace('-', "_");
    let mut s = format!(
        "# Generated by OpnTerm's updater from the release tarball\n\
         pkgname = opnterm-bin\n\
         pkgbase = opnterm-bin\n\
         xdata = pkgtype=pkg\n\
         pkgver = {ver}-1\n\
         pkgdesc = Terminal and SSH, Telnet and SFTP connection manager\n\
         url = https://github.com/Stevy2191/OpnTerm\n\
         builddate = {builddate}\n\
         packager = OpnTerm updater\n\
         size = {size}\n\
         arch = x86_64\n\
         license = GPL-3.0-or-later\n\
         provides = opnterm\n\
         conflict = opnterm\n"
    );
    for d in AUR_DEPENDS {
        s.push_str(&format!("depend = {d}\n"));
    }
    s.push_str(
        "optdepend = vulkan-driver: GPU drawing (for example vulkan-radeon, vulkan-intel or nvidia-utils)\n",
    );
    s
}

/// One downloadable file of a release.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReleaseFile {
    pub name: String,
    pub url: String,
}

#[derive(Deserialize)]
struct Release {
    tag_name: String,
    html_url: String,
    body: Option<String>,
    #[serde(default)]
    assets: Vec<Asset>,
}

#[derive(Deserialize)]
struct Asset {
    name: String,
    browser_download_url: String,
}

pub fn parse_latest_release(json: &str) -> Result<UpdateInfo, String> {
    let r: Release = serde_json::from_str(json).map_err(|e| e.to_string())?;
    let file = |a: &Asset| ReleaseFile {
        name: a.name.clone(),
        url: a.browser_download_url.clone(),
    };
    let dmg = r
        .assets
        .iter()
        .find(|a| a.name.starts_with("OpnTerm_") && a.name.ends_with("_aarch64.dmg"))
        .map(file);
    let apk = r
        .assets
        .iter()
        .find(|a| a.name.starts_with("OpnTerm-") && a.name.ends_with(".apk"))
        .map(file);
    let find = |pred: &dyn Fn(&str) -> bool| r.assets.iter().find(|a| pred(&a.name)).map(file);
    let deb = find(&|n| n.starts_with("opnterm_") && n.ends_with("_amd64.deb"));
    let rpm = find(&|n| n.starts_with("opnterm-") && n.ends_with(".x86_64.rpm"));
    let arch_pkg = find(&|n| n.starts_with("opnterm-") && n.ends_with("-x86_64.pkg.tar.zst"));
    let tarball = find(&|n| n.starts_with("opnterm-") && n.ends_with("-x86_64-linux.tar.gz"));
    let windows_setup = find(&|n| n.starts_with("OpnTerm-") && n.ends_with("-x64-setup.exe"));
    let checksums = r.assets.iter().find(|a| a.name == CHECKSUMS_FILE).map(file);
    let checksums_sig = r
        .assets
        .iter()
        .find(|a| a.name == CHECKSUMS_SIG_FILE)
        .map(file);
    Ok(UpdateInfo {
        version: r.tag_name,
        url: r.html_url,
        notes: r.body.unwrap_or_default(),
        dmg,
        apk,
        deb,
        rpm,
        arch_pkg,
        tarball,
        windows_setup,
        checksums,
        checksums_sig,
    })
}

/// The SHA-256 (lowercase hex) that a `SHA256SUMS` file lists for `file`.
/// Lines are `<hex>  <name>` (or `<hex> *<name>`, binary mode).
pub fn checksum_for(sums: &str, file: &str) -> Option<String> {
    sums.lines().find_map(|line| {
        let (hash, name) = line.trim().split_once(char::is_whitespace)?;
        let name = name.trim_start().trim_start_matches('*');
        let ok = name == file && hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit());
        ok.then(|| hash.to_ascii_lowercase())
    })
}

/// The `.app` bundle the running executable is in
/// (`OpnTerm.app/Contents/MacOS/opnterm-mac`), or `None` when it is not in
/// one (a development build), where updating in place is not possible.
pub fn app_bundle_of(exe: &Path) -> Option<PathBuf> {
    let macos = exe.parent()?;
    let contents = macos.parent()?;
    let bundle = contents.parent()?;
    let is_app = bundle.extension().is_some_and(|e| e == "app");
    (macos.file_name()? == "MacOS" && contents.file_name()? == "Contents" && is_app)
        .then(|| bundle.to_path_buf())
}

/// Where an update stands, for the banner.
#[derive(Clone, Debug, PartialEq)]
pub enum UpdatePhase {
    /// A newer release exists; nothing started.
    Available,
    /// Downloading, with the fraction done when the size is known.
    Downloading(Option<f32>),
    /// Downloaded and verified, waiting to be installed: when OpnTerm
    /// quits (`on_quit`, macOS) or when "Install now" is clicked (Linux,
    /// which asks for the administrator password).
    Ready { on_quit: bool },
    /// Checking the download and replacing the app.
    Installing,
    /// Installed; OpnTerm restarts.
    Restarting,
    /// It failed; the text says why. "View release" stays as a fallback.
    Failed(String),
}

/// The banner's message for `version` (a tag such as `v0.1.2`) in `phase`.
pub fn banner_text(version: &str, phase: &UpdatePhase) -> String {
    let v = version.trim_start_matches('v');
    match phase {
        UpdatePhase::Available => format!("OpnTerm {v} is available."),
        UpdatePhase::Downloading(Some(f)) => {
            let pct = (f.clamp(0.0, 1.0) * 100.0).round() as u32;
            format!("Downloading OpnTerm {v}\u{2026} {pct}%")
        }
        UpdatePhase::Downloading(None) => format!("Downloading OpnTerm {v}\u{2026}"),
        UpdatePhase::Ready { on_quit: true } => {
            format!("OpnTerm {v} is downloaded and installs when OpnTerm quits.")
        }
        UpdatePhase::Ready { on_quit: false } => {
            format!("OpnTerm {v} is downloaded and verified, ready to install.")
        }
        UpdatePhase::Installing => format!("Installing OpnTerm {v}\u{2026}"),
        UpdatePhase::Restarting => format!("OpnTerm {v} is installed. Restarting\u{2026}"),
        UpdatePhase::Failed(why) => format!("Could not update to {v}: {why}"),
    }
}

/// The question asked before updating while sessions are open, or `None`
/// when nothing is connected.
pub fn update_confirm_text(open_sessions: usize) -> Option<String> {
    match open_sessions {
        0 => None,
        1 => Some("Updating restarts OpnTerm and closes 1 open session.".into()),
        n => Some(format!(
            "Updating restarts OpnTerm and closes {n} open sessions."
        )),
    }
}

fn parse_version(s: &str) -> Option<Version> {
    let s = s.trim();
    Version::parse(s.strip_prefix('v').unwrap_or(s)).ok()
}

/// True when `tag` is a newer release than `current`. Unparseable input is never
/// newer; a pre-release tag is never newer than a stable current version.
pub fn is_newer(current: &str, tag: &str) -> bool {
    let (Some(cur), Some(new)) = (parse_version(current), parse_version(tag)) else {
        return false;
    };
    if cur.pre.is_empty() && !new.pre.is_empty() {
        return false;
    }
    new > cur
}

const CHECK_INTERVAL: Duration = Duration::from_secs(24 * 60 * 60);

/// At most one check per 24 hours; a `last` in the future counts as due.
pub fn should_check(last: Option<SystemTime>, now: SystemTime, enabled: bool) -> bool {
    if !enabled {
        return false;
    }
    match last {
        None => true,
        Some(l) => match now.duration_since(l) {
            Ok(d) => d >= CHECK_INTERVAL,
            Err(_) => true,
        },
    }
}

/// Where a "Check now" (from Settings) stands.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum CheckStatus {
    #[default]
    Idle,
    Checking,
    UpToDate,
    /// A newer release, by tag.
    Available(String),
    Failed(String),
}

/// The line shown next to "Check now", or `None` before the first check.
pub fn check_status_text(status: &CheckStatus, current: &str) -> Option<String> {
    match status {
        CheckStatus::Idle => None,
        CheckStatus::Checking => Some("Checking\u{2026}".into()),
        CheckStatus::UpToDate => Some(format!("OpnTerm {current} is the latest version.")),
        CheckStatus::Available(tag) => Some(format!(
            "OpnTerm {} is available.",
            tag.trim_start_matches('v')
        )),
        CheckStatus::Failed(why) => Some(format!("Could not check: {why}")),
    }
}

/// The version beside the OpnTerm name in the title bar: `v0.4.9`, or
/// `v0.4.9 → v0.5.0` when a newer release is out (as on the web page).
pub fn version_badge_text(current: &str, newer: Option<&str>) -> String {
    let v = |s: &str| format!("v{}", s.trim().trim_start_matches('v'));
    match newer {
        Some(n) => format!("{} \u{2192} {}", v(current), v(n)),
        None => v(current),
    }
}
