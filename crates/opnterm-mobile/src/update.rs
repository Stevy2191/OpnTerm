// SPDX-License-Identifier: GPL-3.0-or-later
//! Updates from GitHub Releases: which release is newer, and whether a
//! downloaded APK is the one the release key signed for.

use std::io::Read;

use opnterm_state::{
    RELEASE_PUBLIC_KEY, checksum_for, is_newer, parse_latest_release, verify_checksums_with,
};
use sha2::{Digest, Sha256};

use crate::error::MobileError;

/// A newer release with an Android app.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AndroidUpdate {
    /// The release tag, e.g. "v0.3.0".
    pub version: String,
    /// The release page.
    pub url: String,
    pub notes: String,
    pub apk_name: String,
    pub apk_url: String,
    pub checksums_url: String,
    pub checksums_sig_url: String,
}

/// The update to offer, if `release_json` (GitHub's "latest release") is
/// newer than `current` and has an APK with signed checksums.
#[uniffi::export]
pub fn android_update(release_json: String, current: String) -> Option<AndroidUpdate> {
    let info = parse_latest_release(&release_json).ok()?;
    if !is_newer(&current, &info.version) {
        return None;
    }
    let (apk, sums, sig) = (info.apk?, info.checksums?, info.checksums_sig?);
    Some(AndroidUpdate {
        version: info.version,
        url: info.url,
        notes: info.notes,
        apk_name: apk.name,
        apk_url: apk.url,
        checksums_url: sums.url,
        checksums_sig_url: sig.url,
    })
}

/// Checks a downloaded APK before it is installed: `checksums` must carry
/// the release key's signature for release `tag`, and list this APK with
/// the file's SHA-256.
#[uniffi::export]
pub fn verify_apk(
    checksums: Vec<u8>,
    signature: String,
    tag: String,
    apk_name: String,
    apk_path: String,
) -> Result<(), MobileError> {
    verify_apk_with(
        RELEASE_PUBLIC_KEY,
        &checksums,
        &signature,
        &tag,
        &apk_name,
        &apk_path,
    )
}

pub(crate) fn verify_apk_with(
    public_key: &str,
    checksums: &[u8],
    signature: &str,
    tag: &str,
    apk_name: &str,
    apk_path: &str,
) -> Result<(), MobileError> {
    verify_checksums_with(public_key, checksums, signature, tag).map_err(MobileError::Invalid)?;
    let sums = std::str::from_utf8(checksums)
        .map_err(|_| MobileError::Invalid("the checksum file is not text".into()))?;
    let expected = checksum_for(sums, apk_name)
        .ok_or_else(|| MobileError::Invalid(format!("the release doesn't list {apk_name}")))?;
    let mut file =
        std::fs::File::open(apk_path).map_err(|e| MobileError::Storage(e.to_string()))?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = file
            .read(&mut buf)
            .map_err(|e| MobileError::Storage(e.to_string()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    let got: String = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    if got != expected {
        return Err(MobileError::Invalid(
            "the download doesn't match the signed checksum".into(),
        ));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const DIR: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/update");

    fn fixture(name: &str) -> String {
        std::fs::read_to_string(format!("{DIR}/{name}")).unwrap()
    }

    fn release(tag: &str, with_apk: bool) -> String {
        let apk = if with_apk {
            r#"{"name":"OpnTerm-0.3.0.apk","browser_download_url":"https://x/OpnTerm-0.3.0.apk"},"#
        } else {
            ""
        };
        format!(
            r#"{{"tag_name":"{tag}","html_url":"https://x/r","body":"notes","assets":[
            {apk}
            {{"name":"SHA256SUMS","browser_download_url":"https://x/SHA256SUMS"}},
            {{"name":"SHA256SUMS.minisig","browser_download_url":"https://x/SHA256SUMS.minisig"}}]}}"#
        )
    }

    #[test]
    fn offers_only_newer_releases_with_an_apk() {
        let u = android_update(release("v0.3.0", true), "0.2.3".into()).unwrap();
        assert_eq!(u.version, "v0.3.0");
        assert_eq!(u.apk_name, "OpnTerm-0.3.0.apk");
        assert_eq!(u.checksums_sig_url, "https://x/SHA256SUMS.minisig");
        assert_eq!(
            android_update(release("v0.2.3", true), "0.2.3".into()),
            None
        );
        assert_eq!(
            android_update(release("v0.3.0", false), "0.2.3".into()),
            None
        );
        assert_eq!(android_update("not json".into(), "0.2.3".into()), None);
    }

    #[test]
    fn verifies_the_signed_apk() {
        let key = fixture("test.pub");
        let sums = fixture("SHA256SUMS");
        let sig = fixture("SHA256SUMS.minisig");
        let apk = format!("{DIR}/OpnTerm-0.2.3.apk");
        let ok = |tag: &str, name: &str, path: &str, sums: &str| {
            verify_apk_with(&key, sums.as_bytes(), &sig, tag, name, path)
        };
        ok("v0.2.3", "OpnTerm-0.2.3.apk", &apk, &sums).unwrap();
        // Signed for another release.
        assert!(ok("v0.2.4", "OpnTerm-0.2.3.apk", &apk, &sums).is_err());
        // Not listed.
        assert!(ok("v0.2.3", "OpnTerm-9.apk", &apk, &sums).is_err());
        // Checksums changed after signing.
        let tampered = sums.replace("not", "NOT").replacen('a', "b", 1);
        assert!(ok("v0.2.3", "OpnTerm-0.2.3.apk", &apk, &tampered).is_err());
        // A different file than the one signed.
        let other = tempfile::NamedTempFile::new().unwrap();
        std::fs::write(other.path(), b"evil").unwrap();
        let err = ok(
            "v0.2.3",
            "OpnTerm-0.2.3.apk",
            other.path().to_str().unwrap(),
            &sums,
        );
        assert!(matches!(err, Err(MobileError::Invalid(m)) if m.contains("doesn't match")));
        // The real release key did not sign the test file.
        assert!(
            verify_apk(
                sums.into_bytes(),
                sig,
                "v0.2.3".into(),
                "OpnTerm-0.2.3.apk".into(),
                apk
            )
            .is_err()
        );
    }
}
