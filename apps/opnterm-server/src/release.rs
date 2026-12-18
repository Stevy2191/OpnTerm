// SPDX-License-Identifier: AGPL-3.0-or-later
//! The signed server-image manifest of a release (#120).
//!
//! The release workflow publishes `server-image.json` (the version, the image
//! repository, the multi-arch image's digest and the per-platform digests)
//! with `server-image.json.minisig`, signed by the release key with the
//! trusted comment `opnterm-release vX.Y.Z`. An update runs only the image
//! digest this module has verified, never a mutable tag.

use std::fmt;

/// The image repository every official release is published to.
pub const SERVER_IMAGE: &str = "ghcr.io/stevy2191/opnterm-server";
/// The signed manifest in a release, and its signature.
pub const MANIFEST_FILE: &str = "server-image.json";
pub const MANIFEST_SIG_FILE: &str = "server-image.json.minisig";

/// The public half of the release signing key (the one the apps ship with).
pub const RELEASE_PUBLIC_KEY: &str = include_str!("../../../packaging/release-signing.pub");

/// A manifest whose signature, release and digest were all checked.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedImage {
    pub version: String,
    /// `sha256:<64 hex>`: the multi-arch image's manifest list.
    pub digest: String,
}

impl VerifiedImage {
    /// What to run: `ghcr.io/stevy2191/opnterm-server@sha256:...`.
    pub fn reference(&self) -> String {
        format!("{SERVER_IMAGE}@{}", self.digest)
    }
}

impl fmt::Display for VerifiedImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.reference())
    }
}

#[derive(serde::Deserialize)]
struct Manifest {
    version: String,
    image: String,
    digest: String,
}

/// The trusted comment the workflow puts on the signature of release `tag`.
fn trusted_comment(version: &str) -> String {
    format!("opnterm-release v{version}")
}

/// `sha256:` and 64 lowercase hex digits.
pub fn is_digest(s: &str) -> bool {
    s.strip_prefix("sha256:")
        .is_some_and(|h| h.len() == 64 && h.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f')))
}

/// Checks `manifest` (the text of `server-image.json`) against `sig` (the
/// text of `server-image.json.minisig`) and the release key, and that it
/// describes release `tag` of the official image.
pub fn verify(manifest: &[u8], sig: &str, tag: &str) -> Result<VerifiedImage, String> {
    verify_with(RELEASE_PUBLIC_KEY, manifest, sig, tag)
}

/// [`verify`] with another public key (for tests).
pub fn verify_with(
    public_key: &str,
    manifest: &[u8],
    sig: &str,
    tag: &str,
) -> Result<VerifiedImage, String> {
    const NOT_SIGNED: &str =
        "the release's image manifest is not signed with OpnTerm's release key";
    let version = tag.trim().trim_start_matches('v');
    if version.is_empty() || version == "latest" || semver::Version::parse(version).is_err() {
        return Err(format!(
            "\u{201c}{tag}\u{201d} is not a release version; updates run only a signed release"
        ));
    }
    let key = minisign_verify::PublicKey::decode(public_key.trim())
        .map_err(|e| format!("the built-in release key is unreadable: {e}"))?;
    let sig = minisign_verify::Signature::decode(sig.trim()).map_err(|_| NOT_SIGNED.to_string())?;
    // Prehashed signatures only, as for the apps' SHA256SUMS.
    key.verify(manifest, &sig, false)
        .map_err(|_| NOT_SIGNED.to_string())?;
    // The trusted comment is covered by the signature now: it ties this
    // manifest to this release, so another release's cannot be replayed.
    if sig.trusted_comment() != trusted_comment(version) {
        return Err(format!(
            "the image manifest is signed for another release (\u{201c}{}\u{201d})",
            sig.trusted_comment()
        ));
    }
    let m: Manifest = serde_json::from_slice(manifest)
        .map_err(|_| "the release's image manifest is not understood".to_string())?;
    if m.version != version {
        return Err(format!(
            "the image manifest is for {}, not {version}",
            m.version
        ));
    }
    if m.image != SERVER_IMAGE {
        return Err("the image manifest names another image repository".into());
    }
    if !is_digest(&m.digest) {
        return Err("the image manifest has no valid image digest".into());
    }
    Ok(VerifiedImage {
        version: m.version,
        digest: m.digest,
    })
}

/// `verify-release TAG MANIFEST SIG`: prints the verified digest. The host
/// updater runs this from the image already running, so a digest is trusted
/// only after the server's own verification.
pub fn cli(args: &[String]) -> Result<Vec<String>, String> {
    let [tag, manifest, sig] = args else {
        return Err("usage: opnterm-server verify-release vX.Y.Z server-image.json server-image.json.minisig".into());
    };
    let manifest = std::fs::read(manifest).map_err(|e| format!("cannot read {manifest}: {e}"))?;
    let sig = std::fs::read_to_string(sig).map_err(|e| format!("cannot read {sig}: {e}"))?;
    verify(&manifest, &sig, tag).map(|v| vec![v.digest])
}

#[cfg(test)]
mod tests;
