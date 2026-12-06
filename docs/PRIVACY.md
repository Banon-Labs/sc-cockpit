# Privacy notice

What sc-cockpit sends over the network, to whom, and how to turn it off.
Everything not listed here stays on your computer: telemetry from the game's
local port, `Game.log`, keybinds, settings, and report bundles (SPEC SS9: a
report is saved locally and never uploaded).

Each networked feature has its own section below.

## Update check

- **When:** each time the dashboard starts (on by default), when you click
  CHECK NOW in the UPDATE view, and when you run `sc-cockpit --check-update`.
  Turn the check on start off with the CHECK ON START button in the UPDATE
  view, or `update_check = false` in `~/.config/sc-cockpit/settings.toml`.
- **Who:** GitHub, which hosts the releases (github.com and the download host
  it redirects to).
- **What they see:** your IP address and your sc-cockpit version (sent as
  `User-Agent: sc-cockpit/<version>`). Nothing else is sent: no account, no
  identifier, no game data.
- **What is fetched:** the release feed and its signature; and only when you
  click INSTALL, the new AppImage and its signature.
- A build without a release key has self-update off and contacts nothing; it
  says "self-update is not set up in this build".

The dashboard shows this line next to the setting:

> The update check asks GitHub, which hosts the releases, for the release
> feed: GitHub sees your IP address and sc-cockpit version. Nothing else is
> sent.

## Social relay

Not written yet: the relay host is not decided (SPEC SS8, SS10). This section
will say who runs the relay, what it sees and keeps, and for how long, before
the relay is turned on for anyone. Until then nothing is sent to a relay
unless you opt in and name one yourself.
