# Releases and self-update

How a release is signed and published so the app's self-update (SPEC SS9)
accepts it. The code is `crates/core/src/update.rs` (feed, signatures,
replacement), `crates/app/src/update_net.rs` (HTTPS), `update_cmd.rs`
(`--check-update`, install) and `update_view.rs` (the dashboard's UPDATE view).

## The two built-in values

Both are constants at the top of `crates/core/src/update.rs`:

| Constant             | Value                                                                                          |
|----------------------|------------------------------------------------------------------------------------------------|
| `RELEASE_FEED_URL`   | `Some("https://github.com/Banon-Labs/sc-cockpit/releases/latest/download/sc-cockpit-feed.json")` |
| `RELEASE_PUBLIC_KEY` | `None` until the maintainer makes the release key (below)                                       |

While either is `None` the update check is off: nothing is contacted, and the
dashboard and `--check-update` say "self-update is not set up in this build".
The feed's signature is fetched from the feed URL with `.minisig` added.

`releases/latest/download/<asset>` is GitHub's stable link to an asset of the
latest release; it redirects to the asset of whichever release is latest.
Drafts and prereleases are not "latest" (GitHub's documentation; not tested
here), so a release is offered to users once it is published as a full
release.

## Trust

One Ed25519 minisign key signs every release. Its secret key stays offline;
its public key is `RELEASE_PUBLIC_KEY`, built into the app. The app refuses:

- a feed or AppImage whose signature does not verify with that key, or that
  was signed by another key, whoever serves it;
- a malformed signature, or a legacy (not prehashed) one;
- a signature whose trusted comment is not exactly the one below for that
  version. The trusted comment is covered by the signature, so this stops a
  validly signed older AppImage from being served in place of a newer one;
- a feed in a format other than 1, a version that is not semver, or URLs in
  the feed that are not https.

It offers a release only when the feed's version is newer (semver) than the
running build's `CARGO_PKG_VERSION`, and installs it only when the user clicks
INSTALL. INSTALL downloads the AppImage to `.<name>.sc-cockpit-update` next to
the running AppImage (`$APPIMAGE`), checks its signature, gives it the old
file's permissions and renames it over the old file in one step; the old file
stays until that rename. A copy not run as an AppImage (no `$APPIMAGE`) does
not replace itself and says so. The replaced file keeps its old name (e.g.
`sc-cockpit-0.1.0-x86_64.AppImage` now holds 0.2.0).

## Feed format

`sc-cockpit-feed.json`, an asset of each release:

```json
{
  "format": 1,
  "version": "0.2.0",
  "changelog": "What changed, as plain text.\nOne item per line.",
  "appimage": "https://github.com/Banon-Labs/sc-cockpit/releases/download/v0.2.0/sc-cockpit-0.2.0-x86_64.AppImage",
  "signature": "https://github.com/Banon-Labs/sc-cockpit/releases/download/v0.2.0/sc-cockpit-0.2.0-x86_64.AppImage.minisig"
}
```

| Field       | Meaning                                                             |
|-------------|---------------------------------------------------------------------|
| `format`    | Always `1` for this layout. A build refuses formats it does not know. |
| `version`   | The release's semver version, without a `v`.                        |
| `changelog` | Plain text shown above INSTALL.                                     |
| `appimage`  | https URL of the AppImage.                                          |
| `signature` | https URL of the AppImage's `.minisig`.                             |

Unknown extra fields are ignored. Limits: feed 256 KiB, each signature 4 KiB,
AppImage 1 GiB.

Trusted comments (exact text, set with `minisign -t`):

| File                     | Trusted comment            |
|--------------------------|----------------------------|
| the AppImage             | `sc-cockpit appimage 0.2.0` |
| `sc-cockpit-feed.json`   | `sc-cockpit feed 0.2.0`     |

## Making the release key (once, offline)

On the offline machine:

```sh
minisign -G -p sc-cockpit-release.pub -s sc-cockpit-release.key
```

The `.pub` file's second line (starting `RW`) is the public key: put it in
`RELEASE_PUBLIC_KEY` as `Some("RW...")` and commit. Keep the `.key` file and
its password offline. Losing it means users must install the next release by
hand with a new key built in.

## Signing and publishing a release

The example is version 0.2.0.

1. Set `version = "0.2.0"` in `crates/app/Cargo.toml`, commit, and build:
   `packaging/build-appimage.sh` makes
   `dist/sc-cockpit-0.2.0-x86_64.AppImage`.
2. Write `dist/sc-cockpit-feed.json` as above, with the URLs for tag `v0.2.0`.
3. On the offline machine, sign both files:

   ```sh
   minisign -S -s sc-cockpit-release.key -t "sc-cockpit appimage 0.2.0" -m sc-cockpit-0.2.0-x86_64.AppImage
   minisign -S -s sc-cockpit-release.key -t "sc-cockpit feed 0.2.0" -m sc-cockpit-feed.json
   ```

   Each writes `<file>.minisig` next to the file.
4. Check both before publishing:

   ```sh
   minisign -V -p sc-cockpit-release.pub -m sc-cockpit-0.2.0-x86_64.AppImage
   minisign -V -p sc-cockpit-release.pub -m sc-cockpit-feed.json
   ```

   Each should succeed and show the trusted comment from step 3.
5. Publish the four files as assets of one release:

   ```sh
   gh release create v0.2.0 --repo Banon-Labs/sc-cockpit --title "sc-cockpit 0.2.0" \
       --notes-file changelog.txt --latest \
       dist/sc-cockpit-0.2.0-x86_64.AppImage dist/sc-cockpit-0.2.0-x86_64.AppImage.minisig \
       dist/sc-cockpit-feed.json dist/sc-cockpit-feed.json.minisig
   ```

   `gh release create` makes a draft, uploads the assets, then publishes it.
   The release is offered to users only once it is published, because
   `releases/latest` does not include drafts. Do not use `--prerelease` or
   `--draft` for a release meant to be offered.

### Where the flags come from

- `minisign`: from the man page of minisign 0.12 (the version in Arch
  `extra`), `share/man/man1/minisign.1` at tag `0.12` of
  github.com/jedisct1/minisign: `-G` generate a key pair, `-S` sign, `-V`
  verify, `-p` public key file, `-s` secret key file, `-m` file, `-t` trusted
  comment, `-x` signature file (default `<file>.minisig`), `-l` sign in the
  legacy format. minisign is not installed on the machine this was written
  on, so these commands have **not been run**. The app refuses legacy
  signatures; the man page offers `-l` to opt into the legacy format, so the
  default is the prehashed one the app needs, but that inference is
  unchecked. The current development man page (master branch) differs (a
  `minisign2` key format and default names); if a newer minisign is used,
  read its man page first and check that it still writes Ed25519 `.minisig`
  files.
- `gh release create`: from `gh release create --help` (`--repo`, `--title`,
  `--notes-file`, `--latest`, `--draft`, `--prerelease`, asset files as
  arguments), checked on 2026-12-06.
