// SPDX-License-Identifier: MPL-2.0

//! In-process activation: given a class name, find the library that
//! provides the class, load it, and ask it for the class's factory.
//!
//! # Where a class is looked for
//!
//! These places are tried in order, and the first one that has the class
//! wins.
//!
//! 1. Activation hooks. These are plain C functions that runtime support
//!    libraries add with [`capi::hk_add_activation_hook`]. They have to be added
//!    before the first [`capi::hk_get_factory`] call, which is what initializes
//!    activation. Every call asks them in the order they were added. A hook
//!    either answers or passes by returning `HK_ACTIVATION_NOT_FOUND`. Hooks
//!    are where a support library does what the runtime doesn't do itself,
//!    such as searching a development path of libraries that were built
//!    without packaging tooling.
//! 2. The application's manifest (see [`crate::manifest`]). That is the
//!    bundle's manifest, or the one embedded in the executable, or one a
//!    host gave with [`capi::hk_set_application_manifest`]. Within it:
//!    1. its own `Library` entries;
//!    2. its frameworks' entries, which are read the first time a class
//!       isn't among the application's own;
//!    3. probing by namespace. The bundle's `Contents/lib/<tuple>/` is
//!       searched (unless the manifest says `probing="false"`), then each
//!       development `LibraryPath`. For `A.B.Klass` each directory is
//!       tried for `A.B.so` and then `A.so` (`.dylib` on Apple platforms).
//!       An image that says it doesn't provide the class is passed over.
//! 3. The user's registry: `HKRT_USER_REGISTRY`, or by default
//!    `$XDG_DATA_HOME/hkrt/<tuple>/registry.d`. Secure-execution processes
//!    skip it.
//! 4. The system registry: `HKRT_SYSTEM_REGISTRY`, or by default the
//!    directory chosen when libbright was built ([`system_registry`]).
//!    Secure-execution processes ignore the environment variable.
//!
//! `<tuple>` is the process's architecture as a multiarch tuple, such as
//! `aarch64-linux-gnu` (see [`TUPLE`]). Registry fragments name libraries
//! built for one architecture, so each architecture has its own registries
//! and caches.
//!
//! # Registries and caches
//!
//! Fragments and caches are `.hkdb` files (see [`crate::registry`]). A
//! registry isn't read fragment by fragment on every start. The user and
//! system scopes are read through a cache that merges their fragments. The
//! system cache is in `HKRT_SYSTEM_CACHE` (default
//! [`SYSTEM_CACHE`]`/<tuple>`). If that can't be used, the per-user cache
//! directory `HKRT_USER_CACHE` (default `$XDG_CACHE_HOME/hkrt/<tuple>`) is
//! tried, and failing that the fragments are merged in memory. Each scope
//! is loaded at most once per process, when a lookup first reaches it.
//!
//! # Loading
//!
//! Libraries are loaded by their real path with `RTLD_NOW | RTLD_LOCAL`.
//! The same file (by device and inode) is loaded only once, and nothing is
//! ever unloaded. Activation reads no metadata. It asks the library for the
//! class through the one function every library exports,
//! `hk_component_get_factory`. If an entry names a library that turns out
//! not to provide the class, that is reported as [`errors::NOT_FOUND`].
//!
//! A class whose entry says it should run in a surrogate (`host`) is loaded
//! in process for now, because surrogates don't exist yet.
//!
//! Factories found through the manifest or a registry are cached per class
//! and ABI version for the life of the process. Whatever a hook returns is
//! the hook's own business to cache.
//!
//! # Debugging
//!
//! Setting `HKRT_DEBUG` to any non-empty value prints where each scope came
//! from and why lookups fail. Conflicts between fragments, and manifest
//! entries dropped by a check, are always printed.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use hkdb::File;

use crate::abi::error::{activation as codes, domain, runtime};
use crate::abi::{HkError, HkString, IObject, Status, status};

use crate::error::Report;

use crate::error::capi::hk_error_release;
use crate::manifest::{self, App, Lookup, Origin};
use crate::registry::{self, Found, ScopeConfig, Source, load_scope};

/// The statuses [`capi::hk_get_factory`] returns on failure.
///
/// Each one is also the code of the error it reports, in the
/// `Hikari.Activation` domain (`crate::abi::error::activation`). The set
/// isn't settled yet and may change.
pub mod errors {
    use crate::abi::Status;
    use crate::abi::error::activation as codes;

    pub const NOT_FOUND: Status = codes::NOT_FOUND;
    pub const ABI_VERSION_NOT_FOUND: Status = codes::ABI_VERSION_NOT_FOUND;
    pub const LOAD_FAILED: Status = codes::LOAD_FAILED;
    pub const NOT_A_LIBRARY: Status = codes::NOT_A_LIBRARY;
    pub const FACTORY_FAILED: Status = codes::FACTORY_FAILED;
}

/// Builds an activation failure: the status, and the error describing it.
fn failure(code: Status, name: &str, abi_version: u32, message: String) -> (Status, *mut HkError) {
    let error = Report::new(domain::ACTIVATION, code)
        .message(&message)
        .string("class", name)
        .unsigned("abi_version", u64::from(abi_version))
        .finish();
    (code, error)
}

/// What a library's entry point returns for a class it doesn't provide.
const CLASS_NOT_FOUND: Status = 1;

/// A library's entry point, `hk_component_get_factory`, which every library
/// exports.
type EntryFn = unsafe extern "C" fn(HkString, *mut *mut IObject, *mut *mut HkError) -> Status;

// --- Configuration ----------------------------------------------------------

/// The process's architecture as a multiarch tuple.
///
/// These are Debian's names (`x86_64-linux-gnu`, `aarch64-linux-gnu`,
/// `arm-linux-gnueabihf`, ...). They have no vendor part, because what they
/// name is the ABI. A build can set the tuple with `HKRT_TUPLE` in its
/// environment. Otherwise it is worked out from the compilation target.
pub const TUPLE: &str = match option_env!("HKRT_TUPLE") {
    Some(tuple) => tuple,
    None => target_tuple(),
};

/// `<arch>-linux-<env>` for Linux targets.
macro_rules! linux {
    ($arch:literal) => {
        if cfg!(target_env = "musl") {
            concat!($arch, "-linux-musl")
        } else if cfg!(target_abi = "x32") {
            concat!($arch, "-linux-gnux32")
        } else if cfg!(target_abi = "eabihf") {
            concat!($arch, "-linux-gnueabihf")
        } else if cfg!(target_abi = "eabi") {
            concat!($arch, "-linux-gnueabi")
        } else {
            concat!($arch, "-linux-gnu")
        }
    };
}

const fn target_tuple() -> &'static str {
    if cfg!(target_os = "linux") {
        if cfg!(target_arch = "x86_64") {
            linux!("x86_64")
        } else if cfg!(target_arch = "x86") {
            linux!("i386")
        } else if cfg!(target_arch = "aarch64") {
            linux!("aarch64")
        } else if cfg!(target_arch = "arm") {
            linux!("arm")
        } else if cfg!(target_arch = "riscv64") {
            linux!("riscv64")
        } else if cfg!(target_arch = "loongarch64") {
            linux!("loongarch64")
        } else if cfg!(target_arch = "s390x") {
            linux!("s390x")
        } else if cfg!(all(target_arch = "powerpc64", target_endian = "little")) {
            linux!("powerpc64le")
        } else if cfg!(target_arch = "powerpc64") {
            linux!("powerpc64")
        } else {
            // A Linux architecture that isn't listed here. Build with
            // HKRT_TUPLE set.
            "unknown-linux"
        }
    } else if cfg!(target_vendor = "apple") {
        // Apple has no multiarch convention, so use the toolchain's triple.
        if cfg!(target_arch = "aarch64") {
            "aarch64-apple-darwin"
        } else if cfg!(target_arch = "x86_64") {
            "x86_64-apple-darwin"
        } else {
            "unknown-apple-darwin"
        }
    } else {
        "unknown"
    }
}

/// The system registry's `registry.d` directory.
///
/// It is fixed when libbright is built, from `HKRT_SYSTEM_REGISTRY_DIR` in
/// the build environment. The build's `hkrt_system_registry_dir` option
/// sets that to `<libdir>/hkrt/registry.d` for the install layout, which is
/// `/usr/lib/<tuple>/hkrt/registry.d` with a multiarch libdir. Without the
/// variable the default is `/usr/lib/<tuple>/hkrt/registry.d`.
pub fn system_registry() -> PathBuf {
    match option_env!("HKRT_SYSTEM_REGISTRY_DIR") {
        Some(dir) => PathBuf::from(dir),
        None => Path::new("/usr/lib").join(TUPLE).join("hkrt/registry.d"),
    }
}

/// The directory system caches go in, with one subdirectory per tuple.
///
/// Like the registry directory, it is fixed at build time, from
/// `HKRT_SYSTEM_CACHE_DIR`. The default is `/var/cache/hkrt`.
pub const SYSTEM_CACHE: &str = match option_env!("HKRT_SYSTEM_CACHE_DIR") {
    Some(dir) => dir,
    None => "/var/cache/hkrt",
};

struct Config {
    debug: bool,
    user_registry: Option<PathBuf>,
    system_registry: PathBuf,
    system_cache: PathBuf,
    user_cache: Option<PathBuf>,
}

/// An environment variable as a path. An empty value counts as unset.
fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// The activation settings, read from the environment once. A
/// secure-execution process ignores the overrides and has no user registry
/// or user cache.
fn config() -> &'static Config {
    static CONFIG: OnceLock<Config> = OnceLock::new();
    CONFIG.get_or_init(|| {
        let secure = secure_execution();
        let home = env_path("HOME");
        let debug = std::env::var_os("HKRT_DEBUG").is_some_and(|v| !v.is_empty());
        let system_registry = system_registry();
        let system_cache = Path::new(SYSTEM_CACHE).join(TUPLE);
        if secure {
            // A setuid or otherwise privileged process must not take
            // components from anywhere the invoking user controls.
            return Config {
                debug,
                user_registry: None,
                system_registry,
                system_cache,
                user_cache: None,
            };
        }
        let user_registry = env_path("HKRT_USER_REGISTRY").or_else(|| {
            env_path("XDG_DATA_HOME")
                .or_else(|| home.as_ref().map(|h| h.join(".local/share")))
                .map(|d| d.join("hkrt").join(TUPLE).join("registry.d"))
        });
        let user_cache = env_path("HKRT_USER_CACHE").or_else(|| {
            env_path("XDG_CACHE_HOME")
                .or_else(|| home.as_ref().map(|h| h.join(".cache")))
                .map(|d| d.join("hkrt").join(TUPLE))
        });
        Config {
            debug,
            user_registry,
            system_registry: env_path("HKRT_SYSTEM_REGISTRY").unwrap_or(system_registry),
            system_cache: env_path("HKRT_SYSTEM_CACHE").unwrap_or(system_cache),
            user_cache,
        }
    })
}

/// Prints a line to stderr, but only when `HKRT_DEBUG` is set.
macro_rules! debug {
    ($($arg:tt)*) => {
        if config().debug {
            eprintln!("hkrt: {}", format_args!($($arg)*));
        }
    };
}

// After the macros, which it uses.
pub mod capi;

/// Whether the process runs with elevated privileges (setuid and the like),
/// where nothing the invoking user controls may be trusted.
#[cfg(target_os = "linux")]
fn secure_execution() -> bool {
    unsafe extern "C" {
        fn getauxval(kind: core::ffi::c_ulong) -> core::ffi::c_ulong;
    }
    const AT_SECURE: core::ffi::c_ulong = 23;
    // SAFETY: getauxval has no preconditions.
    unsafe { getauxval(AT_SECURE) != 0 }
}

/// Whether the process runs with elevated privileges (setuid and the like),
/// where nothing the invoking user controls may be trusted.
#[cfg(any(
    target_vendor = "apple",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
))]
fn secure_execution() -> bool {
    unsafe extern "C" {
        fn issetugid() -> core::ffi::c_int;
    }
    // SAFETY: issetugid has no preconditions.
    unsafe { issetugid() != 0 }
}

/// Other platforms give no way to tell, so the process is never treated as
/// secure-execution.
#[cfg(not(any(
    target_os = "linux",
    target_vendor = "apple",
    target_os = "freebsd",
    target_os = "netbsd",
    target_os = "openbsd"
)))]
fn secure_execution() -> bool {
    false
}

// --- Dynamic loading ----------------------------------------------------------

#[cfg(unix)]
mod dl {
    use core::ffi::{c_char, c_int, c_void};

    #[cfg_attr(all(target_os = "linux", target_env = "gnu"), link(name = "dl"))]
    unsafe extern "C" {
        pub fn dlopen(path: *const c_char, flags: c_int) -> *mut c_void;
        pub fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        pub fn dlerror() -> *mut c_char;
    }

    pub const RTLD_NOW: c_int = 2;
    #[cfg(target_vendor = "apple")]
    pub const RTLD_LOCAL: c_int = 4;
    #[cfg(not(target_vendor = "apple"))]
    pub const RTLD_LOCAL: c_int = 0;
}

/// A loaded library.
struct Loaded {
    path: PathBuf,
    entry: Option<EntryFn>,
}

/// Loaded libraries, by (device, inode) of the file.
type Libraries = Mutex<HashMap<(u64, u64), Arc<Loaded>>>;

fn libraries() -> &'static Libraries {
    static LIBRARIES: OnceLock<Libraries> = OnceLock::new();
    LIBRARIES.get_or_init(Default::default)
}

/// Loads a library by its real path and finds its entry point. A file is
/// loaded once, however many paths lead to it (it is identified by device
/// and inode), and it is never unloaded.
#[cfg(unix)]
fn load_library(path: &Path) -> Result<Arc<Loaded>, String> {
    use std::os::unix::ffi::OsStrExt as _;
    use std::os::unix::fs::MetadataExt as _;

    let canonical = std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
    let meta =
        std::fs::metadata(&canonical).map_err(|e| format!("{}: {e}", canonical.display()))?;
    let key = (meta.dev(), meta.ino());
    if let Some(loaded) = libraries()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(&key)
    {
        return Ok(loaded.clone());
    }

    let c_path = std::ffi::CString::new(canonical.as_os_str().as_bytes())
        .map_err(|_| format!("{}: path contains NUL", canonical.display()))?;
    // SAFETY: c_path is a valid C string; loading runs the library's
    // initialisers, which is what activation means.
    let handle = unsafe { dl::dlopen(c_path.as_ptr(), dl::RTLD_NOW | dl::RTLD_LOCAL) };
    if handle.is_null() {
        // SAFETY: dlerror returns null or a valid C string.
        let message = unsafe {
            let e = dl::dlerror();
            if e.is_null() {
                "unknown error".to_owned()
            } else {
                std::ffi::CStr::from_ptr(e).to_string_lossy().into_owned()
            }
        };
        return Err(format!("{}: {message}", canonical.display()));
    }
    // SAFETY: handle is live; the name is a C string.
    let entry = unsafe { dl::dlsym(handle, c"hk_component_get_factory".as_ptr()) };
    let entry = (!entry.is_null())
        // SAFETY: the symbol has the component entry point's type.
        .then(|| unsafe { std::mem::transmute::<*mut core::ffi::c_void, EntryFn>(entry) });

    let loaded = Arc::new(Loaded {
        path: canonical,
        entry,
    });
    let mut map = libraries().lock().unwrap_or_else(PoisonError::into_inner);
    Ok(map.entry(key).or_insert(loaded).clone())
}

/// Loading isn't implemented on other platforms, so every class fails to
/// load.
#[cfg(not(unix))]
fn load_library(path: &Path) -> Result<Arc<Loaded>, String> {
    Err(format!(
        "{}: activation is not supported on this platform yet",
        path.display()
    ))
}

// --- Scopes -------------------------------------------------------------------

/// Prints a loaded scope's warnings (and, under `HKRT_DEBUG`, where it came
/// from) and returns its database.
fn report(scope: &str, loaded: registry::Loaded) -> File {
    for warning in &loaded.warnings {
        eprintln!("hkrt: warning: {scope} registry: {warning}");
    }
    match &loaded.source {
        Source::Empty => debug!("{scope} registry: empty"),
        Source::Cache(p) => debug!("{scope} registry: cache hit {}", p.display()),
        Source::Rebuilt(p) => debug!("{scope} registry: rebuilt cache {}", p.display()),
        Source::Direct => debug!("{scope} registry: no usable cache; read fragments directly"),
    }
    loaded.db
}

/// The manifest a host gave with `capi::hk_set_application_manifest`, kept here
/// until activation is initialized.
struct Pending {
    manifest: Option<(Vec<u8>, PathBuf)>,
    frozen: bool,
}

static PENDING: Mutex<Pending> = Mutex::new(Pending {
    manifest: None,
    frozen: false,
});

/// Ends the configuration that is only allowed before activation, and
/// returns the host's manifest if one was given.
fn freeze_configuration() -> Option<(Vec<u8>, PathBuf)> {
    let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
    pending.frozen = true;
    pending.manifest.take()
}

/// Prints a manifest log: warnings always, notes only under `HKRT_DEBUG`.
fn print(log: manifest::Log) {
    for warning in log.warnings {
        eprintln!("hkrt: warning: {warning}");
    }
    for note in log.notes {
        debug!("{note}");
    }
}

/// The real path of the running executable.
fn executable() -> Option<PathBuf> {
    std::env::current_exe()
        .ok()
        .map(|exe| std::fs::canonicalize(&exe).unwrap_or(exe))
}

/// Ends the configuration that is only allowed before activation, leaving
/// the host's manifest in place for [`application`] to take. The first
/// `capi::hk_get_factory` calls this.
fn configuration_frozen() {
    PENDING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .frozen = true;
}

/// The application, read the first time activation reaches it.
fn application() -> Option<&'static App> {
    static APP: OnceLock<Option<App>> = OnceLock::new();
    APP.get_or_init(|| {
        let mut log = manifest::Log::default();
        let exe = executable();
        let origin = if let Some((bytes, base)) = freeze_configuration() {
            Some(Origin::Host { bytes, base })
        } else if let Some(root) = exe.as_deref().and_then(manifest::bundle_of) {
            Some(Origin::Bundle { root })
        } else {
            manifest::embedded().map(|bytes| Origin::Embedded {
                bytes: bytes.to_vec(),
                dir: exe
                    .as_deref()
                    .and_then(Path::parent)
                    .map(Path::to_path_buf)
                    .unwrap_or_default(),
            })
        };
        let app = match origin {
            Some(origin) => App::load(origin, !secure_execution(), &mut log),
            None => {
                debug!("no application manifest");
                None
            }
        };
        print(log);
        app
    })
    .as_ref()
}

/// Whether the system registry has `namespace`. Frameworks' entries are
/// checked against this.
fn system_has_namespace(namespace: &str) -> bool {
    registry::has_namespace(system_scope(), namespace)
}

/// The user's registry, loaded on first use. Empty when there is no user
/// registry, as in a secure-execution process.
fn user_scope() -> &'static File {
    static USER: OnceLock<File> = OnceLock::new();
    USER.get_or_init(|| {
        let config = config();
        let Some(registry) = &config.user_registry else {
            return registry::empty();
        };
        let cache_dirs: Vec<PathBuf> = config.user_cache.iter().cloned().collect();
        report(
            "user",
            load_scope(&ScopeConfig {
                name: "user",
                fragments_dir: registry,
                cache_dirs: &cache_dirs,
            }),
        )
    })
}

/// The system registry, loaded on first use. Its cache may be in the system
/// cache directory or, failing that, the user's.
fn system_scope() -> &'static File {
    static SYSTEM: OnceLock<File> = OnceLock::new();
    SYSTEM.get_or_init(|| {
        let config = config();
        let mut cache_dirs = vec![config.system_cache.clone()];
        cache_dirs.extend(config.user_cache.iter().cloned());
        report(
            "system",
            load_scope(&ScopeConfig {
                name: "system",
                fragments_dir: &config.system_registry,
                cache_dirs: &cache_dirs,
            }),
        )
    })
}

/// Looks `name` up at `abi_version` in the user and system registries, and
/// returns the library's path and the name of the scope that had it.
///
/// `other_abi` says whether somewhere searched earlier knew the class at a
/// different ABI version. It only decides which error a miss gives.
fn lookup(name: &str, abi_version: u32, other_abi: bool) -> Result<(String, &'static str), Status> {
    let mut other_abi = other_abi;
    let mut check = |scope: &'static str, db: &File| -> Option<(String, &'static str)> {
        match registry::find_class(db, name, abi_version) {
            Found::Library(path) => Some((path.to_owned(), scope)),
            Found::OtherAbiVersion => {
                other_abi = true;
                None
            }
            Found::Missing => None,
        }
    };
    if let Some(found) = check("user", user_scope()) {
        return Ok(found);
    }
    if let Some(found) = check("system", system_scope()) {
        return Ok(found);
    }
    Err(if other_abi {
        errors::ABI_VERSION_NOT_FOUND
    } else {
        errors::NOT_FOUND
    })
}

// --- Activation hooks -------------------------------------------------------------

/// An activation hook. It has the same signature as `capi::hk_get_factory`.
pub type HookFn =
    unsafe extern "C" fn(HkString, u32, *mut *mut IObject, *mut *mut HkError) -> Status;

/// The list of hooks. Hooks can be added until the first `capi::hk_get_factory`,
/// which freezes the list: `added` is taken (leaving `None`) and its
/// contents move to `frozen`.
struct Hooks {
    added: Mutex<Option<Vec<HookFn>>>,
    frozen: OnceLock<Box<[HookFn]>>,
}

impl Hooks {
    const fn new() -> Hooks {
        Hooks {
            added: Mutex::new(Some(Vec::new())),
            frozen: OnceLock::new(),
        }
    }

    /// Adds a hook, unless the list is frozen.
    fn add(&self, hook: HookFn) -> Status {
        let mut added = self.added.lock().unwrap_or_else(PoisonError::into_inner);
        match added.as_mut() {
            Some(list) => {
                list.push(hook);
                status::OK
            }
            None => status::INVALID_STATE,
        }
    }

    /// The hooks, frozen on first use.
    fn frozen(&self) -> &[HookFn] {
        self.frozen.get_or_init(|| {
            let added = self
                .added
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .take()
                .unwrap_or_default();
            if !added.is_empty() {
                debug!("activation initialized with {} hook(s)", added.len());
            }
            added.into_boxed_slice()
        })
    }
}

/// The process's hooks.
static HOOKS: Hooks = Hooks::new();

/// Asks each hook for a class in turn. Returns the first answer, or `None`
/// if every hook passed.
fn ask_hooks(
    hooks: &[HookFn],
    class_name: HkString,
    name: &str,
    abi_version: u32,
) -> Option<Result<*mut IObject, (Status, *mut HkError)>> {
    for hook in hooks {
        let mut factory: *mut IObject = core::ptr::null_mut();
        let mut error: *mut HkError = core::ptr::null_mut();
        // SAFETY: a hook has capi::hk_get_factory's contract: the caller's live
        // name, borrowed for the call, and two writable out-pointers.
        let status = unsafe { hook(class_name, abi_version, &mut factory, &mut error) };
        if status == codes::NOT_FOUND {
            // SAFETY: null or an owned error.
            unsafe { hk_error_release(error) };
            continue;
        }
        if status == status::OK && !factory.is_null() {
            // SAFETY: as above (a success has no error to keep).
            unsafe { hk_error_release(error) };
            debug!("{name} (ABI {abi_version}): from a hook");
            return Some(Ok(factory));
        }
        debug!("{name} (ABI {abi_version}): a hook failed with status {status}");
        if status == status::OK {
            // Success without a factory: the hook broke its contract.
            // SAFETY: null or an owned error.
            unsafe { hk_error_release(error) };
            return Some(Err(failure(
                codes::FACTORY_FAILED,
                name,
                abi_version,
                "an activation hook returned no factory".to_owned(),
            )));
        }
        if error.is_null() {
            error = Report::new(domain::RUNTIME, runtime::UNEXPECTED)
                .message("an activation hook failed without an error")
                .finish();
        }
        return Some(Err((status, error)));
    }
    None
}

// --- Activation -----------------------------------------------------------------

type Key = (String, u32);

/// The factory cache. Each value is the address of a factory the cache holds
/// a reference to, which it never releases.
fn factories() -> &'static Mutex<HashMap<Key, usize>> {
    static FACTORIES: OnceLock<Mutex<HashMap<Key, usize>>> = OnceLock::new();
    FACTORIES.get_or_init(Default::default)
}

/// The lock for one class's activation. Threads activating the same class
/// for the first time wait for each other, while different classes proceed
/// in parallel.
fn in_flight(key: &Key) -> Arc<Mutex<()>> {
    static IN_FLIGHT: OnceLock<Mutex<HashMap<Key, Arc<Mutex<()>>>>> = OnceLock::new();
    let map = IN_FLIGHT.get_or_init(Default::default);
    map.lock()
        .unwrap_or_else(PoisonError::into_inner)
        .entry(key.clone())
        .or_default()
        .clone()
}

/// Retains `object` and returns it.
unsafe fn retained(object: *mut IObject) -> *mut IObject {
    // SAFETY: object is a live object (guaranteed by the caller).
    unsafe { ((*(*object).vtable).retain)(object) };
    object
}

/// Returns the cached factory for a class, or finds it and caches it. The
/// class's in-flight lock is held while it looks, and the caller gets a new
/// reference each time.
fn activate(
    name: &str,
    class_name: HkString,
    abi_version: u32,
) -> Result<*mut IObject, (Status, *mut HkError)> {
    let key = (name.to_owned(), abi_version);
    let cached = |key: &Key| {
        factories()
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(key)
            .copied()
    };
    if let Some(factory) = cached(&key) {
        // SAFETY: the cache holds a reference, so the factory is live.
        return Ok(unsafe { retained(factory as *mut IObject) });
    }
    let lock = in_flight(&key);
    let _guard = lock.lock().unwrap_or_else(PoisonError::into_inner);
    if let Some(factory) = cached(&key) {
        // SAFETY: as above.
        return Ok(unsafe { retained(factory as *mut IObject) });
    }

    let factory = find_and_ask(name, class_name, abi_version)?;
    // The cache keeps the reference the entry point returned, for the life
    // of the process. The caller gets a reference of its own.
    factories()
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(key, factory as usize);
    // SAFETY: factory is live.
    Ok(unsafe { retained(factory) })
}

/// Goes through the manifest and then the registries for the image that
/// provides a class, and asks that image for the factory.
fn find_and_ask(
    name: &str,
    class_name: HkString,
    abi_version: u32,
) -> Result<*mut IObject, (Status, *mut HkError)> {
    let mut other_abi = false;
    if let Some(app) = application() {
        let mut found = None;
        for step in 0..2 {
            let map = if step == 0 {
                &app.classes
            } else {
                let mut log = manifest::Log::default();
                let map = app.framework_classes(&system_has_namespace, &mut log);
                print(log);
                map
            };
            match map.find(name, abi_version) {
                Lookup::Found(entry) => {
                    found = Some(entry);
                    break;
                }
                Lookup::OtherAbiVersion => other_abi = true,
                Lookup::Missing => {}
            }
        }
        if let Some(entry) = found {
            debug!(
                "{name} (ABI {abi_version}): {} lists {}",
                entry.source,
                entry.image.display()
            );
            if let Some(host) = &entry.host {
                debug!(
                    "{name}: listed to run in surrogate {host}; surrogates aren't \
                     implemented yet, so it is loaded in process"
                );
            }
            return match ask(&entry.image, name, class_name, abi_version) {
                Asked::Factory(factory) => Ok(factory),
                Asked::NotProvided(e) | Asked::Failed(e) => Err(e),
            };
        }
        for image in app.probe_candidates(name) {
            debug!("{name} (ABI {abi_version}): probing {}", image.display());
            match ask(&image, name, class_name, abi_version) {
                Asked::Factory(factory) => return Ok(factory),
                // SAFETY: an owned error.
                Asked::NotProvided((_, error)) => unsafe { hk_error_release(error) },
                Asked::Failed(e) => return Err(e),
            }
        }
    }

    let (path, scope) = lookup(name, abi_version, other_abi).map_err(|status| {
        debug!("{name} (ABI {abi_version}): not registered (status {status})");
        let message = if status == codes::ABI_VERSION_NOT_FOUND {
            format!("{name} is known, but not at ABI version {abi_version}")
        } else {
            format!("no manifest or registry has {name}")
        };
        failure(status, name, abi_version, message)
    })?;
    debug!("{name} (ABI {abi_version}): {scope} registry says {path}");
    match ask(Path::new(&path), name, class_name, abi_version) {
        Asked::Factory(factory) => Ok(factory),
        Asked::NotProvided(e) | Asked::Failed(e) => Err(e),
    }
}

/// What an image said when asked for a class.
enum Asked {
    Factory(*mut IObject),
    /// Its entry point doesn't provide the class.
    NotProvided((Status, *mut HkError)),
    Failed((Status, *mut HkError)),
}

/// Loads the image at `path` and asks its entry point for the class.
fn ask(path: &Path, name: &str, class_name: HkString, abi_version: u32) -> Asked {
    let display = path.display().to_string();
    let library = match load_library(path) {
        Ok(library) => library,
        Err(e) => {
            debug!("{name} (ABI {abi_version}): cannot load {e}");
            let (code, error) = failure(
                codes::LOAD_FAILED,
                name,
                abi_version,
                format!("cannot load {e}"),
            );
            return Asked::Failed((code, Report(error).string("library", &display).finish()));
        }
    };
    let with_library = |(code, error): (Status, *mut HkError)| {
        (
            code,
            Report(error)
                .string("library", &library.path.to_string_lossy())
                .finish(),
        )
    };
    let Some(entry) = library.entry else {
        debug!(
            "{name}: {} has no hk_component_get_factory",
            library.path.display()
        );
        return Asked::Failed(with_library(failure(
            codes::NOT_A_LIBRARY,
            name,
            abi_version,
            format!(
                "{} is not a library (no hk_component_get_factory)",
                library.path.display()
            ),
        )));
    };
    let mut factory: *mut IObject = core::ptr::null_mut();
    let mut error: *mut HkError = core::ptr::null_mut();
    // SAFETY: entry is the component's entry point; class_name is the
    // caller's live string, borrowed for the call; both out-pointers are
    // valid.
    let status = unsafe { entry(class_name, &mut factory, &mut error) };
    if status == CLASS_NOT_FOUND {
        // The image doesn't provide the class. As far as the caller is
        // concerned the class isn't found, so the library's own error is
        // dropped.
        debug!(
            "{name}: {} does not provide it (its entry point says not found)",
            library.path.display()
        );
        // SAFETY: null or an owned error.
        unsafe { hk_error_release(error) };
        return Asked::NotProvided(with_library(failure(
            codes::NOT_FOUND,
            name,
            abi_version,
            format!("{} doesn't provide {name}", library.path.display()),
        )));
    }
    if status != status::OK || factory.is_null() {
        debug!(
            "{name}: entry point of {} failed with status {status}",
            library.path.display()
        );
        let cause = if status != status::OK {
            error
        } else {
            // SAFETY: null or an owned error (a success has none to keep).
            unsafe { hk_error_release(error) };
            core::ptr::null_mut()
        };
        let (code, e) = with_library(failure(
            codes::FACTORY_FAILED,
            name,
            abi_version,
            format!("the entry point of {} failed", library.path.display()),
        ));
        return Asked::Failed((code, Report(e).cause(cause).finish()));
    }
    Asked::Factory(factory)
}

/// A string's bytes. The lifetime is whatever the caller asks for, so the
/// slice must not be kept longer than the string lives.
fn string_bytes<'a>(string: HkString) -> &'a [u8] {
    let mut len = 0u32;
    // SAFETY: string is null or a live handle (caller's contract); len is
    // valid for writes.
    let data = unsafe { crate::string::hk_string_buffer(string, &mut len) };
    // SAFETY: hk_string_buffer returns `len` readable bytes.
    unsafe { std::slice::from_raw_parts(data, len as usize) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::Value;
    use crate::abi::error::text;
    use crate::error::capi::{hk_error_code, hk_error_domain, hk_error_field, hk_error_text};
    use crate::localized::tests::{string, text_of};

    #[test]
    fn an_unknown_class_reports_an_activation_error() {
        let mut factory = core::ptr::dangling_mut();
        let mut error = core::ptr::null_mut();
        // SAFETY: a live name; both out-pointers writable.
        let status = unsafe {
            capi::hk_get_factory(
                string("Example.Nowhere.NoSuchClass"),
                3,
                &mut factory,
                &mut error,
            )
        };
        assert_eq!(status, errors::NOT_FOUND);
        assert!(factory.is_null());
        // SAFETY: an owned error, never null on failure.
        unsafe {
            assert_eq!(text_of(hk_error_domain(error)), domain::ACTIVATION);
            assert_eq!(hk_error_code(error), codes::NOT_FOUND);
            assert!(!hk_error_text(error, text::MESSAGE).is_null());
            let mut class = Value::NONE;
            assert!(hk_error_field(error, string("class"), &mut class));
            assert_eq!(text_of(class.data.handle), "Example.Nowhere.NoSuchClass");
            let mut version = Value::NONE;
            assert!(hk_error_field(error, string("abi_version"), &mut version));
            assert_eq!(version.data.u64, 3);
            hk_error_release(error);
        }
    }

    unsafe extern "C" fn passing_hook(
        _: HkString,
        _: u32,
        _: *mut *mut IObject,
        error: *mut *mut HkError,
    ) -> Status {
        // A hook that passes may still write an error. libbright releases
        // it.
        let e = Report::new(domain::ACTIVATION, codes::NOT_FOUND).finish();
        // SAFETY: writable (hook contract).
        unsafe { error.write(e) };
        codes::NOT_FOUND
    }

    unsafe extern "C" fn failing_hook(
        _: HkString,
        _: u32,
        _: *mut *mut IObject,
        _: *mut *mut HkError,
    ) -> Status {
        // Fails without writing an error, so libbright supplies one.
        codes::LOAD_FAILED
    }

    unsafe extern "C" fn empty_success_hook(
        _: HkString,
        _: u32,
        _: *mut *mut IObject,
        _: *mut *mut HkError,
    ) -> Status {
        status::OK
    }

    #[test]
    fn the_tuple_names_the_architecture() {
        #[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
        assert_eq!(TUPLE, "x86_64-linux-gnu");
        #[cfg(all(target_os = "linux", target_arch = "aarch64", target_env = "gnu"))]
        assert_eq!(TUPLE, "aarch64-linux-gnu");
        #[cfg(all(target_os = "macos", target_arch = "aarch64"))]
        assert_eq!(TUPLE, "aarch64-apple-darwin");
        #[cfg(all(target_os = "macos", target_arch = "x86_64"))]
        assert_eq!(TUPLE, "x86_64-apple-darwin");
        assert!(!TUPLE.starts_with("unknown"), "{TUPLE}");
    }

    #[test]
    fn hooks_are_added_until_frozen() {
        let hooks = Hooks::new();
        assert_eq!(hooks.add(passing_hook), status::OK);
        assert_eq!(hooks.add(failing_hook), status::OK);
        assert_eq!(hooks.frozen().len(), 2);
        assert_eq!(hooks.add(passing_hook), status::INVALID_STATE);
        assert_eq!(hooks.frozen().len(), 2);
    }

    #[test]
    fn hooks_are_asked_in_order_and_may_pass() {
        let name = string("Example.Hooked");
        assert!(ask_hooks(&[], name, "Example.Hooked", 1).is_none());
        assert!(ask_hooks(&[passing_hook], name, "Example.Hooked", 1).is_none());

        let Some(Err((status, error))) =
            ask_hooks(&[passing_hook, failing_hook], name, "Example.Hooked", 1)
        else {
            panic!("the failing hook answers");
        };
        assert_eq!(status, codes::LOAD_FAILED);
        // SAFETY: an owned error.
        unsafe {
            assert_eq!(text_of(hk_error_domain(error)), domain::RUNTIME);
            hk_error_release(error);
        }

        let Some(Err((status, error))) =
            ask_hooks(&[empty_success_hook], name, "Example.Hooked", 1)
        else {
            panic!("a success without a factory is a failure");
        };
        assert_eq!(status, codes::FACTORY_FAILED);
        // SAFETY: an owned error.
        unsafe { hk_error_release(error) };
    }

    #[test]
    fn an_empty_name_is_not_found() {
        let mut factory = core::ptr::null_mut();
        let mut error = core::ptr::null_mut();
        // SAFETY: null is the empty string; out-pointers writable.
        let status =
            unsafe { capi::hk_get_factory(core::ptr::null(), 1, &mut factory, &mut error) };
        assert_eq!(status, errors::NOT_FOUND);
        // SAFETY: an owned error.
        unsafe {
            assert_eq!(hk_error_code(error), codes::NOT_FOUND);
            hk_error_release(error);
        }
    }
}
