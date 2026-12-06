//! End-to-end sealing (`docs/RELAY.md`, "Sealing"): XChaCha20-Poly1305 with
//! a random nonce in front of the ciphertext; pair keys from X25519 + HKDF;
//! random party keys.

use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use hkdf::Hkdf;
use sha2::Sha256;

use crate::identity::{Identity, Public};
use crate::{Key, PartyId};

const NONCE: usize = 24;

/// A symmetric key: a pair key or a party key.
#[derive(Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct SecretKey(pub [u8; 32]);

impl std::fmt::Debug for SecretKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("SecretKey(..)")
    }
}

impl SecretKey {
    pub fn random() -> SecretKey {
        let mut k = [0u8; 32];
        getrandom::fill(&mut k).expect("system random source");
        SecretKey(k)
    }
}

/// The key two friends share. Both sides get the same key.
pub fn pair_key(me: &Identity, them: &Public) -> Option<SecretKey> {
    let shared = me.shared(&them.sealing)?;
    let mine = me.public().identity;
    let (a, b) = if mine <= them.identity { (mine, them.identity) } else { (them.identity, mine) };
    let mut out = [0u8; 32];
    Hkdf::<Sha256>::new(Some(&[a, b].concat()), &shared).expand(b"sc-cockpit pair key", &mut out).expect("valid length");
    Some(SecretKey(out))
}

pub fn direct_aad(from: &Key, to: &Key) -> Vec<u8> {
    [b"direct".as_slice(), from, to].concat()
}

pub fn party_aad(party: &PartyId, epoch: u32, from: &Key) -> Vec<u8> {
    [b"party".as_slice(), party, &epoch.to_le_bytes(), from].concat()
}

pub fn seal(key: &SecretKey, aad: &[u8], msg: &[u8]) -> Vec<u8> {
    let mut nonce = [0u8; NONCE];
    getrandom::fill(&mut nonce).expect("system random source");
    let cipher = XChaCha20Poly1305::new(&key.0.into());
    let ct = cipher.encrypt(&XNonce::from(nonce), Payload { msg, aad }).expect("message within AEAD limits");
    [nonce.as_slice(), &ct].concat()
}

/// `None` when the blob was not sealed with this key and context.
pub fn open(key: &SecretKey, aad: &[u8], blob: &[u8]) -> Option<Vec<u8>> {
    if blob.len() < NONCE {
        return None;
    }
    let (n, ct) = blob.split_at(NONCE);
    let nonce: [u8; NONCE] = n.try_into().ok()?;
    XChaCha20Poly1305::new(&key.0.into()).decrypt(&XNonce::from(nonce), Payload { msg: ct, aad }).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pair_keys_match_and_seal() {
        let (a, b, c) = (Identity::generate(), Identity::generate(), Identity::generate());
        let ab = pair_key(&a, &b.public()).unwrap();
        assert_eq!(ab, pair_key(&b, &a.public()).unwrap());
        assert_ne!(ab, pair_key(&a, &c.public()).unwrap());
        let aad = direct_aad(&a.public().identity, &b.public().identity);
        let blob = seal(&ab, &aad, b"hello");
        assert_eq!(open(&ab, &aad, &blob).as_deref(), Some(b"hello".as_slice()));
        // Wrong key, wrong context, tampered: all refused.
        assert!(open(&pair_key(&a, &c.public()).unwrap(), &aad, &blob).is_none());
        assert!(open(&ab, &direct_aad(&b.public().identity, &a.public().identity), &blob).is_none());
        let mut bad = blob.clone();
        *bad.last_mut().unwrap() ^= 1;
        assert!(open(&ab, &aad, &bad).is_none());
        assert!(open(&ab, &aad, &blob[..10]).is_none());
        // Fresh nonce each time.
        assert_ne!(seal(&ab, &aad, b"hello"), blob);
    }

    #[test]
    fn party_context_binds_epoch() {
        let k = SecretKey::random();
        let blob = seal(&k, &party_aad(&[1; 16], 3, &[2; 32]), b"status");
        assert!(open(&k, &party_aad(&[1; 16], 3, &[2; 32]), &blob).is_some());
        assert!(open(&k, &party_aad(&[1; 16], 4, &[2; 32]), &blob).is_none());
        assert_eq!(format!("{k:?}"), "SecretKey(..)");
    }
}
