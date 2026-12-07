//! Headless core of the cockpit dashboard.
//!
//! Everything here reads local data only: the game's local telemetry stream,
//! `Game.log`, the install layout and the keybind files. Every format fact it
//! relies on is recorded, with its source, in `SOURCES.md` at the repository
//! root.

pub mod buttons;
pub mod context;
pub mod cryxml;
pub mod discovery;
pub mod fill;
pub mod fsutil;
pub mod fields;
pub mod gamelog;
pub mod keybinds;
pub mod keycodes;
pub mod keysend;
pub mod launch;
pub mod layout;
pub mod p4k;
pub mod report;
pub mod session;
pub mod settings;
pub mod shipview;
pub mod source;
pub mod telemetry;
pub mod update;
pub mod wire;
