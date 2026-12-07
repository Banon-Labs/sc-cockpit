//! `--transfer-export FILE` and `--transfer-import FILE --code CODE`: move the
//! social identity (install seed) and the friends file to another install
//! (SPEC §8, `docs/RELAY.md` "Identity"). The file is sealed with a key from
//! a random 10-character code that is printed once and never stored. Nothing
//! is sent anywhere: the user carries the file.

use std::io::Write;
use std::path::Path;

use gtk::glib;
use sc_cockpit_social::codes;
use sc_cockpit_social::identity::Identity;
use sc_cockpit_social::transfer::{self, Bundle};

use crate::social_cfg;

/// Seal this install's identity and friends into `out` (which must not
/// exist yet). Returns the code.
pub fn export(data_home: &Path, out: &Path, rounds: u32) -> Result<String, String> {
    let idp = Identity::path(data_home);
    let seed: [u8; 32] = match std::fs::read(&idp) {
        Ok(b) => b.try_into().map_err(|_| format!("{} is not a 32-byte identity", idp.display()))?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Err("this install has no social identity yet (turn social on once first)".into()),
        Err(e) => return Err(format!("{}: {e}", idp.display())),
    };
    let fp = social_cfg::friends_path(data_home);
    let friends = match std::fs::read(&fp) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Vec::new(),
        Err(e) => return Err(format!("{}: {e}", fp.display())),
    };
    let code = transfer::new_code();
    let file = transfer::seal_bundle(&Bundle { seed, friends }, &code, rounds).map_err(|e| e.to_string())?;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create_new(true).mode(0o600).open(out).map_err(|e| format!("{}: {e}", out.display()))?;
    f.write_all(&file).and_then(|()| f.sync_all()).map_err(|e| format!("{}: {e}", out.display()))?;
    Ok(code)
}

/// Open a transfer file and install its identity and friends here. An
/// existing, different identity is replaced only with `force`. Returns the
/// friend code now in use.
pub fn import(data_home: &Path, file: &Path, code: &str, force: bool) -> Result<String, String> {
    let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
    let b = transfer::open_bundle(&bytes, code).map_err(|e| e.to_string())?;
    let incoming = Identity::from_seed(b.seed);
    let idp = Identity::path(data_home);
    let replace = match std::fs::read(&idp) {
        Ok(cur) if cur.as_slice() == b.seed.as_slice() => false,
        Ok(_) if !force => {
            return Err(format!(
                "this install already has a different social identity ({}); importing replaces it and its friend code. Run again with --force to do that",
                idp.display()
            ));
        }
        Ok(_) => true,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => return Err(format!("{}: {e}", idp.display())),
    };
    // Parsed before anything is written, so a damaged file changes nothing here.
    let text = String::from_utf8(b.friends).map_err(|_| "the friends list in the transfer file is not text".to_owned())?;
    let data = if text.is_empty() { None } else { Some(social_cfg::parse_friends(&text).map_err(|e| format!("friends list in the transfer file: {e}"))?) };
    if replace || !idp.exists() {
        Identity::store_seed(&idp, &b.seed, replace).map_err(|e| format!("{}: {e}", idp.display()))?;
    }
    if let Some(data) = data {
        social_cfg::save_friends(&social_cfg::friends_path(data_home), &data)?;
    }
    Ok(codes::friend_code(&incoming.public().identity))
}

pub fn run_export(out: &Path) -> glib::ExitCode {
    let Some(data) = social_cfg::data_home() else {
        eprintln!("no data folder (HOME unset)");
        return glib::ExitCode::FAILURE;
    };
    match export(&data, out, transfer::ROUNDS) {
        Ok(code) => {
            println!("wrote {}", out.display());
            println!("transfer code: {code}");
            println!("Copy the file to the other install and run there:");
            println!("  sc-cockpit --transfer-import FILE --code {code}");
            println!("Anyone with both the file and the code can take over your friend code; keep them apart and delete the file after.");
            glib::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("transfer export: {e}");
            glib::ExitCode::FAILURE
        }
    }
}

pub fn run_import(file: &Path, code: &str, force: bool) -> glib::ExitCode {
    let Some(data) = social_cfg::data_home() else {
        eprintln!("no data folder (HOME unset)");
        return glib::ExitCode::FAILURE;
    };
    match import(&data, file, code, force) {
        Ok(fc) => {
            println!("imported: this install now has friend code {fc} and the transferred friends list");
            glib::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("transfer import: {e}");
            glib::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use sc_cockpit_social::client::Friend;

    #[test]
    fn identity_and_friends_move_to_another_install() {
        let base = tempfile::tempdir().unwrap();
        let (old, new) = (base.path().join("old"), base.path().join("new"));
        assert!(export(&old, &base.path().join("x"), 1000).is_err(), "no identity yet");
        let id = Identity::load_or_create(&Identity::path(&old)).unwrap();
        let data = social_cfg::SocialData { friends: vec![Friend { public: Identity::generate().public(), name: "Ben".into(), org: "TEST".into() }], blocked: vec![[3; 32]] };
        social_cfg::save_friends(&social_cfg::friends_path(&old), &data).unwrap();

        let file = base.path().join("move.sct");
        let code = export(&old, &file, 1000).unwrap();
        assert!(export(&old, &file, 1000).is_err(), "never overwrites a file");
        assert!(import(&new, &file, "2222222222", false).unwrap_err().contains("wrong code"));
        let fc = import(&new, &file, &code, false).unwrap();
        assert_eq!(fc, codes::friend_code(&id.public().identity));
        assert_eq!(Identity::load_or_create(&Identity::path(&new)).unwrap().public(), id.public());
        assert_eq!(social_cfg::load_friends(&social_cfg::friends_path(&new)).unwrap(), data);
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(Identity::path(&new)).unwrap().permissions().mode() & 0o777, 0o600);

        // A different identity already there: refused unless forced.
        let other = base.path().join("other");
        let theirs = Identity::load_or_create(&Identity::path(&other)).unwrap();
        assert!(import(&other, &file, &code, false).unwrap_err().contains("--force"));
        assert_eq!(Identity::load_or_create(&Identity::path(&other)).unwrap().public(), theirs.public());
        import(&other, &file, &code, true).unwrap();
        assert_eq!(Identity::load_or_create(&Identity::path(&other)).unwrap().public(), id.public());
    }
}
