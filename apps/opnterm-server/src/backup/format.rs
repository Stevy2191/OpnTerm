// SPDX-License-Identifier: AGPL-3.0-or-later
//! The encrypted backup file (`.obak`) and the backup key.
//!
//! Layout:
//! ```text
//! MAGIC (16) | header length (u32 BE) | header (JSON) | chunks...
//! chunk = ciphertext length (u32 BE) | XChaCha20-Poly1305(plaintext <= CHUNK)
//! ```
//! Each chunk's nonce is the header's 19-byte random prefix, the chunk
//! counter (u32 BE) and a last-chunk flag (1 byte); the associated data is
//! MAGIC and the header. So chunks can't be reordered, dropped, cut off or
//! moved to another file, and the header can't be changed.
//!
//! The plaintext is a manifest (u32 BE length, then JSON with the server
//! secret key) followed by the SQLite database file.

use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use chacha20poly1305::aead::{Aead, Payload};
use chacha20poly1305::{KeyInit, XChaCha20Poly1305, XNonce};
use hmac::{Hmac, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;
use std::io::{self, Read, Write};
use zeroize::Zeroizing;

pub const MAGIC: &[u8; 16] = b"OPNTERM-BACKUP\0\x01";
pub const FORMAT: u32 = 1;
/// Plaintext bytes per chunk.
pub const CHUNK: usize = 1024 * 1024;
const TAG: usize = 16;
const PREFIX: usize = 19;
const MAX_HEADER: usize = 4096;
const MAX_MANIFEST: usize = 64 * 1024;
/// Crockford base32: no I, L, O or U.
const ALPHABET: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";

/// A 256-bit backup key.
pub struct BackupKey(pub Zeroizing<[u8; 32]>);

impl BackupKey {
    pub fn random() -> BackupKey {
        BackupKey(Zeroizing::new(crate::crypto::random_bytes::<32>()))
    }

    /// Identifies the key without revealing it: 16 hex digits of
    /// HMAC-SHA256(key, "opnterm backup key id").
    pub fn id(&self) -> String {
        let mut mac = <Hmac<Sha256> as hmac::KeyInit>::new_from_slice(self.0.as_ref())
            .expect("HMAC accepts any key length");
        mac.update(b"opnterm backup key id");
        let out = mac.finalize().into_bytes();
        out[..8].iter().map(|b| format!("{b:02x}")).collect()
    }

    /// Crockford base32 in groups of 4, e.g. `ABCD-EFGH-...` (13 groups).
    pub fn display(&self) -> Zeroizing<String> {
        let mut bits = 0u32;
        let mut n = 0u32;
        let mut chars = Zeroizing::new(String::new());
        for &b in self.0.iter() {
            bits = (bits << 8) | u32::from(b);
            n += 8;
            while n >= 5 {
                n -= 5;
                chars.push(ALPHABET[((bits >> n) & 31) as usize] as char);
            }
        }
        if n > 0 {
            chars.push(ALPHABET[((bits << (5 - n)) & 31) as usize] as char);
        }
        let mut out = Zeroizing::new(String::new());
        for (i, c) in chars.chars().enumerate() {
            if i > 0 && i % 4 == 0 {
                out.push('-');
            }
            out.push(c);
        }
        out
    }

    /// Parses what `display` printed. Spaces and dashes are ignored, case
    /// doesn't matter, and I/L read as 1, O as 0 (Crockford).
    pub fn parse(s: &str) -> Option<BackupKey> {
        let mut bits = 0u32;
        let mut n = 0u32;
        let mut out = Zeroizing::new(Vec::with_capacity(32));
        let mut count = 0;
        for c in s.chars() {
            let c = match c.to_ascii_uppercase() {
                ' ' | '-' | '\t' | '\n' | '\r' => continue,
                'I' | 'L' => '1',
                'O' => '0',
                c => c,
            };
            let v = ALPHABET.iter().position(|&a| a as char == c)? as u32;
            count += 1;
            bits = (bits << 5) | v;
            n += 5;
            if n >= 8 {
                n -= 8;
                out.push((bits >> n) as u8);
            }
        }
        // 256 bits = 52 characters; the 4 spare bits must be zero.
        if count != 52 || out.len() != 32 || bits & ((1 << n) - 1) != 0 {
            return None;
        }
        let mut key = Zeroizing::new([0u8; 32]);
        key.copy_from_slice(&out);
        Some(BackupKey(key))
    }
}

/// Unencrypted, but authenticated as associated data of every chunk.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Header {
    pub format: u32,
    /// Unix seconds.
    pub created_at: i64,
    pub server_version: String,
    /// The database's schema version (`PRAGMA user_version`).
    pub schema_version: u32,
    pub key_id: String,
    pub nonce_prefix: String,
}

/// Secret part of the plaintext, before the database bytes.
#[derive(Serialize, Deserialize)]
struct Manifest {
    /// `OPNTERM_SECRET_KEY` (base64url): the restored server needs it, or
    /// nobody with two-factor can sign in.
    secret_key: String,
    db_len: u64,
}

#[derive(Debug)]
pub enum FormatError {
    NotABackup,
    NewerFormat(u32),
    WrongKey,
    /// Authentication failed: damaged, cut off or tampered with.
    Damaged,
    Io(io::Error),
}

impl std::fmt::Display for FormatError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::NotABackup => write!(f, "this is not an OpnTerm server backup"),
            Self::NewerFormat(v) => write!(
                f,
                "this backup was made by a newer opnterm-server (format {v}); upgrade first"
            ),
            Self::WrongKey => write!(f, "this backup was made with a different backup key"),
            Self::Damaged => write!(
                f,
                "the backup is damaged, incomplete or was changed (it does not decrypt)"
            ),
            Self::Io(e) => write!(f, "{e}"),
        }
    }
}

impl From<io::Error> for FormatError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

fn nonce(prefix: &[u8; PREFIX], counter: u32, last: bool) -> XNonce {
    let mut n = [0u8; 24];
    n[..PREFIX].copy_from_slice(prefix);
    n[PREFIX..PREFIX + 4].copy_from_slice(&counter.to_be_bytes());
    n[23] = u8::from(last);
    XNonce::from(n)
}

/// Writes plaintext in sealed chunks. Call `finish` at the end, or the
/// file has no last chunk and won't restore.
pub struct Encryptor<W: Write> {
    out: W,
    cipher: XChaCha20Poly1305,
    prefix: [u8; PREFIX],
    aad: Vec<u8>,
    counter: u32,
    buf: Zeroizing<Vec<u8>>,
    written: u64,
}

impl<W: Write> Encryptor<W> {
    pub fn new(
        mut out: W,
        key: &BackupKey,
        created_at: i64,
        schema_version: u32,
        secret_key: &[u8],
        db_len: u64,
    ) -> io::Result<Encryptor<W>> {
        let prefix = crate::crypto::random_bytes::<PREFIX>();
        let header = Header {
            format: FORMAT,
            created_at,
            server_version: env!("CARGO_PKG_VERSION").into(),
            schema_version,
            key_id: key.id(),
            nonce_prefix: URL_SAFE_NO_PAD.encode(prefix),
        };
        let header = serde_json::to_vec(&header).map_err(io::Error::other)?;
        out.write_all(MAGIC)?;
        out.write_all(&(header.len() as u32).to_be_bytes())?;
        out.write_all(&header)?;
        let mut aad = MAGIC.to_vec();
        aad.extend_from_slice(&header);
        let mut e = Encryptor {
            out,
            cipher: XChaCha20Poly1305::new((&*key.0).into()),
            prefix,
            aad,
            counter: 0,
            buf: Zeroizing::new(Vec::with_capacity(CHUNK)),
            written: (MAGIC.len() + 4 + header.len()) as u64,
        };
        let manifest = Zeroizing::new(
            serde_json::to_vec(&Manifest {
                secret_key: URL_SAFE_NO_PAD.encode(secret_key),
                db_len,
            })
            .map_err(io::Error::other)?,
        );
        e.write_all(&(manifest.len() as u32).to_be_bytes())?;
        e.write_all(&manifest)?;
        Ok(e)
    }

    fn seal(&mut self, last: bool) -> io::Result<()> {
        let ct = self
            .cipher
            .encrypt(
                &nonce(&self.prefix, self.counter, last),
                Payload {
                    msg: &self.buf,
                    aad: &self.aad,
                },
            )
            .map_err(|_| io::Error::other("encryption failed"))?;
        self.counter = self
            .counter
            .checked_add(1)
            .ok_or_else(|| io::Error::other("backup too large"))?;
        self.out.write_all(&(ct.len() as u32).to_be_bytes())?;
        self.out.write_all(&ct)?;
        self.written += 4 + ct.len() as u64;
        self.buf.clear();
        Ok(())
    }

    /// Seals the last chunk; returns the writer and the file's size.
    pub fn finish(mut self) -> io::Result<(W, u64)> {
        self.seal(true)?;
        self.out.flush()?;
        Ok((self.out, self.written))
    }
}

impl<W: Write> Write for Encryptor<W> {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        let n = data.len().min(CHUNK - self.buf.len());
        self.buf.extend_from_slice(&data[..n]);
        if self.buf.len() == CHUNK {
            self.seal(false)?;
        }
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.out.flush()
    }
}

/// Reads the header without a key (to show which key a file needs).
pub fn read_header<R: Read>(r: &mut R) -> Result<(Header, Vec<u8>), FormatError> {
    let mut magic = [0u8; 16];
    r.read_exact(&mut magic)
        .map_err(|_| FormatError::NotABackup)?;
    if magic[..15] != MAGIC[..15] {
        return Err(FormatError::NotABackup);
    }
    let mut len = [0u8; 4];
    r.read_exact(&mut len)
        .map_err(|_| FormatError::NotABackup)?;
    let len = u32::from_be_bytes(len) as usize;
    if len > MAX_HEADER {
        return Err(FormatError::NotABackup);
    }
    let mut raw = vec![0u8; len];
    r.read_exact(&mut raw)
        .map_err(|_| FormatError::NotABackup)?;
    let header: Header = serde_json::from_slice(&raw).map_err(|_| FormatError::NotABackup)?;
    if magic != *MAGIC || header.format > FORMAT {
        return Err(FormatError::NewerFormat(header.format));
    }
    Ok((header, raw))
}

/// What a backup holds, after it decrypted and verified completely.
pub struct Restored {
    pub secret_key: Zeroizing<Vec<u8>>,
}

/// Decrypts `r`, writing the database bytes to `db_out`. Fails unless every
/// chunk authenticates and the last one is marked last, with nothing after.
/// `db_out` may hold partial data on error: the caller throws it away.
pub fn decrypt<R: Read, W: Write>(
    mut r: R,
    key: &BackupKey,
    mut db_out: W,
) -> Result<Restored, FormatError> {
    let (header, raw) = read_header(&mut r)?;
    if header.key_id != key.id() {
        return Err(FormatError::WrongKey);
    }
    let prefix: [u8; PREFIX] = URL_SAFE_NO_PAD
        .decode(&header.nonce_prefix)
        .ok()
        .and_then(|p| p.try_into().ok())
        .ok_or(FormatError::NotABackup)?;
    let mut aad = MAGIC.to_vec();
    aad.extend_from_slice(&raw);
    let cipher = XChaCha20Poly1305::new((&*key.0).into());
    let mut counter = 0u32;
    let mut pending: Zeroizing<Vec<u8>> = Zeroizing::new(Vec::new());
    let mut manifest: Option<(Zeroizing<Vec<u8>>, u64)> = None;
    let mut db_written = 0u64;
    loop {
        let mut len = [0u8; 4];
        r.read_exact(&mut len).map_err(|_| FormatError::Damaged)?;
        let len = u32::from_be_bytes(len) as usize;
        if !(TAG..=CHUNK + TAG).contains(&len) {
            return Err(FormatError::Damaged);
        }
        let mut ct = vec![0u8; len];
        r.read_exact(&mut ct).map_err(|_| FormatError::Damaged)?;
        // Not last: a full chunk. Try "not last" first, then "last".
        let (pt, last) = match cipher.decrypt(
            &nonce(&prefix, counter, false),
            Payload {
                msg: &ct,
                aad: &aad,
            },
        ) {
            Ok(pt) if pt.len() == CHUNK => (pt, false),
            _ => (
                cipher
                    .decrypt(
                        &nonce(&prefix, counter, true),
                        Payload {
                            msg: &ct,
                            aad: &aad,
                        },
                    )
                    .map_err(|_| FormatError::Damaged)?,
                true,
            ),
        };
        let pt = Zeroizing::new(pt);
        counter = counter.checked_add(1).ok_or(FormatError::Damaged)?;
        let mut data: &[u8] = &pt;
        if manifest.is_none() {
            pending.extend_from_slice(data);
            data = &[];
            if pending.len() >= 4 {
                let mlen = u32::from_be_bytes(pending[..4].try_into().expect("4")) as usize;
                if mlen > MAX_MANIFEST {
                    return Err(FormatError::Damaged);
                }
                if pending.len() >= 4 + mlen {
                    let m: Manifest = serde_json::from_slice(&pending[4..4 + mlen])
                        .map_err(|_| FormatError::Damaged)?;
                    let secret = Zeroizing::new(
                        URL_SAFE_NO_PAD
                            .decode(&m.secret_key)
                            .map_err(|_| FormatError::Damaged)?,
                    );
                    let rest = pending[4 + mlen..].to_vec();
                    manifest = Some((secret, m.db_len));
                    db_out.write_all(&rest)?;
                    db_written += rest.len() as u64;
                }
            }
        }
        if !data.is_empty() {
            db_out.write_all(data)?;
            db_written += data.len() as u64;
        }
        if last {
            break;
        }
    }
    let mut extra = [0u8; 1];
    if r.read(&mut extra)? != 0 {
        return Err(FormatError::Damaged);
    }
    let (secret_key, db_len) = manifest.ok_or(FormatError::Damaged)?;
    if db_written != db_len {
        return Err(FormatError::Damaged);
    }
    db_out.flush()?;
    Ok(Restored { secret_key })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make(key: &BackupKey, db: &[u8]) -> Vec<u8> {
        let mut e = Encryptor::new(
            Vec::new(),
            key,
            1_800_000_000,
            4,
            b"server secret",
            db.len() as u64,
        )
        .unwrap();
        e.write_all(db).unwrap();
        e.finish().unwrap().0
    }

    #[test]
    fn key_display_parse_round_trip() {
        let k = BackupKey::random();
        let shown = k.display();
        assert_eq!(shown.len(), 52 + 12);
        assert!(
            shown
                .chars()
                .all(|c| c == '-' || ALPHABET.contains(&(c as u8)))
        );
        let back = BackupKey::parse(&shown).unwrap();
        assert_eq!(*back.0, *k.0);
        let sloppy = shown.to_lowercase().replace('-', " ");
        assert_eq!(*BackupKey::parse(&sloppy).unwrap().0, *k.0);
        assert!(BackupKey::parse(&shown[..shown.len() - 1]).is_none());
        assert!(BackupKey::parse("U").is_none());
        assert_eq!(k.id().len(), 16);
        assert_ne!(k.id(), BackupKey::random().id());
    }

    #[test]
    fn round_trip_small_and_multi_chunk() {
        let key = BackupKey::random();
        for size in [0, 1, CHUNK - 30, CHUNK, 2 * CHUNK + 5] {
            let db: Vec<u8> = (0..size).map(|i| (i % 251) as u8).collect();
            let file = make(&key, &db);
            let mut out = Vec::new();
            let r = decrypt(&file[..], &key, &mut out).unwrap();
            assert_eq!(out, db, "size {size}");
            assert_eq!(&*r.secret_key, b"server secret");
            let (h, _) = read_header(&mut &file[..]).unwrap();
            assert_eq!(h.schema_version, 4);
            assert_eq!(h.created_at, 1_800_000_000);
        }
    }

    #[test]
    fn plaintext_is_not_in_the_file() {
        let key = BackupKey::random();
        let file = make(&key, b"alice@example.com host-name-secret");
        let s = String::from_utf8_lossy(&file);
        assert!(!s.contains("alice"));
        assert!(!s.contains("server secret"));
        assert!(!s.contains(&URL_SAFE_NO_PAD.encode(b"server secret")));
    }

    #[test]
    fn wrong_key_damage_truncation_and_extension_refused() {
        let key = BackupKey::random();
        let db: Vec<u8> = vec![7; 2 * CHUNK + 100];
        let file = make(&key, &db);
        let dec = |f: &[u8], k: &BackupKey| decrypt(f, k, Vec::new()).map(|_| ());
        assert!(matches!(
            dec(&file, &BackupKey::random()),
            Err(FormatError::WrongKey)
        ));
        // A flipped byte in the ciphertext.
        let mut bad = file.clone();
        let at = bad.len() - 50;
        bad[at] ^= 1;
        assert!(matches!(dec(&bad, &key), Err(FormatError::Damaged)));
        // Cut after a full chunk (the remaining chunks look complete).
        let header_len = 16 + 4 + u32::from_be_bytes(file[16..20].try_into().unwrap()) as usize;
        let first = header_len + 4 + CHUNK + TAG;
        assert!(matches!(
            dec(&file[..first], &key),
            Err(FormatError::Damaged)
        ));
        assert!(matches!(
            dec(&file[..file.len() - 1], &key),
            Err(FormatError::Damaged)
        ));
        let mut longer = file.clone();
        longer.push(0);
        assert!(matches!(dec(&longer, &key), Err(FormatError::Damaged)));
        // A changed header (e.g. the creation time) breaks every chunk.
        let mut hdr = file.clone();
        let pos = hdr.windows(10).position(|w| w == b"1800000000").unwrap();
        hdr[pos] = b'9';
        assert!(matches!(dec(&hdr, &key), Err(FormatError::Damaged)));
        assert!(matches!(
            dec(b"not a backup at all", &key),
            Err(FormatError::NotABackup)
        ));
        // Chunks swapped.
        let c = 4 + CHUNK + TAG;
        let mut swapped = file.clone();
        let (a, b) = (header_len, header_len + c);
        let first_chunk = swapped[a..a + c].to_vec();
        let second_chunk = swapped[b..b + c].to_vec();
        swapped[a..a + c].copy_from_slice(&second_chunk);
        swapped[b..b + c].copy_from_slice(&first_chunk);
        assert!(matches!(dec(&swapped, &key), Err(FormatError::Damaged)));
    }

    #[test]
    fn newer_format_refused() {
        let key = BackupKey::random();
        let mut file = make(&key, b"x");
        file[15] = 2;
        assert!(matches!(
            decrypt(&file[..], &key, Vec::new()),
            Err(FormatError::NewerFormat(_))
        ));
    }
}
