//! Content checksums: the dedup key and the integrity baseline.

use futures_util::StreamExt;
use sha2::{Digest, Sha256, Sha384, Sha512, Sha512_256};
use sha3::{Sha3_256, Sha3_384, Sha3_512};
use subtle::ConstantTimeEq;

use crate::config::ChecksumAlgorithm;

/// A running digest of one algorithm.
#[derive(Clone)]
pub(crate) enum Hasher {
    Sha256(Sha256),
    Sha384(Sha384),
    Sha512(Sha512),
    Sha512_256(Sha512_256),
    Sha3_256(Sha3_256),
    Sha3_384(Sha3_384),
    Sha3_512(Sha3_512),
}

impl Hasher {
    pub(crate) fn new(algorithm: ChecksumAlgorithm) -> Self {
        match algorithm {
            ChecksumAlgorithm::Sha256 => Self::Sha256(Sha256::new()),
            ChecksumAlgorithm::Sha384 => Self::Sha384(Sha384::new()),
            ChecksumAlgorithm::Sha512 => Self::Sha512(Sha512::new()),
            ChecksumAlgorithm::Sha512_256 => Self::Sha512_256(Sha512_256::new()),
            ChecksumAlgorithm::Sha3_256 => Self::Sha3_256(Sha3_256::new()),
            ChecksumAlgorithm::Sha3_384 => Self::Sha3_384(Sha3_384::new()),
            ChecksumAlgorithm::Sha3_512 => Self::Sha3_512(Sha3_512::new()),
        }
    }

    pub(crate) fn update(&mut self, bytes: &[u8]) {
        match self {
            Self::Sha256(hasher) => hasher.update(bytes),
            Self::Sha384(hasher) => hasher.update(bytes),
            Self::Sha512(hasher) => hasher.update(bytes),
            Self::Sha512_256(hasher) => hasher.update(bytes),
            Self::Sha3_256(hasher) => hasher.update(bytes),
            Self::Sha3_384(hasher) => hasher.update(bytes),
            Self::Sha3_512(hasher) => hasher.update(bytes),
        }
    }

    pub(crate) fn finish(self) -> String {
        match self {
            Self::Sha256(hasher) => hex::encode(hasher.finalize()),
            Self::Sha384(hasher) => hex::encode(hasher.finalize()),
            Self::Sha512(hasher) => hex::encode(hasher.finalize()),
            Self::Sha512_256(hasher) => hex::encode(hasher.finalize()),
            Self::Sha3_256(hasher) => hex::encode(hasher.finalize()),
            Self::Sha3_384(hasher) => hex::encode(hasher.finalize()),
            Self::Sha3_512(hasher) => hex::encode(hasher.finalize()),
        }
    }
}

/// The hex digest of `bytes`.
pub fn digest(algorithm: ChecksumAlgorithm, bytes: &[u8]) -> String {
    let mut hasher = Hasher::new(algorithm);
    hasher.update(bytes);
    hasher.finish()
}

/// Whether a stored file still matches `recorded`. Tries the configured algorithm, then every
/// other one whose digest has the recorded length, so checksums written before an algorithm
/// change still verify.
pub(crate) async fn matches_stored(configured: ChecksumAlgorithm, recorded: &str, disk: &str, path: &str) -> bool {
    let recorded = recorded.to_ascii_lowercase();
    if recorded.is_empty() {
        return false;
    }
    let Ok(disk) = laravel::storage::disk(disk) else {
        return false;
    };
    let Ok(file) = disk.read_stream(path).await else {
        return false;
    };
    let mut hashers = vec![Hasher::new(configured)];
    for algorithm in ChecksumAlgorithm::ALL {
        if algorithm != configured && algorithm.digest_length() == recorded.len() {
            hashers.push(Hasher::new(algorithm));
        }
    }
    let mut stream = file.stream;
    while let Some(chunk) = stream.next().await {
        let Ok(chunk) = chunk else {
            return false;
        };
        for hasher in &mut hashers {
            hasher.update(&chunk);
        }
    }
    hashers
        .into_iter()
        .any(|hasher| bool::from(hasher.finish().as_bytes().ct_eq(recorded.as_bytes())))
}
