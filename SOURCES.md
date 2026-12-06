# Sources

Each file format, setting name, or protocol detail the code depends on, with
where it came from.

"Local install" means the developer's own Star Citizen LIVE install, build
4.10.201.48085 (`build_manifest.id`, branch `sc-alpha-4.10.0`, P4 change
13220821), under Wine at
`drive_c/Program Files/Roberts Space Industries/StarCitizen/`. Log samples come
from its `Game.log` and the 41 game-log backups in `logbackups/` (the folder
also holds 2 `PSOCacheGen` logs).

Personal values (entity ids, shard ids, account balance) are replaced with
placeholders such as `<id>` in this file and in `research/captures/`.

"Verified" means a runtime test on this machine showed it, with the evidence
named in the row (a capture in `research/captures/`, or the log lines or
command output). Anything weaker says so.

## Installation layout

| Fact | Source | Date checked |
|---|---|---|
| Channels sit side by side under `Roberts Space Industries/StarCitizen/<CHANNEL>/` (only `LIVE` present locally; PTU layout still to confirm) | local install | 2026-12-04 |
| Each channel has `build_manifest.id`, a JSON object whose `Data` holds `Branch`, `Version`, `RequestedP4ChangeNum`, `BuildId`, `Tag` | local install | 2026-12-04 |
| Game binary is `<CHANNEL>/Bin64/StarCitizen.exe`; `Game.log` names its full path on line 5 (`Executable: ...`) | local install | 2026-12-04 |
| The user config file is `<CHANNEL>/user.cfg` (lower case on disk); read it case-insensitively | local install | 2026-12-04 |
| `user.cfg` holds one `name = value` per line (e.g. `r_WindowMode = 1`) | local install | 2026-12-04 |
| Linux install discovery: the LUG Helper stores the Wine prefix in `${XDG_CONFIG_HOME:-~/.config}/starcitizen-lug/winedir.conf` and the game folder (the `StarCitizen` directory that holds the channels) in `gamedir.conf`, one path per file. Its default prefix is `~/Games/star-citizen` and the default game folder `<prefix>/drive_c/Program Files/Roberts Space Industries/StarCitizen`. Its launch script is `<prefix>/sc-launch.sh`, and the Helper itself rewrites that script's `wine_path=` line when the runner changes | `/usr/bin/lug-helper` (package lug-helper 4.13) (`conf_subdir`, `wine_conf`, `game_conf`, `default_install_path`, `launch_script_name`, `get_current_runner`); local files | 2026-12-04 |
| Detecting the running game: the game process's command line starts with its Windows path, e.g. `Z:\home\...\StarCitizen\LIVE\Bin64/StarCitizen.exe -no_login_dialog -envtag PUB ...` (mixed separators), so the channel can be read from it. The launcher runs as `RSI Launcher.exe` processes and the prefix's `wineserver` from the runner's `bin/`. When telemetry is on, port 2942 listens only while the game runs (closed again after the prefix was shut down) | local `/proc/<pid>/cmdline` via `pgrep -a`, `ss -ltn`, 2026-12-04 session | 2026-12-04 |

## Keybinds

| Fact | Source | Date checked |
|---|---|---|
| Active bindings: `<CHANNEL>/user/client/0/Profiles/default/actionmaps.xml` | local install | 2026-12-04 |
| Schema: `ActionMaps > ActionProfiles[profileName] > actionmap[name] > action[name] > rebind[input]`; also `options[type,instance,Product]` per device | local install | 2026-12-04 |
| Keyboard inputs are written `kb<instance>_<key>`, e.g. `kb1_np_5` (numpad 5), `kb1_mouse4` (mouse sits on the keyboard device), `kb1_insert`, `kb1_delete`, `kb1_semicolon` (the last three written by the game when the player bound them in its options menu) | local install | 2026-12-04 |
| `actionmaps.xml` only lists bindings the player changed, not the defaults. The default table is not in the user folder: `Profiles/defaultActions.xml` maps interaction states to action names, not keys | local install | 2026-12-04 |
| The running game rewrites `actionmaps.xml` and `attributes.xml` from memory during a session: seen at 11:38 (content unchanged), 11:45 (after the player added binds in the options menu) and 11:48 local time on 2026-12-04, all within one session. An outside edit made while the game runs can therefore be overwritten; nothing seen suggests the game re-reads the file. These are session observations (file mtimes against the `Game.log` session start); no before/after copies were kept | local install | 2026-12-04 |
| Default key table: `Data\Libs\Config\defaultProfile.xml` inside `<CHANNEL>/Data.p4k` (184,081 bytes on this build) | local install | 2026-12-04 |
| `Data.p4k` is a zip64 archive whose members are stored or zstd-compressed (method 100, a CIG extension); Python's `zipfile` cannot open it; some members are encrypted and are not needed | local install; zip64 layout from PKWARE APPNOTE; encrypted-member flag from scdatatools (MIT, community) | 2026-12-04 |
| `defaultProfile.xml` is binary CryXmlB (magic `CryXmlB\0`), not text XML | local install | 2026-12-04 |
| Decoded: root `profile[version, optionsVersion, rebindVersion]`, 50 `actionmap[name]`, 1,104 `action[name, activationMode, keyboard, gamepad, joystick, UILabel, UIDescription, Category]`; 514 actions have a default `keyboard` | local install | 2026-12-04 |
| Default binds use a different notation from rebinds: `keyboard="lalt+1"` (no device prefix) vs `rebind input="kb1_np_5"`; both `" "` and `""` mean unbound. Combos join exactly two names with `+`, in **either order**: 78 modifier-first (`ralt+y`, `lctrl+c`) and 7 key-first (`u+lshift`, `f6+lalt`); modifiers are `lalt ralt lctrl rctrl lshift rshift`. Case varies (`ralt+K`), so compare lower-cased. `]` and `rbracket` both occur as key names | local install (`defaultProfile.xml`, parsed as XML) | 2026-12-04 |
| Besides the `keyboard` attribute, 5 actions give the keyboard bind as a child: `<keyboard activationMode="double_tap" input="q"/>` (its own activation mode), or `<keyboard><inputdata input="enter"/><inputdata input="np_enter"/></keyboard>` (several keys for one action) | local install | 2026-12-04 |
| The default key names number 99 (letters, digits, `f1`-`f12`, `np_0`-`np_9`, `np_add np_subtract np_multiply np_divide np_period np_enter`, arrows, `home end pgup pgdn`, `space enter escape tab backspace pause`, `comma equals minus slash lbracket rbracket ]`, the six modifiers, plus mouse and HMD inputs). Rebinds made in the game's menu also used `insert`, `delete`, `semicolon`. No complete list of names exists in the local files (`global.ini` labels only punctuation: `cc_apostrophe backslash colon comma equals lbracket minus period rbracket semicolon slash underline`). The app therefore maps a fixed table of seen names to Linux key codes and treats any other name as untriggerable | local install | 2026-12-04 |
| Game key names map to Linux evdev key codes (`KEY_*` in `/usr/include/linux/input-event-codes.h`) by name: letters, digits, `f1`-`f12`, `np_*` to `KEY_KP*`, `pgup`/`pgdn` to `KEY_PAGEUP`/`KEY_PAGEDOWN`, `lbracket`/`rbracket`/`]` to `KEY_LEFTBRACE`/`KEY_RIGHTBRACE`, `equals` to `KEY_EQUAL`, `period` to `KEY_DOT`, modifiers to `KEY_LEFT*`/`KEY_RIGHT*`. The match of each game name to a physical key is by name (inference); Wine turns the evdev code into the Windows scancode directly (see "Linux input and windows") | Linux UAPI header (table generated into `crates/core/src/keycodes.rs`) | 2026-12-04 |
| How a rebind with a modifier is written in `actionmaps.xml` has not been seen (no such rebind exists locally) | local install | 2026-12-04 |
| Layout of the file as the game writes it: one element per line, indented one space per level (`ActionProfiles` 1, `actionmap` 2, `action` 3, `rebind` 4), CRLF line ends, ASCII; device `options` and `<modifiers />` come before the `actionmap` elements | local install (1,739-byte file, 2026-12-04) | 2026-12-04 |
| An action can sit in several default actionmaps: `v_toggle_all_doors` and `v_toggle_all_doorlocks` are in `spaceship_general` and `vehicle_general`, `v_master_mode_cycle` only in `spaceship_movement`. When the player bound the two door actions in the game's menu, the game wrote each rebind once, under `spaceship_general` (the first map listing them in `defaultProfile.xml`). "Fill missing binds" follows that: one rebind under the first map | local install (`defaultProfile.xml`, `actionmaps.xml`) | 2026-12-04 |
| Keys not used by any default or rebind on this install, with or without modifiers, among the names the app can press: `apostrophe`, `period`, `backslash`, `8` (with the player's own `insert`, `delete`, `semicolon` rebinds removed, those three are free too). Whether a key is free only in some actionmaps (contexts that are never active together) is not known, so the app counts a key as used if any actionmap uses it | local install (`crates/core/tests/local_install.rs`, `fill_plan_and_round_trip_on_the_real_file`) | 2026-12-04 |
| Whether the game keeps a rebind added to `actionmaps.xml` while it was closed is **not verified** | — | 2026-12-04 |
| CryXmlB layout: magic `CryXmlB\0`; nine little-endian u32 (file size, node table offset and count, attribute table offset and count, child table offset and count, string table offset and size); 28-byte nodes (tag, content, attribute count u16, child count u16, parent index i32, first attribute i32, first child i32, unused); 8-byte attributes (key, value); NUL-terminated strings. A node's parent index is lower than its own; the root's is -1. Decoding `defaultProfile.xml` this way gives the counts in the next row | the developer's own backseat-gamer project (`hauling_sc.cryxml`); local install (decoded result) | 2026-12-04 |
| `Data.p4k` reading: the end-of-central-directory record is found in the last 22 + 65,535 bytes; if a field there is saturated, the zip64 locator gives the zip64 end record (count at +32, size +40, offset +48); each central entry's zip64 extra block (id 0x0001) holds the saturated size, compressed size and offset in that order (PKWARE APPNOTE 4.5.3). The stored CRC is not the content's CRC-32, so the decoded size is checked instead | PKWARE APPNOTE; the developer's own backseat-gamer `p4k.py`; local install | 2026-12-04 |
| Ship actions the dashboard's buttons use, with their default keyboard key and activation mode on 4.10.201: `v_lights` (lights_controller) L press; `v_ifcs_vector_decoupling_toggle` C tap; `v_master_mode_cycle` none, tap (`v_master_mode_cycle_long` is B, delayed_press); `v_power_toggle` U, `v_power_toggle_thrusters` I, `v_power_toggle_shields` O, `v_power_toggle_weapons` P, all press; `v_toggle_landing_system` N tap; `v_vtol_toggle` K tap; `v_flightready` RAlt+R press; `v_weapon_gimbals_state_toggle` G tap; `v_toggle_all_doors`, `v_toggle_all_doorlocks` none, press | local install (`defaultProfile.xml`) | 2026-12-04 |
| The 50 default actionmaps on 4.10.201 include `player` (144 actions, 71 with a keyboard key), `player_choice`, `player_emotes`, `prone`, `incapacitated`, `zero_gravity_eva`, `zero_gravity_traversal`, `seat_general`, `lights_controller` (holds `v_lights`), `IFCS_controls`, `vehicle_driver`, `vehicle_general`, `vehicle_mfd`, `vehicle_mobiglas`, `turret_movement`, `turret_advanced`, 22 `spaceship_*` maps, `default`, `mapui`, `player_input_optical_tracking`, plus UI, debug, spectator and camera maps. Which maps the game listens to on foot or in a seat is **inferred from these names**, not tested (table in `crates/core/src/context.rs`) | local install (`defaultProfile.xml`) | 2026-12-04 |
| On-foot actions the dashboard offers, with default key and activation mode, all in `player`: `toggle_flashlight` T press; `toggleEquipHelmet` RAlt+H tap; `visor_wipe` LAlt+X press; `holster` R delayed_press_medium; `thirdperson` F4 tap; `mobiglas` F1 press; `v_starmap` F2 press | local install (`defaultProfile.xml`) | 2026-12-04 |
| No default keyboard key for `v_toggle_all_doors`, `v_toggle_all_doorlocks`, `v_master_mode_cycle` (and the other door and master-mode actions); these are what "fill missing binds" has to cover | local install | 2026-12-04 |
| `activationMode` (e.g. `tap`, `press`, `delayed_hold_no_retrigger`) decides whether one key-down/up counts as a trigger. The profile defines 18 modes as `ActivationMode[name, onPress, onHold, onRelease, multiTap, multiTapBlock, pressTriggerThreshold, releaseTriggerThreshold, releaseTriggerDelay, retriggerable]` (seconds; -1 = none). Examples: `tap` fires on release within 0.25 s; `tap_quicker` within 0.15 s; `press` fires on press; `delayed_press` after holding 0.25 s (`_quicker` 0.15, `_medium` 0.5, `_long` 1.5); `double_tap` needs 2 taps; `hold` fires on press and release. 178 keyboard-bound actions have no `activationMode` and instead carry `onPress`/`onRelease` attributes themselves. So the key sender must hold a key for a time chosen from the action's mode (e.g. under 0.15 s for `tap`, over 0.25 s for `delayed_press`, two taps for `double_tap`); whether the game reads these thresholds as stated is unchecked | local install (`defaultProfile.xml` `ActivationModes`) | 2026-12-04 |
| `UILabel` values (`@ui_...`) resolve through `Data\Localization\english\global.ini`, whose lines are `key=value` or `key,P=value` (strip the `,P` suffix from the key) | local install | 2026-12-04 |

## Game.log

An entry is `<ISO-8601 UTC timestamp> [Severity] <Event Name> free text [Team_..][Tag]..`.
An entry can span several lines: a line whose text after the timestamp starts
with whitespace continues the previous entry.

File format: `Game.log` is mostly CRLF (12,502 of 12,616 lines; the rest are LF, inside multi-line entries) and is **not valid UTF-8**: device names are written as raw bytes (e.g. a camera name), so read it as bytes and decode with replacement. Every entry line starts `<YYYY-MM-DDTHH:MM:SS.mmmZ>` (UTC). Earlier sessions are kept in `logbackups/` as `Game Build(<P4 change>) DD Mon YY (HH MM SS).log`; the first line of a live log carries the matching `BackupNameAttachment` (source: local install (`Game.log`, `logbackups/`), checked 2026-12-04).

| Event | What it carries | Example | Source | Date checked |
|---|---|---|---|---|
| `<Startup Settings>` | continuation lines `[Env Var  ] NAME=value` and `[Cmdline  ] --flag=value`; shows whether `GRPC_CLIENT_SERVER_ENABLED=true` reached the game | `[Env Var  ] GRPC_CLIENT_SERVER_ENABLED=true` | local logs | 2026-12-04 |
| `<Register Service>`, `<Service Startup>`, `<GRPC Server>` | the local telemetry server: service name, endpoint, and whether it is secured | `Service 'sc.game.telemetry.v1.GameTelemetryService' registered`; continuation `Endpoint '127.0.0.1:2942' Secured: False`; `[sc.game.telemetry.v1.GameTelemetryService]: 127.0.0.1:2942 [Insecure]` | local logs (2026-12-04 session) | 2026-12-04 |
| `<GameTelemetry>` | `Client connected (id=N total=N)` when a client opens the telemetry stream | | local logs | 2026-12-04 |
| `<Join PU>` | server `address[]`, `port[]`, `shard[]`, `locationId[]` | `shard[pub_<region>_<build>_<n>]` | local logs | 2026-12-04 |
| `<Update Shard Id>` | `New Shard Id: <shard>` | | local logs | 2026-12-04 |
| `<Change Server Start>` / `<Change Server End>` | `IsShardPersisted[] IsServer[] IsMultiplayer[]`; frontend to PU switch | | local logs | 2026-12-04 |
| `<Channel Disconnected>` | `cause=`, `reason="..."`, `map=`, `gamerules=` | `reason="Nub destroyed"` | local logs | 2026-12-04 |
| `<LoginCompleted>` | login finished | | local logs | 2026-12-04 |
| `<Vehicle Control Flow>` | ship entity `'<Manufacturer>_<Model>_<id>'` the player takes or releases control of | `'RSI_Apollo_Medivac_<id>'` | local logs | 2026-12-04 |
| `<Player Selected Quantum Target - Local>` | current ship entity and the chosen destination as an internal point name | `[Notice] <Player Selected Quantum Target - Local> [ItemNavigation][CL][1188] \| NOT AUTH \| DRAK_Clipper_<id>[<id>]\|CSCItemNavigation::OnPlayerSelectedQuantumTarget\|Player has selected point rs_ext_pyro5_l2 as their destination, routing locally [Team_CGP4][QuantumTravel]`. The point names are internal ids (`rs_ext_pyro5_l2`), not display names | local logs | 2026-12-04 |
| `<ObjectiveUpserted>` | `mission_id`, `objective_id`, `state MISSION_OBJECTIVE_STATE_*`, `flags=` | | local logs | 2026-12-04 |
| `<SHUDEvent_OnNotification>` | HUD notification text, `MissionId`, `ObjectiveId` | `"Entering Armistice Zone - Combat Prohibited: "` | local logs | 2026-12-04 |
| `<Initializing Game Telemetry>` | the local player's telemetry component starts (tagged `[Haptic]`) | | local logs | 2026-12-04 |

Event names, wording, and tags change between builds; the parser must tolerate
unknown and changed lines. No door or lock events appeared while doors were
toggled.

## Telemetry stream: how to reach it

| Fact | Source | Date checked |
|---|---|---|
| The client links gRPC C++ 1.49.2 (`grpc.primary_user_agent=grpc-c++/1.49.2`) and talks to CIG services over gRPC (`sc.external.services.*.v1.*Service` on `:443`). None of the 41 backup logs (all from before the variable below was set) mentions a local server | local logs | 2026-12-04 |
| The setting is absent from all 54 packaged `.cfg` files and has no options-menu text in `global.ini` (only `ASD_CoreTelemetryData`, an in-game item name) | local install | 2026-12-04 |
| `g_telemetryConfig` selects `Data\Libs\Telemetry\{SP,MP,All,None}.xml`, CryXmlB `TelemetryConfig > Events > Event[name, enabled]` lists such as `lookdir`, `player_action`. This is the engine's event telemetry, **not** the dashboard stream | local install (`Engine\Config\singleplayer.cfg`) | 2026-12-04 |
| 4.8 PTU added D-BOX haptics: "the game client transmits real-time telemetry through the SDK at frame rate", "no need to configure anything on your game client"; "working to expand our telemetry data output to support other channels and integrations ... as we get closer to 4.9" | CIG, Bault-CIG, Spectrum "Star Citizen Haptic System Support - Experimental Release (4.8 PTU)", May 8 2026 (https://robertsspaceindustries.com/spectrum/community/SC/forum/1/thread/wip-star-citizen-haptic-system-support-experimenta) | 2026-12-04 |
| CIG's 4.9 LIVE release notes, 4.9 hotfix list, and 4.10 PTU notes do not mention telemetry output, a gRPC server, or a setting for it | CIG Spectrum patch-notes threads `star-citizen-alpha-4-9-live-release-notes`, `star-citizen-alpha-4-9-live-hotfix-central`, `all-waves-star-citizen-alpha-4-10-ptu-patch-note-2` | 2026-12-04 |
| **Verified on 4.10.201.48085 LIVE:** with `GRPC_CLIENT_SERVER_ENABLED=true` in the launcher's environment (Unix env, passed through Wine), the game logs the variable, registers `sc.game.telemetry.v1.GameTelemetryService`, and serves it on `127.0.0.1:2942` unsecured; `ss` shows the listening socket (owned by `wineserver`) and a plaintext gRPC connect succeeds | `Game.log` `<Startup Settings>` / `<Register Service>` / `<GRPC Server>` lines; `ss -ltnp`; local connect | 2026-12-04 |
| The server offers no gRPC server reflection (`grpc.reflection.v1.ServerReflection` and `v1alpha` both `UNIMPLEMENTED`) and no standard health service (`grpc.health.v1.Health/Check` `UNIMPLEMENTED`), so the schema cannot be read from the running server | runtime, `research/probe2942.py`, grpcio 1.86.0 | 2026-12-04 |
| **Community, unverified:** the server first appeared in 5.0 PTU build 13238477 and also accepts commands | player posts, Spectrum "Official API is here - sort of" (Nov 20 2026, https://robertsspaceindustries.com/spectrum/community/SC/forum/50172/thread/official-api-is-here-sort-of) | 2026-12-04 |
| **Community, unverified:** on 5.0, `user.cfg` lines `grpc.client.server.enabled = 1`, `grpc.client.server.port = 2942`, `server.game.telemetry.enabled = 1` turn it on; on LIVE 4.10.3 those lines reportedly do not, and the environment variable is needed | README of github.com/NoNaNelson/StarCitizenTelemetryServerExample; player replies in the thread above and on the 5.0 PTU notes (Nov 29 2026) | 2026-12-04 |
| **Community, unverified:** reported as disabled in a 5.0 PTU build before 13284307 (Nov 25 2026) and still disabled in `5.0.0-PTU.13284307`, schema unchanged; players got the `.proto` by extracting it from the game executable; CIG has published none | player posts, Spectrum "Any chance telemetry could stay open to the community?" (https://robertsspaceindustries.com/spectrum/community/SC/forum/50259/thread/any-chance-telemetry-could-stay-open-to-the-commun) | 2026-12-04 |

### About the community repo

github.com/NoNaNelson/StarCitizenTelemetryServerExample (no licence, says it was
"made possible with AI", not CIG) was read for leads only: the method name, the
health field path, and a list of field and action names. Every fact used from it is re-checked here against the
running game or the game's own log; anything not re-checked is marked
"community, unverified". The service name it gives is confirmed by the game's
own `Game.log`; the method name and health path by runtime tests.

## Telemetry stream: message layout

Field paths are protobuf field numbers from the frame root, e.g. 6.1.1 is field
1 of field 1 of field 6. Zero values are left out (proto3 style), so a missing
field means 0, false or empty (protobuf encoding guide,
https://protobuf.dev/programming-guides/encoding/).

| Fact | Source | Date checked |
|---|---|---|
| **Verified:** the read stream is the server-streaming method `/sc.game.telemetry.v1.GameTelemetryService/TelemetryStream`, called with an empty request; about 13 to 16 frames/s, repeating unchanged state (81 frames, 6 changes in 5 s on foot) | method name: community `main.py`, service name confirmed by `Game.log`; runtime `research/stream2942.py` (`research/captures/onfoot.txt`) | 2026-12-04 |
| Observed: 6.1.1 is a message of two float32 fields, 100/100 in every capture; read as player health (current, max) from the community comment only, never tied to a change | community `main.py` comment `TelemetryStreamResponse.actor.vitals.health`; runtime | 2026-12-04 |
| Observed but **not tied to a change** (names from value and community list order only): 6.1.2 = 1/1 (oxygen?), 6.1.3 and 6.1.4 = 100/100 (hunger? thirst?), 6.1.5 = 36.5/100 (body temperature?), 6.1.7  60 (heart rate?), 6.1.8  1.0003 (gravity or pressure?), 6.1.9 = 1; 6.2.4 = an integer equal across captures (aUEC balance?); 6.3.1 = 21 (external temperature?), 6.3.3 = 1 (breathable atmosphere?) | runtime (`captures/onfoot.txt`, `captures/ship-baseline.txt`) | 2026-12-04 |
| **Verified:** 6.2.1 changes 1 -> 3 between on foot and seated (its meaning, e.g. locomotion, is a guess); 6.2.3 is the seat entity name (`DRAK_Clipper_Pilot_Seat_<id>`) | runtime (`captures/onfoot.txt`, `captures/ship-baseline.txt`) | 2026-12-04 |
| **Verified:** 3 = vehicle, 3.2 = its state; 3.2.1 = entity name (`DRAK_Clipper_<id>`), 3.2.2 = class (`DRAK_Clipper`) | runtime (`captures/ship-baseline.txt`) | 2026-12-04 |
| **Verified:** 3.2.5 = lights on (bool) | runtime, lights toggled twice (`captures/run1.log` 222.9-229.3 s) | 2026-12-04 |
| **Verified:** 3.2.9.3 = weapons powered, 3.2.7.2 = weapons annunciator (4 -> 2 when weapons power is off, 6 briefly while it comes back), 4.4[gun].2 = gun powered | runtime, weapons power cycled twice (`captures/run1.log` 269.6-277.6 s) | 2026-12-04 |
| **Verified:** 3.2.8.2.1 = coupled mode {1 = enabled, 2 = active}, both cleared when decoupled | runtime, coupled toggled twice (`captures/run1.log` 293.7-297.9 s) | 2026-12-04 |
| 3.2.9.8 and 3.2.9.9 go off together and 3.2.7.4 steps 1 -> 2 -> 4 -> 1 around a shield power cycle; read as shield generators, shield emitters and the shields annunciator. The split between 3.2.9.8 and 3.2.9.9 is from the community list order only | runtime, shields cycled twice during the shields redo (`captures/run2.log` 37.3-42.3 s) | 2026-12-04 |
| `v_master_mode_cycle` presses (`kb1_semicolon`) show the same shield change plus 3.2.7.6 flipping 2 <-> 1. 3.2.7.6 is the only field seen to change with master mode and not with a plain shield cycle. Which value is NAV is **open** (not checked against the in-game mode); there is no separate mode field. Run 4 repeated it with the fixed recorder: three presses at 120.4, 123.1 and 125.7 s gave 3.2.7.6 2 -> 1 -> 2 -> 1, with 3.2.9.8/3.2.9.9 absent whenever 3.2.7.6 = 1, and nothing else changed. So 1 is the mode with shields off; calling that NAV is an inference about the game's modes, not a HUD reading | runtime (`captures/run3.log`, `captures/run4.log` 120.4-126.1 s; `captures/run2.log` saw the same presses, it was still running) | 2026-12-04 |
| 4.1.8: present (1) in the ship baseline, absent at the start of run 2, then 1 for 0.8 s after the gimbal-lock key (G) and absent again. Gimbal lock is the likely meaning (community list order), but the latched state was not confirmed in game: **tentative** | runtime (`captures/ship-baseline.txt`, `captures/run2.log` 25.1-25.9 s) | 2026-12-04 |
| 4.4 (repeated) = one entry per gun with 4.4.1 entity name; 4.4.3 is the gun's ready flag (community name "readyToFire"). It flipped off/on/off about 1.5-1.8 s apart during run 1's NAV/SCM attempt (no master-mode key was bound then, and 3.2.7.6 did not change), went absent -> 1 at the first master-mode press, and off-on within 0.1 s once at about 11:48:52. Cause of the flips **open** | runtime (`captures/run1.log` 233.6-236.9 s, `captures/run3.log`) | 2026-12-04 |
| 4.5 (repeated) = two entries {1, 2} = {1, 48} and {2, 5}; read as countermeasure type and count from the community list; **not exercised** | runtime (`captures/ship-baseline.txt`) | 2026-12-04 |
| Unexplained, seen three times (run 1 at 246.8 and 258.9 s, in the slot where the player pressed the shield key; run 2 at 58.5 s): 3.2.8.2.4.2 cleared while 3.2.8.3.5 (already present with field 3 = 1) gained field 1 = 1 and field 2 = a small rising float, for about 1-3 s each. No shield field changed. **open** | runtime (`captures/run1.log`, `captures/run2.log`) | 2026-12-04 |
| Doors and locks: with `v_toggle_all_doors` on `kb1_insert` and `v_toggle_all_doorlocks` on `kb1_delete`, the player heard a sound on Insert but could not see whether the doors moved. No field changed, but the recorder used then compared floats only frame to frame and could miss slow changes. Run 4 used the fixed recorder (any varint, string or new field is reported): the player, seated and in third person (F4), pressed Insert twice and Delete twice in the 26 s between powering up (94.5 s) and the first master-mode press (120.4 s), and only player vitals changed. Field 3.2.6 never appeared. The player did not report whether the doors moved, so this shows that **the stream carries no door or lock state for these presses**, not that the presses worked | runtime (`captures/run3.log`, `captures/run4.log` 94.5-120.4 s) | 2026-12-04 |
| **Community only, unverified:** further groups events, force feedback and turret, about 130 named leaves in all; a write RPC `TriggerGameAction(action_name, hold_ms)` taking 112 action names. Not called: it changes game state | community `read_data.txt`, `write_data.txt` | 2026-12-04 |

The captures in `research/captures/` were recorded with earlier versions of the
recorder: they index repeated fields by position (`4.4[1]`) and drop float
changes smaller than 5 between consecutive frames. The current
`research/watch2942.py` keys guns by name, compares floats against the last
reported value, logs a baseline and a heartbeat.

Flight data, from `research/captures/flight1.log` (a scripted Clipper flight:
sit still, accelerate, yaw left, yaw right, climb, descend, roll, stop; 15 s
each), mapped by an agent that had not seen the schema and spot-checked:

| Fact | Source | Date checked |
|---|---|---|
| `3.2.8.3.1` (f32) is speed in m/s: step means 1.5 at rest, 140 accelerating (rising to ~187), 81-123 during manoeuvres, 47 slowing; jumps 0.5 → 86 at the moment acceleration began; never smaller than `|3.2.8.3.8|`, so likely total speed rather than forward speed (unresolved) | runtime capture | 2026-12-04 |
| `3.2.8.3.8` (f32) is vertical speed in m/s, positive climbing: ~0 at rest, +57 in the climbing acceleration, −75 descending; matches the 1 s derivative of `3.2.8.3.6` at r = 0.9985 | runtime capture | 2026-12-04 |
| `3.2.8.3.6` and `3.2.8.3.7` (f32) are altitudes in metres: 1620 parked, peak 4558, within ±4.2 m of each other; datum and the difference between them unknown | runtime capture | 2026-12-04 |
| `3.2.8.3.10` (f32) is a heading in degrees, 0-360, wrapping: unwrapped +162° during the step labelled "yaw left" and −160° during "yaw right" — the opposite of a compass, so either the field turns the other way or the player turned the other way (unresolved) | runtime capture | 2026-12-04 |
| `3.2.8.3.4.1` (f32) reads ~1.00 at rest and up to 8.5 while manoeuvring: read as g load (inference); `3.2.8.3.4.2` stays 7.5875 | runtime capture | 2026-12-04 |
| Not mapped: `3.2.8.3.9` falls with altitude like exp(−Δh/~3440 m) (air density or pressure, inference); `3.2.8.3.2` falls steadily 0.976 → 0.962, faster in flight (fuel fraction, inference). No pitch, roll or position field changed during the flight | runtime capture | 2026-12-04 |
| The vehicle fields (`3.*`) are absent while the player is not seated in a vehicle | runtime capture (`research/captures`, a 14 s on-foot read) | 2026-12-04 |

## RSI terms that constrain the design

From the RSI Terms of Service (U.S.), last updated and effective October 30,
2026 (https://robertsspaceindustries.com/en/tos), read 2026-12-04, and the EULA
US 1.2 of February 1, 2015 (https://robertsspaceindustries.com/en/eula).

| Clause | Effect on this project |
|---|---|
| TOS IV bans using or distributing "auto" software programs, "macro" software programs or other "cheat utility" software, and "automated measures like bots". "Macro" is not defined; enforcement is "at its reasonable discretion" | Key triggering (SPEC §7) sends one bound key per tap, no sequences, no timing loops, nothing without a user press. Whether that counts as a "macro" is not stated in the TOS; the user's position (2026-12-04) is that it is the same as a Stream Deck, which they understand to be allowed. Not confirmed from RSI text |
| TOS IV and XIII.C ban reverse engineering, decompiling, disassembling or making derivative works from RSI Software; EULA I bans deriving source code from it | The game executable is not a source |
| TOS IV bans attempts to "decipher any transmissions to or from the servers" and connections "using programs or tools not expressly approved by RSI"; EULA I bans software that intercepts or collects information from the game, naming RAM readers, with an exception RSI may grant for third-party user interfaces | The app reads only the local telemetry stream the game serves when its own setting is on, `Game.log`, and the keybind files. It never touches game memory, network traffic, or RSI servers (SPEC §2) |
| TOS IV points to the RSI Knowledge Base "Rules and Regulations" section (https://support.robertsspaceindustries.com/hc/en-us/sections/115003574248-Rules-and-Regulations) for further detail. Its "Rules of Conduct" article (Thrysurr-CIG, "10 months ago Updated" as of 2026-12-04) lists, among example behaviours, "Use of cheats, exploits, or game modifications to gain an unfair advantage over others", and says nothing about macros, key-sending tools, Stream Deck or third-party apps | No added restriction beyond the TOS. The app modifies no game file except the user-requested keybind and launch-script edits (SPEC SS4) and gives no advantage beyond pressing a bound key. Text supplied by the user from their browser (the site blocks automated reads) |

## Linux input and windows (Wine Wayland driver, Hyprland)

The game runs on Wine's native Wayland driver here (the launch script unsets
`DISPLAY`; Hyprland reports the window as not XWayland). Sources: upstream Wine
tag `wine-11.5`, `dlls/winewayland.drv` (the runner is a wine-tkg 11.5 build,
assumed unpatched in this driver; not diffed), and Hyprland tag `v0.56.2`
(matches the installed `hyprctl version`). V = read in source, I = inference.

| Fact | Source | Date checked |
|---|---|---|
| (V) Winewayland locks the pointer when the game clips the cursor (or its client area covers the whole virtual screen) and hides it, and confines it to the clip rectangle when the cursor is visible: `needs_lock = wl_surface && (((confine_rect \|\| covers_vscreen) && !is_visible) \|\| force_lock)`, `needs_confine = wl_surface && confine_rect && is_visible && ...` | `wayland_pointer.c:892-896` (`wayland_pointer_update_constraint`) | 2026-12-04 |
| (V) Wine's X11 driver does the same under X11/XWayland: `X11DRV_ClipCursor` calls `grab_clipping_window`, which does `XGrabPointer` on a window covering the clip rectangle. So the mouse lock is not specific to Wayland; on Windows, `ClipCursor` likewise confines the cursor | Wine `wine-11.5` `dlls/winex11.drv/mouse.c:366-410, 1439-1441` | 2026-12-04 |
| (V) Hyprland moves pointer constraints with focus: the old surface's is deactivated and the new one's activated on focus change | Hyprland `src/desktop/state/FocusState.cpp` | 2026-12-04 |
| (I) So a game that clips the cursor keeps the mouse off the dashboard while it has focus. **Observed:** on this machine the player can move the cursor to any window while Star Citizen runs, so the game does not clip it here (player report, 2026-12-04; modes not itemised) | rows above; player report | 2026-12-04 |
| (V) Touch input ignores pointer constraints: Hyprland delivers touch-down to the surface under the finger, but it calls `refocus()` first, so a dashboard window needs a no-focus rule to keep the game focused | Hyprland `src/managers/input/Touch.cpp:17-117` (`onTouchDown`) | 2026-12-04 |
| (V) Winewayland turns a key event into a Windows scancode from the raw evdev code (`UINT scan = key2scan(key)`, `if (key <= KEY_KPDOT) return key;`); the xkb keymap only feeds the VK/character tables | `wayland_keyboard.c:153, 821` | 2026-12-04 |
| (V) Winewayland drops key events while none of its surfaces has keyboard focus (`if (!(hwnd = wayland_keyboard_get_focused_hwnd())) return;`) and releases all held keys on keyboard leave | `wayland_keyboard.c:827`; `keyboard_handle_leave` | 2026-12-04 |
| (V) Modifier state sent through the Wayland modifiers event is not passed to Windows; Ctrl/Shift/Alt must be sent as their own key presses | `wayland_keyboard.c` `keyboard_handle_modifiers` | 2026-12-04 |
| (V) `wtype` sends keys through the virtual-keyboard protocol on keycodes it numbers itself (first key = evdev 1), so the game would see wrong scancodes. **Not usable** | wtype `main.c` (master) | 2026-12-04 |
| (I) A `uinput` virtual keyboard sends real evdev codes, which reach the focused window unchanged, so the game gets the right scancodes. Untested | from the scancode row above | 2026-12-04 |
| (V) Hyprland's `sendshortcut` moves keyboard focus to the target window, sends the key, then moves focus back. For Wine that means focus enter (which makes the game the foreground window) and leave (which releases every held key, e.g. throttle). Its modifiers go through the modifiers event, which Wine ignores. **Unsuitable** for a game being flown | Hyprland `ConfigActions.cpp` `Actions::pass`, `DispatcherTranslator.cpp` | 2026-12-04 |
| (V) Hyprland reports focus changes on `$XDG_RUNTIME_DIR/hypr/$HYPRLAND_INSTANCE_SIGNATURE/.socket2.sock` as lines `activewindow>>CLASS,TITLE` and `activewindowv2>>ADDRESS`; commands go to `.socket.sock` in the same folder. The game window's class is reported by an earlier review as `starcitizen.exe` (not yet seen in this session with the game running) | Hyprland wiki `content/ipc/_index.md` (hyprland-wiki main); local `$HYPRLAND_INSTANCE_SIGNATURE` set | 2026-12-04 |
| (V) Hyprland window rules in 0.56.2 include `no_focus`, `no_initial_focus`, `pin` (floating windows only, shows on all workspaces), `stay_focused`, `no_follow_mouse` | Hyprland `WindowRuleEffectContainer.cpp`; wiki window-rules page | 2026-12-04 |
| (V) A normal window takes keyboard focus when clicked (`processMouseDownNormal` calls `refocus()`). A **layer-shell surface** (`zwlr_layer_shell_v1`) whose keyboard interactivity is `NONE` is never given keyboard focus, but still receives pointer focus and clicks: the refocus is skipped when `interactivity != ZWLR_LAYER_SURFACE_V1_KEYBOARD_INTERACTIVITY_NONE` is false, and `setPointerFocus` is called regardless. This is how on-screen keyboards take clicks without stealing focus | Hyprland `v0.56.2` `src/managers/input/InputManager.cpp:733-743, 861-910` | 2026-12-04 |
| **Verified (Hyprland 0.56.2, focused game Space Station 14, native):** 12 clicks on a layer-shell panel with keyboard mode NONE (`research/focus_click_test.py`) left keyboard focus on the game window every time; no focus change followed any click. Focus **did** move without clicks while the pointer crossed other windows, because `input:follow_mouse = 1` focuses the window under the pointer; two later clicks landed after that. So the panel itself is safe, but the pointer's path to it matters: with follow-mouse on, the dashboard should be reachable without crossing other windows (e.g. it fills its monitor), or the user sets `follow_mouse` to 2 or 3. The player reports that their own key presses keep reaching the game after clicking the panel (2026-12-04). A key sent through `uinput` into a Wine game is still untested; `research/uinput_key_test.py` does it and refuses unless the game is the active window | runtime (`captures/focus-click-ss14.log`; window matched to the game by process id; `hyprctl getoption input:follow_mouse`) | 2026-12-04 |
| (I) The layer-shell protocol is implemented by Hyprland, KDE Plasma and wlroots compositors (sway etc.), not by GNOME. On X11 the equivalent is a window whose `WM_HINTS` input field is false. Toolkits: `gtk4-layer-shell`, Qt `LayerShellQt`. Not checked per compositor | general knowledge, unchecked | 2026-12-04 |
| `/dev/uinput` is usable by the logged-in user here through `uaccess` udev tags in `/usr/lib/udev/rules.d/60-steam-input.rules` (Steam) and `40-kdeconnect-uinput.rules`; without such rules it is root/`input` group only (`80-uinput.rules`) | local `/usr/lib/udev/rules.d` | 2026-12-04 |
| **Verified in Star Citizen (4.10.201 LIVE, Wine Wayland driver, Hyprland):** `research/uinput_key_test.py` sent `KEY_L` (evdev 38, held 80 ms) twice, 8 s apart, through a `uinput` virtual keyboard while the game window (native Wayland, pid of `StarCitizen.exe`) had focus; seated in a powered ship, the player saw the ship lights toggle on each press. Two earlier runs show the gate working: one refused (game never focused within 60 s), one sent while the player was on foot (no effect seen; `v_lights` is a vehicle action). The game window's Hyprland `pid` is the `StarCitizen.exe` process id | runtime (script log; player report) | 2026-12-04 |
| **Verified in Star Citizen, through the dashboard:** with the controls unlocked, two clicks on the dashboard's Lights button (a no-keyboard layer-shell surface on another monitor) were each followed by the app's own check that the game window still had keyboard focus (Hyprland `activewindow` pid = `StarCitizen.exe`), then `L` sent through the app's `uinput` keyboard; the player saw the lights toggle both times. So clicking the dashboard does not take focus from the game under winewayland, matching the Space Station 14 test | runtime (app log lines `keys: click on Lights (L): sending` / `keys: sent Lights (L)`; player report) | 2026-12-04 |
| **Verified in Star Citizen, modifier combo:** the dashboard's Flight ready button sent `RAlt+R` as Right Alt down, 25 ms, R down, hold 60 ms, R up, Right Alt up (`crates/core/src/keysend.rs`); the player saw the ship switch flight-ready state. Weapon power (`P`) was also sent twice from the dashboard | runtime (app log `keys: sent Flight ready (RAlt+R)`; player report) | 2026-12-04 |
| **Verified live:** after `--telemetry on` and a restart through the LUG launch script (the RSI Launcher process had `GRPC_CLIENT_SERVER_ENABLED=true` in its environment), the dashboard switched to live data by itself once the game served frames (127-byte frames, 16 leaves at first); the page followed the player standing up and sitting down (`page: on-foot`, `page: vehicle`), and the player confirmed the tiles matched. Three dashboard presses were refused because the game had lost focus: with `input:follow_mouse = 1`, the pointer crossed the 24 px margin between the game's monitor edge and the dashboard over another window, which took focus | runtime (app log; player report; `hyprctl getoption input:follow_mouse`) | 2026-12-04 |

## Packaging (AppImage)

| Fact | Source | Date checked |
|---|---|---|
| A type 2 AppImage is an ELF runtime with a SquashFS image appended; the runtime mounts the image with FUSE (or extracts it with `--appimage-extract-and-run`) and runs `AppRun` at its root; the root also holds a `.desktop` file, an icon and `.DirIcon` | AppImageSpec draft (https://github.com/AppImage/AppImageSpec/blob/master/draft.md); `--help` of the runtime binary | 2026-12-04 |
| The runtime (AppImage/type2-runtime) is published only as a moving "continuous" release, with no versioned tags or published checksums; Guix pins it by source commit for that reason. The project pins the downloaded `runtime-x86_64` by SHA-256 (`packaging/runtime-x86_64.sha256`, runtime commit `fedfad5` per its `--appimage-version`); its strings show zstd support | https://github.com/AppImage/type2-runtime ; Guix `gnu/packages/appimage.scm`; local download | 2026-12-04 |
| linuxdeploy-plugin-gtk sets `GDK_BACKEND=x11`, which has no layer-shell; Wayland users of it report crashes and patch it out. So the project does not use it and does not bundle GTK | AppImageKit wiki "Bundling GTK3 apps" (https://github.com/AppImage/AppImageKit/wiki/Bundling-GTK3-apps); https://dev.to/fengzeng/fixing-wayland-crashes-in-tauri-appimage-linuxdeploy-gtk-issue-1381 | 2026-12-04 |
| `gtk4-layer-shell` is MIT-licensed (its LICENSE ships in the image); GTK 4.12 added `gtk_css_provider_load_from_string`, which the app uses (gtk4-rs feature `v4_12`) | Arch package metadata (`pacman -Qi gtk4-layer-shell`); gtk4-rs feature gate | 2026-12-04 |
| Checked: the image runs on this machine through FUSE; the dashboard loaded `libgtk4-layer-shell.so.0` from the image and `libgtk-4.so.1` (4.24) from the system, as a layer surface | runtime (`/proc/<pid>/maps`, `hyprctl layers`) | 2026-12-04 |
