//! Transfer code (`docs/RELAY.md`, "Identity"): the install seed and the
//! friends file, sealed with a key derived from a random 10-character code,
//! so a user can move their identity and friend list to another install.
//! Not relay traffic: the user carries the file and types the code.
//!
//! File: `MAGIC || rounds (u32 LE) || salt (16) || sealed`, where `sealed` is
//! [`crate::seal::seal`] (XChaCha20-Poly1305, random nonce) over the postcard
//! of [`Bundle`], with `MAGIC` as associated data. The key is
//! PBKDF2-HMAC-SHA256(code, salt, rounds): the code has 50 bits, so the
//! key derivation is made slow.

use hmac::{Hmac, KeyInit, Mac};
use serde::{Deserialize, Serialize};
use sha2::Sha256;

use crate::codes::{self, ALPHABET};
use crate::seal::{self, SecretKey};

pub const CODE_LEN: usize = 10;
pub const MAGIC: &[u8] = b"sc-cockpit transfer v1\n";
/// Key derivation rounds written into new files.
pub const ROUNDS: u32 = 300_000;
const MIN_ROUNDS: u32 = 1_000;
const MAX_ROUNDS: u32 = 10_000_000;
const SALT: usize = 16;

/// What a transfer file carries.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bundle {
    pub seed: [u8; 32],
    /// The friends file as it was (`friends.toml`), byte for byte.
    pub friends: Vec<u8>,
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum TransferError {
    #[error("not a sc-cockpit transfer file")]
    NotTransfer,
    #[error("the code must be {CODE_LEN} characters from 2-9 and A-Z without O and I")]
    BadCode,
    #[error("wrong code, or the file was changed")]
    WrongCode,
}

/// A new random transfer code.
pub fn new_code() -> String {
    let mut b = [0u8; CODE_LEN];
    getrandom::fill(&mut b).expect("system random source");
    b.iter().map(|x| ALPHABET[usize::from(x & 31)] as char).collect()
}

/// PBKDF2-HMAC-SHA256 with one 32-byte output block (RFC 8018 §5.2).
pub fn pbkdf2_sha256(password: &[u8], salt: &[u8], rounds: u32) -> [u8; 32] {
    let keyed = <Hmac<Sha256> as KeyInit>::new_from_slice(password).expect("HMAC takes any key length");
    let mut mac = keyed.clone();
    mac.update(salt);
    mac.update(&1u32.to_be_bytes());
    let mut u: [u8; 32] = mac.finalize().into_bytes().into();
    let mut out = u;
    for _ in 1..rounds {
        let mut mac = keyed.clone();
        mac.update(&u);
        u = mac.finalize().into_bytes().into();
        for (o, x) in out.iter_mut().zip(u) {
            *o ^= x;
        }
    }
    out
}

fn key(code: &str, salt: &[u8], rounds: u32) -> SecretKey {
    SecretKey(pbkdf2_sha256(code.as_bytes(), salt, rounds))
}

/// Seal a bundle with `code` (normalised first). Returns the file bytes.
pub fn seal_bundle(b: &Bundle, code: &str, rounds: u32) -> Result<Vec<u8>, TransferError> {
    let code = codes::normalize(code, CODE_LEN).ok_or(TransferError::BadCode)?;
    let mut salt = [0u8; SALT];
    getrandom::fill(&mut salt).expect("system random source");
    let plain = postcard::to_stdvec(b).expect("bundle serialises");
    let sealed = seal::seal(&key(&code, &salt, rounds), MAGIC, &plain);
    Ok([MAGIC, &rounds.to_le_bytes(), &salt, &sealed].concat())
}

/// Open a transfer file with the code the user typed.
pub fn open_bundle(file: &[u8], code: &str) -> Result<Bundle, TransferError> {
    let rest = file.strip_prefix(MAGIC).ok_or(TransferError::NotTransfer)?;
    if rest.len() < 4 + SALT {
        return Err(TransferError::NotTransfer);
    }
    let code = codes::normalize(code, CODE_LEN).ok_or(TransferError::BadCode)?;
    let rounds = u32::from_le_bytes(rest[..4].try_into().expect("4 bytes"));
    if !(MIN_ROUNDS..=MAX_ROUNDS).contains(&rounds) {
        return Err(TransferError::NotTransfer);
    }
    let (salt, sealed) = rest[4..].split_at(SALT);
    let plain = seal::open(&key(&code, salt, rounds), MAGIC, sealed).ok_or(TransferError::WrongCode)?;
    postcard::from_bytes(&plain).map_err(|_| TransferError::WrongCode)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pbkdf2_matches_rfc7914_vector() {
        // RFC 7914 §11: PBKDF2-HMAC-SHA256, P = "passwd", S = "salt", c = 1 (first 32 bytes).
        let want = [
            0x55, 0xac, 0x04, 0x6e, 0x56, 0xe3, 0x08, 0x9f, 0xec, 0x16, 0x91, 0xc2, 0x25, 0x44, 0xb6, 0x05, 0xf9, 0x41, 0x85, 0x21, 0x6d, 0xde, 0x04, 0x65, 0xe6, 0x8b, 0x9d, 0x57, 0xc2, 0x0d,
            0xac, 0xbc,
        ];
        assert_eq!(pbkdf2_sha256(b"passwd", b"salt", 1), want);
        assert_ne!(pbkdf2_sha256(b"passwd", b"salt", 2), want);
    }

    #[test]
    fn bundle_round_trip_and_refusals() {
        let code = new_code();
        assert_eq!(code.len(), CODE_LEN);
        assert!(codes::normalize(&code, CODE_LEN).is_some());
        let b = Bundle { seed: [7; 32], friends: b"[[friend]]\nname = \"Ben\"\n".to_vec() };
        let file = seal_bundle(&b, &code, MIN_ROUNDS).unwrap();
        assert!(!file.windows(3).any(|w| w == b"Ben"), "sealed");
        assert_eq!(open_bundle(&file, &code.to_lowercase()).unwrap(), b);
        let mut wrong = code.clone().into_bytes();
        wrong[0] = if wrong[0] == b'A' { b'B' } else { b'A' };
        assert_eq!(open_bundle(&file, std::str::from_utf8(&wrong).unwrap()), Err(TransferError::WrongCode));
        assert_eq!(open_bundle(&file, "short"), Err(TransferError::BadCode));
        assert_eq!(open_bundle(b"something else", &code), Err(TransferError::NotTransfer));
        let mut bad = file.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert_eq!(open_bundle(&bad, &code), Err(TransferError::WrongCode));
        assert_eq!(seal_bundle(&b, "OOOOOOOOOO", MIN_ROUNDS), Err(TransferError::BadCode));
    }
}
