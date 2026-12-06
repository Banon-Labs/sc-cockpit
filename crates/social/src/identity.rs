//! The install's identity: a random seed kept on the user's machine, and the
//! Ed25519 (identity) and X25519 (sealing) keys derived from it
//! (`docs/RELAY.md`, "Identity" and "Session").

use std::io::Write;
use std::path::{Path, PathBuf};

use ed25519_dalek::{Signature, Signer, SigningKey, VerifyingKey};
use hkdf::Hkdf;
use sha2::Sha256;
use x25519_dalek::{PublicKey, StaticSecret};

use crate::Key;

pub const HELLO_CONTEXT: &[u8] = b"sc-cockpit relay v1";

/// The two public keys the relay and friends see.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
pub struct Public {
    pub identity: Key,
    pub sealing: Key,
}

pub struct Identity {
    seed: [u8; 32],
    signing: SigningKey,
    sealing: StaticSecret,
}

fn derive(seed: &[u8; 32], label: &[u8]) -> [u8; 32] {
    let mut out = [0u8; 32];
    Hkdf::<Sha256>::new(None, seed).expand(label, &mut out).expect("32 bytes is a valid HKDF length");
    out
}

impl Identity {
    pub fn from_seed(seed: [u8; 32]) -> Identity {
        let signing = SigningKey::from_bytes(&derive(&seed, b"sc-cockpit identity ed25519"));
        let sealing = StaticSecret::from(derive(&seed, b"sc-cockpit sealing x25519"));
        Identity { seed, signing, sealing }
    }

    pub fn generate() -> Identity {
        let mut seed = [0u8; 32];
        getrandom::fill(&mut seed).expect("system random source");
        Identity::from_seed(seed)
    }

    pub fn seed(&self) -> &[u8; 32] {
        &self.seed
    }

    pub fn public(&self) -> Public {
        Public { identity: self.signing.verifying_key().to_bytes(), sealing: PublicKey::from(&self.sealing).to_bytes() }
    }

    /// `$XDG_DATA_HOME/sc-cockpit/identity`.
    pub fn path(data_home: &Path) -> PathBuf {
        data_home.join("sc-cockpit").join("identity")
    }

    /// Read the seed, or make one and write it with mode 0600.
    pub fn load_or_create(path: &Path) -> std::io::Result<Identity> {
        match std::fs::read(path) {
            Ok(b) => {
                let seed: [u8; 32] = b.try_into().map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{} is not a 32-byte identity", path.display())))?;
                Ok(Identity::from_seed(seed))
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                let id = Identity::generate();
                if let Some(dir) = path.parent() {
                    std::fs::create_dir_all(dir)?;
                }
                use std::os::unix::fs::OpenOptionsExt;
                let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
                f.write_all(&id.seed)?;
                f.sync_all()?;
                Ok(id)
            }
            Err(e) => Err(e),
        }
    }

    /// Write a seed brought over by a transfer code, mode 0600. Without
    /// `replace`, an existing identity file is not touched.
    pub fn store_seed(path: &Path, seed: &[u8; 32], replace: bool) -> std::io::Result<()> {
        use std::os::unix::fs::OpenOptionsExt;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        if !replace {
            let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(path)?;
            f.write_all(seed)?;
            return f.sync_all();
        }
        let tmp = path.with_extension("new");
        let _ = std::fs::remove_file(&tmp);
        let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(&tmp)?;
        f.write_all(seed)?;
        f.sync_all()?;
        std::fs::rename(&tmp, path)
    }

    /// The `Hello` signature over the server's challenge.
    pub fn sign_hello(&self, nonce: &[u8; 32]) -> Vec<u8> {
        self.signing.sign(&hello_message(nonce, &self.public().sealing)).to_bytes().to_vec()
    }

    /// The X25519 shared secret with another install's sealing key.
    pub(crate) fn shared(&self, their_sealing: &Key) -> Option<[u8; 32]> {
        let s = self.sealing.diffie_hellman(&PublicKey::from(*their_sealing));
        s.was_contributory().then(|| s.to_bytes())
    }
}

fn hello_message(nonce: &[u8; 32], sealing: &Key) -> Vec<u8> {
    [HELLO_CONTEXT, nonce, sealing].concat()
}

/// Check a `Hello`: the identity key signed the challenge and the sealing key.
pub fn verify_hello(public: &Public, nonce: &[u8; 32], sig: &[u8]) -> bool {
    let (Ok(vk), Ok(sig)) = (VerifyingKey::from_bytes(&public.identity), <[u8; 64]>::try_from(sig)) else { return false };
    vk.verify_strict(&hello_message(nonce, &public.sealing), &Signature::from_bytes(&sig)).is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_and_hello() {
        let a = Identity::from_seed([1; 32]);
        assert_eq!(a.public(), Identity::from_seed([1; 32]).public());
        assert_ne!(a.public().identity, a.public().sealing);
        let nonce = [9u8; 32];
        let sig = a.sign_hello(&nonce);
        assert!(verify_hello(&a.public(), &nonce, &sig));
        assert!(!verify_hello(&a.public(), &[8u8; 32], &sig));
        let mut other = a.public();
        other.sealing = Identity::generate().public().sealing;
        assert!(!verify_hello(&other, &nonce, &sig), "sealing key is bound by the signature");
        assert!(!verify_hello(&a.public(), &nonce, &sig[..63]));
    }

    #[test]
    fn stored_with_private_mode() {
        use std::os::unix::fs::PermissionsExt;
        let dir = std::env::temp_dir().join(format!("sc-cockpit-id-test-{}", std::process::id()));
        let p = Identity::path(&dir);
        let a = Identity::load_or_create(&p).unwrap();
        assert_eq!(std::fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o600);
        assert_eq!(Identity::load_or_create(&p).unwrap().public(), a.public());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
