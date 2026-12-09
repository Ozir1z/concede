//! Saving an edited file safely (ADR 0026, close-the-loop step 7b).
//!
//! Two guards. **Stale check:** the editor remembers the file's [`FileStamp`] (size and
//! modified time) from when it read it, and a save is refused when the file on disk no
//! longer has that stamp: an agent or another editor changed it meanwhile, and writing
//! would silently throw that change away. **Atomic write:** the new text goes to a temporary
//! file next to the original, which is then renamed over it, so a crash or a full disk
//! mid-write never leaves half a file.

use std::fmt;
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

/// A file's size and modified time: enough to tell that it changed since it was read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileStamp {
    pub len: u64,
    pub modified: SystemTime,
}

impl FileStamp {
    /// The stamp of the file at `path`, or `None` when it doesn't exist (or can't be read).
    pub fn of(path: &Path) -> Option<Self> {
        let meta = fs::metadata(path).ok()?;
        Some(Self {
            len: meta.len(),
            modified: meta.modified().ok()?,
        })
    }
}

/// Why a save didn't happen.
#[derive(Debug)]
pub enum SaveError {
    /// The file on disk isn't the one the edits started from.
    Changed,
    Io(std::io::Error),
}

impl fmt::Display for SaveError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            SaveError::Changed => f.write_str("the file changed on disk since it was read"),
            SaveError::Io(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for SaveError {}

impl From<std::io::Error> for SaveError {
    fn from(error: std::io::Error) -> Self {
        SaveError::Io(error)
    }
}

/// Write `bytes` to `path`, provided the file still has the stamp `expected` (`None`: it
/// didn't exist). `force` skips that check, after the user saw the warning. Returns the
/// new stamp, to check the next save against.
pub fn save_file(
    path: &Path,
    bytes: &[u8],
    expected: Option<FileStamp>,
    force: bool,
) -> Result<FileStamp, SaveError> {
    if !force && FileStamp::of(path) != expected {
        return Err(SaveError::Changed);
    }
    let temp = temp_path(path);
    if let Err(error) = write_temp(&temp, path, bytes) {
        let _ = fs::remove_file(&temp);
        return Err(error.into());
    }
    // Writing and flushing can take a while: look again right before replacing, so an
    // edit that landed meanwhile isn't lost (what's left is a window of microseconds).
    if !force && FileStamp::of(path) != expected {
        let _ = fs::remove_file(&temp);
        return Err(SaveError::Changed);
    }
    if let Err(error) = fs::rename(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(error.into());
    }
    FileStamp::of(path).ok_or_else(|| {
        SaveError::Io(std::io::Error::new(
            std::io::ErrorKind::NotFound,
            "the file is gone right after saving",
        ))
    })
}

/// A hidden name next to `path`, on the same disk so the rename is atomic.
fn temp_path(path: &Path) -> PathBuf {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    path.with_file_name(format!(".{name}.concede-save"))
}

/// Write and flush the temporary file, with the original's permissions (a script stays
/// executable).
fn write_temp(temp: &Path, original: &Path, bytes: &[u8]) -> std::io::Result<()> {
    let mut file = fs::File::create(temp)?;
    file.write_all(bytes)?;
    file.sync_all()?;
    drop(file);
    if let Ok(meta) = fs::metadata(original) {
        fs::set_permissions(temp, meta.permissions())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_save_writes_atomically_and_refuses_a_stale_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("Order.cs");
        fs::write(&path, "class Order {}\r\n").unwrap();
        let read = FileStamp::of(&path);

        // Unchanged since the read: written, with nothing left behind.
        let saved = save_file(&path, b"class Order { int Id; }\r\n", read, false).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"class Order { int Id; }\r\n");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        assert_eq!(Some(saved), FileStamp::of(&path));

        // Someone else writes: the next save from the old stamp is refused.
        fs::write(&path, "class Order { int Id; string Agent; }\r\n").unwrap();
        let refused = save_file(&path, b"mine", Some(saved), false);
        assert!(matches!(refused, Err(SaveError::Changed)));
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            "class Order { int Id; string Agent; }\r\n"
        );

        // After the warning, a forced save overwrites.
        save_file(&path, b"mine", Some(saved), true).unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"mine");

        // A file deleted since the read counts as changed too.
        let gone = dir.path().join("Gone.cs");
        fs::write(&gone, "x").unwrap();
        let stamp = FileStamp::of(&gone);
        fs::remove_file(&gone).unwrap();
        assert!(matches!(
            save_file(&gone, b"y", stamp, false),
            Err(SaveError::Changed)
        ));
    }
}
