// SPDX-License-Identifier: MPL-2.0

//! Tests for reading the application's manifest: values, class maps,
//! bundles, frameworks, probing, development settings and ELF notes. The
//! manifests they read are built and encoded by the helpers in this file.

use super::*;

/// An element to encode: (namespace, name), attributes, text, children.
pub(crate) struct Node {
    namespace: Option<&'static str>,
    name: &'static str,
    attributes: Vec<(&'static str, String)>,
    text: Option<String>,
    children: Vec<Node>,
}

pub(crate) fn core(name: &'static str) -> Node {
    Node {
        namespace: Some(CORE),
        name,
        attributes: Vec::new(),
        text: None,
        children: Vec::new(),
    }
}

pub(crate) fn dev(name: &'static str, text: &str) -> Node {
    Node {
        namespace: Some(DEVELOPMENT),
        text: Some(text.to_owned()),
        ..core(name)
    }
}

impl Node {
    pub(crate) fn attr(mut self, name: &'static str, value: &str) -> Node {
        self.attributes.push((name, value.to_owned()));
        self
    }

    pub(crate) fn child(mut self, child: Node) -> Node {
        self.children.push(child);
        self
    }
}

/// A bundle of `kind` with an identity.
pub(crate) fn bundle(kind: &str) -> Node {
    core("Bundle").attr("kind", kind).child(
        core("Identity")
            .attr("id", "org.example.Test")
            .attr("version", "1"),
    )
}

/// A `Library` section: name, ABI version, image, namespaces, classes.
pub(crate) fn library(
    name: &str,
    abi: u32,
    image: &str,
    namespaces: &[&str],
    classes: &[&str],
) -> Node {
    let mut node = core("Library")
        .attr("name", name)
        .attr("abiVersion", &abi.to_string())
        .attr("image", image);
    for n in namespaces {
        node = node.child(core("Namespace").attr("name", n));
    }
    for c in classes {
        node = node.child(core("Class").attr("name", c));
    }
    node
}

/// Encodes a document in the compiled format, which libhkmf's `lib.rs`
/// describes. This is only for tests. The real writer is the SDK's
/// `hkmf-write`.
pub(crate) fn encode(root: &Node) -> Vec<u8> {
    #[derive(Default)]
    struct Tables {
        strings: Vec<String>,
        namespaces: Vec<&'static str>,
        elements: Vec<[u32; 6]>,
        attributes: Vec<[u32; 3]>,
    }
    impl Tables {
        fn string(&mut self, s: &str) -> u32 {
            match self.strings.iter().position(|x| x == s) {
                Some(i) => i as u32,
                None => {
                    self.strings.push(s.to_owned());
                    (self.strings.len() - 1) as u32
                }
            }
        }
        fn namespace(&mut self, uri: Option<&'static str>) -> u32 {
            let Some(uri) = uri else { return u32::MAX };
            match self.namespaces.iter().position(|x| *x == uri) {
                Some(i) => i as u32,
                None => {
                    self.namespaces.push(uri);
                    (self.namespaces.len() - 1) as u32
                }
            }
        }
        fn element(&mut self, node: &Node) -> u32 {
            let at = self.elements.len();
            let namespace = self.namespace(node.namespace);
            let name = self.string(node.name);
            let text = node.text.as_deref().map_or(u32::MAX, |t| self.string(t));
            let first = self.attributes.len() as u32;
            for (name, value) in &node.attributes {
                let record = [u32::MAX, self.string(name), self.string(value)];
                self.attributes.push(record);
            }
            self.elements.push([
                namespace,
                name,
                text,
                first,
                node.attributes.len() as u32,
                0,
            ]);
            let descendants: u32 = node.children.iter().map(|c| 1 + self.element(c)).sum();
            self.elements[at][5] = descendants;
            descendants
        }
    }
    let mut t = Tables::default();
    t.element(root);
    // Prefixes for the namespaces: n0, n1, ...
    let prefixes: Vec<u32> = (0..t.namespaces.len())
        .map(|i| t.string(&format!("n{i}")))
        .collect();
    let uris: Vec<u32> = t.namespaces.clone().iter().map(|u| t.string(u)).collect();

    let data: Vec<u8> = t.strings.concat().into_bytes();
    let mut out = Vec::new();
    let u32s = |out: &mut Vec<u8>, values: &[u32]| {
        for v in values {
            out.extend_from_slice(&v.to_le_bytes());
        }
    };
    out.extend_from_slice(b"HKMF\r\n\x1a\n");
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    u32s(&mut out, &[0]); // total length, below
    out.extend_from_slice(&[0; 8]); // checksum, below
    u32s(
        &mut out,
        &[
            t.strings.len() as u32,
            t.namespaces.len() as u32,
            t.elements.len() as u32,
            t.attributes.len() as u32,
            data.len() as u32,
        ],
    );
    let mut offset = 0u32;
    u32s(&mut out, &[0]);
    for s in &t.strings {
        offset += s.len() as u32;
        u32s(&mut out, &[offset]);
    }
    for (uri, prefix) in uris.iter().zip(&prefixes) {
        u32s(&mut out, &[*uri, *prefix]);
    }
    for e in &t.elements {
        u32s(&mut out, e);
    }
    for a in &t.attributes {
        u32s(&mut out, a);
    }
    out.extend_from_slice(&data);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    let total = out.len() as u32;
    out[12..16].copy_from_slice(&total.to_le_bytes());
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in &out[24..] {
        hash ^= u64::from(*b);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    out[16..24].copy_from_slice(&hash.to_le_bytes());
    out
}

/// A fresh directory for one test.
fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("hkrt-manifest-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn host(root: &Node, base: &str) -> (Option<App>, Log) {
    let mut log = Log::default();
    let origin = Origin::Host {
        bytes: encode(root),
        base: PathBuf::from(base),
    };
    (App::load(origin, true, &mut log), log)
}

fn found(map: &ClassMap, name: &str, abi: u32) -> Option<PathBuf> {
    match map.find(name, abi) {
        Lookup::Found(entry) => Some(entry.image.clone()),
        _ => None,
    }
}

#[test]
fn values_are_strict() {
    assert_eq!(decimal("0"), Some(0));
    assert_eq!(decimal("12"), Some(12));
    for bad in ["", "01", "+1", "-1", "1.0", " 1", "4294967296"] {
        assert_eq!(decimal(bad), None, "{bad:?}");
    }
    assert_eq!(boolean("true"), Some(true));
    assert_eq!(boolean("True"), None);
    assert!(is_file_name("Example.Widgets.so"));
    for bad in ["", ".", "..", "a/b"] {
        assert!(!is_file_name(bad), "{bad:?}");
    }
    assert!(is_development_path("../build/Frameworks"));
    for bad in ["", "/abs", "a//b", "./a", "a/"] {
        assert!(!is_development_path(bad), "{bad:?}");
    }
    assert!(is_dotted_name("Example.Widgets_2"));
    for bad in ["", "A..B", ".A", "A.1B", "A-B"] {
        assert!(!is_dotted_name(bad), "{bad:?}");
    }
    assert!(within("Hikari.IO", "Hikari") && within("Hikari", "Hikari"));
    assert!(!within("HikariX.IO", "Hikari"));
    assert_eq!(
        enclosing("A.B.C").collect::<Vec<_>>(),
        ["A.B.C", "A.B", "A"]
    );
}

#[test]
fn a_hosts_manifest_gives_library_entries() {
    let root = bundle("application")
        .child(library(
            "Example.Widgets",
            2,
            "w.so",
            &["Example.Widgets"],
            &["Example.Widgets.Button", "Hikari.IO.File"],
        ))
        .child(library(
            "Example.Widgets",
            3,
            "w3.so",
            &[],
            &["Example.Widgets.Button"],
        ))
        .child(core("Library").attr("name", "Example.Broken"));
    let (app, log) = host(&root, "/host");
    let app = app.unwrap();
    assert_eq!(
        found(&app.classes, "Example.Widgets.Button", 2),
        Some(PathBuf::from("/host/w.so"))
    );
    assert_eq!(
        found(&app.classes, "Example.Widgets.Button", 3),
        Some(PathBuf::from("/host/w3.so"))
    );
    assert_eq!(
        app.classes.find("Example.Widgets.Button", 1),
        Lookup::OtherAbiVersion
    );
    // The system's class isn't there, however it was listed, and neither
    // is the broken section.
    assert_eq!(app.classes.find("Hikari.IO.File", 2), Lookup::Missing);
    assert_eq!(app.classes.len(), 2);
    assert_eq!(log.warnings.len(), 2, "{log:?}");
    // A host's manifest has no frameworks and no bundle to probe.
    assert!(app.frameworks.is_empty() && app.probe_dirs.is_empty());
}

#[test]
fn only_application_manifests_are_read() {
    let (app, log) = host(&bundle("framework"), "/host");
    assert!(app.is_none());
    assert!(log.warnings[0].contains("kind"), "{log:?}");
    let mut other = bundle("application");
    other.namespace = Some("urn:hikari:manifest:2");
    assert!(host(&other, "/host").0.is_none());
    assert!(parse_application(b"not a manifest").is_err());
}

#[test]
fn an_executable_in_contents_bin_tuple_is_bundled() {
    let exe = Path::new("/Apps/W.app/Contents/bin").join(TUPLE).join("W");
    assert_eq!(bundle_of(&exe), Some(PathBuf::from("/Apps/W.app")));
    assert_eq!(
        bundle_of(Path::new("/Apps/W.app/Contents/bin/other-tuple/W")),
        None
    );
    assert_eq!(bundle_of(Path::new("/usr/bin/W")), None);
}

/// A bundle in `dir`: the application's manifest and two frameworks.
fn bundle_fixture(dir: &Path, application: Node) {
    write(&dir.join("Contents/manifest"), &encode(&application));
    let gadgets = bundle("framework").child(library(
        "Example.Gadgets",
        2,
        "g.so",
        &["Example.Gadgets"],
        &[
            "Example.Gadgets.Dial",
            "Example.Elsewhere.Thing", // not in a namespace it owns
            "Example.Installed.Knob",  // the system registry has Example.Installed
        ],
    ));
    write(
        &dir.join("Contents/Frameworks/A.framework/Contents/manifest"),
        &encode(&gadgets),
    );
    // This one claims Dial after A already did, and owns a namespace the
    // system registry has.
    let other = bundle("framework")
        .child(library(
            "Example.Gadgets",
            2,
            "other.so",
            &["Example.Gadgets"],
            &["Example.Gadgets.Dial"],
        ))
        .child(library(
            "Example.Installed",
            1,
            "i.so",
            &["Example.Installed"],
            &["Example.Installed.Knob"],
        ));
    write(
        &dir.join("Contents/Frameworks/B.framework/Contents/manifest"),
        &encode(&other),
    );
    // Not a framework at all.
    write(
        &dir.join("Contents/Frameworks/C.framework/Contents/manifest"),
        &encode(&bundle("application")),
    );
}

#[test]
fn a_bundle_reads_its_frameworks_in_order_and_checks_them() {
    let dir = scratch("bundle");
    bundle_fixture(
        &dir,
        bundle("application").child(library(
            "Example.Own",
            1,
            "own.so",
            &[],
            &["Example.Own.Thing"],
        )),
    );
    let mut log = Log::default();
    let app = App::load(Origin::Bundle { root: dir.clone() }, true, &mut log).unwrap();
    let lib = dir.join("Contents/lib").join(TUPLE);
    assert_eq!(
        found(&app.classes, "Example.Own.Thing", 1),
        Some(lib.join("own.so"))
    );
    assert_eq!(app.probe_dirs, [lib]);
    assert_eq!(app.frameworks.len(), 3);

    let system_has = |ns: &str| ns == "Example.Installed";
    let map = app.framework_classes(&system_has, &mut log);
    let a = dir
        .join("Contents/Frameworks/A.framework/Contents/lib")
        .join(TUPLE);
    assert_eq!(found(map, "Example.Gadgets.Dial", 2), Some(a.join("g.so")));
    assert_eq!(map.find("Example.Elsewhere.Thing", 2), Lookup::Missing);
    assert_eq!(map.find("Example.Installed.Knob", 2), Lookup::Missing);
    assert_eq!(map.find("Example.Installed.Knob", 1), Lookup::Missing);
    assert_eq!(map.len(), 1);
    let warned = |what: &str| log.warnings.iter().any(|w| w.contains(what));
    assert!(warned("Example.Elsewhere.Thing"), "{log:?}");
    assert!(warned("may not own Example.Installed"), "{log:?}");
    assert!(warned("C.framework"), "{log:?}");
    assert!(
        log.notes.iter().any(|n| n.contains("Example.Gadgets.Dial")),
        "{log:?}"
    );
}

#[test]
fn a_frameworks_list_is_complete_and_may_override() {
    let dir = scratch("listed");
    let application = bundle("application")
        .child(
            core("Application")
                .attr("executable", "W")
                .attr("probing", "false"),
        )
        .child(
            core("Frameworks")
                .child(core("Framework").attr("path", "B.framework"))
                .child(
                    core("Framework")
                        .attr("path", "A.framework")
                        .attr("host", "Importers")
                        .child(library(
                            "Example.Gadgets",
                            2,
                            "fixed.so",
                            &[],
                            &["Example.Gadgets.Dial"],
                        )),
                ),
        );
    bundle_fixture(&dir, application);
    let mut log = Log::default();
    let app = App::load(Origin::Bundle { root: dir.clone() }, true, &mut log).unwrap();
    assert!(app.probe_dirs.is_empty());
    assert_eq!(app.frameworks.len(), 2);
    let map = app.framework_classes(&|_| false, &mut log);
    // B is first in the list, so A's override isn't read.
    let b = dir
        .join("Contents/Frameworks/B.framework/Contents/lib")
        .join(TUPLE);
    assert_eq!(
        found(map, "Example.Gadgets.Dial", 2),
        Some(b.join("other.so"))
    );
    assert_eq!(
        found(map, "Example.Installed.Knob", 1),
        Some(b.join("i.so"))
    );
}

#[test]
fn an_override_is_the_applications_entry() {
    let dir = scratch("override");
    let application = bundle("application").child(
        core("Frameworks").child(
            core("Framework")
                .attr("path", "A.framework")
                .attr("host", "Importers")
                .child(library(
                    "Example.Gadgets",
                    2,
                    "fixed.so",
                    &[],
                    &["Example.Gadgets.Dial", "Example.Installed.Knob"],
                )),
        ),
    );
    bundle_fixture(&dir, application);
    let mut log = Log::default();
    let app = App::load(Origin::Bundle { root: dir.clone() }, true, &mut log).unwrap();
    let map = app.framework_classes(&|ns| ns == "Example.Installed", &mut log);
    let Lookup::Found(entry) = map.find("Example.Gadgets.Dial", 2) else {
        panic!("{log:?}");
    };
    let a = dir
        .join("Contents/Frameworks/A.framework/Contents/lib")
        .join(TUPLE);
    assert_eq!(entry.image, a.join("fixed.so"));
    assert_eq!(entry.host.as_deref(), Some("Importers"));
    // An override is the application's own entry, so it isn't checked
    // against the system registry.
    assert!(matches!(
        map.find("Example.Installed.Knob", 2),
        Lookup::Found(_)
    ));
}

#[test]
fn development_settings_need_an_unbundled_executable() {
    let dir = scratch("development");
    std::fs::create_dir_all(dir.join("exe")).unwrap();
    let fw = bundle("framework").child(library(
        "Example.Dev",
        1,
        "d.so",
        &["Example.Dev"],
        &["Example.Dev.Tool"],
    ));
    write(
        &dir.join("build/Frameworks/D.framework/Contents/manifest"),
        &encode(&fw),
    );
    let probe = dir.join("build/lib");
    write(&probe.join(format!("Example.Probe{IMAGE_SUFFIX}")), b"");
    write(&probe.join(format!("Example{IMAGE_SUFFIX}")), b"");
    let root = bundle("application")
        .child(library(
            "Example.Listed",
            1,
            "listed.so",
            &[],
            &["Example.Listed.Gadget"],
        ))
        .child(dev("FrameworkPath", "../build/Frameworks"))
        .child(dev("LibraryPath", "../build/lib"))
        .child(dev("LibraryPath", "/absolute"));
    let embedded = |development: bool, log: &mut Log| {
        let origin = Origin::Embedded {
            bytes: encode(&root),
            dir: dir.join("exe"),
        };
        App::load(origin, development, log).unwrap()
    };

    let mut log = Log::default();
    let app = embedded(true, &mut log);
    assert_eq!(
        found(&app.classes, "Example.Listed.Gadget", 1),
        Some(dir.join("exe/listed.so"))
    );
    assert_eq!(app.probe_dirs, [dir.join("exe/../build/lib")]);
    assert!(
        log.warnings.iter().any(|w| w.contains("/absolute")),
        "{log:?}"
    );
    assert!(matches!(
        app.framework_classes(&|_| false, &mut log)
            .find("Example.Dev.Tool", 1),
        Lookup::Found(_)
    ));
    let lib = dir.join("exe/../build/lib");
    assert_eq!(
        app.probe_candidates("Example.Probe.Deep.Widget"),
        [
            lib.join(format!("Example.Probe{IMAGE_SUFFIX}")),
            lib.join(format!("Example{IMAGE_SUFFIX}"))
        ]
    );
    assert!(app.probe_candidates("NoNamespace").is_empty());

    // A secure-execution process still gets the entries, but not the
    // development settings.
    let app = embedded(false, &mut Log::default());
    assert!(app.frameworks.is_empty() && app.probe_dirs.is_empty());
    assert_eq!(app.classes.len(), 1);
}

#[test]
fn a_bundle_ignores_development_settings() {
    let dir = scratch("bundle-dev");
    write(&dir.join("lib").join(format!("Example{IMAGE_SUFFIX}")), b"");
    write(
        &dir.join("Contents/manifest"),
        &encode(&bundle("application").child(dev("LibraryPath", "../../lib"))),
    );
    let app = App::load(
        Origin::Bundle { root: dir.clone() },
        true,
        &mut Log::default(),
    )
    .unwrap();
    assert_eq!(app.probe_dirs, [dir.join("Contents/lib").join(TUPLE)]);
}

#[test]
fn notes_are_found_at_either_alignment() {
    let note = |name: &[u8], kind: u32, desc: &[u8], align: usize| {
        let pad = |v: &mut Vec<u8>| {
            while !v.len().is_multiple_of(align) {
                v.push(0);
            }
        };
        let mut v = Vec::new();
        v.extend_from_slice(&(name.len() as u32).to_ne_bytes());
        v.extend_from_slice(&(desc.len() as u32).to_ne_bytes());
        v.extend_from_slice(&kind.to_ne_bytes());
        v.extend_from_slice(name);
        pad(&mut v);
        v.extend_from_slice(desc);
        pad(&mut v);
        v
    };
    for align in [4, 8] {
        let mut notes = note(b"GNU\0", 3, &[1, 2, 3, 4, 5], align);
        notes.extend(note(NOTE_NAME, 2, b"wrong", align));
        notes.extend(note(NOTE_NAME, NOTE_TYPE, b"manifest", align));
        assert_eq!(manifest_note(&notes, align), Some(&b"manifest"[..]));
        assert_eq!(manifest_note(&notes[..notes.len() - 4], align), None);
    }
    assert_eq!(manifest_note(&[], 4), None);
}

/// Checks the manifest in `fixtures/` that `tests/c/manifest.c` embeds.
/// Run with `HKRT_UPDATE_FIXTURES` set to rewrite it.
#[test]
fn the_c_tests_manifest_is_current() {
    let root = bundle("application")
        .child(library(
            "Example.Listed",
            1,
            "Example.Listed.image",
            &["Example.Listed"],
            &["Example.Listed.Gadget"],
        ))
        .child(dev("LibraryPath", "probe"));
    let bytes = encode(&root);
    assert!(parse_application(&bytes).is_ok());
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("fixtures/embedded.hkmf");
    if std::env::var_os("HKRT_UPDATE_FIXTURES").is_some() {
        write(&path, &bytes);
    }
    assert_eq!(
        std::fs::read(&path).ok(),
        Some(bytes),
        "HKRT_UPDATE_FIXTURES=1 rewrites it"
    );
}

/// The test program is unbundled and has no embedded manifest.
#[test]
fn the_test_program_embeds_no_manifest() {
    assert!(embedded().is_none());
}
