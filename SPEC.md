# Functional spec (draft 1)

Facts about the game, Wine and the desktop come from `SOURCES.md`. This is a
statement of behaviour, not design. Items marked **UNKNOWN** must be settled
from public sources and recorded in `SOURCES.md`.

## 1. Purpose

A live companion display for Star Citizen, on a second monitor or in a
floating window. It shows ship, flight, and personal status so the player can
turn off the in-game HUD. It can also trigger the player's own keybinds.

## 2. Data inputs (read-only)

| Input | What it provides | Status |
|---|---|---|
| Game telemetry (a gRPC stream the game serves on `127.0.0.1:2942`) | observed: vehicle identity, lights, weapons and shield power, coupled mode, seat, player health, flight data (speed, vertical speed, altitude, heading, g load); expected but **not yet seen**: hull, contracts, location | settled for 4.10 LIVE: enabled by `GRPC_CLIENT_SERVER_ENABLED=true` in the launcher's environment; plaintext gRPC, server-streaming `GameTelemetryService/TelemetryStream`, protobuf frames (see `SOURCES.md`). Field list partly settled. 5.0 enable path (reportedly `user.cfg` lines) **UNKNOWN** |
| `Game.log` | session events, including the game server id | settled for login, server join, shard id, vehicle control, quantum target, objectives, HUD notices (see `SOURCES.md`); other events still open |
| `USER.cfg` | game settings; on 5.0 possibly whether telemetry is on | format is plain `key = value` lines, file is `user.cfg` on disk (see `SOURCES.md`); on 4.10 LIVE it does not control telemetry |
| Keybind XML (the player's active bindings plus the game's default table) | the keyboard key for each game action | settled: `actionmaps.xml` for changes, `defaultProfile.xml` in `Data.p4k` for defaults (see `SOURCES.md`) |

Known limits (reported, unconfirmed): no ammo counts and no pitch or roll in
telemetry, and some builds (often PTU) send no telemetry at all. Re-check
these against the game itself.

The app must never read game memory or network traffic, and never contact CIG
servers.

## 3. Game installation discovery

- Find the Star Citizen install automatically, and let the user add a folder
  by hand.
- Support multiple channels (LIVE, PTU, ...) under one install root.
- For each channel, show whether telemetry is enabled: from the last session's
  `Game.log` (`[Env Var  ] GRPC_CLIENT_SERVER_ENABLED=true` and the
  `<Register Service>` line for `127.0.0.1:2942`), and live by connecting to it.

## 4. Writes to game files (only on explicit user action)

- **Enable telemetry**: on 4.10 LIVE, set `GRPC_CLIENT_SERVER_ENABLED=true` in
  the environment the launcher starts with (on Linux, the user's launch script,
  e.g. the LUG Helper's `sc-launch.sh`); on 5.0, possibly `user.cfg` lines
  (unverified). Back up the original first. Mark the added lines so they can be
  removed cleanly. Tell the user a game restart is needed.
- **Fill missing keyboard binds**: give a spare keyboard key to every action
  the dashboard can trigger that has none (by default that includes the door,
  lock and master-mode actions). Only allowed while the game is not running:
  the running game rewrites `actionmaps.xml` from memory and would overwrite
  the change (see `SOURCES.md`). Back up the keybind file first.
- Uninstall path: the backup or the marked lines restore the original state.

## 5. Live / demo state

- Until telemetry arrives, run on synthetic demo data and say so clearly.
- Switch to live automatically when data arrives.
- If the running build sends no telemetry, say so.

## 6. Display

- Panels: on-foot status, flight, ground vehicle, social. **Decided:
  every page is tied to where the player is** (no free-standing
  multi-function page); the page follows the player's context: on foot vs
  seated from `seated_state`, in a vehicle from `vehicle_name`, the seat from
  `seat_name`. Telling a ground vehicle from a ship is not verified yet (needs
  a capture in a ground vehicle).
- **Decided:** social is the one exception. Every context page carries a small
  social panel (party members, join requests, beacons; collapsible, can pop
  out). A larger SOCIAL page with the full features (friends, invites, party
  management, presets, settings switches) is opened from its tab like a peek:
  the next context change switches back to the context page.
- **Decided:** the page switches by itself when the context changes. The
  user may peek at another page; the next context change switches back. A
  peeked page's buttons are shown disabled when the game would not accept
  them in the current context.
- **Decided:** a page's buttons are limited to actions in the game's
  actionmaps for that context (e.g. door actions are only in
  `spaceship_general` and `vehicle_general`, so they belong to vehicle pages,
  not on foot). Which actionmap is live in which context is inferred from the
  map names and not yet tested in game. Within that set the user picks and
  orders the buttons per page; a reset restores the defaults.
- Each panel can be popped out and docked back. A popped-out panel is a
  no-focus layer surface placed by the app (§7, §10), not an ordinary window.
- The user can hide panels and rearrange tiles; a reset restores the defaults.
- A 3D view of the current ship whose attitude is estimated from heading and
  speed (telemetry has no pitch or roll). **Ship models must come from a
  non-CIG source or be generic.** Decided: one generic self-made shape (§10).
- Window modes: fill a monitor (e.g. 32:9), or panels anchored to monitor
  edges and corners (§10). An ordinary floating window would take focus when
  clicked, so it is used only for settings, never for buttons.
- The dashboard must never take keyboard focus away from the game, except
  while the user types into a text field (**decided**): clicking a join-code,
  friend-code or name field switches the surface to layer-shell's exclusive
  keyboard mode (on-demand would only hand focus over on a later click),
  Enter, Escape or the field's button switches it back to none, and
  a "typing — game keys paused" banner shows meanwhile. The user returns
  focus to the game themselves (click it, or the pointer with follow-mouse).
  How Wine behaves when focus leaves and comes back is not yet tested.
- A lock that prevents accidental clicks.

## 7. Key triggering

- A button sends the player's bound keyboard key for one game action, one
  press per tap.
- Only while the game window has focus. Keyboard keys only, no joystick
  buttons.
- List which actions can be triggered and their current binds.
- Linux (Wine Wayland driver, Hyprland), from source reading (see `SOURCES.md`):
  - Keys go in through a `uinput` virtual keyboard while the game has keyboard
    focus. `wtype` sends wrong scancodes and Hyprland `sendshortcut` releases
    held keys, so neither is used. Modifiers are sent as their own presses.
    Verified in game for a single key (lights, L) and a modifier combo
    (flight ready, RAlt+R).
  - Buttons are clicked with the mouse: on the developer's setup the cursor
    moves freely to other windows while the game runs, so the game does not
    clip it there. A game that did clip it would lock the mouse (Wine does
    this on Wayland and X11 alike); touch would then still work.
  - A click on an ordinary window moves keyboard focus to it, and Wine then
    drops the key. So the clickable dashboard is a layer-shell surface with
    keyboard interactivity "none" (as on-screen keyboards do): it receives
    clicks but never keyboard focus (Hyprland, KDE, wlroots compositors). On
    X11, a window that declines input focus (`WM_HINTS` input = false). GNOME
    has no equivalent: there the buttons would not work while the game is
    focused. Verified in game: clicking the dashboard kept focus on the game.
- Possible alternative, **unverified**: the telemetry server reportedly has a
  `TriggerGameAction(action_name, hold_ms)` call that runs a game action by
  name, with no keybind or key injection. Its request format is unknown and it
  has not been called (see `SOURCES.md`).

## 8. Social (networked, optional)

Needs a relay server run by this project. All of it is opt-in.

- **Party**: create one with a short code, join by code, leave. The party ends
  when everyone has left. **Decided:** a code only requests a join; the
  leader approves each request (nothing about the party is shared before
  that). The leader may let friends of members skip approval. Codes are 6
  characters from an alphabet without lookalikes (no O/0, I/1), join attempts
  are rate-limited per connection, and a code dies with its party.
- Member status: online, away (game closed and app idle for 5 minutes),
  offline (no contact; removed after 2 minutes).
- Names (**decided**, default taken, the user had no preference): a display
  name the user types, stored locally, shown with a short tag derived from
  the friend code (`Name #7K2Q`). The RSI handle is never read or sent
  automatically. Names cannot be verified without accounts; the tag is what
  tells two same-named people apart.
- Shared per member: display name, ship, hull, shields, flight mode, speed,
  location, star system, game server.
  **Decided:** two switches on the social page, saved locally and applied to
  every party: "hide location" (only the star system is sent) and "hide game
  server". Others then see "location hidden" / "server hidden". The rest of
  the list is always shared with the party.
- Leader controls: squads, private mode (only the leader invites), removing
  members and blocking them from rejoining that party.
  **Decided (squads):** named sub-groups. The leader splits the party into
  named squads (e.g. Alpha, Bravo); members see their squad grouped first
  and can send presets/beacons to their squad only. Nothing else changes.
  Only the leader creates, renames and removes squads and assigns members;
  a member is in at most one squad, and may be in none. Squad names follow
  the display-name rules (24 characters, control and invisible characters
  stripped). Squads travel sealed inside the party like everything else:
  the relay learns no squad names or membership. Members who join later get
  the current squads; a member who leaves or is removed leaves their squad.
  The party list shows the viewer's squad first, then the other squads,
  then members in no squad. Presets, emotes and beacons can go to "my squad
  only" (a squad-only beacon goes to no friends).
- Preset messages and emotes only, no free text.
- Moderation (**decided**): none on the server in v1. The only free text is
  the display name, seen only by accepted friends and approved party members.
  Tools: the leader removes and blocks members; anyone can block a person
  locally (hides them, drops the friendship). Names are at most 24 characters
  with control and invisible characters stripped. No reports, no name lists,
  no moderators.
- Members at the same location are shown alongside the player.
- **Friends**: a friend code derived from a random install id, requests that
  need accepting, online presence, appear-offline, invites that expire if
  unanswered, join an open party or request to join a private one, an optional
  local "org" tag. **Decided: no accounts or sign-in in v1.** Identity is a
  random install id kept on the user's machine; the relay sees only a key
  derived from it. The friend list is stored locally. A transfer code moves
  the identity and friend list to another install directly. Losing the
  machine without a transfer code loses the friend code; friends re-add by
  code.
- **Beacons**: help requests in categories (medical, reinforcements, mining,
  fuel). **Decided: v1 sends them to friends and the party only.** No public
  or same-game-server beacons (the relay would match strangers by shard and
  advertise a stranded ship to anyone listening), and no org beacons (the org
  tag is self-declared and unverifiable without accounts). Receiving is off
  by default, per category. Accepting one joins the sender's party.
- Notification overlay on top of the game (**decided: in v1, on by
  default**, can be turned off, corner selectable). A layer-shell surface on
  the overlay layer over the game's monitor with no input and no focus. Shows
  only what needs attention: join requests (to the leader), friend invites,
  beacons from friends or the party. One toast, 5 seconds, no sound, not
  clickable; the user acts on it at the dashboard. Without layer-shell there
  is no overlay (never an ordinary window).
- Server keeps only live state in memory. **Decided:** no usage counts of any
  kind, no access logs, no stored IP addresses (held in memory only for
  per-connection rate limits, dropped on disconnect); error logs carry no
  keys, addresses or message sizes. Whatever host or proxy is picked later
  must run without access logs; the privacy notice says so.
- Encryption (**decided**): end to end. TLS to the relay, and inside it every
  party and friend payload (status, presets, beacons, names, invites) is
  sealed so the relay forwards opaque messages. Party: the leader's app sends
  the party key to each approved member, sealed to that member's key, and
  rolls a new key when someone is removed. Friends: a pair key agreed when a
  request is accepted. The relay still sees which install keys are connected,
  which party or friend links they belong to, and message sizes and timing.
  Crypto from audited crates: RustCrypto (MIT/Apache) for
  XChaCha20-Poly1305, HKDF and SHA-256; dalek (BSD-3) for X25519 and
  Ed25519. Protocol: `docs/RELAY.md`.

## 9. Housekeeping

- Self-update from the project's own release channel. **Decided:** releases
  are signed (Ed25519, minisign format) with a key kept offline; the public
  key is built into the app and an update whose signature does not verify is
  refused, whoever serves it. The app checks on start (on by default, can be
  turned off), shows the new version and changelog, and installs only when
  the user clicks. The check contacts the release host, which sees the
  user's IP address and app version; the privacy notice says so.
- Local crash/report bundle with personal data removed. **Decided: no upload
  endpoint.** The app writes a zip to `~/.local/share/sc-cockpit/reports/`
  (app log, version, desktop info, panic backtrace; username and home path
  replaced by `~`; no display names, friend codes or keys) and shows its
  contents as text. The user attaches it to a bug report themselves; the app
  never sends it.

## 10. Open decisions

- Target platform: **decided: Linux first** (the game under Wine,
  Wayland desktop). Windows support may follow; the telemetry client is the same.
- Licence: **decided: `MIT OR Apache-2.0`** (dual, the user picks;
  `LICENSE-MIT`, `LICENSE-APACHE`). Dependencies must be compatible with both,
  so no GPL. CIG's game data and names are not covered by this licence.
- Desktop independence: **decided**. Telemetry, `Game.log`, keybind
  files and `uinput` key sending work the same on any Linux desktop (X11 or
  Wayland, any compositor). Only two parts depend on the desktop and sit behind
  one small interface each: (1) keeping the dashboard window on top without
  taking keyboard focus, (2) knowing whether the game window has focus.
  Hyprland is the first implementation; X11/XWayland, KDE and GNOME can follow.
  No compositor-only drawing (e.g. a Hyprland-only overlay) and no compositor
  key sending (`sendshortcut`).
- Language and toolkit: **decided: Rust + GTK4** (gtk4-rs, the
  gtk4-layer-shell crate for no-focus panels). gRPC/protobuf, uinput and the
  3D view use Rust crates under MIT/Apache/BSD-style licences; GTK is LGPL,
  which is allowed (only GPL is excluded). The Python scripts in `research/`
  stay research tools and are ported, not shipped.
- Packaging: **decided: AppImage** for Linux. No sandbox, so the
  app can read `/proc`, the Wine prefix, `~/.config/starcitizen-lug`, the
  Hyprland socket and `/dev/uinput`. Self-update (SS9) replaces the AppImage from
  a release feed. **Decided:** releases are hosted on GitHub Releases of
  `Banon-Labs/sc-cockpit` (feed format and signing: `docs/RELEASES.md`); GitHub
  sees each update check's IP address and app version, and the privacy notice
  (`docs/PRIVACY.md`) says so. **Decided:** the AppImage carries the app and `gtk4-layer-shell` and
  uses the system's GTK 4 (4.12 or newer) and its Wayland and graphics
  libraries; it says so plainly on systems with an older GTK. The usual GTK
  bundler forces the X11 backend, which has no layer-shell, so the packaging
  script is this project's own (`packaging/build-appimage.sh`).
- Placement: **decided: both, the user picks**. Full-monitor mode
  (one monitor filled, no-focus layer; the pointer reaches it without crossing
  other windows) and panels anchored to monitor edges and corners, placed by
  the app. Because follow-mouse focus can move focus while the pointer crosses
  other windows, the app tells the user when panel mode is used with
  follow-mouse on, and corner panels sit flush against the edges by default
  (a gap over another window took focus from the game in the live test).
- Ship view: **decided: one generic, self-made 3D shape** (the same
  for every ship) turned by the attitude estimate. No CIG models or art. The
  speed, vertical speed and heading fields it uses are mapped from an in-game capture (`research/captures/flight1.log`).
- Social server: **decided: in v1** (SPEC §8). Opens new questions
  before it can be built: who hosts the relay and where, how sign-in works,
  moderation of presets and blocks, data kept and for how long, and the
  privacy notice. **Decided:** the relay runs on a small VPS the
  project owns, terminating TLS itself (`--tls-cert`/`--tls-key`) with no
  proxy in front, so nothing logs requests. The host name is picked before
  release. The rest of v1 must still work with the server off or
  unreachable, and nothing is sent until the user opts in.
