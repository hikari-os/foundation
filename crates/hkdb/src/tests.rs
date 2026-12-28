// SPDX-License-Identifier: MPL-2.0

use crate::disk;
use crate::file;
use crate::format;
use crate::read::{Checksum, Db, Dir, OpenError, Value};
use crate::write::{BuildError, Builder, Item};

fn sample() -> Builder {
    let mut b = Builder::new();
    b.content_id([7; 16]);
    b.set(
        "/classes/Example.Widgets.Button",
        Item::Array(vec![
            Item::String("/usr/lib/libwidgets.so".into()),
            Item::U64(3),
        ]),
    )
    .unwrap();
    b.set(
        "/classes/Example.Widgets.Label",
        Item::String("/usr/lib/libwidgets.so".into()),
    )
    .unwrap();
    b.set("/window/width", Item::I64(800)).unwrap();
    b.set("/window/maximized", Item::Bool(true)).unwrap();
    b.set("/window/scale", Item::F64(1.5)).unwrap();
    b.set("/data/blob", Item::Bytes(vec![0, 1, 2, 255]))
        .unwrap();
    b.set("/data/count", Item::U64(u64::MAX)).unwrap();
    b.set("/data/timeout", Item::Duration(-5)).unwrap();
    b.set("/data/when", Item::Instant(1_798_000_000_000_000_000))
        .unwrap();
    b.set(
        "/data/nested",
        Item::Array(vec![Item::Array(vec![Item::I64(1)]), Item::Array(vec![])]),
    )
    .unwrap();
    b.directory("/empty").unwrap();
    b
}

fn get<'a>(db: &Db<'a>, path: &str) -> Value<'a> {
    db.get(path)
        .unwrap()
        .unwrap_or_else(|| panic!("{path} not found"))
}

#[test]
fn every_kind_reads_back() {
    let bytes = sample().finish().unwrap();
    let db = Db::open(&bytes, Checksum::Verify).unwrap();
    assert_eq!(db.content_id(), [7; 16]);
    assert!(matches!(get(&db, "/window/width"), Value::I64(800)));
    assert!(matches!(get(&db, "/window/maximized"), Value::Bool(true)));
    assert!(matches!(get(&db, "/window/scale"), Value::F64(f) if f == 1.5));
    assert!(matches!(
        get(&db, "/data/blob"),
        Value::Bytes(&[0, 1, 2, 255])
    ));
    assert!(matches!(get(&db, "/data/count"), Value::U64(u64::MAX)));
    assert!(matches!(get(&db, "/data/timeout"), Value::Duration(-5)));
    assert!(matches!(
        get(&db, "/data/when"),
        Value::Instant(1_798_000_000_000_000_000)
    ));
    assert!(matches!(
        get(&db, "/classes/Example.Widgets.Label"),
        Value::String("/usr/lib/libwidgets.so")
    ));
    let Value::Array(a) = get(&db, "/classes/Example.Widgets.Button") else {
        panic!()
    };
    assert_eq!(a.len(), 2);
    assert!(matches!(
        a.get(0).unwrap(),
        Value::String("/usr/lib/libwidgets.so")
    ));
    assert!(matches!(a.get(1).unwrap(), Value::U64(3)));
    let Value::Array(n) = get(&db, "/data/nested") else {
        panic!()
    };
    let Value::Array(inner) = n.get(0).unwrap() else {
        panic!()
    };
    assert!(matches!(inner.get(0).unwrap(), Value::I64(1)));
    assert!(matches!(n.get(1).unwrap(), Value::Array(e) if e.is_empty()));
    assert_eq!(db.dir("/empty").unwrap().unwrap().len(), 0);
}

#[test]
fn directories_list_their_children_in_order() {
    let bytes = sample().finish().unwrap();
    let db = Db::open(&bytes, Checksum::Verify).unwrap();
    let names = |d: Dir<'_>| {
        d.iter()
            .map(|c| c.unwrap().0.to_owned())
            .collect::<Vec<_>>()
    };
    assert_eq!(names(db.root()), ["classes", "data", "empty", "window"]);
    assert_eq!(
        names(db.dir("/window").unwrap().unwrap()),
        ["maximized", "scale", "width"]
    );
    let window = db.dir("/window").unwrap().unwrap();
    assert!(matches!(
        window.get("width").unwrap(),
        Some(Value::I64(800))
    ));
    assert!(window.get("height").unwrap().is_none());
    assert!(matches!(db.get("/").unwrap(), Some(Value::Directory(_))));
}

#[test]
fn missing_and_malformed_paths_are_not_found() {
    let bytes = sample().finish().unwrap();
    let db = Db::open(&bytes, Checksum::Verify).unwrap();
    for path in [
        "/nope",
        "/window/height",
        "/window/width/deeper",
        "window/width",
        "/window/",
        "//window",
        "/./window",
        "",
    ] {
        assert!(db.get(path).unwrap().is_none(), "{path}");
    }
}

#[test]
fn strings_are_followed_by_a_nul_in_the_file() {
    let bytes = sample().finish().unwrap();
    let db = Db::open(&bytes, Checksum::Verify).unwrap();
    let Value::String(s) = get(&db, "/classes/Example.Widgets.Label") else {
        panic!()
    };
    let at = s.as_ptr() as usize - bytes.as_ptr() as usize;
    assert_eq!(bytes[at + s.len()], 0);
}

#[test]
fn many_keys_are_all_found() {
    let mut b = Builder::new();
    for i in 0..2000u64 {
        b.set(&format!("/k/{}/v{i}", i % 37), Item::U64(i)).unwrap();
    }
    let bytes = b.finish().unwrap();
    let db = Db::open(&bytes, Checksum::Verify).unwrap();
    for i in 0..2000u64 {
        assert!(matches!(get(&db, &format!("/k/{}/v{i}", i % 37)), Value::U64(v) if v == i));
        assert!(
            db.get(&format!("/k/{}/v{i}", (i + 1) % 37))
                .unwrap()
                .is_none()
        );
    }
}

#[test]
fn the_builder_refuses_conflicts() {
    let mut b = sample();
    assert!(matches!(
        b.set("/window/width/x", Item::I64(1)),
        Err(BuildError::Conflict(_))
    ));
    assert!(matches!(
        b.set("/window", Item::I64(1)),
        Err(BuildError::Conflict(_))
    ));
    assert!(matches!(
        b.set("/", Item::I64(1)),
        Err(BuildError::InvalidPath(_))
    ));
    assert!(matches!(
        b.set("/a//b", Item::I64(1)),
        Err(BuildError::InvalidPath(_))
    ));
    let mut deep = Item::I64(0);
    for _ in 0..40 {
        deep = Item::Array(vec![deep]);
    }
    b.set("/deep", deep).unwrap();
    assert_eq!(b.finish(), Err(BuildError::TooDeep));
}

#[test]
fn a_file_reads_back_into_a_builder() {
    let bytes = sample().finish().unwrap();
    let db = Db::open(&bytes, Checksum::Verify).unwrap();
    let mut b = Builder::from_db(&db).unwrap();
    assert_eq!(b.get("/window/width"), Some(&Item::I64(800)));
    b.set("/window/width", Item::I64(1024)).unwrap();
    assert!(b.remove("/data"));
    b.content_id([7; 16]);
    let again = b.finish().unwrap();
    let db = Db::open(&again, Checksum::Verify).unwrap();
    assert!(matches!(get(&db, "/window/width"), Value::I64(1024)));
    assert!(db.get("/data/count").unwrap().is_none());
    assert!(db.dir("/empty").unwrap().is_some());
    // The same contents give the same bytes.
    let mut b = Builder::from_db(&db).unwrap();
    b.content_id([7; 16]);
    assert_eq!(b.finish().unwrap(), again);
}

#[test]
fn bad_headers_are_refused() {
    let good = sample().finish().unwrap();
    assert_eq!(
        Db::open(&good[..10], Checksum::Skip).err(),
        Some(OpenError::TooSmall)
    );
    let with = |at: usize, v: u8| {
        let mut b = good.clone();
        b[at] = v;
        Db::open(&b, Checksum::Skip).err()
    };
    assert_eq!(with(0, b'X'), Some(OpenError::BadMagic));
    assert_eq!(with(4, 1), Some(OpenError::UnsupportedVersion));
    assert_eq!(with(24, 1), Some(OpenError::UnsupportedLayout));
    assert_eq!(
        Db::open(&good[..good.len() - 4], Checksum::Skip).err(),
        Some(OpenError::SizeMismatch)
    );
    let mut flipped = good.clone();
    let last = flipped.len() - 1;
    flipped[last] ^= 1;
    assert_eq!(
        Db::open(&flipped, Checksum::Verify).err(),
        Some(OpenError::BadChecksum)
    );
}

/// xorshift64*, so the corruption tests are repeatable.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 >> 12;
        self.0 ^= self.0 << 25;
        self.0 ^= self.0 >> 27;
        self.0.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
}

/// Reads everything reachable, ignoring errors. It stops at a depth limit,
/// as any reader that walks a whole file should.
fn walk(value: Value<'_>, depth: usize) {
    if depth > 64 {
        return;
    }
    match value {
        Value::Directory(d) => d.iter().flatten().for_each(|(_, v)| walk(v, depth + 1)),
        Value::Array(a) => a.iter().flatten().for_each(|v| walk(v, depth + 1)),
        _ => {}
    }
}

#[test]
fn corrupt_files_never_panic() {
    let good = sample().finish().unwrap();
    let paths = [
        "/classes/Example.Widgets.Button",
        "/window/width",
        "/data/nested",
        "/data/blob",
        "/empty",
        "/missing",
        "/window",
    ];
    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut opened = 0;
    for _ in 0..20_000 {
        let mut bytes = good.clone();
        for _ in 0..1 + rng.next() % 4 {
            // Mostly past the header, so the file still opens.
            let at = HEADER + (rng.next() as usize) % (bytes.len() - HEADER);
            bytes[at] = match rng.next() % 3 {
                0 => rng.next() as u8,
                1 => 0xFF,
                _ => 0,
            };
        }
        let Ok(db) = Db::open(&bytes, Checksum::Skip) else {
            continue;
        };
        opened += 1;
        for p in paths {
            if let Ok(Some(v)) = db.get(p) {
                walk(v, 0);
            }
        }
        walk(Value::Directory(db.root()), 0);
        let _ = Builder::from_db(&db).map(|b| b.finish());
    }
    assert!(opened > 10_000, "only {opened} corrupt files opened");
}

const HEADER: usize = format::HEADER_SIZE;

#[test]
fn files_are_read_and_mapped() {
    let dir = std::env::temp_dir().join(format!("hkdb-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("sample.hkdb");
    std::fs::write(&path, sample().finish().unwrap()).unwrap();
    for bytes in [
        file::Bytes::read(&path).unwrap(),
        file::Bytes::map(&path).unwrap(),
    ] {
        let db = bytes.db(Checksum::Verify).unwrap();
        assert!(matches!(
            db.get("/window/width").unwrap(),
            Some(Value::I64(800))
        ));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

/// `fixtures/sample.hkdb` holds the bytes of `sample()`, for readers outside
/// this crate such as the safe `hkdb` crate and the C tests. Run with
/// `HKDB_WRITE_FIXTURES=1` to rewrite it after a deliberate format change.
#[test]
fn the_fixture_is_current() {
    let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/sample.hkdb");
    let bytes = sample().finish().unwrap();
    if std::env::var_os("HKDB_WRITE_FIXTURES").is_some() {
        std::fs::write(&path, &bytes).unwrap();
    }
    assert_eq!(
        std::fs::read(&path).unwrap(),
        bytes,
        "run with HKDB_WRITE_FIXTURES=1"
    );
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("hkdb-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn replacing_leaves_open_readers_on_the_old_file() {
    let dir = scratch("replace");
    let path = dir.join("a.hkdb");
    disk::replace(&path, &sample().finish().unwrap()).unwrap();
    let old = file::Bytes::map(&path).unwrap();
    let mut b = sample();
    b.set("/window/width", Item::I64(1)).unwrap();
    disk::replace(&path, &b.finish().unwrap()).unwrap();
    let old = old.db(Checksum::Verify).unwrap();
    assert!(matches!(
        old.get("/window/width").unwrap(),
        Some(Value::I64(800))
    ));
    let new = file::Bytes::read(&path).unwrap();
    let new = new.db(Checksum::Verify).unwrap();
    assert!(matches!(
        new.get("/window/width").unwrap(),
        Some(Value::I64(1))
    ));
    // No temporary files left behind.
    let names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(names, ["a.hkdb"]);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn concurrent_updates_lose_nothing() {
    let dir = scratch("update");
    let path = dir.join("counter.hkdb");
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let path = path.clone();
            std::thread::spawn(move || {
                for i in 0..25 {
                    disk::update::<()>(&path, |b| {
                        let n = match b.get("/count") {
                            Some(Item::U64(n)) => *n,
                            _ => 0,
                        };
                        b.set("/count", Item::U64(n + 1)).unwrap();
                        b.set(&format!("/by/{t}/{i}"), Item::Bool(true)).unwrap();
                        Ok(())
                    })
                    .unwrap();
                }
            })
        })
        .collect();
    threads.into_iter().for_each(|t| t.join().unwrap());
    let bytes = file::Bytes::read(&path).unwrap();
    let db = bytes.db(Checksum::Verify).unwrap();
    assert!(matches!(db.get("/count").unwrap(), Some(Value::U64(200))));
    assert_eq!(db.dir("/by/7").unwrap().unwrap().len(), 25);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_cancelled_or_failed_update_writes_nothing() {
    let dir = scratch("cancel");
    let path = dir.join("a.hkdb");
    disk::replace(&path, &sample().finish().unwrap()).unwrap();
    let before = std::fs::read(&path).unwrap();
    let r = disk::update(&path, |b| {
        b.set("/window/width", Item::I64(1)).unwrap();
        Err("no")
    });
    assert!(matches!(r, Err(disk::UpdateError::Cancelled("no"))));
    let r = disk::update::<()>(&path, |b| {
        b.set("/window/width/x", Item::I64(1)).map_err(|_| ())
    });
    assert!(matches!(r, Err(disk::UpdateError::Cancelled(()))));
    assert_eq!(std::fs::read(&path).unwrap(), before);
    // A corrupt file isn't overwritten.
    let mut bad = before.clone();
    let last = bad.len() - 1;
    bad[last] ^= 1;
    std::fs::write(&path, &bad).unwrap();
    let r = disk::update::<()>(&path, |_| Ok(()));
    assert!(matches!(
        r,
        Err(disk::UpdateError::Open(OpenError::BadChecksum))
    ));
    assert_eq!(std::fs::read(&path).unwrap(), bad);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn the_same_contents_make_the_same_bytes() {
    let build = |value: &str| {
        let mut b = Builder::new();
        b.set("/a/b", Item::String(value.into())).unwrap();
        b.set("/a/c", Item::U64(3)).unwrap();
        b.finish().unwrap()
    };
    let (one, two) = (build("x"), build("x"));
    assert_eq!(one, two, "reproducible");
    let other = build("y");
    let id = |bytes: &[u8]| Db::open(bytes, Checksum::Verify).unwrap().content_id();
    assert_ne!(id(&one), id(&other), "different contents, different IDs");
    // The ID is the FNV-1a 128 of the file with its ID and checksum zeroed.
    let mut zeroed = one.clone();
    zeroed[12..16].fill(0);
    zeroed[32..48].fill(0);
    assert_eq!(id(&one), crate::hash::fnv1a_128(&zeroed).to_le_bytes());
    // Rebuilding from the file without changes gives the same file.
    let db = Db::open(&one, Checksum::Verify).unwrap();
    assert_eq!(Builder::from_db(&db).unwrap().finish().unwrap(), one);
}
