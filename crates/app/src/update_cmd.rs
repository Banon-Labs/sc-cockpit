//! Self-update (SPEC §9): `--check-update` and the work behind the dashboard's
//! UPDATE view. The check fetches the signed release feed; INSTALL downloads
//! the AppImage next to the running one, checks its signature and replaces
//! it. While this build has no release key (`sc_cockpit_core::update`) nothing
//! is contacted and both say "self-update is not set up in this build".

use std::path::PathBuf;

use gtk::glib;
use sc_cockpit_core::update::{self, Feed, Trust, Verdict};

use crate::update_net::Client;

/// One line of the privacy notice (docs/PRIVACY.md), shown next to the setting.
pub const PRIVACY_LINE: &str = "The update check asks GitHub, which hosts the releases, for the release feed: GitHub sees your IP address and sc-cockpit version. Nothing else is sent.";

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");

/// What a check found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Found {
    /// Self-update is off in this build: the reason. Nothing was contacted.
    NotSetUp(String),
    /// The feed URL itself is a 404: no release has been published yet.
    NoRelease,
    UpToDate { latest: String },
    Newer(Feed),
}

/// Whether `err` (from fetching the feed) says the feed URL is missing:
/// GitHub's "latest release asset" URL is a plain 404, with no redirect,
/// while the project has no release. A 404 after a redirect is a release
/// that lacks the feed, which stays an error.
fn no_release_yet(err: &str, feed_url: &str) -> bool {
    err == format!("{feed_url}: HTTP 404 Not Found")
}

fn runtime() -> Result<tokio::runtime::Runtime, String> {
    tokio::runtime::Builder::new_current_thread().enable_all().build().map_err(|e| e.to_string())
}

async fn check_with(client: &Client, trust: &Trust, current: &str) -> Result<Verdict, String> {
    let body = client.get_bytes(&trust.feed_url, update::FEED_LIMIT).await?;
    let sig = client.get_bytes(&trust.feed_signature_url(), update::SIGNATURE_LIMIT).await?;
    let feed = update::read_feed(trust, &body, &sig)?;
    update::judge(feed, current)
}

/// Download, verify and put the new AppImage in place of `target`.
async fn install_with(client: &Client, trust: &Trust, target: &std::path::Path, feed: &Feed) -> Result<(), String> {
    let sig = client.get_bytes(&feed.signature, update::SIGNATURE_LIMIT).await?;
    let (tmp, mut file) = update::create_temp(target)?;
    let mut written = 0;
    let got = client.get(&feed.appimage, update::APPIMAGE_LIMIT, |chunk| update::append(&mut file, &mut written, chunk, update::APPIMAGE_LIMIT)).await;
    drop(file);
    if let Err(e) = got {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    update::replace(trust, target, &tmp, &sig, &feed.version)
}

/// Look for a newer release (blocking). Contacts nothing when not set up.
pub fn check() -> Result<Found, String> {
    let trust = match Trust::built_in() {
        Ok(t) => t,
        Err(e) => return Ok(Found::NotSetUp(e)),
    };
    let client = Client::new()?;
    Ok(match runtime()?.block_on(check_with(&client, &trust, CURRENT)) {
        Ok(Verdict::UpToDate { latest }) => Found::UpToDate { latest },
        Ok(Verdict::Newer(f)) => Found::Newer(f),
        Err(e) if update::RELEASE_FEED_URL.is_some_and(|u| no_release_yet(&e, u)) => Found::NoRelease,
        Err(e) => return Err(e),
    })
}

/// The AppImage this run would replace, or why it would not.
pub fn target() -> Result<PathBuf, String> {
    update::target(std::env::var_os("APPIMAGE"))
}

/// Install `feed`'s AppImage over the running one (blocking). Returns the path replaced.
pub fn install(feed: &Feed) -> Result<PathBuf, String> {
    let trust = Trust::built_in()?;
    let target = target()?;
    let client = Client::new()?;
    runtime()?.block_on(install_with(&client, &trust, &target, feed))?;
    Ok(target)
}

pub fn installed_note(version: &str, path: &std::path::Path) -> String {
    format!("installed sc-cockpit {version} into {}; restart the dashboard to use it", path.display())
}

/// What a check found, as lines for the command line and the dashboard.
pub fn describe(found: &Found) -> Vec<String> {
    match found {
        Found::NotSetUp(why) => vec![format!("{why}; nothing was contacted")],
        Found::NoRelease => vec![format!("no sc-cockpit release has been published yet (this is {CURRENT})")],
        Found::UpToDate { latest } => vec![format!("sc-cockpit {CURRENT} is up to date (latest release: {latest})")],
        Found::Newer(f) => vec![format!("sc-cockpit {} is available (this is {CURRENT})", f.version), "changelog:".into(), f.changelog.clone()],
    }
}

/// `--check-update`: report what a check finds and what INSTALL would do. Installs nothing.
pub fn run_cli() -> glib::ExitCode {
    if let Err(e) = Trust::built_in() {
        println!("{e}; nothing was contacted");
        return glib::ExitCode::SUCCESS;
    }
    if !crate::install::choice().update_check {
        println!("(the check on start is off in settings.toml; checking because you asked)");
    }
    println!("{PRIVACY_LINE}");
    let found = match check() {
        Ok(f) => f,
        Err(e) => {
            eprintln!("update check: {e}");
            return glib::ExitCode::FAILURE;
        }
    };
    for l in describe(&found) {
        println!("{l}");
    }
    if let Found::Newer(f) = &found {
        match target() {
            Ok(p) => println!("INSTALL in the dashboard would download {}, check its signature against the key built into this build, and replace {} (the old file stays until the new one is in place)", f.appimage, p.display()),
            Err(e) => println!("INSTALL would not replace anything: {e}"),
        }
    }
    glib::ExitCode::SUCCESS
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::update_net::tests::{chunked, ok, redirect, serve_with};
    use std::collections::BTreeMap;
    use std::io::Cursor;
    use std::sync::{Arc, Mutex};
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn only_a_plain_404_of_the_feed_means_no_release_yet() {
        let u = "https://github.com/o/r/releases/latest/download/f.json";
        assert!(no_release_yet(&format!("{u}: HTTP 404 Not Found"), u));
        // A release without the feed: the 404 is at the redirected URL.
        assert!(!no_release_yet("https://github.com/o/r/releases/download/v1/f.json: HTTP 404 Not Found", u));
        assert!(!no_release_yet(&format!("{u}: HTTP 500 Internal Server Error"), u));
        assert_eq!(describe(&Found::NoRelease), vec![format!("no sc-cockpit release has been published yet (this is {CURRENT})")]);
    }

    fn sign(pair: &minisign::KeyPair, data: &[u8], comment: &str) -> Vec<u8> {
        minisign::sign(Some(&pair.pk), &pair.sk, Cursor::new(data), Some(comment), None).unwrap().into_string().into_bytes()
    }

    /// A release served from 127.0.0.1 the way GitHub serves it: the feed
    /// behind a "latest" redirect, the AppImage chunked.
    async fn release(pair: &minisign::KeyPair, image: &[u8], image_sig: Vec<u8>) -> (Trust, String) {
        // The feed names URLs on the server, so the routes are filled in once its port is known.
        let table = Arc::new(Mutex::new(BTreeMap::<String, Vec<u8>>::new()));
        let t = table.clone();
        let base = serve_with(move |path| t.lock().unwrap().get(path).cloned()).await;
        let body = format!(
            r#"{{"format":1,"version":"0.9.0","changelog":"New things.","appimage":"{base}/dl/v0.9.0/sc-cockpit-0.9.0-x86_64.AppImage","signature":"{base}/dl/v0.9.0/sc-cockpit-0.9.0-x86_64.AppImage.minisig"}}"#
        )
        .into_bytes();
        let mut routes = BTreeMap::new();
        routes.insert("/latest/feed.json".to_owned(), redirect("/dl/v0.9.0/feed.json"));
        routes.insert("/latest/feed.json.minisig".to_owned(), redirect("/dl/v0.9.0/feed.json.minisig"));
        routes.insert("/dl/v0.9.0/feed.json".to_owned(), ok(&body));
        routes.insert("/dl/v0.9.0/feed.json.minisig".to_owned(), ok(&sign(pair, &body, "sc-cockpit feed 0.9.0")));
        routes.insert("/dl/v0.9.0/sc-cockpit-0.9.0-x86_64.AppImage".to_owned(), chunked(image));
        routes.insert("/dl/v0.9.0/sc-cockpit-0.9.0-x86_64.AppImage.minisig".to_owned(), ok(&image_sig));
        *table.lock().unwrap() = routes;
        let trust = Trust::with_any_scheme(&format!("{base}/latest/feed.json"), &pair.pk.to_base64()).unwrap();
        (trust, base)
    }

    #[tokio::test]
    async fn check_and_install_from_a_release() {
        let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let image = b"new AppImage".repeat(3000);
        let (trust, _) = release(&pair, &image, sign(&pair, &image, "sc-cockpit appimage 0.9.0")).await;
        let c = crate::update_net::Client::plain_http_for_tests();
        let Verdict::Newer(feed) = check_with(&c, &trust, "0.1.0").await.unwrap() else { panic!("expected a newer release") };
        assert_eq!(feed.changelog, "New things.");
        assert_eq!(check_with(&c, &trust, "0.9.0").await.unwrap(), Verdict::UpToDate { latest: "0.9.0".into() });

        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("sc-cockpit.AppImage");
        std::fs::write(&target, b"old").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o755)).unwrap();
        install_with(&c, &trust, &target, &feed).await.unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), image);
        assert_eq!(std::fs::metadata(&target).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1, "no download file left");
    }

    #[tokio::test]
    async fn a_release_signed_by_another_key_is_refused() {
        let pair = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let other = minisign::KeyPair::generate_unencrypted_keypair().unwrap();
        let image = b"evil AppImage".to_vec();
        let (trust, _) = release(&pair, &image, sign(&other, &image, "sc-cockpit appimage 0.9.0")).await;
        let c = crate::update_net::Client::plain_http_for_tests();
        let Verdict::Newer(feed) = check_with(&c, &trust, "0.1.0").await.unwrap() else { panic!() };
        let d = tempfile::tempdir().unwrap();
        let target = d.path().join("sc-cockpit.AppImage");
        std::fs::write(&target, b"old").unwrap();
        assert!(install_with(&c, &trust, &target, &feed).await.unwrap_err().contains("different key"));
        assert_eq!(std::fs::read(&target).unwrap(), b"old");
        assert_eq!(std::fs::read_dir(d.path()).unwrap().count(), 1, "no download file left");
        // A feed this build's key did not sign is refused before anything in it is used.
        let wrong = Trust::with_any_scheme(&trust.feed_url, &other.pk.to_base64()).unwrap();
        assert!(check_with(&c, &wrong, "0.1.0").await.unwrap_err().contains("different key"));
    }

    #[test]
    fn not_set_up_contacts_nothing() {
        // This build has no release key yet; the check says so without a client.
        if sc_cockpit_core::update::RELEASE_PUBLIC_KEY.is_none() {
            let Found::NotSetUp(why) = check().unwrap() else { panic!("expected not set up") };
            assert!(why.starts_with(update::NOT_SET_UP), "{why}");
            assert!(describe(&Found::NotSetUp(why))[0].ends_with("nothing was contacted"));
        }
    }
}
