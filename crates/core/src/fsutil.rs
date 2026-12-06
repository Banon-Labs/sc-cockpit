//! Small file helpers shared by the modules that write files.

use std::fs;
use std::io::Write;
use std::path::Path;

/// Write `text` to a temporary file next to `path`, keep `path`'s permissions
/// when it exists, and rename it into place.
pub fn write_atomic(path: &Path, text: &str) -> std::io::Result<()> {
    let perms = fs::metadata(path).ok().map(|m| m.permissions());
    let dir = path.parent().unwrap_or(Path::new("."));
    let tmp = dir.join(format!(".{}.sc-cockpit-tmp", path.file_name().map(|n| n.to_string_lossy()).unwrap_or_default()));
    {
        let mut f = fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        f.sync_all()?;
    }
    if let Some(p) = perms {
        fs::set_permissions(&tmp, p)?;
    }
    fs::rename(&tmp, path)
}
