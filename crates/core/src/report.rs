//! Local crash/report bundle (SPEC §9).
//!
//! A zip in `$XDG_DATA_HOME/sc-cockpit/reports/` with the app log, the last
//! panic, the version and desktop facts. Before anything is written, the home
//! path and the user name are replaced by `~`. Nothing here sends anything:
//! the user attaches the zip to a bug report themselves.

use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// The files of the app's data directory a report reads.
pub const LOG: &str = "app.log";
pub const PREV_LOG: &str = "app.prev.log";
pub const PANIC: &str = "panic.txt";
pub const REPORTS: &str = "reports";

/// One file of the bundle, already scrubbed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub name: String,
    pub text: String,
}

/// Replace the home path, then every whole-word occurrence of the user name,
/// with `~`. Over-scrubbing (a user name that is also a common word) is the
/// safe direction.
pub fn scrub(text: &str, home: Option<&str>, user: Option<&str>) -> String {
    let mut out = match home.map(|h| h.trim_end_matches('/')).filter(|h| h.len() > 1) {
        Some(h) => text.replace(h, "~"),
        None => text.to_owned(),
    };
    if let Some(u) = user.filter(|u| !u.is_empty()) {
        out = replace_word(&out, u, "~");
    }
    out
}

fn replace_word(text: &str, word: &str, with: &str) -> String {
    let is_word = |c: char| c.is_alphanumeric() || c == '_';
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    let mut prev: Option<char> = None;
    while let Some(i) = rest.find(word) {
        let before = rest[..i].chars().next_back().or(if i == 0 { prev } else { None });
        let after = rest[i + word.len()..].chars().next();
        out.push_str(&rest[..i]);
        if before.is_some_and(is_word) || after.is_some_and(is_word) {
            out.push_str(word);
        } else {
            out.push_str(with);
        }
        prev = word.chars().next_back();
        rest = &rest[i + word.len()..];
    }
    out.push_str(rest);
    out
}

/// Desktop facts without anything identifying: which desktop and session
/// type, which display variables are set (not their values), kernel and OS.
pub fn desktop_info() -> String {
    let env = |k: &str| std::env::var(k).unwrap_or_else(|_| "(unset)".into());
    let set = |k: &str| if std::env::var_os(k).is_some() { "set" } else { "unset" };
    let kernel = fs::read_to_string("/proc/sys/kernel/osrelease").map(|s| s.trim().to_owned()).unwrap_or_else(|_| "(unknown)".into());
    let os = fs::read_to_string("/etc/os-release")
        .ok()
        .and_then(|s| s.lines().find_map(|l| l.strip_prefix("PRETTY_NAME=").map(|v| v.trim_matches('"').to_owned())))
        .unwrap_or_else(|| "(unknown)".into());
    format!(
        "XDG_CURRENT_DESKTOP={}\nXDG_SESSION_TYPE={}\nWAYLAND_DISPLAY {}\nDISPLAY {}\nHYPRLAND_INSTANCE_SIGNATURE {}\nkernel {kernel}\nos {os}\n",
        env("XDG_CURRENT_DESKTOP"),
        env("XDG_SESSION_TYPE"),
        set("WAYLAND_DISPLAY"),
        set("DISPLAY"),
        set("HYPRLAND_INSTANCE_SIGNATURE"),
    )
}

/// Gather the bundle's files from `data_dir` (missing files are skipped) and
/// scrub them. `about` is the version and desktop text the caller assembles.
pub fn collect(data_dir: &Path, about: &str, home: Option<&str>, user: Option<&str>) -> Vec<Entry> {
    let mut files = vec![Entry { name: "about.txt".into(), text: about.to_owned() }];
    for name in [PANIC, LOG, PREV_LOG] {
        if let Ok(bytes) = fs::read(data_dir.join(name)) {
            files.push(Entry { name: name.into(), text: String::from_utf8_lossy(&bytes).into_owned() });
        }
    }
    for f in &mut files {
        f.text = scrub(&f.text, home, user);
    }
    files
}

/// The bundle as one text, the way the app shows it to the user.
pub fn as_text(files: &[Entry]) -> String {
    let mut out = String::new();
    for f in files {
        out.push_str(&format!("===== {} =====\n{}", f.name, f.text));
        if !f.text.ends_with('\n') {
            out.push('\n');
        }
    }
    out
}

/// Write `files` as `reports/sc-cockpit-report-<unix seconds>.zip` under
/// `data_dir` and return its path.
pub fn write(data_dir: &Path, files: &[Entry]) -> std::io::Result<PathBuf> {
    let dir = data_dir.join(REPORTS);
    fs::create_dir_all(&dir)?;
    let secs = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let path = dir.join(format!("sc-cockpit-report-{secs}.zip"));
    let entries: Vec<(&str, &[u8])> = files.iter().map(|f| (f.name.as_str(), f.text.as_bytes())).collect();
    fs::write(&path, zip_stored(&entries))?;
    Ok(path)
}

/// CRC-32 (IEEE, reflected, as zip uses).
pub fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= b as u32;
        for _ in 0..8 {
            crc = if crc & 1 != 0 { (crc >> 1) ^ 0xEDB8_8320 } else { crc >> 1 };
        }
    }
    !crc
}

/// A zip of uncompressed ("stored") members with UTF-8 names (PKWARE
/// APPNOTE 4.3: local headers, central directory, end record). Members and
/// the archive must stay under 4 GiB, which a report always does.
pub fn zip_stored(files: &[(&str, &[u8])]) -> Vec<u8> {
    const DOS_DATE: u16 = (1 << 5) | 1; // 1980-01-01
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in files {
        let offset = out.len() as u32;
        let crc = crc32(data);
        let size = u32::try_from(data.len()).expect("report member under 4 GiB");
        let name = name.as_bytes();
        let common = |v: &mut Vec<u8>| {
            v.extend_from_slice(&20u16.to_le_bytes()); // version needed
            v.extend_from_slice(&0x0800u16.to_le_bytes()); // UTF-8 names
            v.extend_from_slice(&0u16.to_le_bytes()); // stored
            v.extend_from_slice(&0u16.to_le_bytes()); // time
            v.extend_from_slice(&DOS_DATE.to_le_bytes());
            v.extend_from_slice(&crc.to_le_bytes());
            v.extend_from_slice(&size.to_le_bytes());
            v.extend_from_slice(&size.to_le_bytes());
            v.extend_from_slice(&(name.len() as u16).to_le_bytes());
            v.extend_from_slice(&0u16.to_le_bytes()); // extra
        };
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        common(&mut out);
        out.extend_from_slice(name);
        out.extend_from_slice(data);

        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&0x031eu16.to_le_bytes()); // made by: Unix, 3.0
        common(&mut central);
        central.extend_from_slice(&0u16.to_le_bytes()); // comment
        central.extend_from_slice(&0u16.to_le_bytes()); // disk
        central.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
        central.extend_from_slice(&(0o100644u32 << 16).to_le_bytes()); // external: regular file 0644
        central.extend_from_slice(&offset.to_le_bytes());
        central.extend_from_slice(name);
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_size.to_le_bytes());
    out.extend_from_slice(&cd_offset.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn scrubs_home_and_user() {
        let t = "open /home/pat/.config/x failed\nZ:\\home\\pat\\Games\nuser pat, patty, pat_1, (pat)\n";
        let s = scrub(t, Some("/home/pat/"), Some("pat"));
        assert_eq!(s, "open ~/.config/x failed\nZ:\\home\\~\\Games\nuser ~, patty, pat_1, (~)\n");
        assert_eq!(scrub("a /home/pat b", None, None), "a /home/pat b");
        assert_eq!(scrub("pat", Some("/"), Some("")), "pat");
        assert_eq!(scrub("patpat pat", None, Some("pat")), "patpat ~");
    }

    #[test]
    fn collect_skips_missing_and_scrubs() {
        let d = tempfile::tempdir().unwrap();
        fs::write(d.path().join(LOG), "started in /home/pat/x\n").unwrap();
        let files = collect(d.path(), "v1 pat\n", Some("/home/pat"), Some("pat"));
        let names: Vec<_> = files.iter().map(|f| f.name.as_str()).collect();
        assert_eq!(names, ["about.txt", LOG]);
        assert_eq!(files[0].text, "v1 ~\n");
        assert_eq!(files[1].text, "started in ~/x\n");
        assert_eq!(as_text(&files), "===== about.txt =====\nv1 ~\n===== app.log =====\nstarted in ~/x\n");
    }

    #[test]
    fn zip_layout() {
        let z = zip_stored(&[("a.txt", b"hello"), ("b.txt", b"")]);
        // End record: 2 entries, central directory right after the members.
        let end = &z[z.len() - 22..];
        assert_eq!(&end[..4], &0x0605_4b50u32.to_le_bytes());
        assert_eq!(u16::from_le_bytes([end[10], end[11]]), 2);
        let cd_size = u32::from_le_bytes(end[12..16].try_into().unwrap()) as usize;
        let cd_offset = u32::from_le_bytes(end[16..20].try_into().unwrap()) as usize;
        assert_eq!(cd_offset + cd_size, z.len() - 22);
        // First local header: name, then the stored bytes.
        assert_eq!(&z[..4], &0x0403_4b50u32.to_le_bytes());
        assert_eq!(u32::from_le_bytes(z[14..18].try_into().unwrap()), crc32(b"hello"));
        assert_eq!(&z[30..35], b"a.txt");
        assert_eq!(&z[35..40], b"hello");
        // Second member's central entry points at its local header.
        let second_local = 30 + 5 + 5;
        assert_eq!(&z[second_local..second_local + 4], &0x0403_4b50u32.to_le_bytes());
        let c2 = cd_offset + 46 + 5;
        assert_eq!(u32::from_le_bytes(z[c2 + 42..c2 + 46].try_into().unwrap()) as usize, second_local);
    }

    #[test]
    fn write_names_and_places_the_zip() {
        let d = tempfile::tempdir().unwrap();
        let p = write(d.path(), &[Entry { name: "about.txt".into(), text: "x".into() }]).unwrap();
        assert!(p.starts_with(d.path().join(REPORTS)));
        let n = p.file_name().unwrap().to_string_lossy().into_owned();
        assert!(n.starts_with("sc-cockpit-report-") && n.ends_with(".zip"), "{n}");
    }
}
