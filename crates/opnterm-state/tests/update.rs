// SPDX-License-Identifier: GPL-3.0-or-later
use opnterm_state::*;
use std::time::{Duration, SystemTime};

#[test]
fn is_newer_cases() {
    assert!(is_newer("0.1.0", "v0.2.0"));
    assert!(!is_newer("0.1.0", "v0.1.0"));
    assert!(!is_newer("0.1.0", "v0.2.0-rc.1"));
    assert!(!is_newer("0.1.0", "garbage"));
    assert!(is_newer("0.1.0-rc.1", "v0.1.0"));
    assert!(is_newer("0.1.0", "0.1.1"));
    assert!(!is_newer("0.3.0", "v0.2.0"));
}

#[test]
fn parse_release_fixture() {
    let j = r#"{"tag_name":"v0.2.0","html_url":"https://github.com/x/y/releases/tag/v0.2.0","body":"Notes","id":1}"#;
    let u = parse_latest_release(j).unwrap();
    assert_eq!(u.version, "v0.2.0");
    assert_eq!(u.url, "https://github.com/x/y/releases/tag/v0.2.0");
    assert_eq!(u.notes, "Notes");
    let j = r#"{"tag_name":"v0.2.0","html_url":"u","body":null}"#;
    assert_eq!(parse_latest_release(j).unwrap().notes, "");
    assert!(parse_latest_release("{").is_err());
    assert!(parse_latest_release("{}").is_err());
}

#[test]
fn check_once_per_day() {
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs(10_000_000);
    let h = |n: u64| Duration::from_secs(n * 3600);
    assert!(should_check(None, now, true));
    assert!(!should_check(None, now, false));
    assert!(!should_check(Some(now - h(23)), now, true));
    assert!(should_check(Some(now - h(24)), now, true));
    assert!(should_check(Some(now + h(1)), now, true));
    assert!(!should_check(Some(now - h(48)), now, false));
}

#[test]
fn release_assets() {
    let j = r#"{"tag_name":"v0.1.2","html_url":"h","body":"n","assets":[
        {"name":"SHA256SUMS","browser_download_url":"https://x/SHA256SUMS"},
        {"name":"OpnTerm_0.1.2_aarch64.dmg","browser_download_url":"https://x/OpnTerm_0.1.2_aarch64.dmg"}]}"#;
    // A release without a signature is not installable.
    assert!(
        !parse_latest_release(j)
            .unwrap()
            .installable(InstallKind::MacApp)
    );
    let j = r#"{"tag_name":"v0.1.2","html_url":"h","body":"n","assets":[
        {"name":"SHA256SUMS","browser_download_url":"https://x/SHA256SUMS"},
        {"name":"SHA256SUMS.minisig","browser_download_url":"https://x/SHA256SUMS.minisig"},
        {"name":"OpnTerm_0.1.2_aarch64.dmg","browser_download_url":"https://x/OpnTerm_0.1.2_aarch64.dmg"}]}"#;
    let u = parse_latest_release(j).unwrap();
    assert!(u.installable(InstallKind::MacApp));
    // A dmg only: nothing to install on Linux.
    assert!(!u.installable(InstallKind::Deb));
    assert!(!u.installable(InstallKind::AurBin));
    assert_eq!(u.dmg.as_ref().unwrap().name, "OpnTerm_0.1.2_aarch64.dmg");
    assert_eq!(u.checksums.as_ref().unwrap().url, "https://x/SHA256SUMS");
    assert_eq!(
        u.checksums_sig.as_ref().unwrap().url,
        "https://x/SHA256SUMS.minisig"
    );
    // No assets (or no checksum file): only "View release" is possible.
    let j = r#"{"tag_name":"v0.1.2","html_url":"h","body":null}"#;
    assert!(
        !parse_latest_release(j)
            .unwrap()
            .installable(InstallKind::MacApp)
    );
    let j = r#"{"tag_name":"v0.1.2","html_url":"h","body":null,"assets":[
        {"name":"OpnTerm_0.1.2_aarch64.dmg","browser_download_url":"u"}]}"#;
    assert!(
        !parse_latest_release(j)
            .unwrap()
            .installable(InstallKind::MacApp)
    );
}

#[test]
fn checksum_lines() {
    let h = "a".repeat(64);
    let sums = format!(
        "{h}  OpnTerm_0.1.2_aarch64.dmg\n{}  other.dmg\n",
        "b".repeat(64)
    );
    assert_eq!(
        checksum_for(&sums, "OpnTerm_0.1.2_aarch64.dmg"),
        Some(h.clone())
    );
    assert_eq!(checksum_for(&sums, "other.dmg"), Some("b".repeat(64)));
    assert_eq!(checksum_for(&sums, "missing.dmg"), None);
    // Binary-mode marker and upper case.
    let up = "ABCDEF0123456789".repeat(4);
    let sums = format!("{up} *x.dmg");
    assert_eq!(checksum_for(&sums, "x.dmg"), Some(up.to_lowercase()));
    // Not a SHA-256.
    assert_eq!(checksum_for("abc  x.dmg", "x.dmg"), None);
    assert_eq!(
        checksum_for(&format!("{}  x.dmg", "g".repeat(64)), "x.dmg"),
        None
    );
}

#[test]
fn bundle_from_exe() {
    use std::path::{Path, PathBuf};
    assert_eq!(
        app_bundle_of(Path::new(
            "/Applications/OpnTerm.app/Contents/MacOS/opnterm-mac"
        )),
        Some(PathBuf::from("/Applications/OpnTerm.app"))
    );
    assert_eq!(
        app_bundle_of(Path::new("/home/u/OpnTerm/target/debug/opnterm-mac")),
        None
    );
    assert_eq!(app_bundle_of(Path::new("/x/Foo/Contents/MacOS/bin")), None);
    assert_eq!(app_bundle_of(Path::new("opnterm-mac")), None);
}

#[test]
fn banner_texts() {
    assert_eq!(
        banner_text("v0.1.2", &UpdatePhase::Available),
        "OpnTerm 0.1.2 is available."
    );
    assert_eq!(
        banner_text("v0.1.2", &UpdatePhase::Downloading(Some(0.456))),
        "Downloading OpnTerm 0.1.2\u{2026} 46%"
    );
    assert_eq!(
        banner_text("0.1.2", &UpdatePhase::Failed("no space".into())),
        "Could not update to 0.1.2: no space"
    );
    assert_eq!(
        banner_text("v0.1.2", &UpdatePhase::Ready { on_quit: true }),
        "OpnTerm 0.1.2 is downloaded and installs when OpnTerm quits."
    );
    assert_eq!(
        banner_text("v0.1.2", &UpdatePhase::Ready { on_quit: false }),
        "OpnTerm 0.1.2 is downloaded and verified, ready to install."
    );
    assert_eq!(update_confirm_text(0), None);
    assert!(update_confirm_text(1).unwrap().contains("1 open session."));
    assert!(update_confirm_text(3).unwrap().contains("3 open sessions."));
}

#[test]
fn check_now_texts() {
    assert_eq!(check_status_text(&CheckStatus::Idle, "0.1.3"), None);
    assert_eq!(
        check_status_text(&CheckStatus::UpToDate, "0.1.3").unwrap(),
        "OpnTerm 0.1.3 is the latest version."
    );
    assert!(
        check_status_text(&CheckStatus::Available("v0.1.4".into()), "0.1.3")
            .unwrap()
            .starts_with("OpnTerm 0.1.4 is available.")
    );
    assert_eq!(
        check_status_text(&CheckStatus::Failed("offline".into()), "0.1.3").unwrap(),
        "Could not check: offline"
    );
}

const TEST_KEY: &str = include_str!("fixtures/update/test.pub");
const TEST_SUMS: &[u8] = include_bytes!("fixtures/update/SHA256SUMS");
const TEST_SIG: &str = include_str!("fixtures/update/SHA256SUMS.minisig");

#[test]
fn signed_checksums_verify() {
    assert_eq!(release_trusted_comment("v0.2.3"), "opnterm-release v0.2.3");
    assert_eq!(release_trusted_comment("0.2.3"), "opnterm-release v0.2.3");
    assert_eq!(
        verify_checksums_with(TEST_KEY, TEST_SUMS, TEST_SIG, "v0.2.3"),
        Ok(())
    );
    assert_eq!(
        verify_checksums_with(TEST_KEY, TEST_SUMS, TEST_SIG, "0.2.3"),
        Ok(())
    );
}

#[test]
fn bad_signatures_are_refused() {
    // A changed checksum file.
    let mut sums = TEST_SUMS.to_vec();
    sums[0] = b'c';
    let e = verify_checksums_with(TEST_KEY, &sums, TEST_SIG, "v0.2.3").unwrap_err();
    assert!(e.contains("not signed"), "{e}");
    // The right file, but signed for another release.
    let e = verify_checksums_with(TEST_KEY, TEST_SUMS, TEST_SIG, "v0.2.4").unwrap_err();
    assert!(e.contains("another release"), "{e}");
    // A signature that is not a signature.
    let e = verify_checksums_with(TEST_KEY, TEST_SUMS, "garbage", "v0.2.3").unwrap_err();
    assert!(e.contains("not signed"), "{e}");
    // The app trusts only the release key, never the test key.
    let e = verify_checksums(TEST_SUMS, TEST_SIG, "v0.2.3").unwrap_err();
    assert!(e.contains("not signed"), "{e}");
}

#[test]
fn release_key_is_readable() {
    assert!(minisign_verify::PublicKey::decode(RELEASE_PUBLIC_KEY.trim()).is_ok());
    assert_ne!(RELEASE_PUBLIC_KEY.trim(), TEST_KEY.trim());
}

/// The asset names the release workflow publishes (release.yml and
/// packaging/linux/build-packages.sh).
const LINUX_RELEASE: &str = r#"{"tag_name":"v0.3.0","html_url":"h","body":"n","assets":[
    {"name":"SHA256SUMS","browser_download_url":"https://x/SHA256SUMS"},
    {"name":"SHA256SUMS.minisig","browser_download_url":"https://x/SHA256SUMS.minisig"},
    {"name":"OpnTerm_0.3.0_aarch64.dmg","browser_download_url":"https://x/d"},
    {"name":"OpnTerm-0.3.0.apk","browser_download_url":"https://x/a"},
    {"name":"opnterm_0.3.0_amd64.deb","browser_download_url":"https://x/deb"},
    {"name":"opnterm-0.3.0-1.x86_64.rpm","browser_download_url":"https://x/rpm"},
    {"name":"opnterm-0.3.0-1-x86_64.pkg.tar.zst","browser_download_url":"https://x/arch"},
    {"name":"opnterm-0.3.0-x86_64-linux.tar.gz","browser_download_url":"https://x/tar"}]}"#;

#[test]
fn linux_release_assets() {
    let u = parse_latest_release(LINUX_RELEASE).unwrap();
    let name = |k| u.package_for(k).map(|f| f.name.as_str());
    assert_eq!(name(InstallKind::MacApp), Some("OpnTerm_0.3.0_aarch64.dmg"));
    assert_eq!(name(InstallKind::Deb), Some("opnterm_0.3.0_amd64.deb"));
    assert_eq!(name(InstallKind::Rpm), Some("opnterm-0.3.0-1.x86_64.rpm"));
    assert_eq!(
        name(InstallKind::Pacman),
        Some("opnterm-0.3.0-1-x86_64.pkg.tar.zst")
    );
    assert_eq!(
        name(InstallKind::AurBin),
        Some("opnterm-0.3.0-x86_64-linux.tar.gz")
    );
    assert_eq!(
        name(InstallKind::Tarball),
        Some("opnterm-0.3.0-x86_64-linux.tar.gz")
    );
    for k in [
        InstallKind::MacApp,
        InstallKind::Deb,
        InstallKind::Rpm,
        InstallKind::Pacman,
        InstallKind::AurBin,
        InstallKind::Tarball,
    ] {
        assert!(u.installable(k), "{k:?}");
    }
    // Without the signature nothing is installable.
    let mut unsigned = u.clone();
    unsigned.checksums_sig = None;
    assert!(!unsigned.installable(InstallKind::Deb));
}

#[test]
fn package_owners() {
    use PackageTool::*;
    assert_eq!(
        package_owner(Dpkg, "opnterm: /usr/bin/opnterm\n").as_deref(),
        Some("opnterm")
    );
    assert_eq!(
        package_owner(Dpkg, "opnterm:amd64: /usr/bin/opnterm").as_deref(),
        Some("opnterm")
    );
    assert_eq!(package_owner(Rpm, "opnterm\n").as_deref(), Some("opnterm"));
    assert_eq!(
        package_owner(Pacman, "opnterm-bin\n").as_deref(),
        Some("opnterm-bin")
    );
    assert_eq!(package_owner(Pacman, ""), None);
    assert_eq!(package_owner(Rpm, "bad name; rm -rf /"), None);

    assert_eq!(install_kind_for(Dpkg, "opnterm"), Ok(InstallKind::Deb));
    assert_eq!(install_kind_for(Rpm, "opnterm"), Ok(InstallKind::Rpm));
    assert_eq!(install_kind_for(Pacman, "opnterm"), Ok(InstallKind::Pacman));
    assert_eq!(
        install_kind_for(Pacman, "opnterm-bin"),
        Ok(InstallKind::AurBin)
    );
    let e = install_kind_for(Pacman, "opnterm-git").unwrap_err();
    assert!(e.contains("opnterm-git"), "{e}");
    assert!(install_kind_for(Dpkg, "opnterm-bin").is_err());
}

#[test]
fn installed_linux_binary() {
    use std::path::Path;
    assert!(is_installed_linux_binary(Path::new("/usr/bin/opnterm")));
    assert!(is_installed_linux_binary(Path::new(
        "/home/u/.local/bin/opnterm"
    )));
    assert!(!is_installed_linux_binary(Path::new(
        "/home/u/OpnTerm/target/release/opnterm-mac"
    )));
}

#[test]
fn aur_package_info() {
    let info = aur_pkginfo("v0.3.0", 12345, 1700000000);
    let lines: Vec<&str> = info.lines().collect();
    for want in [
        "pkgname = opnterm-bin",
        "pkgver = 0.3.0-1",
        "size = 12345",
        "builddate = 1700000000",
        "arch = x86_64",
        "provides = opnterm",
        "conflict = opnterm",
        "depend = wayland",
    ] {
        assert!(lines.contains(&want), "missing {want:?} in\n{info}");
    }
    assert!(
        lines
            .iter()
            .all(|l| l.starts_with('#') || l.contains(" = "))
    );
    // A pre-release tag cannot put '-' in pkgver.
    assert!(aur_pkginfo("v0.3.0-rc.1", 1, 1).contains("pkgver = 0.3.0_rc.1-1\n"));
}

/// The package made by "Update now" must depend on what the AUR package
/// does, or pacman would drop or add dependencies on update.
#[test]
fn aur_depends_match_the_pkgbuild() {
    let pkgbuild = include_str!("../../../packaging/aur/opnterm-bin/PKGBUILD.in");
    let line = pkgbuild
        .lines()
        .find(|l| l.starts_with("depends=("))
        .expect("PKGBUILD.in has a depends line");
    let listed: Vec<&str> = line
        .trim_start_matches("depends=(")
        .trim_end_matches(')')
        .split_whitespace()
        .map(|d| d.trim_matches('\''))
        .collect();
    assert_eq!(listed, AUR_DEPENDS);
}

#[test]
fn version_badge_shows_the_update() {
    assert_eq!(version_badge_text("0.4.9", None), "v0.4.9");
    assert_eq!(version_badge_text("v0.4.9", None), "v0.4.9");
    assert_eq!(
        version_badge_text("0.4.9", Some("v0.5.0")),
        "v0.4.9 \u{2192} v0.5.0"
    );
}

#[test]
fn windows_release_assets() {
    let j = r#"{"tag_name":"v0.6.3","html_url":"h","body":"n","assets":[
    {"name":"OpnTerm-0.6.3-x64-setup.exe","browser_download_url":"https://x/setup"},
    {"name":"OpnTerm-0.6.3-x64-portable.zip","browser_download_url":"https://x/zip"},
    {"name":"SHA256SUMS","browser_download_url":"https://x/sums"},
    {"name":"SHA256SUMS.minisig","browser_download_url":"https://x/sig"}]}"#;
    let u = parse_latest_release(j).unwrap();
    assert_eq!(
        u.package_for(InstallKind::WindowsSetup)
            .map(|f| f.name.as_str()),
        Some("OpnTerm-0.6.3-x64-setup.exe")
    );
    assert!(u.installable(InstallKind::WindowsSetup));
    assert!(!u.installable(InstallKind::Deb));
}
