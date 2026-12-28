// SPDX-License-Identifier: MPL-2.0

//! Getting a file's bytes. Small files, such as settings, are read whole.
//! Large ones, such as the system index, are mapped. Either way the file is
//! opened so that a writer can replace it while a reader holds it, which on
//! Windows takes `FILE_SHARE_DELETE`.
//!
//! A mapped file must never be changed in place, because truncating it
//! would make the reader fault. Writers only ever replace files, so that
//! doesn't happen.

use std::fmt;
use std::fs::{self, OpenOptions};
use std::io::{self, Read};
use std::path::Path;

use crate::read::{Checksum, Db, OpenError};

/// A file's bytes, owned or mapped.
pub struct Bytes {
    inner: Inner,
}

enum Inner {
    Owned(Vec<u8>),
    #[cfg(all(unix, target_pointer_width = "64"))]
    Mapped(map::Mapping),
}

/// Opens a file for reading. On Windows it shares everything, including
/// delete, so a writer can replace the file while it's open.
fn open(path: &Path) -> io::Result<fs::File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE.
        options.share_mode(0x1 | 0x2 | 0x4);
    }
    options.open(path)
}

impl Bytes {
    /// Bytes already in memory.
    pub fn owned(bytes: Vec<u8>) -> Self {
        Bytes {
            inner: Inner::Owned(bytes),
        }
    }

    /// Reads the whole file into memory.
    pub fn read(path: &Path) -> io::Result<Self> {
        let mut file = open(path)?;
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(Bytes {
            inner: Inner::Owned(bytes),
        })
    }

    /// Maps the file read-only where mapping is implemented, which for now
    /// is 64-bit Unix. Elsewhere it reads the file.
    pub fn map(path: &Path) -> io::Result<Self> {
        #[cfg(all(unix, target_pointer_width = "64"))]
        {
            let file = open(path)?;
            let len = file.metadata()?.len();
            if len == 0 {
                return Ok(Bytes {
                    inner: Inner::Owned(Vec::new()),
                });
            }
            let len =
                usize::try_from(len).map_err(|_| io::Error::from(io::ErrorKind::FileTooLarge))?;
            Ok(Bytes {
                inner: Inner::Mapped(map::Mapping::new(&file, len)?),
            })
        }
        #[cfg(not(all(unix, target_pointer_width = "64")))]
        {
            Self::read(path)
        }
    }

    pub fn as_slice(&self) -> &[u8] {
        match &self.inner {
            Inner::Owned(v) => v,
            #[cfg(all(unix, target_pointer_width = "64"))]
            Inner::Mapped(m) => m.as_slice(),
        }
    }

    /// Opens the bytes as a database.
    pub fn db(&self, checksum: Checksum) -> Result<Db<'_>, OpenError> {
        Db::open(self.as_slice(), checksum)
    }
}

/// An open file. It owns the file's bytes, read or mapped, and checks them
/// once when opened. It is immutable, `Send` and `Sync`. Read it through
/// [`File::db`].
pub struct File {
    // Borrows the buffer behind `bytes`, which is a vector's allocation or
    // a mapping. That buffer stays put when `bytes` moves and lives as long
    // as `bytes` does. This field is declared first so that it is dropped
    // first, and it is never handed out as 'static.
    db: Db<'static>,
    bytes: Bytes,
}

/// Why [`File::open`] failed.
#[derive(Debug)]
pub enum FileError {
    Io(io::Error),
    Open(OpenError),
}

impl fmt::Display for FileError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FileError::Io(e) => e.fmt(f),
            FileError::Open(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for FileError {}

impl File {
    /// Opens the file at `path`, mapping it if `map` is set and reading it
    /// otherwise.
    pub fn open(path: &Path, map: bool, checksum: Checksum) -> Result<File, FileError> {
        let bytes = if map {
            Bytes::map(path)
        } else {
            Bytes::read(path)
        };
        File::new(bytes.map_err(FileError::Io)?, checksum).map_err(FileError::Open)
    }

    /// Opens bytes already in hand.
    pub fn new(bytes: Bytes, checksum: Checksum) -> Result<File, OpenError> {
        let slice = bytes.as_slice();
        // SAFETY: the buffer outlives `db` (see the field) and is never
        // changed. It is either a vector that `Bytes` doesn't touch again,
        // or a read-only mapping of a file that is only ever replaced (see
        // the module's comment).
        let slice: &'static [u8] =
            unsafe { core::slice::from_raw_parts(slice.as_ptr(), slice.len()) };
        let db = Db::open(slice, checksum)?;
        Ok(File { db, bytes })
    }

    /// The file's contents.
    pub fn db(&self) -> Db<'_> {
        self.db
    }

    /// The file's bytes.
    pub fn bytes(&self) -> &[u8] {
        self.bytes.as_slice()
    }
}

impl fmt::Debug for File {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("File")
            .field("len", &self.bytes().len())
            .finish()
    }
}

#[cfg(all(unix, target_pointer_width = "64"))]
mod map {
    use core::ffi::{c_int, c_void};
    use std::fs::File;
    use std::io;
    use std::os::fd::AsRawFd;

    // The same values on Linux and the BSDs, macOS included.
    const PROT_READ: c_int = 1;
    const MAP_PRIVATE: c_int = 2;
    const MAP_FAILED: *mut c_void = !0usize as *mut c_void;

    unsafe extern "C" {
        fn mmap(
            addr: *mut c_void,
            len: usize,
            prot: c_int,
            flags: c_int,
            fd: c_int,
            offset: i64,
        ) -> *mut c_void;
        fn munmap(addr: *mut c_void, len: usize) -> c_int;
    }

    /// A read-only mapping of a whole file.
    pub struct Mapping {
        ptr: *mut c_void,
        len: usize,
    }

    // SAFETY: the mapping is read-only and owned; nothing writes through it.
    unsafe impl Send for Mapping {}
    // SAFETY: as above.
    unsafe impl Sync for Mapping {}

    impl Mapping {
        pub fn new(file: &File, len: usize) -> io::Result<Self> {
            // SAFETY: a fresh read-only private mapping of an open file;
            // `len` is non-zero.
            let ptr = unsafe {
                mmap(
                    core::ptr::null_mut(),
                    len,
                    PROT_READ,
                    MAP_PRIVATE,
                    file.as_raw_fd(),
                    0,
                )
            };
            if ptr == MAP_FAILED {
                return Err(io::Error::last_os_error());
            }
            Ok(Mapping { ptr, len })
        }

        pub fn as_slice(&self) -> &[u8] {
            // SAFETY: `len` readable bytes at `ptr`, mapped until drop.
            unsafe { core::slice::from_raw_parts(self.ptr.cast::<u8>(), self.len) }
        }
    }

    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: mapped by `new`, unmapped once.
            unsafe { munmap(self.ptr, self.len) };
        }
    }
}
