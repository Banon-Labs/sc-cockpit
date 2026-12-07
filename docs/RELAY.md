# Relay protocol

The relay forwards messages between installs for parties, friends and beacons
(SPEC SS8). It keeps live state in memory only, stores nothing, logs no
addresses, and cannot read what it forwards: every payload between people is
sealed end to end. This file is the protocol; `crates/social` implements the
client side and the shared types, `crates/relay` the server.

## Identity

- Each install makes a random 32-byte **seed** once and keeps it in
  `$XDG_DATA_HOME/sc-cockpit/identity` (mode 0600). It never leaves the
  machine except inside a transfer code.
- From the seed: an **Ed25519 signing key** (identity) and an **X25519 key**
  (sealing), via HKDF-SHA256 with distinct labels. The relay sees only the two
  public keys.
- **Friend code**: the first 40 bits of SHA-256(identity public key), as 8
  characters of the code alphabet. **Tag**: its first 4 characters, shown after
  the display name (`Name #7K2Q`).
- **Code alphabet**: `23456789ABCDEFGHJKLMNPQRSTUVWXYZ` (32 symbols, no 0/O,
  1/I). Input is upper-cased; `0`, `O` read as invalid, not guessed.
- **Transfer code**: the seed and the friend list, sealed with a key from a
  random 10-character code the user copies to the new install. Not relay
  traffic: the user moves the file. `sc-cockpit --transfer-export FILE`
  writes it and prints the code; `sc-cockpit --transfer-import FILE --code
  CODE` installs it (a different identity already there is replaced only
  with `--force`). File: `"sc-cockpit transfer v1\n" || rounds (u32 LE) ||
  salt (16 bytes) || sealed`, sealed as under "Sealing" with the magic line
  as associated data and the key PBKDF2-HMAC-SHA256(code, salt, rounds),
  300 000 rounds (the code has only 50 bits).

## Transport

- WebSocket, binary frames, one message per frame, `postcard` encoding of the
  `ClientMsg` / `ServerMsg` enums in `crates/social/src/wire.rs`.
- TLS: the relay terminates it itself (`--tls-cert`, `--tls-key`, PEM), so
  no proxy and no proxy access log is needed; without them it speaks plain
  `ws://` for local tests. Clients check the certificate against the system
  store (rustls, ring). `sc-cockpit --relay-check URL` tests a relay without
  sending anything.
- Frames over 16 KiB close the connection.

## Session

1. Server sends `Challenge { nonce }` (32 random bytes).
2. Client sends `Hello { identity, sealing, sig, visible }`: `sig` is the
   identity key's signature over `"sc-cockpit relay v1" || nonce || sealing`.
   `visible = false` is "appear offline": the relay answers presence queries
   for this key with offline and does not resolve its friend code.
3. Server replies `Welcome { parties }` or `Refused { reason }` and closes.
   `parties` lists the parties still held for this identity (see "Offline
   members"); the client drops any other party it remembers.

One connection per identity: a second `Hello` with the same key replaces the
first.

## Friends

- `Lookup { code }` -> `Found { identity, sealing }` when a visible install
  with that friend code is online, else `NotFound`. Rate-limited.
- Everything between two friends is a `Direct { to, blob }`: `blob` is sealed
  with the **pair key**, HKDF-SHA256 over the X25519 shared secret of the two
  sealing keys, salted with both identity keys in sorted order. The relay
  delivers it as `DirectFrom { from, blob }` if `to` is online, else replies
  `Undelivered { to }`. Nothing is queued.
- Inside the blob (`payload::Direct` in `crates/social`): friend request
  (no name in it: display names are seen only by accepted friends, SPEC
  SS8), accept (with the accepter's name), name (the requester's name,
  sent once the accept arrives, and to each friend when they come online so
  renames reach them; taken only from friends), decline, unfriend, status (online/away, the party id the sender is in
  and whether it is open; sent to online friends whenever it changes, not
  at all while appearing offline; a friend's JOIN PARTY then sends
  `JoinById`, which the leader still approves),
  invite (party id and code, expires after 10 minutes), ask-to-join, beacon.
- Joining a friend's party (open or private, SPEC SS8): the asker sends
  `JoinById` for the party id from the friend's status, so the relay queues
  an ordinary join request for the leader, and `AskToJoin { party }` to the
  friend, who is told (and, see below, can vouch). The leader always
  decides.
- Vouching and "friends of members skip approval" (SPEC SS8, leader's
  option, off by default): a member who gets `AskToJoin` from a friend
  sends the leader `Vouch { party, who }` (sealed `Direct`; the leader
  vouches for its own friends itself). The leader's app shows a join request
  as "friend of ..." and, when the leader has turned the option on, admits
  a vouched request (and its own friends) with an ordinary `Admit`. The
  option lives only in the leader's app; the relay knows nothing of it and
  still admits only on the leader's `Admit`.
- Beacons to friends carry the sender's party id (or none). Accepting one
  does the same as joining a friend's party: `JoinById` plus `AskToJoin` to
  the sender; the leader approves. Party beacons go inside `ToParty`.
- `Watch { identities }` -> the relay sends `Presence { identity, online }` now
  and on every change for those keys (online means connected and visible).
  The relay learns the watcher's friend list this way; SPEC SS8 accepts that.

## Parties

- `CreateParty { open }` -> `PartyCreated { party, code }`. The creator is the
  leader. `code` is 6 characters of the code alphabet, `None` when the party
  is private (`open = false`).
- `JoinByCode { code }`: the relay forwards `JoinRequest { party, from,
  sealing }` to the leader and replies `JoinPending`; a wrong code replies
  `NoSuchParty`. At most 5 attempts per minute per connection; blocked keys
  get `NoSuchParty` too.
- `JoinById { party }`: the same request for a party known by its id, which
  a friend handed over sealed (invite, status, beacon). It works for private
  parties too; the leader still decides. Same rate limit as `JoinByCode`; an
  unknown id or a blocked key gets `NoSuchParty`. Party ids are 16 random
  bytes, so they cannot be guessed.
- Invites (`Direct::Invite`, sealed): in a private party only the leader
  invites. The receiver keeps an invite at most 10 minutes (it counts from
  receipt); accepting sends `JoinById`. A leader's own invite is its
  approval: its app admits that friend's join request without asking again
  until the invite expires. An invite from another member brings the leader
  an ordinary join request.
- `Admit { party, member }` (leader only): the relay adds the member and tells
  everyone `Members { party, leader, members }`. The leader then sends the
  party key to the new member in a `Direct` (sealed with their pair key).
- `Decline { party, member }`, `Remove { party, member, block }` (leader only).
  After a removal the leader makes a new party key (next **epoch**) and sends
  it to each remaining member by `Direct`.
- `Leave { party }`. When the leader leaves, the longest-standing member
  becomes leader. The party ends when the last member leaves; its code dies
  with it.
- `ToParty { party, epoch, blob }` -> every other member gets `FromParty {
  party, from, epoch, blob }`. `blob` is sealed with the party key of that
  epoch: status, presets, emotes, beacons, squads (below).
- `SetOpen { party, open }` (leader only): private mode on or off; turning it
  on drops the code.

### Squads (SPEC SS8)

Squads are not relay state: the relay has no squad messages and knows
nothing of them. They travel inside `ToParty` blobs (`payload::PartyMsg`
in `crates/social`):

- `Squads(list)`: the leader's whole squad list, each squad an `id`
  (stays the same across renames), a name (cleaned like a display name, at
  most 24 characters) and the identity keys of its members. At most 8
  squads; a member in more than one counts in the first. Members take it
  only from the current leader and drop non-members from it. The leader
  sends it on every change, to newcomers right after their party key
  (to the whole party), to members back in contact after a drop, and after
  a removal on the new epoch. Every member also takes a member who leaves
  out of their squad by itself.
- `ToSquad { squad, say }`: a preset, emote or beacon for the sender's own
  squad. It is sealed with the one party key and goes to every member like
  any `ToParty`; a receiver shows it only when both it and the sender are in
  squad `squad` by the receiver's current list, and drops it otherwise
  (members outside the squad can technically open it).
- What the relay can tell: it cannot read whether a `ToParty` is
  party-wide, squad-only or a squad list, and squad-only messages go to
  every member, so delivery does not give it away. Only the size differs:
  a squad-only preset, emote or beacon is a few bytes longer than the
  party-wide one, and a squad list grows with its names and members, so the
  relay could guess from message sizes (SPEC SS8 already accepts that it
  sees sizes and timing).

### Offline members (SPEC SS8: online, away, offline)

- When a member's connection drops, the relay keeps it in its parties for
  2 minutes and tells the others: `Members` carries `offline`, the members
  with no contact. Party messages are not forwarded to them meanwhile.
- If it reconnects within the 2 minutes, `Welcome { parties }` names those
  parties and every member gets a fresh `Members`. The leader's app re-sends
  the current party key to a member coming back, in case the key rolled
  while it was gone.
- After 2 minutes the relay removes it as if it had left (the leader rolls
  the key). A party whose members are all offline ends when the last one
  expires. When the leader leaves, the longest-standing connected member
  leads.
- Away (game closed and the app idle for 5 minutes) is not relay state: it
  travels sealed in each member's status (`MemberStatus.away`).

## Sealing

XChaCha20-Poly1305 with a random 24-byte nonce prefixed to the ciphertext.
Associated data binds the context: `"direct" || from || to` for pair blobs,
`"party" || party || epoch || from` for party blobs. A blob that fails to open
is dropped.

## Limits

Per connection: 20 messages a second on average with bursts of 40, 5 code
lookups and 5 join-by-code attempts a minute, up to 500 watched keys, at most
16 members per party, at most 4 parties per connection. Exceeding a limit replies `Limited` (or closes the connection for
oversized frames).

## What the relay holds, in memory only

Connected keys and their sockets, visibility, watch lists, parties (id, code,
leader, members, blocked keys), rate-limit counters, and each connection's
IP address only as long as the connection lives (for limits). No logs of any
of it; errors are logged without keys, addresses or sizes.
