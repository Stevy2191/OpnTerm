// SPDX-License-Identifier: GPL-3.0-or-later
//! Looks at a private key without using it (for "Import SSH config").

/// `Some(false)`: a private key OpnTerm can use as it is. `Some(true)`: a
/// private key protected by a passphrase. `None`: not a private key OpnTerm
/// can read (a public key, another file, an unsupported format).
pub fn key_needs_passphrase(text: &str) -> Option<bool> {
    match russh::keys::decode_secret_key(text, None) {
        Ok(_) => Some(false),
        Err(russh::keys::Error::KeyIsEncrypted) => Some(true),
        // PKCS#8 says so in its header rather than in an error.
        Err(_) if text.contains("-----BEGIN ENCRYPTED PRIVATE KEY-----") => Some(true),
        Err(_) => None,
    }
}
