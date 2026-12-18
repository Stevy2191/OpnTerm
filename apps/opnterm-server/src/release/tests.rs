// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;

const KEY: &str = include_str!("fixtures/test.pub");
const MANIFEST: &[u8] = include_bytes!("fixtures/server-image.json");
const SIG: &str = include_str!("fixtures/server-image.json.minisig");
const DIGEST: &str = "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

#[test]
fn a_signed_manifest_gives_its_digest() {
    let v = verify_with(KEY, MANIFEST, SIG, "v0.6.2").unwrap();
    assert_eq!(v.version, "0.6.2");
    assert_eq!(v.digest, DIGEST);
    assert_eq!(
        v.reference(),
        format!("ghcr.io/stevy2191/opnterm-server@{DIGEST}")
    );
    // The tag may come without its "v".
    assert!(verify_with(KEY, MANIFEST, SIG, "0.6.2").is_ok());
}

#[test]
fn a_changed_manifest_is_refused() {
    let evil = String::from_utf8_lossy(MANIFEST).replace('a', "d");
    let e = verify_with(KEY, evil.as_bytes(), SIG, "v0.6.2").unwrap_err();
    assert!(e.contains("not signed"), "{e}");
}

#[test]
fn another_key_is_refused() {
    // The real release key did not sign the fixture.
    let e = verify(MANIFEST, SIG, "v0.6.2").unwrap_err();
    assert!(e.contains("not signed"), "{e}");
}

#[test]
fn a_signature_for_another_release_is_refused() {
    // Replaying 0.6.2's signed manifest as 0.6.3's.
    let e = verify_with(KEY, MANIFEST, SIG, "v0.6.3").unwrap_err();
    assert!(e.contains("another release"), "{e}");
}

#[test]
fn latest_and_non_releases_are_refused() {
    for tag in ["latest", "", "v", "main", "1.2"] {
        let e = verify_with(KEY, MANIFEST, SIG, tag).unwrap_err();
        assert!(e.contains("not a release version"), "{tag}: {e}");
    }
}

#[test]
fn garbage_signature_is_refused() {
    assert!(verify_with(KEY, MANIFEST, "nonsense", "v0.6.2").is_err());
    assert!(verify_with(KEY, MANIFEST, "", "v0.6.2").is_err());
}

#[test]
fn digests_are_checked() {
    assert!(is_digest(DIGEST));
    assert!(!is_digest("sha256:abc"));
    assert!(!is_digest(&DIGEST.to_uppercase()));
    assert!(!is_digest(&format!("sha512:{}", &DIGEST[7..])));
    assert!(!is_digest("latest"));
    assert!(!is_digest(&format!("{DIGEST}\n")));
}

#[test]
fn the_built_in_release_key_reads() {
    assert!(minisign_verify::PublicKey::decode(RELEASE_PUBLIC_KEY.trim()).is_ok());
}

#[test]
fn the_cli_prints_the_digest_and_refuses_the_rest() {
    let d = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src/release/fixtures");
    let f = |n: &str| d.join(n).to_string_lossy().into_owned();
    // The real release key did not sign the fixture: refused.
    let r = cli(&[
        "v0.6.2".into(),
        f("server-image.json"),
        f("server-image.json.minisig"),
    ]);
    assert!(r.is_err());
    assert!(cli(&["v0.6.2".into()]).is_err());
    assert!(
        cli(&[
            "v0.6.2".into(),
            "/nonexistent".into(),
            "/nonexistent".into()
        ])
        .is_err()
    );
}
