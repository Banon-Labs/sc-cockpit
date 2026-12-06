# sc-cockpit

A second-screen cockpit dashboard for Star Citizen on Linux. It reads the
game's local telemetry stream, `Game.log` and your keybinds, shows ship,
flight and personal status in a panel the game never loses focus to, and its
buttons press your own keybinds.

Unofficial fan project, not affiliated with Cloud Imperium Games or Roberts
Space Industries. It uses only what the game exposes to the player: the local
telemetry stream, `Game.log`, `user.cfg` and the keybind files. On request it
edits two of your own files, the LUG launch script (to turn telemetry on or
off) and `actionmaps.xml` (to give dashboard actions spare keys, with undo).
It never reads or modifies the game executable.

## Requirements

- Linux with a Wayland compositor that supports layer-shell (tested on
  Hyprland), GTK 4
- Star Citizen installed through the LUG Helper (Wine)
- `/dev/uinput` access for the key-sending buttons
- Rust 1.93 or newer to build

## Build and run

```sh
cargo build --release
target/release/sc-cockpit --help
target/release/sc-cockpit --telemetry on   # enable the game's telemetry stream (restart the game)
target/release/sc-cockpit                  # dashboard on the default monitor
```

`packaging/build-appimage.sh` builds an AppImage.

## Layout

- `crates/core`: telemetry client and field map, `Game.log`, install
  discovery, keybinds (`Data.p4k`, CryXmlB), key sending
- `crates/app`: the GTK 4 dashboard
- `crates/social`, `crates/relay`: end-to-end-sealed party and friend
  messages and the relay server (`docs/RELAY.md`)
- `SPEC.md`: what the app does; `SOURCES.md`: where every game-format fact
  comes from; `research/`: probes and the captures those facts cite

## Licence

MIT OR Apache-2.0.
