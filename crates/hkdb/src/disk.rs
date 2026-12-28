// SPDX-License-Identifier: MPL-2.0

//! Writing files to disk: atomic replacement, the lock file beside each
//! file, and updates that read, change and write under that lock.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::file::Bytes;
use crate::read::{Checksum, Invalid, OpenError};
use crate::write::{BuildError, Builder};

/// Writes `bytes` to `path`, atomically replacing any file already there.
///
/// The bytes go to a temporary file in the same directory, which is
/// flushed and then renamed over `path`. Readers that have the old file
/// open keep reading it. The new file gets the old one's permissions.
///
/// The rename is the standard library's. That is `rename(2)` on Unix. On
/// Windows 10 1607 and later it is a rename with POSIX semantics, which
/// can replace a file that others hold open with `FILE_SHARE_DELETE`, as
/// every reader here does. This hasn't been tested on Windows.
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "no file name"))?;
    let dir = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let mut temp = OsString::from(".");
    temp.push(name);
    temp.push(format!(
        ".tmp.{}.{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    ));
    let temp = dir.join(temp);
    let result = (|| {
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp)?;
        file.write_all(bytes)?;
        if let Ok(old) = fs::metadata(path) {
            file.set_permissions(old.permissions())?;
        }
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, path)?;
        sync_dir(dir)
    })();
    if result.is_err() {
        let _ = fs::remove_file(&temp);
    }
    result
}

/// Makes the rename durable.
#[cfg(unix)]
fn sync_dir(dir: &Path) -> io::Result<()> {
    File::open(dir)?.sync_all()
}

#[cfg(not(unix))]
fn sync_dir(_: &Path) -> io::Result<()> {
    Ok(())
}

/// The exclusive lock that writers of a file take. It is a lock on
/// `<file>.lock` beside the file, and is held until dropped. Readers never
/// take it.
pub struct Lock {
    _file: File,
}

/// The lock file's path, `<file>.lock`.
pub fn lock_path(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_owned();
    p.push(".lock");
    PathBuf::from(p)
}

impl Lock {
    /// Waits for the lock on `path`'s lock file, creating it if needed.
    pub fn acquire(path: &Path) -> io::Result<Lock> {
        let file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(lock_path(path))?;
        file.lock()?;
        Ok(Lock { _file: file })
    }
}

/// Why an update failed.
#[derive(Debug)]
pub enum UpdateError<E> {
    Io(io::Error),
    /// The current file couldn't be opened, because it isn't an `.hkdb`
    /// file, is a version this crate doesn't read, or is corrupt. Nothing
    /// was written.
    Open(OpenError),
    /// The current file opened, but part of it is malformed.
    Invalid,
    Build(BuildError),
    /// The `change` callback returned an error. Nothing was written.
    Cancelled(E),
}

impl<E: std::fmt::Display> std::fmt::Display for UpdateError<E> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            UpdateError::Io(e) => e.fmt(f),
            UpdateError::Open(e) => write!(f, "the current file: {e}"),
            UpdateError::Invalid => {
                f.write_str("the current file is malformed, and was left alone")
            }
            UpdateError::Build(e) => e.fmt(f),
            UpdateError::Cancelled(e) => e.fmt(f),
        }
    }
}

impl<E: std::fmt::Debug + std::fmt::Display> std::error::Error for UpdateError<E> {}

/// Why [`Builder::write`] failed.
#[derive(Debug)]
pub enum WriteError {
    Build(BuildError),
    Io(io::Error),
}

impl std::fmt::Display for WriteError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            WriteError::Build(e) => e.fmt(f),
            WriteError::Io(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for WriteError {}

impl Builder {
    /// Writes the file to `path`, replacing it atomically. This takes no
    /// lock. Use [`update`] to change a file that others may change too.
    pub fn write(&self, path: &Path) -> Result<(), WriteError> {
        let bytes = self.finish().map_err(WriteError::Build)?;
        replace(path, &bytes).map_err(WriteError::Io)
    }
}

impl<E> From<io::Error> for UpdateError<E> {
    fn from(e: io::Error) -> Self {
        UpdateError::Io(e)
    }
}

/// Changes the file at `path` while holding its lock.
///
/// `change` is given the current contents, or an empty builder if there's
/// no file yet, and whatever it leaves there is written back. If `change`
/// returns an error, nothing is written.
pub fn update<E>(
    path: &Path,
    change: impl FnOnce(&mut Builder) -> Result<(), E>,
) -> Result<(), UpdateError<E>> {
    let _lock = Lock::acquire(path)?;
    let mut builder = match Bytes::read(path) {
        Ok(bytes) => {
            let db = bytes.db(Checksum::Verify).map_err(UpdateError::Open)?;
            Builder::from_db(&db).map_err(|Invalid| UpdateError::Invalid)?
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Builder::new(),
        Err(e) => return Err(e.into()),
    };
    change(&mut builder).map_err(UpdateError::Cancelled)?;
    let bytes = builder.finish().map_err(UpdateError::Build)?;
    replace(path, &bytes)?;
    Ok(())
}
