//! Social side of the cockpit dashboard (SPEC §8, `docs/RELAY.md`): install
//! identity, friend and party codes, end-to-end sealing, and the messages
//! exchanged with the relay. Shared by the app and the relay server.

pub mod client;
pub mod codes;
pub mod identity;
pub mod payload;
pub mod seal;
pub mod transfer;
pub mod wire;

/// A 32-byte public key (Ed25519 identity or X25519 sealing).
pub type Key = [u8; 32];
/// A party's random id.
pub type PartyId = [u8; 16];
