// SPDX-License-Identifier: MPL-2.0

//! The registry: which installed library provides which class.
//!
//! The registry is made of fragments, grouped into scopes, and each scope
//! has a merged cache. All of them are `.hkdb` files. The layout isn't
//! settled yet and may change.
//!
//! # Fragments
//!
//! A fragment names the libraries that provide classes and other
//! definitions:
//!
//! ```text
//! /classes/<class>/<abi version>/library        string
//! /interfaces/<interface>/<abi version>/library string
//! /errors/<error set>/<abi version>/library     string
//! /namespaces/<namespace>/<abi version>/library string
//! ```
//!
//! ABI versions are written in decimal (`3`). A library path is either
//! absolute or relative to the directory the fragment file is in. Contracts
//! are registered as classes. A version directory can have other children
//! besides `library`. Merging keeps them for tools to use, but libbright
//! itself only reads `/classes`.
//!
//! # Scopes
//!
//! A scope is a `registry.d` directory of fragments (`*.hkdb`), usually one
//! per package or image layer. Merging takes them in order of file name,
//! compared as bytes. The first fragment to claim an item at an ABI version
//! keeps it, and later claims are reported as warnings.
//!
//! # Merged caches
//!
//! A scope's cache is `<cache dir>/<scope>.hkdb`. It holds the merged
//! fragments with every library path made absolute, plus a key at
//! `/cache/key`. The key is a SHA-1 over the fragment set: each fragment's
//! name, size, device, inode and modification time. Fragments don't change
//! within an image, so a cache whose key matches is current. Every process
//! checks the key before it uses a cache.

use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::abi::type_id::sha1;
use hkdb::{Builder, Bytes, Checksum, File, Item, Value};

/// The tables a fragment can have. All of them are merged the same way.
const TABLES: [&str; 4] = ["classes", "interfaces", "errors", "namespaces"];

/// The file extension of fragments in a `registry.d` directory.
pub(crate) const FRAGMENT_EXTENSION: &str = "hkdb";

/// Where a merged cache keeps its key.
const KEY_PATH: &str = "/cache/key";

/// Part of what the key hashes. Bump it whenever what goes into the key
/// changes, so that caches written by older versions stop matching.
const KEY_VERSION: u32 = 2;

/// What a registry says about a class.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Found<'a> {
    /// The library providing it at that ABI version.
    Library(&'a str),
    /// Registered, but not at that ABI version.
    OtherAbiVersion,
    Missing,
}

/// Whether `name` can be one component of a registry path.
fn is_component(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

/// Looks a class up by `name` at `abi_version`.
pub(crate) fn find_class<'a>(db: &'a File, name: &str, abi_version: u32) -> Found<'a> {
    let db = db.db();
    if !is_component(name) {
        return Found::Missing;
    }
    if let Ok(Some(Value::String(path))) = db.get(&format!("/classes/{name}/{abi_version}/library"))
        && !path.is_empty()
    {
        return Found::Library(path);
    }
    match db.dir(&format!("/classes/{name}")) {
        Ok(Some(versions)) if !versions.is_empty() => Found::OtherAbiVersion,
        _ => Found::Missing,
    }
}

/// Whether the registry has `namespace` at any ABI version.
pub(crate) fn has_namespace(db: &File, namespace: &str) -> bool {
    is_component(namespace)
        && matches!(db.db().dir(&format!("/namespaces/{namespace}")), Ok(Some(v)) if !v.is_empty())
}

/// An empty registry.
pub(crate) fn empty() -> File {
    let bytes = Builder::new().finish().unwrap_or_default();
    File::new(Bytes::owned(bytes), Checksum::Skip).expect("an empty file is valid")
}

/// One fragment to merge: a label for warnings, the directory its relative
/// paths are relative to, and its contents.
pub(crate) struct Part {
    pub label: String,
    pub base: PathBuf,
    pub db: File,
}

/// Merges fragments into a builder, making every library path absolute.
///
/// `parts` is in order of precedence: when two fragments claim the same
/// item, the earlier one wins. Also returns warnings for those conflicts
/// and for entries that don't fit the layout.
pub(crate) fn merge(parts: &[Part]) -> (Builder, Vec<String>) {
    let mut out = Builder::new();
    let mut warnings = Vec::new();
    let mut owners: HashMap<String, &str> = HashMap::new();
    for part in parts {
        let label = part.label.as_str();
        for table in TABLES {
            let items = match part.db.db().get(&format!("/{table}")) {
                Ok(None) => continue,
                Ok(Some(Value::Directory(items))) => items,
                _ => {
                    warnings.push(format!("{label}: `{table}` is not a directory; ignored"));
                    continue;
                }
            };
            for entry in items.iter() {
                let Ok((name, Value::Directory(versions))) = entry else {
                    warnings.push(format!(
                        "{label}: an entry of `{table}` is not a directory; ignored"
                    ));
                    continue;
                };
                for version in versions.iter() {
                    let Ok((abi, Value::Directory(fields))) = version else {
                        warnings.push(format!(
                            "{label}: {table}/{name} has a version that is not a directory; ignored"
                        ));
                        continue;
                    };
                    if abi.parse::<u32>().map(|v| v.to_string()).as_deref() != Ok(abi) {
                        warnings.push(format!(
                            "{label}: {table}/{name}: `{abi}` is not an ABI version; ignored"
                        ));
                        continue;
                    }
                    let key = format!("/{table}/{name}/{abi}");
                    if let Some(first) = owners.get(&key) {
                        warnings.push(format!(
                            "{label}: {table}/{name} at ABI version {abi} is already provided by {first}; ignored"
                        ));
                        continue;
                    }
                    owners.insert(key.clone(), label);
                    if let Err(e) = out.directory(&key) {
                        warnings.push(format!("{label}: {key}: {e}"));
                        continue;
                    }
                    for field in fields.iter() {
                        let Ok((field, value)) = field else { continue };
                        let path = format!("{key}/{field}");
                        let result = match (field, value) {
                            ("library", Value::String(library)) => {
                                match absolute(&part.base, library) {
                                    Some(library) => out.set(&path, Item::String(library)),
                                    None => {
                                        warnings.push(format!(
                                            "{label}: {key}: the library path is not UTF-8"
                                        ));
                                        continue;
                                    }
                                }
                            }
                            _ => copy(&mut out, &path, value),
                        };
                        if let Err(e) = result {
                            warnings.push(format!("{label}: {path}: {e}"));
                        }
                    }
                }
            }
        }
    }
    (out, warnings)
}

/// Makes a library path absolute by joining it to `base`. `None` if the
/// result isn't UTF-8.
fn absolute(base: &Path, library: &str) -> Option<String> {
    let path = Path::new(library);
    if path.is_absolute() {
        Some(library.to_owned())
    } else {
        base.join(path).to_str().map(str::to_owned)
    }
}

/// Copies a value into the builder, descending into directories. An array
/// keeps its scalar elements, and anything nested inside an array is
/// dropped.
fn copy(out: &mut Builder, path: &str, value: Value<'_>) -> Result<(), hkdb::BuildError> {
    fn scalar(value: Value<'_>) -> Option<Item> {
        Some(match value {
            Value::Bool(v) => Item::Bool(v),
            Value::I64(v) => Item::I64(v),
            Value::U64(v) => Item::U64(v),
            Value::F64(v) => Item::F64(v),
            Value::String(v) => Item::String(v.to_owned()),
            Value::Bytes(v) => Item::Bytes(v.to_vec()),
            Value::Duration(v) => Item::Duration(v),
            Value::Instant(v) => Item::Instant(v),
            Value::Directory(_) | Value::Array(_) => return None,
        })
    }
    match value {
        Value::Directory(dir) => {
            out.directory(path)?;
            for (name, child) in dir.iter().flatten() {
                copy(out, &format!("{path}/{name}"), child)?;
            }
            Ok(())
        }
        Value::Array(array) => {
            let items: Vec<Item> = array.iter().flatten().filter_map(scalar).collect();
            out.set(path, Item::Array(items))
        }
        other => match scalar(other) {
            Some(item) => out.set(path, item),
            None => Ok(()),
        },
    }
}

// --- Scopes ---------------------------------------------------------------------

/// One fragment file in a scope, with the attributes that go into the
/// cache key.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct FragmentFile {
    pub name: String,
    pub path: PathBuf,
    pub size: u64,
    pub dev: u64,
    pub ino: u64,
    pub mtime_ns: i128,
}

/// The fragments in `dir`, sorted by file name. A missing directory is an
/// empty scope.
pub(crate) fn fragment_set(dir: &Path) -> io::Result<Vec<FragmentFile>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut files = Vec::new();
    for entry in entries {
        let entry = entry?;
        let path = entry.path();
        if path.extension().and_then(|e| e.to_str()) != Some(FRAGMENT_EXTENSION) {
            continue;
        }
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        // This follows symlinks on purpose. A fragment may be a link into
        // an image layer.
        let meta = match fs::metadata(&path) {
            Ok(meta) if meta.is_file() => meta,
            _ => continue,
        };
        let mtime_ns = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as i128);
        let (dev, ino) = file_identity(&meta);
        files.push(FragmentFile {
            name,
            path,
            size: meta.len(),
            dev,
            ino,
            mtime_ns,
        });
    }
    files.sort_by(|a, b| a.name.as_bytes().cmp(b.name.as_bytes()));
    Ok(files)
}

/// A file's device and inode.
#[cfg(unix)]
fn file_identity(meta: &fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt as _;
    (meta.dev(), meta.ino())
}

/// Other platforms have no device and inode here, so the cache key rests on
/// name, size and modification time alone.
#[cfg(not(unix))]
fn file_identity(_meta: &fs::Metadata) -> (u64, u64) {
    (0, 0)
}

/// The cache key for a set of fragments.
pub(crate) fn fragment_set_key(files: &[FragmentFile]) -> [u8; 20] {
    let mut text = format!("hkrt-registry-key/{KEY_VERSION}\n");
    for f in files {
        text.push_str(&format!(
            "{}\0{}\0{}\0{}\0{}\n",
            f.name, f.size, f.dev, f.ino, f.mtime_ns
        ));
    }
    sha1(text.as_bytes())
}

/// How to load one scope.
pub(crate) struct ScopeConfig<'a> {
    /// Names the cache file (`<name>.hkdb`) and appears in messages.
    pub name: &'a str,
    /// The scope's `registry.d` directory.
    pub fragments_dir: &'a Path,
    /// Cache directories, in order of preference. The first one holding a
    /// current cache is used. If none does, the cache is rebuilt in the
    /// first one that can be written.
    pub cache_dirs: &'a [PathBuf],
}

/// Where a loaded scope came from.
#[derive(Debug)]
pub(crate) enum Source {
    Empty,
    Cache(PathBuf),
    Rebuilt(PathBuf),
    /// No cache directory was usable, so the fragments were merged in
    /// memory.
    Direct,
}

/// What [`load_scope`] returns.
pub(crate) struct Loaded {
    pub db: File,
    pub source: Source,
    /// Conflicts and unreadable fragments found while merging.
    pub warnings: Vec<String>,
}

/// Loads a scope.
///
/// If a cache directory holds a current cache, that is used. Otherwise the
/// fragments are merged and the result is stored in the first cache
/// directory that can be written. If none can, the merge is used from
/// memory. A missing or stale cache only ever costs time. It never gives a
/// wrong answer.
pub(crate) fn load_scope(config: &ScopeConfig<'_>) -> Loaded {
    let mut warnings = Vec::new();
    let files = fragment_set(config.fragments_dir).unwrap_or_else(|e| {
        warnings.push(format!(
            "cannot read registry scope {}: {e}",
            config.fragments_dir.display()
        ));
        Vec::new()
    });
    if files.is_empty() {
        return Loaded {
            db: empty(),
            source: Source::Empty,
            warnings,
        };
    }
    let key = fragment_set_key(&files);
    let cache_file = |dir: &Path| dir.join(format!("{}.{FRAGMENT_EXTENSION}", config.name));
    for dir in config.cache_dirs {
        let path = cache_file(dir);
        if let Ok(db) = File::open(&path, true, Checksum::Skip)
            && matches!(db.db().get(KEY_PATH), Ok(Some(Value::Bytes(k))) if k == key)
        {
            return Loaded {
                db,
                source: Source::Cache(path),
                warnings,
            };
        }
    }

    let mut parts = Vec::new();
    for file in &files {
        match File::open(&file.path, false, Checksum::Verify) {
            Ok(db) => parts.push(Part {
                label: file.name.clone(),
                base: file
                    .path
                    .parent()
                    .map(Path::to_path_buf)
                    .unwrap_or_default(),
                db,
            }),
            Err(e) => warnings.push(format!("cannot read fragment {}: {e}", file.path.display())),
        }
    }
    let (mut merged, mut merge_warnings) = merge(&parts);
    warnings.append(&mut merge_warnings);
    if let Err(e) = merged.set(KEY_PATH, Item::Bytes(key.to_vec())) {
        warnings.push(format!("cannot record the cache key: {e}"));
    }
    let bytes = match merged.finish() {
        Ok(bytes) => bytes,
        Err(e) => {
            warnings.push(format!("cannot encode the merged registry: {e}"));
            return Loaded {
                db: empty(),
                source: Source::Direct,
                warnings,
            };
        }
    };
    let db = File::new(Bytes::owned(bytes), Checksum::Skip).unwrap_or_else(|_| empty());
    for dir in config.cache_dirs {
        let path = cache_file(dir);
        // Several processes may rebuild at once. That is fine: each
        // replaces the file atomically, and with the same contents.
        if fs::create_dir_all(dir).is_ok() && merged.write(&path).is_ok() {
            return Loaded {
                db,
                source: Source::Rebuilt(path),
                warnings,
            };
        }
    }
    Loaded {
        db,
        source: Source::Direct,
        warnings,
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A fragment with these (class, ABI version, library) entries.
    pub(crate) fn fragment(classes: &[(&str, u32, &str)]) -> Vec<u8> {
        let mut b = Builder::new();
        for (name, abi, library) in classes {
            b.set(
                &format!("/classes/{name}/{abi}/library"),
                Item::String(library.to_string()),
            )
            .unwrap();
        }
        b.finish().unwrap()
    }

    fn db(bytes: &[u8]) -> File {
        File::new(Bytes::owned(bytes.to_vec()), Checksum::Verify).unwrap()
    }

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("libbright-registry-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn finds_a_class_at_its_abi_version() {
        let d = db(&fragment(&[
            ("Example.A", 1, "/lib/a.so"),
            ("Example.A", 3, "/lib/a3.so"),
        ]));
        assert_eq!(find_class(&d, "Example.A", 3), Found::Library("/lib/a3.so"));
        assert_eq!(find_class(&d, "Example.A", 2), Found::OtherAbiVersion);
        assert_eq!(find_class(&d, "Example.B", 1), Found::Missing);
        // A name is one path component, never a path.
        assert_eq!(find_class(&d, "Example.A/1", 1), Found::Missing);
        assert_eq!(find_class(&d, "..", 1), Found::Missing);
    }

    #[test]
    fn merging_keeps_the_first_claim_and_makes_paths_absolute() {
        let parts = vec![
            Part {
                label: "a.hkdb".into(),
                base: PathBuf::from("/scope"),
                db: db(&fragment(&[("Example.A", 1, "liba.so")])),
            },
            Part {
                label: "b.hkdb".into(),
                base: PathBuf::from("/other"),
                db: db(&fragment(&[
                    ("Example.A", 1, "/x/liba.so"),
                    ("Example.B", 1, "libb.so"),
                ])),
            },
        ];
        let (merged, warnings) = merge(&parts);
        let merged = db(&merged.finish().unwrap());
        assert_eq!(
            find_class(&merged, "Example.A", 1),
            Found::Library("/scope/liba.so")
        );
        assert_eq!(
            find_class(&merged, "Example.B", 1),
            Found::Library("/other/libb.so")
        );
        assert_eq!(warnings.len(), 1, "{warnings:?}");
        assert!(
            warnings[0].contains("already provided by a.hkdb"),
            "{warnings:?}"
        );
    }

    #[test]
    fn merging_keeps_other_fields_and_tables() {
        let mut b = Builder::new();
        b.set(
            "/interfaces/Example.I/1/library",
            Item::String("libi.so".into()),
        )
        .unwrap();
        b.set(
            "/classes/Example.A/1/library",
            Item::String("liba.so".into()),
        )
        .unwrap();
        b.set(
            "/classes/Example.A/1/tags",
            Item::Array(vec![Item::String("x".into()), Item::U64(2)]),
        )
        .unwrap();
        b.set("/classes/Example.A/1/extra/flag", Item::Bool(true))
            .unwrap();
        let parts = vec![Part {
            label: "a".into(),
            base: PathBuf::from("/s"),
            db: db(&b.finish().unwrap()),
        }];
        let (merged, warnings) = merge(&parts);
        assert!(warnings.is_empty(), "{warnings:?}");
        let merged = db(&merged.finish().unwrap());
        assert!(matches!(
            merged.db().get("/interfaces/Example.I/1/library"),
            Ok(Some(Value::String("/s/libi.so")))
        ));
        assert!(
            matches!(merged.db().get("/classes/Example.A/1/tags"), Ok(Some(Value::Array(a))) if a.len() == 2)
        );
        assert!(matches!(
            merged.db().get("/classes/Example.A/1/extra/flag"),
            Ok(Some(Value::Bool(true)))
        ));
    }

    #[test]
    fn malformed_entries_are_reported_and_skipped() {
        let mut b = Builder::new();
        b.set("/classes/Example.A", Item::String("not a directory".into()))
            .unwrap();
        b.set(
            "/classes/Example.B/one/library",
            Item::String("libb.so".into()),
        )
        .unwrap();
        b.set(
            "/classes/Example.C/01/library",
            Item::String("libc.so".into()),
        )
        .unwrap();
        b.set(
            "/classes/Example.D/1/library",
            Item::String("libd.so".into()),
        )
        .unwrap();
        let parts = vec![Part {
            label: "bad".into(),
            base: PathBuf::from("/s"),
            db: db(&b.finish().unwrap()),
        }];
        let (merged, warnings) = merge(&parts);
        assert_eq!(warnings.len(), 3, "{warnings:?}");
        let merged = db(&merged.finish().unwrap());
        assert_eq!(
            find_class(&merged, "Example.D", 1),
            Found::Library("/s/libd.so")
        );
        assert_eq!(find_class(&merged, "Example.C", 1), Found::Missing);
    }

    #[test]
    fn a_scope_is_cached_and_the_cache_follows_the_fragment_set() {
        let root = scratch("scope");
        let fragments = root.join("registry.d");
        let cache = root.join("cache");
        fs::create_dir_all(&fragments).unwrap();
        fs::write(
            fragments.join("10-a.hkdb"),
            fragment(&[("Example.A", 1, "liba.so")]),
        )
        .unwrap();
        fs::write(fragments.join("ignored.reg"), b"not a fragment").unwrap();
        let config = ScopeConfig {
            name: "test",
            fragments_dir: &fragments,
            cache_dirs: std::slice::from_ref(&cache),
        };

        let first = load_scope(&config);
        assert!(
            matches!(first.source, Source::Rebuilt(_)),
            "{:?}",
            first.source
        );
        let expected = fragments.join("liba.so");
        assert_eq!(
            find_class(&first.db, "Example.A", 1),
            Found::Library(expected.to_str().unwrap())
        );
        let second = load_scope(&config);
        assert!(
            matches!(second.source, Source::Cache(_)),
            "{:?}",
            second.source
        );

        // A new fragment changes the key, so the cache is rebuilt and the
        // new class is found.
        fs::write(
            fragments.join("20-b.hkdb"),
            fragment(&[("Example.B", 2, "/abs/libb.so")]),
        )
        .unwrap();
        let third = load_scope(&config);
        assert!(
            matches!(third.source, Source::Rebuilt(_)),
            "{:?}",
            third.source
        );
        assert_eq!(
            find_class(&third.db, "Example.B", 2),
            Found::Library("/abs/libb.so")
        );

        // With no usable cache directory the merge is done in memory.
        let nowhere = [root.join("10-a.hkdb-is-a-file")];
        fs::write(&nowhere[0], b"").unwrap();
        let direct = load_scope(&ScopeConfig {
            cache_dirs: &nowhere,
            ..config
        });
        assert!(
            matches!(direct.source, Source::Direct),
            "{:?}",
            direct.source
        );
        assert_eq!(
            find_class(&direct.db, "Example.B", 2),
            Found::Library("/abs/libb.so")
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn an_unreadable_fragment_is_reported() {
        let root = scratch("unreadable");
        fs::write(root.join("a.hkdb"), b"HKDB but not really").unwrap();
        fs::write(
            root.join("b.hkdb"),
            fragment(&[("Example.B", 1, "/libb.so")]),
        )
        .unwrap();
        let loaded = load_scope(&ScopeConfig {
            name: "test",
            fragments_dir: &root,
            cache_dirs: &[],
        });
        assert!(matches!(loaded.source, Source::Direct));
        assert_eq!(loaded.warnings.len(), 1, "{:?}", loaded.warnings);
        assert_eq!(
            find_class(&loaded.db, "Example.B", 1),
            Found::Library("/libb.so")
        );
        let _ = fs::remove_dir_all(&root);
    }
}
