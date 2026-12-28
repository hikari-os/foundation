// SPDX-License-Identifier: MPL-2.0

//! The C API declared in `hkdb.h`.
//!
//! The names and status codes aren't settled yet and there is no symbol
//! versioning for now. The rule is that an exported function never changes
//! its meaning or signature. A function that has to change gets a new name.
//!
//! An `hkdb` is an open file. It is immutable, so any number of threads can
//! use it at once. Values borrow from it and stay valid until `hkdb_close`.
//! An `hkdb_builder` holds a file's contents while they are being changed,
//! and only one thread may use it at a time.

use core::ffi::{c_char, c_void};

use crate::disk::{self, UpdateError};
use crate::file::{Bytes, File};
use crate::read::{Checksum, Db, Invalid, OpenError, Value};
use crate::write::{BuildError, Builder, Item};

pub const HKDB_OK: i32 = 0;
pub const HKDB_NOT_FOUND: i32 = 1;
pub const HKDB_INVALID: i32 = 2;
pub const HKDB_BAD_ARGUMENT: i32 = 3;
pub const HKDB_IO_ERROR: i32 = 4;
pub const HKDB_NOT_HKDB: i32 = 5;
pub const HKDB_UNSUPPORTED: i32 = 6;
pub const HKDB_CORRUPT: i32 = 7;
pub const HKDB_CONFLICT: i32 = 8;
pub const HKDB_TOO_LARGE: i32 = 9;
pub const HKDB_TOO_DEEP: i32 = 10;

pub const HKDB_OPEN_MAP: u32 = 1;
pub const HKDB_OPEN_VERIFY: u32 = 2;

/// The library's ABI version, for feature checks.
pub const HKDB_ABI_VERSION: u32 = 1;

/// An open file.
pub struct Hkdb {
    file: File,
}

/// `hkdb_value` in the header. Its layout is part of the ABI.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HkdbValue {
    pub kind: u32,
    /// The length of a string or bytes, or the number of children or
    /// elements of a directory or array.
    pub count: u32,
    /// For a directory or array, an opaque cursor to pass back.
    pub cursor: u64,
    pub value: HkdbValueData,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union HkdbValueData {
    pub boolean: bool,
    pub i64: i64,
    pub u64: u64,
    pub f64: f64,
    /// A string (UTF-8) or bytes. Either one is followed by a NUL.
    pub data: *const u8,
}

const _: () = assert!(size_of::<HkdbValue>() == 24);

impl HkdbValue {
    fn of(value: Value<'_>) -> Self {
        use crate::format::kind;
        let (kind, count, cursor, value) = match value {
            Value::Directory(d) => {
                let (entry, at) = d.raw();
                let cursor = (entry as u64) << 32 | at as u64;
                (
                    kind::DIRECTORY,
                    d.len() as u32,
                    cursor,
                    HkdbValueData { u64: 0 },
                )
            }
            Value::Bool(b) => (kind::BOOL, 0, 0, HkdbValueData { boolean: b }),
            Value::I64(v) => (kind::I64, 0, 0, HkdbValueData { i64: v }),
            Value::U64(v) => (kind::U64, 0, 0, HkdbValueData { u64: v }),
            Value::F64(v) => (kind::F64, 0, 0, HkdbValueData { f64: v }),
            Value::String(s) => (
                kind::STRING,
                s.len() as u32,
                0,
                HkdbValueData { data: s.as_ptr() },
            ),
            Value::Bytes(b) => (
                kind::BYTES,
                b.len() as u32,
                0,
                HkdbValueData { data: b.as_ptr() },
            ),
            Value::Duration(v) => (kind::DURATION, 0, 0, HkdbValueData { i64: v }),
            Value::Instant(v) => (kind::INSTANT, 0, 0, HkdbValueData { i64: v }),
            Value::Array(a) => (
                kind::ARRAY,
                a.len() as u32,
                a.raw() as u64,
                HkdbValueData { u64: 0 },
            ),
        };
        HkdbValue {
            kind,
            count,
            cursor,
            value,
        }
    }
}

fn status_of_open(e: OpenError) -> i32 {
    match e {
        OpenError::TooSmall | OpenError::BadMagic => HKDB_NOT_HKDB,
        OpenError::UnsupportedVersion | OpenError::UnsupportedLayout => HKDB_UNSUPPORTED,
        OpenError::SizeMismatch | OpenError::BadChecksum | OpenError::BadIndex => HKDB_CORRUPT,
    }
}

fn checksum(flags: u32) -> Checksum {
    if flags & HKDB_OPEN_VERIFY != 0 {
        Checksum::Verify
    } else {
        Checksum::Skip
    }
}

/// Checks the bytes and boxes them as an `hkdb`.
fn finish_open(bytes: Bytes, flags: u32, out: *mut *mut Hkdb) -> i32 {
    let file = match File::new(bytes, checksum(flags)) {
        Ok(file) => file,
        Err(e) => return status_of_open(e),
    };
    // SAFETY: `out` checked non-null by the callers.
    unsafe { out.write(Box::into_raw(Box::new(Hkdb { file }))) };
    HKDB_OK
}

/// Borrows a byte string. Null is empty.
///
/// # Safety
///
/// `ptr` is null or points at `len` readable bytes.
unsafe fn slice<'a>(ptr: *const c_char, len: usize) -> &'a [u8] {
    if ptr.is_null() || len == 0 {
        &[]
    } else {
        // SAFETY: guaranteed by the caller.
        unsafe { core::slice::from_raw_parts(ptr.cast(), len) }
    }
}

impl Hkdb {
    /// The file's contents. The file was checked when it was opened, so
    /// this only reads the header again and skips the checksum.
    fn db(&self) -> Result<Db<'_>, i32> {
        Ok(self.file.db())
    }
}

/// Turns a lookup's result into a status. A found value is converted with
/// `f` and written to `out`, which is left untouched otherwise.
fn status<T>(
    r: Result<Option<T>, Invalid>,
    out: *mut HkdbValue,
    f: impl FnOnce(T) -> HkdbValue,
) -> i32 {
    match r {
        Ok(Some(v)) => {
            // SAFETY: `out` checked non-null by the callers.
            unsafe { out.write(f(v)) };
            HKDB_OK
        }
        Ok(None) => HKDB_NOT_FOUND,
        Err(Invalid) => HKDB_INVALID,
    }
}

#[unsafe(no_mangle)]
pub extern "C" fn hkdb_abi_version() -> u32 {
    HKDB_ABI_VERSION
}

/// Opens the file at `path`, a NUL-terminated string (UTF-8 on Windows).
///
/// # Safety
///
/// `path` is a NUL-terminated string; `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_open(path: *const c_char, flags: u32, out: *mut *mut Hkdb) -> i32 {
    if path.is_null() || out.is_null() {
        return HKDB_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let raw = unsafe { core::ffi::CStr::from_ptr(path) };
    #[cfg(unix)]
    let path = {
        use std::os::unix::ffi::OsStrExt;
        std::path::Path::new(std::ffi::OsStr::from_bytes(raw.to_bytes()))
    };
    #[cfg(not(unix))]
    let Ok(path) = raw.to_str().map(std::path::Path::new) else {
        return HKDB_BAD_ARGUMENT;
    };
    let bytes = if flags & HKDB_OPEN_MAP != 0 {
        Bytes::map(path)
    } else {
        Bytes::read(path)
    };
    match bytes {
        Ok(bytes) => finish_open(bytes, flags, out),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => HKDB_NOT_FOUND,
        Err(_) => HKDB_IO_ERROR,
    }
}

/// Opens a copy of `len` bytes at `bytes`. `HKDB_OPEN_MAP` is ignored.
///
/// # Safety
///
/// `bytes` points at `len` readable bytes (or is null with `len` 0); `out`
/// is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_open_bytes(
    bytes: *const c_void,
    len: usize,
    flags: u32,
    out: *mut *mut Hkdb,
) -> i32 {
    if out.is_null() || (bytes.is_null() && len != 0) {
        return HKDB_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let copy = unsafe { slice(bytes.cast(), len) }.to_vec();
    finish_open(Bytes::owned(copy), flags, out)
}

/// Closes a file. Null is ignored. Values read from the file are invalid
/// afterwards.
///
/// # Safety
///
/// `db` is null or an open file, not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_close(db: *mut Hkdb) {
    if !db.is_null() {
        // SAFETY: guaranteed by the caller.
        drop(unsafe { Box::from_raw(db) });
    }
}

/// Writes the file's content ID (16 bytes).
///
/// # Safety
///
/// `db` is an open file; `id` points at 16 writable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_content_id(db: *const Hkdb, id: *mut u8) {
    // SAFETY: guaranteed by the caller.
    let (db, id) = unsafe { (&*db, &mut *id.cast::<[u8; 16]>()) };
    *id = db.db().map(|d| d.content_id()).unwrap_or([0; 16]);
}

/// Writes the root directory.
///
/// # Safety
///
/// `db` is an open file; `out` is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_root(db: *const Hkdb, out: *mut HkdbValue) -> i32 {
    if db.is_null() || out.is_null() {
        return HKDB_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let db = unsafe { &*db };
    match db.db() {
        Ok(d) => status(Ok(Some(d.root())), out, |r| {
            HkdbValue::of(Value::Directory(r))
        }),
        Err(s) => s,
    }
}

/// Looks up the value at a path (`path_len` bytes, UTF-8).
///
/// # Safety
///
/// `db` is an open file; `path` points at `path_len` readable bytes; `out`
/// is writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_get(
    db: *const Hkdb,
    path: *const c_char,
    path_len: usize,
    out: *mut HkdbValue,
) -> i32 {
    if db.is_null() || out.is_null() || (path.is_null() && path_len != 0) {
        return HKDB_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let (db, path) = unsafe { (&*db, slice(path, path_len)) };
    let Ok(path) = std::str::from_utf8(path) else {
        return HKDB_NOT_FOUND;
    };
    match db.db() {
        Ok(d) => status(d.get(path), out, HkdbValue::of),
        Err(s) => s,
    }
}

/// The directory a value describes, if it is a directory.
fn dir_of<'a>(db: &Db<'a>, value: &HkdbValue) -> Result<crate::read::Dir<'a>, i32> {
    if value.kind != crate::format::kind::DIRECTORY {
        return Err(HKDB_BAD_ARGUMENT);
    }
    db.dir_from_raw(
        (value.cursor >> 32) as u32,
        value.cursor as u32,
        value.count,
    )
    .map_err(|_| HKDB_INVALID)
}

/// Gets child `index` of a directory, counting in name order. Writes the
/// child's name and value. The name is borrowed from the file and is
/// followed by a NUL.
///
/// # Safety
///
/// `db` is an open file; `dir` a value read from it; `name`, `name_len`
/// and `out` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_dir_child(
    db: *const Hkdb,
    dir: *const HkdbValue,
    index: u32,
    name: *mut *const c_char,
    name_len: *mut usize,
    out: *mut HkdbValue,
) -> i32 {
    if db.is_null() || dir.is_null() || name.is_null() || name_len.is_null() || out.is_null() {
        return HKDB_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let (db, dir) = unsafe { (&*db, &*dir) };
    let result = db.db().and_then(|d| dir_of(&d, dir)).and_then(|d| {
        if index as usize >= d.len() {
            return Err(HKDB_NOT_FOUND);
        }
        d.child(index as usize).map_err(|_| HKDB_INVALID)
    });
    match result {
        Ok((n, v)) => {
            // SAFETY: checked non-null above.
            unsafe {
                name.write(n.as_ptr().cast());
                name_len.write(n.len());
                out.write(HkdbValue::of(v));
            }
            HKDB_OK
        }
        Err(s) => s,
    }
}

/// Gets the child of a directory named `name` (`name_len` bytes).
///
/// # Safety
///
/// As [`hkdb_dir_child`]; `name` points at `name_len` readable bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_dir_get(
    db: *const Hkdb,
    dir: *const HkdbValue,
    name: *const c_char,
    name_len: usize,
    out: *mut HkdbValue,
) -> i32 {
    if db.is_null() || dir.is_null() || out.is_null() || (name.is_null() && name_len != 0) {
        return HKDB_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let (db, dir, name) = unsafe { (&*db, &*dir, slice(name, name_len)) };
    let Ok(name) = std::str::from_utf8(name) else {
        return HKDB_NOT_FOUND;
    };
    let d = match db.db() {
        Ok(d) => d,
        Err(s) => return s,
    };
    match dir_of(&d, dir) {
        Ok(dir) => status(dir.get(name), out, HkdbValue::of),
        Err(s) => s,
    }
}

/// Gets element `index` of an array.
///
/// # Safety
///
/// `db` is an open file; `array` a value read from it; `out` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_array_get(
    db: *const Hkdb,
    array: *const HkdbValue,
    index: u32,
    out: *mut HkdbValue,
) -> i32 {
    if db.is_null() || array.is_null() || out.is_null() {
        return HKDB_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let (db, array) = unsafe { (&*db, &*array) };
    if array.kind != crate::format::kind::ARRAY {
        return HKDB_BAD_ARGUMENT;
    }
    let d = match db.db() {
        Ok(d) => d,
        Err(s) => return s,
    };
    let Ok(a) = d.array_from_raw(array.cursor as u32, array.count) else {
        return HKDB_INVALID;
    };
    if index as usize >= a.len() {
        return HKDB_NOT_FOUND;
    }
    status(a.get(index as usize).map(Some), out, HkdbValue::of)
}

// --- Building and writing -----------------------------------------------------

/// `hkdb_item` in the header, a value to write. Its layout is part of the
/// ABI.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HkdbItem {
    pub kind: u32,
    /// The length of a string or bytes, or the number of items in an array.
    pub count: u32,
    pub value: HkdbItemData,
}

#[repr(C)]
#[derive(Clone, Copy)]
pub union HkdbItemData {
    pub boolean: bool,
    pub i64: i64,
    pub u64: u64,
    pub f64: f64,
    /// A string (UTF-8) or bytes. No NUL is needed.
    pub data: *const u8,
    /// An array's items.
    pub items: *const HkdbItem,
}

const _: () = assert!(size_of::<HkdbItem>() == 16);

fn build_status(e: BuildError) -> i32 {
    match e {
        BuildError::InvalidPath(_) => HKDB_BAD_ARGUMENT,
        BuildError::Conflict(_) => HKDB_CONFLICT,
        BuildError::TooLarge => HKDB_TOO_LARGE,
        BuildError::TooDeep => HKDB_TOO_DEEP,
    }
}

/// Makes an owned copy of a C item.
///
/// # Safety
///
/// `item`'s pointers are readable for their counts, recursively.
unsafe fn item_of(item: &HkdbItem, nesting: usize) -> Result<Item, i32> {
    use crate::format::kind;
    // SAFETY (the union reads and slices): guaranteed by the caller.
    unsafe {
        let data = || slice(item.value.data.cast(), item.count as usize);
        Ok(match item.kind {
            kind::BOOL => Item::Bool(item.value.boolean),
            kind::I64 => Item::I64(item.value.i64),
            kind::U64 => Item::U64(item.value.u64),
            kind::F64 => Item::F64(item.value.f64),
            kind::STRING => Item::String(
                std::str::from_utf8(data())
                    .map_err(|_| HKDB_BAD_ARGUMENT)?
                    .to_owned(),
            ),
            kind::BYTES => Item::Bytes(data().to_vec()),
            kind::DURATION => Item::Duration(item.value.i64),
            kind::INSTANT => Item::Instant(item.value.i64),
            kind::ARRAY => {
                if nesting >= crate::format::MAX_NESTING {
                    return Err(HKDB_TOO_DEEP);
                }
                let items: &[HkdbItem] = if item.count == 0 {
                    &[]
                } else if item.value.items.is_null() {
                    return Err(HKDB_BAD_ARGUMENT);
                } else {
                    core::slice::from_raw_parts(item.value.items, item.count as usize)
                };
                Item::Array(
                    items
                        .iter()
                        .map(|i| item_of(i, nesting + 1))
                        .collect::<Result<_, _>>()?,
                )
            }
            _ => return Err(HKDB_BAD_ARGUMENT),
        })
    }
}

/// A UTF-8 path argument.
///
/// # Safety
///
/// `path` points at `len` readable bytes, or is null with `len` 0.
unsafe fn path_arg<'a>(path: *const c_char, len: usize) -> Result<&'a str, i32> {
    if path.is_null() && len != 0 {
        return Err(HKDB_BAD_ARGUMENT);
    }
    // SAFETY: guaranteed by the caller.
    std::str::from_utf8(unsafe { slice(path, len) }).map_err(|_| HKDB_BAD_ARGUMENT)
}

/// A NUL-terminated file path argument.
///
/// # Safety
///
/// `path` is null or NUL-terminated.
unsafe fn file_arg(path: *const c_char) -> Result<std::path::PathBuf, i32> {
    if path.is_null() {
        return Err(HKDB_BAD_ARGUMENT);
    }
    // SAFETY: guaranteed by the caller.
    let raw = unsafe { core::ffi::CStr::from_ptr(path) };
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        Ok(std::ffi::OsStr::from_bytes(raw.to_bytes()).into())
    }
    #[cfg(not(unix))]
    raw.to_str().map(Into::into).map_err(|_| HKDB_BAD_ARGUMENT)
}

fn io_status(e: &std::io::Error) -> i32 {
    if e.kind() == std::io::ErrorKind::NotFound {
        HKDB_NOT_FOUND
    } else {
        HKDB_IO_ERROR
    }
}

/// Creates a new, empty builder.
#[unsafe(no_mangle)]
pub extern "C" fn hkdb_builder_new() -> *mut Builder {
    Box::into_raw(Box::new(Builder::new()))
}

/// Creates a builder holding an open file's contents.
///
/// # Safety
///
/// `db` is an open file; `out` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_builder_from(db: *const Hkdb, out: *mut *mut Builder) -> i32 {
    if db.is_null() || out.is_null() {
        return HKDB_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let db = unsafe { &*db };
    let d = match db.db() {
        Ok(d) => d,
        Err(s) => return s,
    };
    match Builder::from_db(&d) {
        // SAFETY: `out` checked non-null.
        Ok(b) => unsafe {
            out.write(Box::into_raw(Box::new(b)));
            HKDB_OK
        },
        Err(Invalid) => HKDB_INVALID,
    }
}

/// Frees a builder. Null is ignored.
///
/// # Safety
///
/// `builder` is null or a builder, not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_builder_free(builder: *mut Builder) {
    if !builder.is_null() {
        // SAFETY: guaranteed by the caller.
        drop(unsafe { Box::from_raw(builder) });
    }
}

/// Sets the value at a path, creating its directories.
///
/// # Safety
///
/// `builder` is a builder; `path` points at `path_len` bytes; `item` is a
/// readable item.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_builder_set(
    builder: *mut Builder,
    path: *const c_char,
    path_len: usize,
    item: *const HkdbItem,
) -> i32 {
    if builder.is_null() || item.is_null() {
        return HKDB_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let (builder, path, item) = unsafe {
        let path = match path_arg(path, path_len) {
            Ok(p) => p,
            Err(s) => return s,
        };
        let item = match item_of(&*item, 0) {
            Ok(i) => i,
            Err(s) => return s,
        };
        (&mut *builder, path, item)
    };
    match builder.set(path, item) {
        Ok(()) => HKDB_OK,
        Err(e) => build_status(e),
    }
}

/// Creates the directory at a path, and its parents.
///
/// # Safety
///
/// `builder` is a builder; `path` points at `path_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_builder_directory(
    builder: *mut Builder,
    path: *const c_char,
    path_len: usize,
) -> i32 {
    if builder.is_null() {
        return HKDB_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let (builder, path) = match unsafe { path_arg(path, path_len) } {
        Ok(p) => (unsafe { &mut *builder }, p),
        Err(s) => return s,
    };
    match builder.directory(path) {
        Ok(()) => HKDB_OK,
        Err(e) => build_status(e),
    }
}

/// Removes the value or directory at a path, with everything in it.
/// Returns `HKDB_NOT_FOUND` if there was nothing there.
///
/// # Safety
///
/// `builder` is a builder; `path` points at `path_len` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_builder_remove(
    builder: *mut Builder,
    path: *const c_char,
    path_len: usize,
) -> i32 {
    if builder.is_null() {
        return HKDB_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let (builder, path) = match unsafe { path_arg(path, path_len) } {
        Ok(p) => (unsafe { &mut *builder }, p),
        Err(s) => return s,
    };
    if builder.remove(path) {
        HKDB_OK
    } else {
        HKDB_NOT_FOUND
    }
}

/// Builds the file's bytes. The caller owns them and frees them with
/// `hkdb_bytes_free`.
///
/// # Safety
///
/// `builder` is a builder; `bytes` and `len` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_builder_finish(
    builder: *const Builder,
    bytes: *mut *mut u8,
    len: *mut usize,
) -> i32 {
    if builder.is_null() || bytes.is_null() || len.is_null() {
        return HKDB_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    match unsafe { &*builder }.finish() {
        Ok(v) => {
            let boxed = v.into_boxed_slice();
            // SAFETY: checked non-null.
            unsafe {
                len.write(boxed.len());
                bytes.write(Box::into_raw(boxed).cast());
            }
            HKDB_OK
        }
        Err(e) => build_status(e),
    }
}

/// Frees bytes from `hkdb_builder_finish`. Null is ignored.
///
/// # Safety
///
/// `bytes` and `len` are as `hkdb_builder_finish` gave them, not used
/// again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_bytes_free(bytes: *mut u8, len: usize) {
    if !bytes.is_null() {
        // SAFETY: guaranteed by the caller.
        drop(unsafe { Box::from_raw(core::ptr::slice_from_raw_parts_mut(bytes, len)) });
    }
}

/// Writes the file to `path`, atomically replacing any file there. It
/// takes no lock, which suits a file with a single writer, such as an index
/// built at install time. Use `hkdb_update` where several may write.
///
/// # Safety
///
/// `builder` is a builder; `path` NUL-terminated.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_builder_write(builder: *const Builder, path: *const c_char) -> i32 {
    if builder.is_null() {
        return HKDB_BAD_ARGUMENT;
    }
    // SAFETY: guaranteed by the caller.
    let (builder, path) = match unsafe { file_arg(path) } {
        Ok(p) => (unsafe { &*builder }, p),
        Err(s) => return s,
    };
    let bytes = match builder.finish() {
        Ok(b) => b,
        Err(e) => return build_status(e),
    };
    match disk::replace(&path, &bytes) {
        Ok(()) => HKDB_OK,
        Err(e) => io_status(&e),
    }
}

/// The callback that makes `hkdb_update`'s change. It returns `HKDB_OK` to
/// have what it leaves in the builder written. Any other value writes
/// nothing, and `hkdb_update` returns that value.
pub type HkdbChange = unsafe extern "C" fn(builder: *mut Builder, context: *mut c_void) -> i32;

/// Changes the file at `path` while holding its lock (`<path>.lock`).
/// `change` is given the current contents, or an empty builder if there's
/// no file yet. If the current file is corrupt it is left alone, and the
/// call returns `HKDB_CORRUPT` or a similar code.
///
/// # Safety
///
/// `path` NUL-terminated; `change` callable with `context`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hkdb_update(
    path: *const c_char,
    change: Option<HkdbChange>,
    context: *mut c_void,
) -> i32 {
    let Some(change) = change else {
        return HKDB_BAD_ARGUMENT;
    };
    // SAFETY: guaranteed by the caller.
    let path = match unsafe { file_arg(path) } {
        Ok(p) => p,
        Err(s) => return s,
    };
    let result = disk::update(&path, |builder| {
        // SAFETY: a live builder for the call; `context` as the caller said.
        match unsafe { change(builder, context) } {
            HKDB_OK => Ok(()),
            status => Err(status),
        }
    });
    match result {
        Ok(()) => HKDB_OK,
        Err(UpdateError::Cancelled(status)) => status,
        Err(UpdateError::Io(e)) => io_status(&e),
        Err(UpdateError::Open(e)) => status_of_open(e),
        Err(UpdateError::Invalid) => HKDB_CORRUPT,
        Err(UpdateError::Build(e)) => build_status(e),
    }
}
