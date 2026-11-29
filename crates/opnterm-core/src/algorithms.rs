// SPDX-License-Identifier: GPL-3.0-or-later
use serde::{Deserialize, Serialize};
use std::collections::BTreeSet;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum AlgKind {
    Kex,
    HostKey,
    Cipher,
    Mac,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum SshAlgorithm {
    Curve25519Sha256,
    EcdhNistp256,
    DhGroup14Sha1,
    DhGroup1Sha1,
    Ed25519,
    RsaSha2_256,
    SshRsaSha1,
    SshDss,
    Chacha20Poly1305,
    Aes256Gcm,
    Aes128Ctr,
    Aes128Cbc,
    Aes256Cbc,
    TripleDesCbc,
    HmacSha2_256Etm,
    HmacSha2_256,
    HmacSha1,
}

impl SshAlgorithm {
    pub const ALL: [SshAlgorithm; 17] = [
        Self::Curve25519Sha256,
        Self::EcdhNistp256,
        Self::DhGroup14Sha1,
        Self::DhGroup1Sha1,
        Self::Ed25519,
        Self::RsaSha2_256,
        Self::SshRsaSha1,
        Self::SshDss,
        Self::Chacha20Poly1305,
        Self::Aes256Gcm,
        Self::Aes128Ctr,
        Self::Aes128Cbc,
        Self::Aes256Cbc,
        Self::TripleDesCbc,
        Self::HmacSha2_256Etm,
        Self::HmacSha2_256,
        Self::HmacSha1,
    ];

    /// The SSH wire name.
    pub fn name(self) -> &'static str {
        match self {
            Self::Curve25519Sha256 => "curve25519-sha256",
            Self::EcdhNistp256 => "ecdh-sha2-nistp256",
            Self::DhGroup14Sha1 => "diffie-hellman-group14-sha1",
            Self::DhGroup1Sha1 => "diffie-hellman-group1-sha1",
            Self::Ed25519 => "ssh-ed25519",
            Self::RsaSha2_256 => "rsa-sha2-256",
            Self::SshRsaSha1 => "ssh-rsa",
            Self::SshDss => "ssh-dss",
            Self::Chacha20Poly1305 => "chacha20-poly1305@openssh.com",
            Self::Aes256Gcm => "aes256-gcm@openssh.com",
            Self::Aes128Ctr => "aes128-ctr",
            Self::Aes128Cbc => "aes128-cbc",
            Self::Aes256Cbc => "aes256-cbc",
            Self::TripleDesCbc => "3des-cbc",
            Self::HmacSha2_256Etm => "hmac-sha2-256-etm@openssh.com",
            Self::HmacSha2_256 => "hmac-sha2-256",
            Self::HmacSha1 => "hmac-sha1",
        }
    }

    pub fn kind(self) -> AlgKind {
        match self {
            Self::Curve25519Sha256
            | Self::EcdhNistp256
            | Self::DhGroup14Sha1
            | Self::DhGroup1Sha1 => AlgKind::Kex,
            Self::Ed25519 | Self::RsaSha2_256 | Self::SshRsaSha1 | Self::SshDss => AlgKind::HostKey,
            Self::Chacha20Poly1305
            | Self::Aes256Gcm
            | Self::Aes128Ctr
            | Self::Aes128Cbc
            | Self::Aes256Cbc
            | Self::TripleDesCbc => AlgKind::Cipher,
            Self::HmacSha2_256Etm | Self::HmacSha2_256 | Self::HmacSha1 => AlgKind::Mac,
        }
    }

    pub fn is_legacy(self) -> bool {
        matches!(
            self,
            Self::DhGroup14Sha1
                | Self::DhGroup1Sha1
                | Self::SshRsaSha1
                | Self::SshDss
                | Self::Aes128Cbc
                | Self::Aes256Cbc
                | Self::TripleDesCbc
                | Self::HmacSha1
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct AlgorithmPolicy {
    pub legacy_enabled: bool,
    pub enabled: BTreeSet<SshAlgorithm>,
}

impl AlgorithmPolicy {
    /// Only modern (non-legacy) algorithms; legacy disabled.
    pub fn modern() -> Self {
        Self {
            legacy_enabled: false,
            enabled: SshAlgorithm::ALL
                .into_iter()
                .filter(|a| !a.is_legacy())
                .collect(),
        }
    }

    /// Every algorithm, legacy included.
    pub fn with_legacy() -> Self {
        Self {
            legacy_enabled: true,
            enabled: SshAlgorithm::ALL.into_iter().collect(),
        }
    }

    /// Enabled algorithms, dropping legacy ones unless `legacy_enabled`.
    pub fn effective(&self) -> Vec<SshAlgorithm> {
        self.enabled
            .iter()
            .copied()
            .filter(|a| self.legacy_enabled || !a.is_legacy())
            .collect()
    }
}
