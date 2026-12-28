// SPDX-License-Identifier: MPL-2.0

//! The application's manifest, read the way activation needs it.
//!
//! The manifest tells activation which libraries provide the application's
//! classes. How manifests are used here isn't settled yet and may change.
//!
//! # Where the manifest comes from
//!
//! The first of these that applies is used.
//!
//! 1. A manifest the host gave with `hk_set_application_manifest` before
//!    the first activation. This is for a host whose main image isn't the
//!    application, such as an interpreter. Only its `Library` entries and
//!    development settings are used, and both are relative to the base
//!    directory the host gave.
//! 2. The bundle's manifest, `<bundle>/Contents/manifest`, when the
//!    executable is `<bundle>/Contents/bin/<tuple>/<name>`. A bundle's
//!    manifest is the only one that counts for it: the executable's
//!    embedded manifest is ignored, and its development settings with it.
//! 3. The manifest embedded in the executable, which is what an unbundled
//!    development build has. It is read from memory (see [`embedded`]). Its
//!    images and development paths are relative to the executable's
//!    directory.
//!
//! # What activation gets from it
//!
//! [`App`] holds three things:
//!
//! - The application's own class map, from its `Library` entries.
//! - Its frameworks' class map, from each framework's manifest or from the
//!   overrides in the application's `Frameworks` list. All the frameworks
//!   are read at once, the first time a class isn't in the application's
//!   own map.
//! - The directories to probe by namespace. These are the bundle's
//!   `Contents/lib/<tuple>/` (unless `probing="false"`) or, in a
//!   development build, each `LibraryPath`.
//!
//! # Checks
//!
//! A manifest is input read at run time, so its entries are checked. The
//! application's entries may not claim a `Hikari.*` class. A framework's
//! classes must be in namespaces the framework owns, and it can't own a
//! namespace that belongs to the system (`Hikari.*`) or that the system
//! registry already has. An entry that fails a check is left out and
//! reported.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use hkmf::{ElementView, Manifest};

use crate::activation::TUPLE;

/// The XML namespace of the manifest's core vocabulary.
pub(crate) const CORE: &str = "urn:hikari:manifest:1";

/// The XML namespace of the development settings, such as `LibraryPath`
/// and `FrameworkPath`.
pub(crate) const DEVELOPMENT: &str = "urn:hikari:manifest:development:1";

/// An embedded manifest is stored in an ELF note. The note's name is
/// `Hikari`, its type is [`NOTE_TYPE`], and its descriptor is the
/// manifest's bytes.
#[cfg_attr(
    not(all(target_os = "linux", target_pointer_width = "64")),
    allow(dead_code)
)]
pub(crate) const NOTE_NAME: &[u8] = b"Hikari\0";
#[cfg_attr(
    not(all(target_os = "linux", target_pointer_width = "64")),
    allow(dead_code)
)]
pub(crate) const NOTE_TYPE: u32 = 1;

/// The file extension probing adds to a namespace to get its image's name.
pub(crate) const IMAGE_SUFFIX: &str = if cfg!(target_vendor = "apple") {
    ".dylib"
} else {
    ".so"
};

/// Messages collected while reading manifests. Warnings are always
/// printed, and notes only when `HKRT_DEBUG` is set.
#[derive(Default, Debug)]
pub(crate) struct Log {
    pub warnings: Vec<String>,
    pub notes: Vec<String>,
}

// --- Values ---------------------------------------------------------------------

/// Parses a decimal `u32` that has no sign and no leading zeros.
fn decimal(value: &str) -> Option<u32> {
    let digits = value.bytes().all(|b| b.is_ascii_digit());
    if !digits || value.is_empty() || (value.len() > 1 && value.starts_with('0')) {
        return None;
    }
    value.parse().ok()
}

fn boolean(value: &str) -> Option<bool> {
    match value {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

/// Whether `name` is a single path component: not empty, not `.` or `..`,
/// and without `/` or NUL.
fn is_file_name(name: &str) -> bool {
    !name.is_empty() && name != "." && name != ".." && !name.contains(['/', '\0'])
}

/// Whether `path` is acceptable as a development path: relative, separated
/// by `/`, with no empty or `.` components. `..` is allowed, because that
/// is how a build directory is usually reached.
fn is_development_path(path: &str) -> bool {
    !path.is_empty() && !path.contains('\0') && path.split('/').all(|c| !c.is_empty() && c != ".")
}

/// Whether `name` is a dotted name such as `Example.Widgets`. Each
/// component is letters, digits and `_`, is not empty and doesn't start
/// with a digit.
fn is_dotted_name(name: &str) -> bool {
    !name.is_empty()
        && name.split('.').all(|c| {
            !c.is_empty()
                && !c.starts_with(|ch: char| ch.is_ascii_digit())
                && c.chars().all(|ch| ch.is_alphanumeric() || ch == '_')
        })
}

/// Whether `name` is `namespace` or inside it.
fn within(name: &str, namespace: &str) -> bool {
    name.strip_prefix(namespace)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
}

/// `name` and then each namespace enclosing it, innermost first. `A.B.C`
/// gives `A.B.C`, `A.B`, `A`.
fn enclosing(name: &str) -> impl Iterator<Item = &str> {
    let mut next = Some(name);
    std::iter::from_fn(move || {
        let current = next?;
        next = current.rfind('.').map(|dot| &current[..dot]);
        Some(current)
    })
}

/// The namespace a class is in, which is its name up to the last dot.
fn namespace_of(class: &str) -> Option<&str> {
    class.rfind('.').map(|dot| &class[..dot])
}

fn is_system_namespace(namespace: &str) -> bool {
    within(namespace, "Hikari")
}

// --- Library sections -------------------------------------------------------------

/// A `Library` section.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LibrarySpec {
    pub name: String,
    pub abi_version: u32,
    pub image: String,
    pub host: Option<String>,
    pub namespaces: Vec<String>,
    pub classes: Vec<String>,
}

/// The `Library` children of `parent`, in order. Malformed ones are left
/// out with a warning.
fn libraries(parent: ElementView<'_, '_>, label: &str, log: &mut Log) -> Vec<LibrarySpec> {
    let mut out = Vec::new();
    for (i, library) in parent.children_named(Some(CORE), "Library").enumerate() {
        match library_spec(library) {
            Ok(spec) => out.push(spec),
            Err(why) => log
                .warnings
                .push(format!("{label}: Library #{} ignored: {why}", i + 1)),
        }
    }
    out
}

/// Reads one `Library` element, or says why it is malformed.
fn library_spec(library: ElementView<'_, '_>) -> Result<LibrarySpec, String> {
    let name = library
        .attribute(None, "name")
        .filter(|n| is_dotted_name(n))
        .ok_or("no valid name")?;
    let abi_version = library
        .attribute(None, "abiVersion")
        .and_then(decimal)
        .ok_or_else(|| format!("{name}: no valid abiVersion"))?;
    let image = library
        .attribute(None, "image")
        .ok_or_else(|| format!("{name}: no image"))?;
    if !is_file_name(image) {
        return Err(format!("{name}: image {image:?} is not a file name"));
    }
    let names = |local: &str| -> Result<Vec<String>, String> {
        library
            .children_named(Some(CORE), local)
            .map(|e| match e.attribute(None, "name") {
                Some(n) if is_dotted_name(n) => Ok(n.to_owned()),
                other => Err(format!("{name}: {local} with no valid name ({other:?})")),
            })
            .collect()
    };
    Ok(LibrarySpec {
        name: name.to_owned(),
        abi_version,
        image: image.to_owned(),
        host: library.attribute(None, "host").map(str::to_owned),
        namespaces: names("Namespace")?,
        classes: names("Class")?,
    })
}

// --- Class maps -------------------------------------------------------------------

/// Where to find a class at one ABI version.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Entry {
    pub image: PathBuf,
    /// The surrogate the class should run in, if any.
    pub host: Option<String>,
    /// Which manifest the entry came from, for messages.
    pub source: String,
}

/// Classes by name and ABI version. When two libraries claim the same
/// class and version, the first claim stays.
#[derive(Debug, Default)]
pub(crate) struct ClassMap {
    classes: HashMap<String, BTreeMap<u32, Entry>>,
}

/// What a class map says about a class.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Lookup<'a> {
    Found(&'a Entry),
    /// Listed, but not at that ABI version.
    OtherAbiVersion,
    Missing,
}

impl ClassMap {
    /// Looks a class up at an ABI version.
    pub(crate) fn find(&self, name: &str, abi_version: u32) -> Lookup<'_> {
        match self.classes.get(name) {
            Some(versions) => versions
                .get(&abi_version)
                .map_or(Lookup::OtherAbiVersion, Lookup::Found),
            None => Lookup::Missing,
        }
    }

    pub(crate) fn len(&self) -> usize {
        self.classes.values().map(BTreeMap::len).sum()
    }

    /// Checks a library's entries and adds its classes. The library's
    /// image is taken to be in `dir`.
    ///
    /// `framework` turns on the stricter checks that apply to a framework.
    /// `system_has` says whether the system registry has a namespace.
    fn add(
        &mut self,
        spec: &LibrarySpec,
        dir: &Path,
        source: &str,
        framework: bool,
        system_has: &dyn Fn(&str) -> bool,
        log: &mut Log,
    ) {
        let claimed_elsewhere = |namespace: &str| -> Option<&'static str> {
            if is_system_namespace(namespace) {
                Some("the system owns it")
            } else if framework && system_has(namespace) {
                Some("the system registry has it")
            } else {
                None
            }
        };
        for namespace in &spec.namespaces {
            if let Some(why) = enclosing(namespace).find_map(claimed_elsewhere) {
                log.warnings.push(format!(
                    "{source}: library {} ignored: it may not own {namespace}: {why}",
                    spec.name
                ));
                return;
            }
        }
        for class in &spec.classes {
            let Some(namespace) = namespace_of(class) else {
                log.warnings
                    .push(format!("{source}: {class} ignored: not in a namespace"));
                continue;
            };
            if let Some(why) = enclosing(namespace).find_map(claimed_elsewhere) {
                log.warnings.push(format!(
                    "{source}: {class} ignored: may not be provided here: {why}"
                ));
                continue;
            }
            if framework && !spec.namespaces.iter().any(|owned| within(namespace, owned)) {
                log.warnings.push(format!(
                    "{source}: {class} ignored: not in a namespace library {} owns",
                    spec.name
                ));
                continue;
            }
            let versions = self.classes.entry(class.clone()).or_default();
            if let Some(kept) = versions.get(&spec.abi_version) {
                log.notes.push(format!(
                    "{source}: {class} (ABI {}) ignored: {} has it",
                    spec.abi_version, kept.source
                ));
                continue;
            }
            versions.insert(
                spec.abi_version,
                Entry {
                    image: dir.join(&spec.image),
                    host: spec.host.clone(),
                    source: source.to_owned(),
                },
            );
        }
    }
}

// --- The application ----------------------------------------------------------------

/// A framework the application uses: its directory, and the `Library`
/// sections from the application's `Framework` element, if it has any.
/// When present, they are used instead of the framework's own manifest.
#[derive(Debug)]
pub(crate) struct FrameworkRef {
    pub dir: PathBuf,
    pub host: Option<String>,
    pub overrides: Option<Vec<LibrarySpec>>,
}

/// Everything activation knows about the application.
#[derive(Debug)]
pub(crate) struct App {
    /// Where the manifest came from, for messages.
    pub label: String,
    pub classes: ClassMap,
    pub frameworks: Vec<FrameworkRef>,
    /// Directories to probe by namespace, in order.
    pub probe_dirs: Vec<PathBuf>,
    framework_classes: OnceLock<ClassMap>,
}

/// Where the application's manifest comes from.
pub(crate) enum Origin {
    /// Given by a host, along with its base directory.
    Host { bytes: Vec<u8>, base: PathBuf },
    /// The manifest of the bundle at `root`.
    Bundle { root: PathBuf },
    /// Embedded in the executable, which is in `dir`.
    Embedded { bytes: Vec<u8>, dir: PathBuf },
}

/// Checks that `manifest` describes a bundle of the given `kind`. Its root
/// has to be the core vocabulary's `Bundle` element, so a manifest written
/// for a core version this runtime doesn't know is refused.
fn check_kind(manifest: &Manifest, kind: &str) -> Result<(), String> {
    let root = manifest.root();
    if !root.is(Some(CORE), "Bundle") {
        return Err(format!(
            "not a manifest this runtime reads (root {} in {:?})",
            root.local_name(),
            root.namespace().unwrap_or("no namespace")
        ));
    }
    match root.attribute(None, "kind") {
        Some(k) if k == kind => Ok(()),
        other => Err(format!("kind is {other:?}, not {kind:?}")),
    }
}

/// Parses `bytes` as an application's manifest, and refuses anything else.
pub(crate) fn parse_application(bytes: &[u8]) -> Result<Manifest<'_>, String> {
    let manifest = Manifest::parse(bytes).map_err(|e| e.to_string())?;
    check_kind(&manifest, "application")?;
    Ok(manifest)
}

/// The development paths in the manifest's root, resolved against `base`.
/// `local` is the element to collect, `LibraryPath` or `FrameworkPath`.
fn development_paths(
    root: ElementView<'_, '_>,
    local: &str,
    base: &Path,
    log: &mut Log,
) -> Vec<PathBuf> {
    root.children_named(Some(DEVELOPMENT), local)
        .filter_map(|e| match e.text() {
            Some(path) if is_development_path(path) => Some(base.join(path)),
            other => {
                log.warnings
                    .push(format!("{local} {other:?} ignored: not a relative path"));
                None
            }
        })
        .collect()
}

/// The `*.framework` directories in `dir`, sorted by the bytes of their
/// names.
fn frameworks_in(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == "framework") && p.is_dir())
        .collect();
    found.sort_by(|a, b| a.as_os_str().cmp(b.as_os_str()));
    found
}

/// The directory a bundle or framework keeps this architecture's images in,
/// `Contents/lib/<tuple>`.
fn lib_dir(bundle: &Path) -> PathBuf {
    bundle.join("Contents/lib").join(TUPLE)
}

/// The bundle an executable is in, if its path is
/// `<bundle>/Contents/bin/<tuple>/<name>`.
pub(crate) fn bundle_of(executable: &Path) -> Option<PathBuf> {
    let tuple = executable.parent()?;
    let bin = tuple.parent()?;
    let contents = bin.parent()?;
    let named = |p: &Path, name: &str| p.file_name().is_some_and(|n| n == name);
    (named(tuple, TUPLE) && named(bin, "bin") && named(contents, "Contents"))
        .then(|| contents.parent().map(Path::to_path_buf))?
}

impl App {
    /// Reads the application's manifest from `origin`.
    ///
    /// `development` says whether development settings are used. The
    /// caller turns them off in secure-execution processes.
    pub(crate) fn load(origin: Origin, development: bool, log: &mut Log) -> Option<App> {
        let (label, manifest, base, bundle) = match origin {
            Origin::Host { bytes, base } => ("the host's manifest".to_owned(), bytes, base, None),
            Origin::Bundle { root } => {
                let path = root.join("Contents/manifest");
                match std::fs::read(&path) {
                    Ok(bytes) => (
                        path.display().to_string(),
                        bytes,
                        lib_dir(&root),
                        Some(root),
                    ),
                    Err(e) => {
                        log.warnings.push(format!("{}: {e}", path.display()));
                        return None;
                    }
                }
            }
            Origin::Embedded { bytes, dir } => {
                ("the embedded manifest".to_owned(), bytes, dir, None)
            }
        };
        let manifest = match parse_application(&manifest) {
            Ok(m) => m,
            Err(why) => {
                log.warnings.push(format!("{label}: ignored: {why}"));
                return None;
            }
        };
        let root = manifest.root();
        let mut app = App {
            label: label.clone(),
            classes: ClassMap::default(),
            frameworks: Vec::new(),
            probe_dirs: Vec::new(),
            framework_classes: OnceLock::new(),
        };
        // The application's own entries are only checked against Hikari.*.
        // It is allowed to bundle its own copy of something that is also
        // installed, and its copy wins.
        let none = |_: &str| false;
        for spec in libraries(root, &label, log) {
            app.classes.add(&spec, &base, &label, false, &none, log);
        }

        if let Some(bundle) = &bundle {
            let application = root.child(Some(CORE), "Application");
            let probing = match application.and_then(|a| a.attribute(None, "probing")) {
                None => true,
                Some(value) => boolean(value).unwrap_or_else(|| {
                    log.warnings.push(format!(
                        "{label}: probing={value:?} is not a boolean; probing"
                    ));
                    true
                }),
            };
            if probing {
                app.probe_dirs.push(lib_dir(bundle));
            }
            let frameworks_dir = bundle.join("Contents/Frameworks");
            match root.child(Some(CORE), "Frameworks") {
                Some(list) => {
                    for framework in list.children_named(Some(CORE), "Framework") {
                        let Some(path) = framework
                            .attribute(None, "path")
                            .filter(|p| is_file_name(p))
                        else {
                            log.warnings
                                .push(format!("{label}: a Framework without a valid path ignored"));
                            continue;
                        };
                        let has_overrides = framework
                            .children_named(Some(CORE), "Library")
                            .next()
                            .is_some();
                        app.frameworks.push(FrameworkRef {
                            dir: frameworks_dir.join(path),
                            host: framework.attribute(None, "host").map(str::to_owned),
                            overrides: has_overrides
                                .then(|| libraries(framework, &format!("{label} ({path})"), log)),
                        });
                    }
                }
                None => {
                    app.frameworks
                        .extend(frameworks_in(&frameworks_dir).into_iter().map(|dir| {
                            FrameworkRef {
                                dir,
                                host: None,
                                overrides: None,
                            }
                        }))
                }
            }
        } else if development {
            // Development settings count only in the main image's manifest
            // or the host's, never in a bundle's.
            for dir in development_paths(root, "FrameworkPath", &base, log) {
                app.frameworks
                    .extend(frameworks_in(&dir).into_iter().map(|dir| FrameworkRef {
                        dir,
                        host: None,
                        overrides: None,
                    }));
            }
            app.probe_dirs
                .extend(development_paths(root, "LibraryPath", &base, log));
        }
        log.notes.push(format!(
            "application manifest: {label}: {} classes, {} frameworks, probing {:?}",
            app.classes.len(),
            app.frameworks.len(),
            app.probe_dirs
        ));
        Some(app)
    }

    /// The frameworks' class map, built on first use.
    ///
    /// Every framework's manifest is read in order, or the application's
    /// override of it where there is one. The first framework to claim a
    /// class at an ABI version keeps it.
    pub(crate) fn framework_classes(
        &self,
        system_has: &dyn Fn(&str) -> bool,
        log: &mut Log,
    ) -> &ClassMap {
        self.framework_classes.get_or_init(|| {
            let mut map = ClassMap::default();
            for framework in &self.frameworks {
                let label = framework.dir.display().to_string();
                let images = lib_dir(&framework.dir);
                let with_host = |mut spec: LibrarySpec| {
                    if spec.host.is_none() {
                        spec.host.clone_from(&framework.host);
                    }
                    spec
                };
                if let Some(overrides) = &framework.overrides {
                    // These entries are the application's, so they get
                    // the application's checks, not a framework's.
                    let label = format!("{} (for {label})", self.label);
                    for spec in overrides.iter().cloned().map(with_host) {
                        map.add(&spec, &images, &label, false, &|_| false, log);
                    }
                    continue;
                }
                let path = framework.dir.join("Contents/manifest");
                let bytes = match hkmf::read_file(&path) {
                    Ok(bytes) => bytes,
                    Err(e) => {
                        log.warnings
                            .push(format!("{}: framework ignored: {e}", path.display()));
                        continue;
                    }
                };
                let manifest = match Manifest::parse(&bytes) {
                    Ok(m) => m,
                    Err(e) => {
                        log.warnings
                            .push(format!("{}: framework ignored: {e}", path.display()));
                        continue;
                    }
                };
                if let Err(why) = check_kind(&manifest, "framework") {
                    log.warnings
                        .push(format!("{}: framework ignored: {why}", path.display()));
                    continue;
                }
                for spec in libraries(manifest.root(), &label, log)
                    .into_iter()
                    .map(with_host)
                {
                    map.add(&spec, &images, &label, true, system_has, log);
                }
            }
            log.notes.push(format!(
                "frameworks: {} classes from {} frameworks",
                map.len(),
                self.frameworks.len()
            ));
            map
        })
    }

    /// The images probing should try for `class`, in order.
    ///
    /// In each probe directory, that is the image named after each
    /// namespace enclosing the class, innermost first. For `A.B.C.Klass`
    /// the names are `A.B.C`, `A.B` and `A`. Only files that exist are
    /// returned.
    pub(crate) fn probe_candidates(&self, class: &str) -> Vec<PathBuf> {
        let Some(namespace) = namespace_of(class) else {
            return Vec::new();
        };
        let mut out = Vec::new();
        for dir in &self.probe_dirs {
            for ns in enclosing(namespace) {
                let path = dir.join(format!("{ns}{IMAGE_SUFFIX}"));
                if path.is_file() {
                    out.push(path);
                }
            }
        }
        out
    }
}

// --- The main image's embedded manifest ---------------------------------------------

/// Iterates over the ELF notes in `notes` as (name, type, descriptor).
/// `align` is the note segment's alignment, 4 or 8.
#[cfg_attr(
    not(all(target_os = "linux", target_pointer_width = "64")),
    allow(dead_code)
)]
fn elf_notes(notes: &[u8], align: usize) -> impl Iterator<Item = (&[u8], u32, &[u8])> {
    let align = align.max(4);
    let round = move |n: usize| n.div_ceil(align) * align;
    let mut rest = notes;
    std::iter::from_fn(move || {
        let word = |at: usize| -> Option<u32> {
            Some(u32::from_ne_bytes(rest.get(at..at + 4)?.try_into().ok()?))
        };
        let (name_len, desc_len, kind) = (word(0)? as usize, word(4)? as usize, word(8)?);
        let name_end = 12usize.checked_add(name_len)?;
        // Offsets from the note's start, rounded to the alignment.
        let desc_start = round(name_end);
        let desc_end = desc_start.checked_add(desc_len)?;
        let name = rest.get(12..name_end)?;
        let desc = rest.get(desc_start..desc_end)?;
        rest = rest.get(round(desc_end).min(rest.len())..)?;
        Some((name, kind, desc))
    })
}

/// The manifest in an image's notes, if it has one.
#[cfg_attr(
    not(all(target_os = "linux", target_pointer_width = "64")),
    allow(dead_code)
)]
pub(crate) fn manifest_note(notes: &[u8], align: usize) -> Option<&[u8]> {
    elf_notes(notes, align)
        .find(|(name, kind, _)| *name == NOTE_NAME && *kind == NOTE_TYPE)
        .map(|(_, _, desc)| desc)
}

/// The manifest embedded in the main image, which is its `Hikari` note.
/// The first entry `dl_iterate_phdr` reports is the main program.
#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
pub(crate) fn embedded() -> Option<&'static [u8]> {
    use core::ffi::{c_int, c_void};

    unsafe extern "C" fn first(
        info: *mut libc::dl_phdr_info,
        _size: usize,
        data: *mut c_void,
    ) -> c_int {
        // SAFETY: the loader passes a valid entry; data is our Option.
        unsafe {
            let found = &mut *data.cast::<Option<&'static [u8]>>();
            let info = &*info;
            let headers = std::slice::from_raw_parts(info.dlpi_phdr, info.dlpi_phnum.into());
            for header in headers.iter().filter(|h| h.p_type == libc::PT_NOTE) {
                // The main program's segments are mapped for the life of
                // the process.
                let notes = std::slice::from_raw_parts(
                    (info.dlpi_addr + header.p_vaddr) as *const u8,
                    header.p_memsz as usize,
                );
                if let Some(manifest) = manifest_note(notes, header.p_align as usize) {
                    *found = Some(manifest);
                    break;
                }
            }
        }
        1 // stop after the first entry
    }

    let mut found: Option<&'static [u8]> = None;
    // SAFETY: the callback matches dl_iterate_phdr's; data outlives the call.
    unsafe { libc::dl_iterate_phdr(Some(first), (&raw mut found).cast()) };
    found
}

/// The manifest embedded in the main image, which is its
/// `__DATA_CONST,__hkrt_manifest` section. Image 0 is the main executable.
#[cfg(target_vendor = "apple")]
pub(crate) fn embedded() -> Option<&'static [u8]> {
    use core::ffi::{c_char, c_ulong, c_void};
    unsafe extern "C" {
        fn _dyld_get_image_header(index: u32) -> *const c_void;
        fn getsectiondata(
            header: *const c_void,
            segment: *const c_char,
            section: *const c_char,
            size: *mut c_ulong,
        ) -> *const u8;
    }
    // SAFETY: image 0 always exists; the names are C strings; the section
    // is mapped for the life of the process.
    unsafe {
        let header = _dyld_get_image_header(0);
        if header.is_null() {
            return None;
        }
        let mut size: c_ulong = 0;
        let data = getsectiondata(
            header,
            c"__DATA_CONST".as_ptr(),
            c"__hkrt_manifest".as_ptr(),
            &mut size,
        );
        (!data.is_null()).then(|| std::slice::from_raw_parts(data, size as usize))
    }
}

/// Other platforms have no embedded manifest.
#[cfg(not(any(
    all(target_os = "linux", target_pointer_width = "64"),
    target_vendor = "apple"
)))]
pub(crate) fn embedded() -> Option<&'static [u8]> {
    None
}

#[cfg(test)]
pub(crate) mod tests;
