//! Turning telemetry on or off in the LUG Helper launch script (SPEC §4).
//!
//! Facts relied on (SOURCES.md, "Telemetry stream: how to reach it" and
//! "Installation layout"): on 4.10 LIVE the telemetry server runs when
//! `GRPC_CLIENT_SERVER_ENABLED=true` is in the environment the launcher starts
//! with; the LUG Helper's launch script is `<prefix>/sc-launch.sh`, a bash
//! script whose environment section ends with a `# END ENVIRONMENT VARIABLES`
//! banner; the verified run got the variable from a marked `export` line in
//! that section. A game restart is needed after a change.
//!
//! The change is a block between marker lines, so it can be removed exactly.
//! The original is copied to `<script>.sc-cockpit-backup` before the first
//! change (only if no such copy exists). Writes go to a temporary file in the
//! same folder and are renamed into place, keeping the file's permissions.

use std::fs;
use std::path::{Path, PathBuf};

pub const BEGIN: &str = "# >>> sc-cockpit: telemetry for the cockpit dashboard (remove with the dashboard's \"disable telemetry\")";
pub const END: &str = "# <<< sc-cockpit";
pub const EXPORT: &str = "export GRPC_CLIENT_SERVER_ENABLED=true";
pub const ENV_END_MARK: &str = "# END ENVIRONMENT VARIABLES";
pub const BACKUP_SUFFIX: &str = ".sc-cockpit-backup";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Our marked block is present.
    EnabledByUs,
    /// The variable is exported by a line we did not add.
    EnabledElsewhere,
    Disabled,
}

#[derive(Debug, thiserror::Error)]
pub enum LaunchError {
    #[error("{0}: {1}")]
    Io(PathBuf, std::io::Error),
    #[error("{0} has no \"{ENV_END_MARK}\" line, so it is not a LUG Helper launch script this tool knows how to edit; add `{EXPORT}` to it by hand")]
    UnknownLayout(PathBuf),
    #[error("{0} has an unfinished sc-cockpit block (begin marker without end); fix it by hand")]
    BrokenBlock(PathBuf),
}

fn exports_variable(line: &str) -> bool {
    let t = line.trim();
    !t.starts_with('#') && t.trim_start_matches("export ").trim().replace(' ', "") == "GRPC_CLIENT_SERVER_ENABLED=true"
}

/// The script's current state.
pub fn state(text: &str) -> State {
    if text.lines().any(|l| l == BEGIN) {
        return State::EnabledByUs;
    }
    if text.lines().any(exports_variable) {
        return State::EnabledElsewhere;
    }
    State::Disabled
}

/// The script text with our block added. `None` if there is nothing to do.
pub fn with_block(text: &str) -> Result<Option<String>, &'static str> {
    if state(text) != State::Disabled {
        return Ok(None);
    }
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let Some(end) = lines.iter().position(|l| l.trim_end() == ENV_END_MARK) else {
        return Err("unknown layout");
    };
    // Put the block above the banner's top rule ("#####...") when there is one.
    let at = if end > 0 && lines[end - 1].trim().len() > 3 && lines[end - 1].trim().chars().all(|c| c == '#') { end - 1 } else { end };
    let mut out = String::with_capacity(text.len() + 200);
    for l in &lines[..at] {
        out.push_str(l);
    }
    if !out.is_empty() && !out.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&format!("{BEGIN}\n{EXPORT}\n{END}\n"));
    for l in &lines[at..] {
        out.push_str(l);
    }
    Ok(Some(out))
}

/// The script text with our block removed. `None` if it has none.
pub fn without_block(text: &str) -> Result<Option<String>, &'static str> {
    let lines: Vec<&str> = text.split_inclusive('\n').collect();
    let Some(b) = lines.iter().position(|l| l.trim_end() == BEGIN) else { return Ok(None) };
    let Some(len) = lines[b..].iter().position(|l| l.trim_end() == END) else { return Err("broken block") };
    let mut out = String::with_capacity(text.len());
    for (i, l) in lines.iter().enumerate() {
        if i < b || i > b + len {
            out.push_str(l);
        }
    }
    Ok(Some(out))
}

fn io(p: &Path) -> impl FnOnce(std::io::Error) -> LaunchError + '_ {
    move |e| LaunchError::Io(p.to_path_buf(), e)
}

fn write_atomic(path: &Path, text: &str) -> Result<(), LaunchError> {
    if !path.exists() {
        return Err(LaunchError::Io(path.into(), std::io::ErrorKind::NotFound.into()));
    }
    crate::fsutil::write_atomic(path, text).map_err(io(path))
}

pub fn backup_path(script: &Path) -> PathBuf {
    let mut s = script.as_os_str().to_owned();
    s.push(BACKUP_SUFFIX);
    PathBuf::from(s)
}

/// What a call changed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Changed { backup: Option<PathBuf> },
    AlreadyDone(State),
}

/// Add the block. Backs up the original first (once).
pub fn enable(script: &Path) -> Result<Outcome, LaunchError> {
    let text = fs::read_to_string(script).map_err(io(script))?;
    match with_block(&text) {
        Err(_) => Err(LaunchError::UnknownLayout(script.to_path_buf())),
        Ok(None) => Ok(Outcome::AlreadyDone(state(&text))),
        Ok(Some(new)) => {
            let bk = backup_path(script);
            let made = if bk.exists() {
                None
            } else {
                fs::copy(script, &bk).map_err(io(&bk))?;
                Some(bk)
            };
            write_atomic(script, &new)?;
            Ok(Outcome::Changed { backup: made })
        }
    }
}

/// Remove the block, if present. A variable exported by a line we did not add
/// is left alone (reported as `AlreadyDone(EnabledElsewhere)`).
pub fn disable(script: &Path) -> Result<Outcome, LaunchError> {
    let text = fs::read_to_string(script).map_err(io(script))?;
    match without_block(&text) {
        Err(_) => Err(LaunchError::BrokenBlock(script.to_path_buf())),
        Ok(None) => Ok(Outcome::AlreadyDone(state(&text))),
        Ok(Some(new)) => {
            write_atomic(script, &new)?;
            Ok(Outcome::Changed { backup: None })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    const LUG: &str = "#!/usr/bin/env bash\nexport WINEPREFIX=\"$HOME/Games/star-citizen\"\nunset DISPLAY\n\n############################################################################\n# END ENVIRONMENT VARIABLES\n############################################################################\n\nwine launcher\n";

    #[test]
    fn adds_above_banner_and_removes_exactly() {
        let added = with_block(LUG).unwrap().unwrap();
        assert!(added.contains(&format!("unset DISPLAY\n\n{BEGIN}\n{EXPORT}\n{END}\n#####")));
        assert_eq!(state(&added), State::EnabledByUs);
        assert_eq!(with_block(&added).unwrap(), None);
        assert_eq!(without_block(&added).unwrap().unwrap(), LUG);
        assert_eq!(without_block(LUG).unwrap(), None);
    }

    #[test]
    fn respects_existing_exports_and_refuses_unknown_layouts() {
        let other = LUG.replace("unset DISPLAY\n", "unset DISPLAY\nexport GRPC_CLIENT_SERVER_ENABLED=true\n");
        assert_eq!(state(&other), State::EnabledElsewhere);
        assert_eq!(with_block(&other).unwrap(), None);
        assert_eq!(state(&LUG.replace("unset DISPLAY\n", "#export GRPC_CLIENT_SERVER_ENABLED=true\n")), State::Disabled);
        assert!(with_block("#!/bin/sh\nwine x\n").is_err());
        assert!(without_block(&format!("{BEGIN}\n{EXPORT}\n")).is_err());
    }

    #[test]
    fn files_backup_once_keep_mode_and_round_trip() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("sc-launch.sh");
        fs::write(&p, LUG).unwrap();
        fs::set_permissions(&p, fs::Permissions::from_mode(0o755)).unwrap();
        let o = enable(&p).unwrap();
        assert_eq!(o, Outcome::Changed { backup: Some(backup_path(&p)) });
        assert_eq!(fs::read_to_string(backup_path(&p)).unwrap(), LUG);
        assert_eq!(fs::metadata(&p).unwrap().permissions().mode() & 0o777, 0o755);
        assert_eq!(enable(&p).unwrap(), Outcome::AlreadyDone(State::EnabledByUs));
        assert_eq!(disable(&p).unwrap(), Outcome::Changed { backup: None });
        assert_eq!(fs::read_to_string(&p).unwrap(), LUG);
        assert_eq!(enable(&p).unwrap(), Outcome::Changed { backup: None }); // backup kept from the first time
        let bad = t.path().join("other.sh");
        fs::write(&bad, "#!/bin/sh\n").unwrap();
        assert!(matches!(enable(&bad), Err(LaunchError::UnknownLayout(_))));
    }
}
