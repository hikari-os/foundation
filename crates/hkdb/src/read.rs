// SPDX-License-Identifier: MPL-2.0

//! Reading files. Nothing here panics, whatever the bytes are. Every offset
//! and length is checked before it's used, and a bad one makes that lookup
//! return [`Invalid`].

use crate::format::{self, HEADER_SIZE, NO_PARENT, kind};
use crate::hash::{file_checksum, fnv1a};

const ENTRY: usize = 16;
const RECORD: usize = 16;

/// Why a file couldn't be opened.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OpenError {
    TooSmall,
    BadMagic,
    UnsupportedVersion,
    UnsupportedLayout,
    /// The size in the header isn't the file's size, so the file is
    /// truncated or has something extra after it.
    SizeMismatch,
    BadChecksum,
    BadIndex,
}

impl std::fmt::Display for OpenError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            OpenError::TooSmall | OpenError::BadMagic => "not an .hkdb file",
            OpenError::UnsupportedVersion => "an .hkdb version this libhkdb doesn't read",
            OpenError::UnsupportedLayout => "an .hkdb layout this libhkdb doesn't read",
            OpenError::SizeMismatch => "a truncated .hkdb file",
            OpenError::BadChecksum => "an .hkdb file whose checksum is wrong",
            OpenError::BadIndex => "a corrupt .hkdb file",
        })
    }
}

impl std::error::Error for OpenError {}

/// The part of the file a lookup reached is malformed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Invalid;

impl std::fmt::Display for Invalid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("a malformed part of an .hkdb file")
    }
}

impl std::error::Error for Invalid {}

/// Whether [`Db::open`] verifies the file's checksum.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Checksum {
    Verify,
    Skip,
}

/// An open file, as a view of its bytes. Cheap to copy.
#[derive(Clone, Copy)]
pub struct Db<'a> {
    bytes: &'a [u8],
    bucket_count: u32,
    entry_count: u32,
    buckets: usize,
    slots: usize,
    entries: usize,
    root: Dir<'a>,
}

/// A value read from a file, borrowing from it.
#[derive(Clone, Copy)]
pub enum Value<'a> {
    Directory(Dir<'a>),
    Bool(bool),
    I64(i64),
    U64(u64),
    F64(f64),
    /// Valid UTF-8, and followed by a NUL in the file, so it can back a
    /// fast-pass `hk_string` without copying.
    String(&'a str),
    /// Also followed by a NUL in the file.
    Bytes(&'a [u8]),
    /// Nanoseconds.
    Duration(i64),
    /// Nanoseconds since the Unix epoch, UTC.
    Instant(i64),
    Array(Array<'a>),
}

/// A directory. Its children are sorted by name.
#[derive(Clone, Copy)]
pub struct Dir<'a> {
    db: DbRef<'a>,
    entry: u32,
    at: usize,
    count: u32,
}

/// An array's elements.
#[derive(Clone, Copy)]
pub struct Array<'a> {
    db: DbRef<'a>,
    at: usize,
    count: u32,
}

/// The parts of a file that a `Dir` or `Array` needs. It is a `Db` without
/// the root, since a `Dir` holding a `Db` would make `Db` contain itself.
#[derive(Clone, Copy)]
struct DbRef<'a> {
    bytes: &'a [u8],
    entry_count: u32,
    entries: usize,
}

#[derive(Clone, Copy)]
struct Entry {
    hash: u32,
    parent: u32,
    name: u32,
    value: u32,
}

/// Reads a little-endian integer at `at`, or `None` if it isn't all inside
/// `b`. The same goes for `u32_at` and `u64_at`.
fn u16_at(b: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        b.get(at..at.checked_add(2)?)?.try_into().ok()?,
    ))
}

fn u32_at(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        b.get(at..at.checked_add(4)?)?.try_into().ok()?,
    ))
}

fn u64_at(b: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(
        b.get(at..at.checked_add(8)?)?.try_into().ok()?,
    ))
}

/// `at + count * size`, if it fits in `len`.
fn span_end(at: usize, count: u32, size: usize, len: usize) -> Option<usize> {
    let end = at.checked_add((count as usize).checked_mul(size)?)?;
    (end <= len).then_some(end)
}

impl<'a> DbRef<'a> {
    fn entry(self, i: u32) -> Result<Entry, Invalid> {
        if i >= self.entry_count {
            return Err(Invalid);
        }
        let at = self.entries + i as usize * ENTRY;
        let field = |n: usize| u32_at(self.bytes, at + 4 * n).ok_or(Invalid);
        Ok(Entry {
            hash: field(0)?,
            parent: field(1)?,
            name: field(2)?,
            value: field(3)?,
        })
    }

    /// A string record's bytes, without the NUL.
    fn string(self, at: u32) -> Result<&'a [u8], Invalid> {
        let at = at as usize;
        if !at.is_multiple_of(4) || at < HEADER_SIZE {
            return Err(Invalid);
        }
        let len = u32_at(self.bytes, at).ok_or(Invalid)? as usize;
        let start = at + 4;
        let end = start.checked_add(len).ok_or(Invalid)?;
        if self.bytes.get(end) != Some(&0) {
            return Err(Invalid);
        }
        self.bytes.get(start..end).ok_or(Invalid)
    }

    fn text(self, at: u32) -> Result<&'a str, Invalid> {
        std::str::from_utf8(self.string(at)?).map_err(|_| Invalid)
    }

    /// A value record's kind and payload.
    fn record(self, at: u32) -> Result<(u32, u64), Invalid> {
        let at = at as usize;
        if !at.is_multiple_of(8) || at < HEADER_SIZE {
            return Err(Invalid);
        }
        let kind = u32_at(self.bytes, at).ok_or(Invalid)?;
        let payload = u64_at(self.bytes, at + 8).ok_or(Invalid)?;
        Ok((kind, payload))
    }

    /// The value at `at`. `entry` is the entry it belongs to, and is `None`
    /// for an array element. A directory is only valid as an entry's value.
    fn value(self, at: u32, entry: Option<u32>) -> Result<Value<'a>, Invalid> {
        let (k, p) = self.record(at)?;
        let lo = p as u32;
        let hi = (p >> 32) as u32;
        Ok(match k {
            kind::DIRECTORY => Value::Directory(self.dir(entry.ok_or(Invalid)?, lo, hi)?),
            kind::BOOL => match p {
                0 => Value::Bool(false),
                1 => Value::Bool(true),
                _ => return Err(Invalid),
            },
            kind::I64 => Value::I64(p as i64),
            kind::U64 => Value::U64(p),
            kind::F64 => Value::F64(f64::from_bits(p)),
            kind::STRING if hi == 0 => Value::String(self.text(lo)?),
            kind::BYTES if hi == 0 => Value::Bytes(self.string(lo)?),
            kind::DURATION => Value::Duration(p as i64),
            kind::INSTANT => Value::Instant(p as i64),
            kind::ARRAY => {
                let start = lo as usize;
                if !start.is_multiple_of(8) || start < HEADER_SIZE {
                    return Err(Invalid);
                }
                // An array's elements lie before its own record, so nesting
                // always goes backwards through the file and ends.
                span_end(start, hi, RECORD, at as usize).ok_or(Invalid)?;
                Value::Array(Array {
                    db: self,
                    at: start,
                    count: hi,
                })
            }
            _ => return Err(Invalid),
        })
    }

    /// A directory whose child list is `count` entry numbers at `at`. Only the
    /// list's bounds are checked here. Each child is checked when it's read.
    fn dir(self, entry: u32, at: u32, count: u32) -> Result<Dir<'a>, Invalid> {
        let at = at as usize;
        if !at.is_multiple_of(4) || at < HEADER_SIZE {
            return Err(Invalid);
        }
        span_end(at, count, 4, self.bytes.len()).ok_or(Invalid)?;
        Ok(Dir {
            db: self,
            entry,
            at,
            count,
        })
    }
}

impl<'a> Db<'a> {
    /// Opens a file's bytes, checking the header and the index.
    pub fn open(bytes: &'a [u8], checksum: Checksum) -> Result<Self, OpenError> {
        if bytes.len() < HEADER_SIZE {
            return Err(OpenError::TooSmall);
        }
        if bytes[..4] != format::MAGIC {
            return Err(OpenError::BadMagic);
        }
        let header = |at| u32_at(bytes, at).ok_or(OpenError::TooSmall);
        if u16_at(bytes, 4) != Some(format::MAJOR) {
            return Err(OpenError::UnsupportedVersion);
        }
        if header(24)? != format::LAYOUT_IMMUTABLE {
            return Err(OpenError::UnsupportedLayout);
        }
        if header(16)? as usize != bytes.len() || bytes.len() > u32::MAX as usize {
            return Err(OpenError::SizeMismatch);
        }
        if checksum == Checksum::Verify && header(12)? != file_checksum(bytes) {
            return Err(OpenError::BadChecksum);
        }

        let bad = OpenError::BadIndex;
        let index = header(20)? as usize;
        if !index.is_multiple_of(8) || index < HEADER_SIZE {
            return Err(bad);
        }
        let bucket_count = u32_at(bytes, index).ok_or(bad)?;
        let entry_count = u32_at(bytes, index + 4).ok_or(bad)?;
        if bucket_count == 0 || entry_count == 0 {
            return Err(bad);
        }
        let buckets = index + 8;
        let slots = span_end(buckets, bucket_count, 4, bytes.len()).ok_or(bad)?;
        let entries = span_end(slots, entry_count, 4, bytes.len()).ok_or(bad)?;
        span_end(entries, entry_count, ENTRY, bytes.len()).ok_or(bad)?;

        let db = DbRef {
            bytes,
            entry_count,
            entries,
        };
        let root = db.entry(0).map_err(|_| bad)?;
        if root.parent != NO_PARENT || !db.string(root.name).map_err(|_| bad)?.is_empty() {
            return Err(bad);
        }
        let Ok(Value::Directory(root)) = db.value(root.value, Some(0)) else {
            return Err(bad);
        };
        Ok(Db {
            bytes,
            bucket_count,
            entry_count,
            buckets,
            slots,
            entries,
            root,
        })
    }

    fn db(&self) -> DbRef<'a> {
        DbRef {
            bytes: self.bytes,
            entry_count: self.entry_count,
            entries: self.entries,
        }
    }

    /// The content ID from the header. Files with different contents have
    /// different IDs.
    pub fn content_id(&self) -> [u8; 16] {
        let mut id = [0; 16];
        id.copy_from_slice(&self.bytes[32..48]);
        id
    }

    /// The root directory, `/`.
    pub fn root(&self) -> Dir<'a> {
        self.root
    }

    /// The value at `path`. Returns `Ok(None)` if there's nothing there or
    /// `path` isn't a valid path.
    pub fn get(&self, path: &str) -> Result<Option<Value<'a>>, Invalid> {
        if !format::is_valid_path(path) {
            return Ok(None);
        }
        if path == "/" {
            return Ok(Some(Value::Directory(self.root)));
        }
        let hash = fnv1a(path.as_bytes());
        let bucket = hash % self.bucket_count;
        let start = self.bucket(bucket)?;
        let end = if bucket + 1 < self.bucket_count {
            self.bucket(bucket + 1)?
        } else {
            self.entry_count
        };
        if start > end || end > self.entry_count {
            return Err(Invalid);
        }
        let db = self.db();
        for slot in start..end {
            let num = u32_at(self.bytes, self.slots + 4 * slot as usize).ok_or(Invalid)?;
            let entry = db.entry(num)?;
            if entry.hash == hash && self.is_path(num, entry, path)? {
                return db.value(entry.value, Some(num)).map(Some);
            }
        }
        Ok(None)
    }

    /// The directory at `path`. Returns `Ok(None)` if there's nothing there
    /// or it's a value.
    pub fn dir(&self, path: &str) -> Result<Option<Dir<'a>>, Invalid> {
        Ok(match self.get(path)? {
            Some(Value::Directory(d)) => Some(d),
            _ => None,
        })
    }

    /// Rebuilds a directory from the parts [`Dir::raw`] gave. The C API's
    /// cursors use this. The parts are checked again, because they have
    /// been outside this crate in the meantime.
    pub(crate) fn dir_from_raw(&self, entry: u32, at: u32, count: u32) -> Result<Dir<'a>, Invalid> {
        self.db().dir(entry, at, count)
    }

    /// Rebuilds an array from the parts [`Array::raw`] gave, checking them
    /// again.
    pub(crate) fn array_from_raw(&self, at: u32, count: u32) -> Result<Array<'a>, Invalid> {
        let start = at as usize;
        if !start.is_multiple_of(8) || start < HEADER_SIZE {
            return Err(Invalid);
        }
        span_end(start, count, RECORD, self.bytes.len()).ok_or(Invalid)?;
        Ok(Array {
            db: self.db(),
            at: start,
            count,
        })
    }

    fn bucket(&self, b: u32) -> Result<u32, Invalid> {
        u32_at(self.bytes, self.buckets + 4 * b as usize).ok_or(Invalid)
    }

    /// Whether entry `num` is the one for `path`. An entry stores only its
    /// own name, so this compares names up through its parents.
    fn is_path(&self, mut num: u32, mut entry: Entry, mut path: &str) -> Result<bool, Invalid> {
        let db = self.db();
        loop {
            let Some((prefix, last)) = path.rsplit_once('/') else {
                return Ok(false);
            };
            if db.string(entry.name)? != last.as_bytes() {
                return Ok(false);
            }
            let parent = entry.parent;
            // Parents come first, so this only ever goes down to 0.
            if parent == NO_PARENT || parent >= num {
                return Err(Invalid);
            }
            if prefix.is_empty() {
                return Ok(parent == 0);
            }
            if parent == 0 {
                return Ok(false);
            }
            let up = db.entry(parent)?;
            if db.record(up.value)?.0 != kind::DIRECTORY {
                return Err(Invalid);
            }
            num = parent;
            entry = up;
            path = prefix;
        }
    }
}

impl<'a> Dir<'a> {
    /// Its entry and the offset of its children, which the C API keeps as a
    /// cursor.
    pub(crate) fn raw(&self) -> (u32, u32) {
        (self.entry, self.at as u32)
    }

    pub fn len(&self) -> usize {
        self.count as usize
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Child `i`'s entry number and entry. The entry has to come after this
    /// directory's and name it as its parent.
    fn child_entry(&self, i: usize) -> Result<(u32, Entry), Invalid> {
        let db = self.db;
        if i >= self.len() {
            return Err(Invalid);
        }
        let num = u32_at(db.bytes, self.at + 4 * i).ok_or(Invalid)?;
        if num <= self.entry {
            return Err(Invalid);
        }
        let entry = db.entry(num)?;
        if entry.parent != self.entry {
            return Err(Invalid);
        }
        Ok((num, entry))
    }

    /// The name and value of child `i`, counting in name order.
    pub fn child(&self, i: usize) -> Result<(&'a str, Value<'a>), Invalid> {
        let db = self.db;
        let (num, entry) = self.child_entry(i)?;
        Ok((db.text(entry.name)?, db.value(entry.value, Some(num))?))
    }

    /// The children, in name order.
    pub fn iter(&self) -> impl Iterator<Item = Result<(&'a str, Value<'a>), Invalid>> + 'a {
        let dir = *self;
        (0..dir.len()).map(move |i| dir.child(i))
    }

    /// The child named `name`, found by binary search.
    pub fn get(&self, name: &str) -> Result<Option<Value<'a>>, Invalid> {
        let db = self.db;
        let (mut lo, mut hi) = (0, self.len());
        while lo < hi {
            let mid = lo + (hi - lo) / 2;
            let (num, entry) = self.child_entry(mid)?;
            match db.string(entry.name)?.cmp(name.as_bytes()) {
                std::cmp::Ordering::Less => lo = mid + 1,
                std::cmp::Ordering::Greater => hi = mid,
                std::cmp::Ordering::Equal => return db.value(entry.value, Some(num)).map(Some),
            }
        }
        Ok(None)
    }
}

impl<'a> Array<'a> {
    /// The offset of its elements, which the C API keeps as a cursor.
    pub(crate) fn raw(&self) -> u32 {
        self.at as u32
    }

    pub fn len(&self) -> usize {
        self.count as usize
    }

    pub fn is_empty(&self) -> bool {
        self.count == 0
    }

    /// Element `i`.
    pub fn get(&self, i: usize) -> Result<Value<'a>, Invalid> {
        if i >= self.len() {
            return Err(Invalid);
        }
        self.db.value((self.at + RECORD * i) as u32, None)
    }

    pub fn iter(&self) -> impl Iterator<Item = Result<Value<'a>, Invalid>> + 'a {
        let array = *self;
        (0..array.len()).map(move |i| array.get(i))
    }
}
