//! The local report bundle (SPEC §9): the app log, the panic hook and
//! `--report`. Nothing here sends anything anywhere.

use std::backtrace::Backtrace;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::{Path, PathBuf};

use gtk::glib;
use sc_cockpit_core::report;

use crate::social_cfg;

/// `$XDG_DATA_HOME/sc-cockpit`.
pub fn data_dir() -> Option<PathBuf> {
    social_cfg::data_home().map(|d| d.join("sc-cockpit"))
}

fn about() -> String {
    format!(
        "sc-cockpit {}\nGTK {}.{}.{}\n{}",
        env!("CARGO_PKG_VERSION"),
        gtk::major_version(),
        gtk::minor_version(),
        gtk::micro_version(),
        report::desktop_info()
    )
}

fn home_and_user() -> (Option<String>, Option<String>) {
    let home = std::env::var("HOME").ok();
    let user = std::env::var("USER").ok().or_else(|| home.as_deref().and_then(|h| Path::new(h).file_name()).map(|n| n.to_string_lossy().into_owned()));
    (home, user)
}

fn bundle(dir: &Path) -> std::io::Result<(PathBuf, String)> {
    let (home, user) = home_and_user();
    let files = report::collect(dir, &about(), home.as_deref(), user.as_deref());
    let path = report::write(dir, &files)?;
    Ok((path, report::as_text(&files)))
}

/// Copy everything written to stderr into `app.log` as well (the previous
/// run's log becomes `app.prev.log`). The terminal, if any, still sees it.
pub fn start_log(dir: &Path) -> std::io::Result<()> {
    fs::create_dir_all(dir)?;
    let log = dir.join(report::LOG);
    if log.exists() {
        fs::rename(&log, dir.join(report::PREV_LOG))?;
    }
    let mut file = OpenOptions::new().create(true).write(true).truncate(true).open(&log)?;
    let (mut reader, writer) = std::io::pipe()?;
    // SAFETY: plain fd calls on fds this process owns; `orig` is a fresh dup
    // of stderr that only the copy thread uses, and dup2 replaces fd 2.
    let mut orig = unsafe {
        let fd = libc::dup(2);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        if libc::dup2(writer.as_raw_fd(), 2) < 0 {
            let e = std::io::Error::last_os_error();
            libc::close(fd);
            return Err(e);
        }
        File::from_raw_fd(fd)
    };
    drop(writer);
    std::thread::Builder::new().name("app-log".into()).spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n) = reader.read(&mut buf) {
            if n == 0 {
                break;
            }
            let _ = orig.write_all(&buf[..n]);
            let _ = file.write_all(&buf[..n]);
        }
    })?;
    Ok(())
}

/// On a panic: write `panic.txt` (message and backtrace) and a report zip,
/// say where it is, then run the default hook.
pub fn install_panic_hook(dir: PathBuf) {
    let prev = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let text = format!("sc-cockpit {} panicked: {info}\n\nbacktrace:\n{}\n", env!("CARGO_PKG_VERSION"), Backtrace::force_capture());
        if fs::write(dir.join(report::PANIC), &text).is_ok() {
            match bundle(&dir) {
                Ok((p, _)) => eprintln!("crash report saved to {} (it stays on this computer; attach it to a bug report if you like)", p.display()),
                Err(e) => eprintln!("crash report: {e}"),
            }
        }
        prev(info);
    }));
}

/// Write a bundle now; its path and exactly what is in it, as text.
pub fn save() -> Result<(PathBuf, String), String> {
    let dir = data_dir().ok_or("neither XDG_DATA_HOME nor HOME is set")?;
    fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    bundle(&dir).map_err(|e| e.to_string())
}

/// The line shown with a saved report.
pub fn saved_note(path: &Path) -> String {
    format!("report saved to {}\nIt stays on this computer: nothing was sent. Attach it to a bug report yourself if you want to.", path.display())
}

/// `--report`: write a bundle now and print exactly what is in it.
pub fn run() -> glib::ExitCode {
    match save() {
        Ok((path, text)) => {
            print!("{text}");
            println!("\n{}", saved_note(&path));
            glib::ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!("report: {e}");
            glib::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn panic_leaves_panic_txt_and_a_zip() {
        let d = tempfile::tempdir().unwrap();
        install_panic_hook(d.path().to_owned());
        let r = std::panic::catch_unwind(|| panic!("boom from the test"));
        let _ = std::panic::take_hook();
        assert!(r.is_err());
        let text = fs::read_to_string(d.path().join(report::PANIC)).unwrap();
        assert!(text.contains("boom from the test") && text.contains("backtrace:"), "{text}");
        let zips: Vec<_> = fs::read_dir(d.path().join(report::REPORTS)).unwrap().collect();
        assert_eq!(zips.len(), 1);
    }
}
