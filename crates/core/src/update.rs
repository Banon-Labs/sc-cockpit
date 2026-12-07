//! Self-update (SPEC §9): the release feed, its minisign signatures, the
//! version comparison and the replacement of the running AppImage.
//!
//! Everything here works on bytes and local files; the app fetches them
//! (`update_net` in the app crate). The feed format and the signing steps are
//! in `docs/RELEASES.md`.
//!
//! Trust: the feed (`<feed>`) and every AppImage are signed with one Ed25519
//! minisign key kept offline; its public key is [`RELEASE_PUBLIC_KEY`]. A
//! feed or AppImage whose signature does not verify with that key is refused,
//! whoever serves it. Each signature's trusted comment names what was signed
//! and its version (`sc-cockpit feed 0.2.0`, `sc-cockpit appimage 0.2.0`), so
//! an older signed AppImage served in place of a newer one is refused too.

use std::fs::{self, File};
use std::io::{Read, Write};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};

use minisign_verify::{PublicKey, Signature};
use semver::Version;
use serde::Deserialize;

// ---------------------------------------------------------------------------
// The two values a release build needs. While either is `None` the update
// check is off: nothing is contacted and the app says "self-update is not set
// up in this build".
// ---------------------------------------------------------------------------

/// Where the signed feed is published: the stable "latest release asset" URL
/// of the project's GitHub Releases. The feed's signature is at the same URL
/// with `.minisig` added.
pub const RELEASE_FEED_URL: Option<&str> = Some("https://github.com/Banon-Labs/sc-cockpit/releases/latest/download/sc-cockpit-feed.json");

/// The release public key: the base64 line of the maintainer's `minisign.pub`
/// (key id 593EFF381E17A031; also in `packaging/minisign.pub`). The secret key
/// is kept offline (`docs/RELEASES.md`).
pub const RELEASE_PUBLIC_KEY: Option<&str> = Some("RWQxoBceOP8+Wfx8zN9e2qhpd8jdKZGtwFrbTdBZ4fNvczCGbywxyjF1");

// ---------------------------------------------------------------------------

/// The one sentence shown wherever the update check would run.
pub const NOT_SET_UP: &str = "self-update is not set up in this build";

/// The feed format this build reads.
pub const FEED_FORMAT: u32 = 1;
/// Largest feed and signature file accepted.
pub const FEED_LIMIT: u64 = 256 * 1024;
pub const SIGNATURE_LIMIT: u64 = 4 * 1024;
/// Largest AppImage accepted.
pub const APPIMAGE_LIMIT: u64 = 1024 * 1024 * 1024;

/// A feed URL and the key its releases must be signed with.
#[derive(Clone)]
pub struct Trust {
    pub feed_url: String,
    key: PublicKey,
    /// The feed and the URLs in it must be https (always, except in tests
    /// that serve a release from 127.0.0.1).
    https_only: bool,
}

impl std::fmt::Debug for Trust {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Trust").field("feed_url", &self.feed_url).finish_non_exhaustive()
    }
}

impl Trust {
    /// `key` is the base64 public key (the `RW...` line of `minisign.pub`).
    pub fn new(feed_url: &str, key: &str) -> Result<Trust, String> {
        if !feed_url.starts_with("https://") {
            return Err(format!("release feed {feed_url} is not https"));
        }
        Ok(Trust { https_only: true, ..Trust::with_any_scheme(feed_url, key)? })
    }

    /// As `new`, but plain-http URLs pass: only for tests that serve a
    /// release from 127.0.0.1. The signatures are checked the same way.
    #[doc(hidden)]
    pub fn with_any_scheme(feed_url: &str, key: &str) -> Result<Trust, String> {
        let key = PublicKey::from_base64(key.trim()).map_err(|e| format!("release public key: {e}"))?;
        Ok(Trust { feed_url: feed_url.to_owned(), key, https_only: false })
    }

    /// The feed's signature file.
    pub fn feed_signature_url(&self) -> String {
        format!("{}.minisig", self.feed_url)
    }

    /// The built-in feed and key; `Err` says what is missing (and starts with
    /// [`NOT_SET_UP`]) or that a set value is broken.
    pub fn built_in() -> Result<Trust, String> {
        built_in_from(RELEASE_FEED_URL, RELEASE_PUBLIC_KEY)
    }
}

fn built_in_from(feed: Option<&str>, key: Option<&str>) -> Result<Trust, String> {
    match (feed, key) {
        (Some(f), Some(k)) => Trust::new(f, k),
        (None, None) => Err(format!("{NOT_SET_UP} (no release feed and no release public key built in)")),
        (None, Some(_)) => Err(format!("{NOT_SET_UP} (no release feed built in)")),
        (Some(_), None) => Err(format!("{NOT_SET_UP} (no release public key built in)")),
    }
}

/// The release feed (`docs/RELEASES.md`).
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Feed {
    pub format: u32,
    pub version: String,
    pub changelog: String,
    /// The AppImage's URL (https).
    pub appimage: String,
    /// The AppImage's `.minisig` URL (https).
    pub signature: String,
}

/// The trusted comment the feed's signature must carry.
pub fn feed_comment(version: &str) -> String {
    format!("sc-cockpit feed {version}")
}

/// The trusted comment an AppImage's signature must carry.
pub fn appimage_comment(version: &str) -> String {
    format!("sc-cockpit appimage {version}")
}

fn signature(text: &[u8]) -> Result<Signature, String> {
    let text = std::str::from_utf8(text).map_err(|_| "the signature is not text".to_owned())?;
    Signature::decode(text).map_err(|e| format!("the signature is malformed: {e}"))
}

fn sig_error(what: &str, e: minisign_verify::Error) -> String {
    match e {
        minisign_verify::Error::UnexpectedKeyId => format!("{what}: signed with a different key than this build trusts; refused"),
        minisign_verify::Error::UnexpectedAlgorithm | minisign_verify::Error::UnsupportedLegacyMode => {
            format!("{what}: legacy (not prehashed) signature; refused")
        }
        e => format!("{what}: signature does not verify ({e}); refused"),
    }
}

/// Check the feed's signature, then read it. Nothing in an unverified feed is used.
pub fn read_feed(trust: &Trust, body: &[u8], sig: &[u8]) -> Result<Feed, String> {
    let s = signature(sig).map_err(|e| format!("release feed: {e}; refused"))?;
    trust.key.verify(body, &s, false).map_err(|e| sig_error("release feed", e))?;
    let feed: Feed = serde_json::from_slice(body).map_err(|e| format!("release feed: {e}"))?;
    if feed.format != FEED_FORMAT {
        return Err(format!("release feed: format {} (this build reads format {FEED_FORMAT}); update by hand", feed.format));
    }
    Version::parse(&feed.version).map_err(|e| format!("release feed: version {:?}: {e}", feed.version))?;
    if s.trusted_comment() != feed_comment(&feed.version) {
        return Err(format!("release feed: signed comment {:?} does not match version {}; refused", s.trusted_comment(), feed.version));
    }
    for u in [&feed.appimage, &feed.signature] {
        if trust.https_only && !u.starts_with("https://") {
            return Err(format!("release feed: {u} is not https; refused"));
        }
    }
    Ok(feed)
}

/// What the feed means for the version running.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    /// The feed's version is not newer.
    UpToDate { latest: String },
    Newer(Feed),
}

pub fn judge(feed: Feed, current: &str) -> Result<Verdict, String> {
    let cur = Version::parse(current).map_err(|e| format!("this build's version {current:?}: {e}"))?;
    let new = Version::parse(&feed.version).map_err(|e| format!("release feed: version {:?}: {e}", feed.version))?;
    Ok(if new > cur { Verdict::Newer(feed) } else { Verdict::UpToDate { latest: feed.version } })
}

/// Check `file` against the signature text `sig` for AppImage `version`.
pub fn verify_appimage(trust: &Trust, file: &Path, sig: &[u8], version: &str) -> Result<(), String> {
    let s = signature(sig).map_err(|e| format!("AppImage: {e}; refused"))?;
    let mut v = trust.key.verify_stream(&s).map_err(|e| sig_error("AppImage", e))?;
    let mut f = File::open(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(|e| format!("{}: {e}", file.display()))?;
        if n == 0 {
            break;
        }
        v.update(&buf[..n]);
    }
    v.finalize().map_err(|e| sig_error("AppImage", e))?;
    if s.trusted_comment() != appimage_comment(version) {
        return Err(format!("AppImage: signed comment {:?} is not {:?}; refused", s.trusted_comment(), appimage_comment(version)));
    }
    Ok(())
}

/// The AppImage to replace: `$APPIMAGE`, which the AppImage runtime sets to
/// the image's own path. Without it the app is not running as an AppImage
/// and does not replace itself.
pub fn target(appimage_env: Option<std::ffi::OsString>) -> Result<PathBuf, String> {
    let Some(p) = appimage_env.filter(|v| !v.is_empty()).map(PathBuf::from) else {
        return Err("not running as an AppImage ($APPIMAGE is unset), so the app does not replace itself; update this copy the way it was installed".into());
    };
    if !p.is_absolute() {
        return Err(format!("$APPIMAGE is {}, not an absolute path; not replacing it", p.display()));
    }
    let m = fs::metadata(&p).map_err(|e| format!("$APPIMAGE {}: {e}", p.display()))?;
    if !m.is_file() {
        return Err(format!("$APPIMAGE {} is not a file; not replacing it", p.display()));
    }
    Ok(p)
}

/// The download's file, next to the AppImage so the final rename stays on one
/// file system.
pub fn temp_path(target: &Path) -> PathBuf {
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    target.with_file_name(format!(".{name}.sc-cockpit-update"))
}

/// A new, empty download file next to `target` (a leftover from an earlier
/// try is removed first). Only the owner can read it until it is verified.
pub fn create_temp(target: &Path) -> Result<(PathBuf, File), String> {
    let tmp = temp_path(target);
    match fs::remove_file(&tmp) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{}: {e}", tmp.display())),
        _ => {}
    }
    let f = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)
        .map_err(|e| format!("cannot write next to the AppImage ({}): {e}", tmp.display()))?;
    fs::set_permissions(&tmp, fs::Permissions::from_mode(0o600)).map_err(|e| format!("{}: {e}", tmp.display()))?;
    Ok((tmp, f))
}

/// Verify the downloaded `tmp`, give it the old file's permissions and rename
/// it over `target`. The old AppImage stays in place until the rename, which
/// replaces it in one step; on any failure `tmp` is removed and `target` is
/// untouched. A running copy keeps working: it holds the old file open.
pub fn replace(trust: &Trust, target: &Path, tmp: &Path, sig: &[u8], version: &str) -> Result<(), String> {
    let r = (|| {
        verify_appimage(trust, tmp, sig, version)?;
        let mode = fs::metadata(target).map(|m| m.permissions().mode() & 0o7777).unwrap_or(0o755) | 0o500;
        fs::set_permissions(tmp, fs::Permissions::from_mode(mode)).map_err(|e| format!("{}: {e}", tmp.display()))?;
        File::open(tmp).and_then(|f| f.sync_all()).map_err(|e| format!("{}: {e}", tmp.display()))?;
        fs::rename(tmp, target).map_err(|e| format!("replacing {}: {e}", target.display()))?;
        if let Some(d) = target.parent() {
            let _ = File::open(d).and_then(|f| f.sync_all());
        }
        Ok(())
    })();
    if r.is_err() {
        let _ = fs::remove_file(tmp);
    }
    r
}

/// Write `chunk` to the download, refusing to grow past `limit`.
pub fn append(f: &mut File, written: &mut u64, chunk: &[u8], limit: u64) -> Result<(), String> {
    *written += chunk.len() as u64;
    if *written > limit {
        return Err(format!("download is larger than {limit} bytes; refused"));
    }
    f.write_all(chunk).map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    /// A release key made for the test with the `minisign` crate (same
    /// format as the minisign tool), and a matching `Trust`.
    struct Keys {
        pair: minisign::KeyPair,
        trust: Trust,
    }

    fn keys() -> Keys {
        let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let trust = Trust::new("https://example.invalid/feed.json", &pair.pk.to_base64()).unwrap();
        Keys { pair, trust }
    }

    fn sign(k: &Keys, data: &[u8], comment: &str) -> Vec<u8> {
        minisign::sign(Some(&k.pair.pk), &k.pair.sk, Cursor::new(data), Some(comment), None).unwrap().into_string().into_bytes()
    }

    fn feed_json(version: &str) -> Vec<u8> {
        format!(
            r#"{{"format":1,"version":"{version}","changelog":"Faster.\nFixes.","appimage":"https://example.invalid/sc-cockpit-{version}-x86_64.AppImage","signature":"https://example.invalid/sc-cockpit-{version}-x86_64.AppImage.minisig"}}"#
        )
        .into_bytes()
    }

    #[test]
    fn not_set_up_until_both_values_are_there() {
        for (f, k) in [(None, None), (Some("https://x.invalid/f.json"), None), (None, Some("RWQ"))] {
            let e = built_in_from(f, k).unwrap_err();
            assert!(e.starts_with(NOT_SET_UP), "{e}");
        }
        let k = keys();
        assert!(built_in_from(Some("https://x.invalid/f.json"), Some(&k.pair.pk.to_base64())).is_ok());
        assert!(built_in_from(Some("http://x.invalid/f.json"), Some(&k.pair.pk.to_base64())).is_err());
        assert!(built_in_from(Some("https://x.invalid/f.json"), Some("not a key")).is_err());
    }

    #[test]
    fn built_in_values_are_valid_when_set() {
        if let Some(f) = RELEASE_FEED_URL {
            assert!(f.starts_with("https://"), "{f}");
        }
        if let (Some(f), Some(k)) = (RELEASE_FEED_URL, RELEASE_PUBLIC_KEY) {
            Trust::new(f, k).expect("the built-in feed URL and key");
        } else {
            assert!(Trust::built_in().unwrap_err().starts_with(NOT_SET_UP));
        }
    }

    #[test]
    fn good_feed_is_read() {
        let k = keys();
        let body = feed_json("0.2.0");
        let f = read_feed(&k.trust, &body, &sign(&k, &body, "sc-cockpit feed 0.2.0")).unwrap();
        assert_eq!(f.version, "0.2.0");
        assert_eq!(f.changelog, "Faster.\nFixes.");
        assert_eq!(k.trust.feed_signature_url(), "https://example.invalid/feed.json.minisig");
    }

    #[test]
    fn bad_feeds_are_refused() {
        let k = keys();
        let other = keys();
        let body = feed_json("0.2.0");
        let sig = sign(&k, &body, "sc-cockpit feed 0.2.0");
        // Tampered body.
        let mut t = body.clone();
        let i = t.windows(6).position(|w| w == b"Faster").unwrap();
        t[i] = b'f';
        assert!(read_feed(&k.trust, &t, &sig).unwrap_err().contains("does not verify"));
        // Signed by another key.
        assert!(read_feed(&k.trust, &body, &sign(&other, &body, "sc-cockpit feed 0.2.0")).unwrap_err().contains("different key"));
        // Malformed signature.
        assert!(read_feed(&k.trust, &body, b"untrusted comment: x\nnot base64\n").unwrap_err().contains("malformed"));
        assert!(read_feed(&k.trust, &body, b"").is_err());
        // Signed, but for another version.
        assert!(read_feed(&k.trust, &body, &sign(&k, &body, "sc-cockpit feed 0.1.9")).unwrap_err().contains("does not match"));
        // Trusted comment altered after signing.
        let s = String::from_utf8(sig.clone()).unwrap().replace("feed 0.2.0", "feed 0.2.1");
        assert!(read_feed(&k.trust, &body, s.as_bytes()).is_err());
        // Signed, but asks for a plain-http download.
        let http = String::from_utf8(body.clone()).unwrap().replace("\"appimage\":\"https", "\"appimage\":\"http");
        assert!(read_feed(&k.trust, http.as_bytes(), &sign(&k, http.as_bytes(), "sc-cockpit feed 0.2.0")).unwrap_err().contains("not https"));
        // Signed, but a format this build does not know.
        let f2 = String::from_utf8(body).unwrap().replace("\"format\":1", "\"format\":2");
        assert!(read_feed(&k.trust, f2.as_bytes(), &sign(&k, f2.as_bytes(), "sc-cockpit feed 0.2.0")).unwrap_err().contains("format 2"));
    }

    #[test]
    fn versions() {
        let k = keys();
        let feed = |v: &str| {
            let b = feed_json(v);
            read_feed(&k.trust, &b, &sign(&k, &b, &feed_comment(v))).unwrap()
        };
        assert!(matches!(judge(feed("0.2.0"), "0.1.0").unwrap(), Verdict::Newer(_)));
        assert!(matches!(judge(feed("0.1.10"), "0.1.9").unwrap(), Verdict::Newer(_)));
        assert_eq!(judge(feed("0.1.0"), "0.1.0").unwrap(), Verdict::UpToDate { latest: "0.1.0".into() });
        assert!(matches!(judge(feed("0.0.9"), "0.1.0").unwrap(), Verdict::UpToDate { .. }));
        assert!(matches!(judge(feed("0.2.0-rc.1"), "0.2.0").unwrap(), Verdict::UpToDate { .. }));
        assert!(matches!(judge(feed("0.2.0"), "0.2.0-rc.1").unwrap(), Verdict::Newer(_)));
        assert!(judge(feed("0.2.0"), "nonsense").is_err());
        let b = br#"{"format":1,"version":"2","changelog":"","appimage":"https://a","signature":"https://b"}"#;
        assert!(read_feed(&k.trust, b, &sign(&k, b, "sc-cockpit feed 2")).is_err());
        assert!(judge(feed(env!("CARGO_PKG_VERSION")), env!("CARGO_PKG_VERSION")).is_ok());
    }

    fn appimage(dir: &Path, content: &[u8]) -> PathBuf {
        let p = dir.join("sc-cockpit-0.1.0-x86_64.AppImage");
        fs::write(&p, content).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        p
    }

    fn download(target: &Path, content: &[u8]) -> PathBuf {
        let (tmp, mut f) = create_temp(target).unwrap();
        let mut n = 0;
        append(&mut f, &mut n, content, APPIMAGE_LIMIT).unwrap();
        tmp
    }

    #[test]
    fn good_appimage_replaces_the_old_one() {
        let k = keys();
        let d = tempfile::tempdir().unwrap();
        let target = appimage(d.path(), b"old image");
        let new = b"new image bytes".repeat(10_000);
        let tmp = download(&target, &new);
        assert_eq!(tmp, d.path().join(".sc-cockpit-0.1.0-x86_64.AppImage.sc-cockpit-update"));
        assert_eq!(fs::metadata(&tmp).unwrap().permissions().mode() & 0o777, 0o600);
        // A running copy holds the old file open; it keeps reading the old bytes.
        let mut held = File::open(&target).unwrap();
        replace(&k.trust, &target, &tmp, &sign(&k, &new, "sc-cockpit appimage 0.2.0"), "0.2.0").unwrap();
        assert_eq!(fs::read(&target).unwrap(), new);
        assert_eq!(fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o755);
        assert!(!tmp.exists());
        let mut old = Vec::new();
        held.read_to_end(&mut old).unwrap();
        assert_eq!(old, b"old image");
    }

    #[test]
    fn bad_appimages_leave_the_old_one() {
        let k = keys();
        let other = keys();
        let d = tempfile::tempdir().unwrap();
        let target = appimage(d.path(), b"old image");
        let new = b"new image".to_vec();
        let good = sign(&k, &new, "sc-cockpit appimage 0.2.0");
        let mut tampered = new.clone();
        tampered[0] ^= 1;
        let cases: Vec<(Vec<u8>, Vec<u8>, &str)> = vec![
            (tampered, good.clone(), "does not verify"),
            (new.clone(), sign(&other, &new, "sc-cockpit appimage 0.2.0"), "different key"),
            (new.clone(), b"untrusted comment: x\nRWQ!!!\n".to_vec(), "malformed"),
            (new.clone(), sign(&k, &new, "sc-cockpit appimage 0.1.5"), "is not"),
            (new.clone(), sign(&k, &new, "sc-cockpit feed 0.2.0"), "is not"),
        ];
        for (content, sig, want) in cases {
            let tmp = download(&target, &content);
            let e = replace(&k.trust, &target, &tmp, &sig, "0.2.0").unwrap_err();
            assert!(e.contains(want), "{e} (wanted {want})");
            assert!(!tmp.exists(), "the refused download is removed");
            assert_eq!(fs::read(&target).unwrap(), b"old image");
        }
    }

    #[test]
    fn download_limit() {
        let d = tempfile::tempdir().unwrap();
        let target = appimage(d.path(), b"old");
        let (_tmp, mut f) = create_temp(&target).unwrap();
        let mut n = 0;
        append(&mut f, &mut n, &[0; 10], 16).unwrap();
        assert!(append(&mut f, &mut n, &[0; 10], 16).is_err());
        // A leftover download from an earlier try is replaced.
        let (tmp, _) = create_temp(&target).unwrap();
        assert_eq!(fs::metadata(tmp).unwrap().len(), 0);
    }

    #[test]
    fn only_an_appimage_replaces_itself() {
        assert!(target(None).unwrap_err().contains("not running as an AppImage"));
        assert!(target(Some("".into())).unwrap_err().contains("not running as an AppImage"));
        assert!(target(Some("relative.AppImage".into())).is_err());
        let d = tempfile::tempdir().unwrap();
        assert!(target(Some(d.path().as_os_str().to_owned())).unwrap_err().contains("not a file"));
        assert!(target(Some(d.path().join("missing").into_os_string())).is_err());
        let p = appimage(d.path(), b"x");
        assert_eq!(target(Some(p.clone().into_os_string())).unwrap(), p);
    }
}
