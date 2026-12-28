// SPDX-License-Identifier: MPL-2.0

//! Building files in memory. [`Builder::finish`] gives the bytes, and the
//! `disk` module writes them to a file.

use std::collections::{BTreeMap, HashMap};

use crate::format::{self, HEADER_SIZE, MAX_NESTING, NO_PARENT, kind};
use crate::hash::{file_checksum, fnv1a, fnv1a_128};
use crate::read::{Db, Dir, Invalid, Value};

/// A value to write.
#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    Bool(bool),
    I64(i64),
    U64(u64),
    F64(f64),
    String(String),
    Bytes(Vec<u8>),
    /// Nanoseconds.
    Duration(i64),
    /// Nanoseconds since the Unix epoch, UTC.
    Instant(i64),
    Array(Vec<Item>),
}

/// Why a change or a build was refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BuildError {
    /// Not a valid path, or the root where a value was asked for.
    InvalidPath(String),
    /// A value where a directory is needed, or the reverse.
    Conflict(String),
    /// Arrays nested deeper than `MAX_NESTING`.
    TooDeep,
    /// The file would be 4 GiB or more.
    TooLarge,
}

impl std::fmt::Display for BuildError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            BuildError::InvalidPath(p) => write!(f, "not a valid .hkdb path: {p:?}"),
            BuildError::Conflict(p) => write!(
                f,
                "a value where a directory is needed, or the reverse: {p:?}"
            ),
            BuildError::TooDeep => f.write_str("arrays nested too deep"),
            BuildError::TooLarge => f.write_str("too large for an .hkdb file"),
        }
    }
}

impl std::error::Error for BuildError {}

#[derive(Debug, Clone)]
enum Node {
    Dir(BTreeMap<String, Node>),
    Leaf(Item),
}

/// A file's contents as a tree, which you change and then write.
#[derive(Debug, Clone, Default)]
pub struct Builder {
    root: BTreeMap<String, Node>,
    content_id: Option<[u8; 16]>,
}

/// Splits a path into its components, refusing one that isn't valid. The
/// root gives none.
fn components(path: &str) -> Result<Vec<&str>, BuildError> {
    if !format::is_valid_path(path) {
        return Err(BuildError::InvalidPath(path.to_owned()));
    }
    Ok(path.split('/').skip(1).filter(|c| !c.is_empty()).collect())
}

impl Builder {
    pub fn new() -> Self {
        Self::default()
    }

    /// Starts from the contents of an open file, to change them and write
    /// them back. Saving a setting works this way: read, change, replace.
    pub fn from_db(db: &Db<'_>) -> Result<Self, Invalid> {
        let mut root = BTreeMap::new();
        load(db.root(), 1, &mut root)?;
        Ok(Builder {
            root,
            content_id: None,
        })
    }

    /// Sets the content ID, instead of deriving one from the contents.
    /// Meant for tests.
    pub fn content_id(&mut self, id: [u8; 16]) -> &mut Self {
        self.content_id = Some(id);
        self
    }

    /// Sets the value at `path`, creating its directories.
    pub fn set(&mut self, path: &str, item: Item) -> Result<(), BuildError> {
        let parts = components(path)?;
        let Some((last, dirs)) = parts.split_last() else {
            return Err(BuildError::InvalidPath(path.to_owned()));
        };
        let dir = self.make_dirs(dirs, path)?;
        if let Some(Node::Dir(_)) = dir.get(*last) {
            return Err(BuildError::Conflict(path.to_owned()));
        }
        dir.insert((*last).to_owned(), Node::Leaf(item));
        Ok(())
    }

    /// Creates the directory at `path`, and its parents.
    pub fn directory(&mut self, path: &str) -> Result<(), BuildError> {
        let parts = components(path)?;
        self.make_dirs(&parts, path).map(|_| ())
    }

    /// Removes the value or directory at `path`, with everything in it.
    /// Returns whether there was one.
    pub fn remove(&mut self, path: &str) -> bool {
        let Ok(parts) = components(path) else {
            return false;
        };
        let Some((last, dirs)) = parts.split_last() else {
            return false;
        };
        let mut dir = &mut self.root;
        for name in dirs {
            match dir.get_mut(*name) {
                Some(Node::Dir(d)) => dir = d,
                _ => return false,
            }
        }
        dir.remove(*last).is_some()
    }

    /// The value at `path`, if there is one and it isn't a directory.
    pub fn get(&self, path: &str) -> Option<&Item> {
        let parts = components(path).ok()?;
        let (last, dirs) = parts.split_last()?;
        let mut dir = &self.root;
        for name in dirs {
            match dir.get(*name)? {
                Node::Dir(d) => dir = d,
                Node::Leaf(_) => return None,
            }
        }
        match dir.get(*last)? {
            Node::Leaf(item) => Some(item),
            Node::Dir(_) => None,
        }
    }

    /// Walks down `names`, creating the directories that are missing. Fails
    /// with a conflict if one of them is already a value.
    fn make_dirs(
        &mut self,
        names: &[&str],
        path: &str,
    ) -> Result<&mut BTreeMap<String, Node>, BuildError> {
        let mut dir = &mut self.root;
        for name in names {
            let node = dir
                .entry((*name).to_owned())
                .or_insert_with(|| Node::Dir(BTreeMap::new()));
            match node {
                Node::Dir(d) => dir = d,
                Node::Leaf(_) => return Err(BuildError::Conflict(path.to_owned())),
            }
        }
        Ok(dir)
    }

    /// The file's bytes.
    pub fn finish(&self) -> Result<Vec<u8>, BuildError> {
        // Number the entries so that parents come first: depth-first, with
        // children in name order.
        let mut flat = vec![Flat {
            parent: NO_PARENT,
            name: "",
            path: "/".to_owned(),
            leaf: None,
            children: Vec::new(),
        }];
        flatten(&self.root, 0, &mut flat)?;
        let count = u32::try_from(flat.len()).map_err(|_| BuildError::TooLarge)?;

        let mut out = Out {
            buf: vec![0; HEADER_SIZE],
            strings: HashMap::new(),
        };
        let mut entries = Vec::with_capacity(flat.len());
        for f in &flat {
            let name = out.string(f.name.as_bytes())?;
            let value = match f.leaf {
                Some(item) => {
                    let (k, p) = out.payload(item, 0)?;
                    out.record(k, p)?
                }
                None => {
                    out.align(4);
                    let at = out.offset()?;
                    for &c in &f.children {
                        out.u32(c);
                    }
                    out.record(kind::DIRECTORY, at as u64 | (f.children.len() as u64) << 32)?
                }
            };
            entries.push([fnv1a(f.path.as_bytes()), f.parent, name, value]);
        }

        // The index: buckets, slots ordered by bucket, entries.
        out.align(8);
        let index = out.offset()?;
        let buckets = count.max(1);
        let bucket_of = |e: &[u32; 4]| e[0] % buckets;
        let mut slots: Vec<u32> = (0..count).collect();
        slots.sort_by_key(|&i| bucket_of(&entries[i as usize]));
        out.u32(buckets);
        out.u32(count);
        let mut next = 0;
        for b in 0..buckets {
            while (next as usize) < slots.len()
                && bucket_of(&entries[slots[next as usize] as usize]) < b
            {
                next += 1;
            }
            out.u32(next);
        }
        for s in &slots {
            out.u32(*s);
        }
        for e in &entries {
            for field in e {
                out.u32(*field);
            }
        }

        let size = out.offset()?;
        let buf = &mut out.buf;
        buf[0..4].copy_from_slice(&format::MAGIC);
        buf[4..6].copy_from_slice(&format::MAJOR.to_le_bytes());
        buf[6..8].copy_from_slice(&format::MINOR.to_le_bytes());
        buf[16..20].copy_from_slice(&size.to_le_bytes());
        buf[20..24].copy_from_slice(&index.to_le_bytes());
        buf[24..28].copy_from_slice(&format::LAYOUT_IMMUTABLE.to_le_bytes());
        // The ID is derived from the file's bytes, while the ID and checksum
        // fields are still zero. The same contents therefore always make
        // the same bytes.
        let id = self
            .content_id
            .unwrap_or_else(|| fnv1a_128(buf).to_le_bytes());
        buf[32..48].copy_from_slice(&id);
        let sum = file_checksum(buf);
        buf[12..16].copy_from_slice(&sum.to_le_bytes());
        Ok(out.buf)
    }
}

struct Flat<'n> {
    parent: u32,
    name: &'n str,
    path: String,
    leaf: Option<&'n Item>,
    children: Vec<u32>,
}

/// Appends everything under `dir` to `flat`, depth-first, as children of
/// entry `me`.
fn flatten<'n>(
    dir: &'n BTreeMap<String, Node>,
    me: u32,
    flat: &mut Vec<Flat<'n>>,
) -> Result<(), BuildError> {
    for (name, node) in dir {
        let index = u32::try_from(flat.len()).map_err(|_| BuildError::TooLarge)?;
        let parent = &flat[me as usize].path;
        let path = if parent == "/" {
            format!("/{name}")
        } else {
            format!("{parent}/{name}")
        };
        flat[me as usize].children.push(index);
        flat.push(Flat {
            parent: me,
            name,
            path,
            leaf: match node {
                Node::Leaf(item) => Some(item),
                Node::Dir(_) => None,
            },
            children: Vec::new(),
        });
        if let Node::Dir(d) = node {
            flatten(d, index, flat)?;
        }
    }
    Ok(())
}

/// Copies a directory read from a file into the tree. A file nested deeper
/// than `MAX_DEPTH` or holding an invalid name is refused.
fn load(dir: Dir<'_>, depth: usize, into: &mut BTreeMap<String, Node>) -> Result<(), Invalid> {
    if depth > format::MAX_DEPTH {
        return Err(Invalid);
    }
    for child in dir.iter() {
        let (name, value) = child?;
        if !format::is_valid_component(name) {
            return Err(Invalid);
        }
        let node = match value {
            Value::Directory(d) => {
                let mut sub = BTreeMap::new();
                load(d, depth + 1, &mut sub)?;
                Node::Dir(sub)
            }
            other => Node::Leaf(item_of(other, 0)?),
        };
        into.insert(name.to_owned(), node);
    }
    Ok(())
}

/// Copies a value read from a file. A directory isn't an item, and arrays
/// nested deeper than `MAX_NESTING` are refused.
fn item_of(value: Value<'_>, nesting: usize) -> Result<Item, Invalid> {
    Ok(match value {
        Value::Directory(_) => return Err(Invalid),
        Value::Bool(b) => Item::Bool(b),
        Value::I64(v) => Item::I64(v),
        Value::U64(v) => Item::U64(v),
        Value::F64(v) => Item::F64(v),
        Value::String(s) => Item::String(s.to_owned()),
        Value::Bytes(b) => Item::Bytes(b.to_vec()),
        Value::Duration(v) => Item::Duration(v),
        Value::Instant(v) => Item::Instant(v),
        Value::Array(a) => {
            if nesting >= MAX_NESTING {
                return Err(Invalid);
            }
            let items = a
                .iter()
                .map(|v| item_of(v?, nesting + 1))
                .collect::<Result<_, _>>()?;
            Item::Array(items)
        }
    })
}

struct Out {
    buf: Vec<u8>,
    strings: HashMap<Vec<u8>, u32>,
}

impl Out {
    fn align(&mut self, to: usize) {
        while !self.buf.len().is_multiple_of(to) {
            self.buf.push(0);
        }
    }

    fn offset(&self) -> Result<u32, BuildError> {
        u32::try_from(self.buf.len()).map_err(|_| BuildError::TooLarge)
    }

    fn u32(&mut self, v: u32) {
        self.buf.extend_from_slice(&v.to_le_bytes());
    }

    /// A string record, shared with any earlier one with the same bytes.
    fn string(&mut self, bytes: &[u8]) -> Result<u32, BuildError> {
        if let Some(&at) = self.strings.get(bytes) {
            return Ok(at);
        }
        self.align(4);
        let at = self.offset()?;
        let len = u32::try_from(bytes.len()).map_err(|_| BuildError::TooLarge)?;
        self.u32(len);
        self.buf.extend_from_slice(bytes);
        self.buf.push(0);
        self.strings.insert(bytes.to_vec(), at);
        Ok(at)
    }

    fn record(&mut self, kind: u32, payload: u64) -> Result<u32, BuildError> {
        self.align(8);
        let at = self.offset()?;
        self.u32(kind);
        self.u32(0);
        self.buf.extend_from_slice(&payload.to_le_bytes());
        Ok(at)
    }

    /// A value's kind and payload. Whatever the value refers to is written
    /// first, because the format requires an array's elements to come
    /// before its record.
    fn payload(&mut self, item: &Item, nesting: usize) -> Result<(u32, u64), BuildError> {
        Ok(match item {
            Item::Bool(b) => (kind::BOOL, *b as u64),
            Item::I64(v) => (kind::I64, *v as u64),
            Item::U64(v) => (kind::U64, *v),
            Item::F64(v) => (kind::F64, v.to_bits()),
            Item::String(s) => (kind::STRING, self.string(s.as_bytes())? as u64),
            Item::Bytes(b) => (kind::BYTES, self.string(b)? as u64),
            Item::Duration(v) => (kind::DURATION, *v as u64),
            Item::Instant(v) => (kind::INSTANT, *v as u64),
            Item::Array(items) => {
                if nesting >= MAX_NESTING {
                    return Err(BuildError::TooDeep);
                }
                let parts = items
                    .iter()
                    .map(|i| self.payload(i, nesting + 1))
                    .collect::<Result<Vec<_>, _>>()?;
                let count = u32::try_from(parts.len()).map_err(|_| BuildError::TooLarge)?;
                self.align(8);
                let at = self.offset()?;
                for (k, p) in parts {
                    self.record(k, p)?;
                }
                (kind::ARRAY, at as u64 | (count as u64) << 32)
            }
        })
    }
}
