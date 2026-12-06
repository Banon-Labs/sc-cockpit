//! Friend codes, tags and party codes, written in an alphabet without
//! look-alike characters (`docs/RELAY.md`, "Identity").

use sha2::{Digest, Sha256};

pub const ALPHABET: &[u8; 32] = b"23456789ABCDEFGHJKLMNPQRSTUVWXYZ";
pub const FRIEND_CODE_LEN: usize = 8;
pub const TAG_LEN: usize = 4;
pub const PARTY_CODE_LEN: usize = 6;

/// `n` characters (5 bits each) from the front of `bytes`.
fn encode(bytes: &[u8], n: usize) -> String {
    let mut out = String::with_capacity(n);
    let (mut acc, mut bits, mut it) = (0u32, 0u32, bytes.iter());
    while out.len() < n {
        if bits < 5 {
            acc = (acc << 8) | u32::from(*it.next().unwrap_or(&0));
            bits += 8;
        }
        bits -= 5;
        out.push(ALPHABET[((acc >> bits) & 31) as usize] as char);
    }
    out
}

pub fn friend_code(identity: &crate::Key) -> String {
    encode(&Sha256::digest(identity), FRIEND_CODE_LEN)
}

pub fn tag(identity: &crate::Key) -> String {
    friend_code(identity)[..TAG_LEN].to_owned()
}

/// A new random party code.
pub fn party_code() -> String {
    let mut b = [0u8; 4];
    getrandom::fill(&mut b).expect("system random source");
    encode(&b, PARTY_CODE_LEN)
}

/// Upper-case and check typed input: `len` alphabet characters, spaces and
/// dashes ignored. Look-alikes (`0 O 1 I`) are rejected, not guessed.
pub fn normalize(input: &str, len: usize) -> Option<String> {
    let s: String = input.chars().filter(|c| !matches!(c, ' ' | '-')).map(|c| c.to_ascii_uppercase()).collect();
    (s.len() == len && s.bytes().all(|b| ALPHABET.contains(&b))).then_some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes() {
        let id = [7u8; 32];
        let c = friend_code(&id);
        assert_eq!(c.len(), FRIEND_CODE_LEN);
        assert_eq!(c, friend_code(&id));
        assert_ne!(c, friend_code(&[8u8; 32]));
        assert!(c.starts_with(&tag(&id)));
        assert_eq!(encode(&[0xff, 0xff], 3), "ZZZ");
        assert_eq!(encode(&[0, 0], 3), "222");
        let p = party_code();
        assert_eq!(normalize(&p.to_lowercase(), PARTY_CODE_LEN), Some(p));
        assert_eq!(normalize("ab-cd ef", 6), Some("ABCDEF".into()));
        assert_eq!(normalize("ABCDE0", 6), None);
        assert_eq!(normalize("ABCDEI", 6), None);
        assert_eq!(normalize("ABCDE", 6), None);
    }
}
