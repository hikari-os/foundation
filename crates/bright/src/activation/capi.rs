// SPDX-License-Identifier: MPL-2.0

//! The C functions of [`super`] (`hkrt/activation.h`).

use super::*;

/// Adds an activation hook.
///
/// A hook is a function with `hk_get_factory`'s signature that is asked on
/// every activation, before the manifest and the registries. It can answer
/// with a factory (`HK_OK` and an owned reference), fail (any other status,
/// with an owned error), or pass by returning `HK_ACTIVATION_NOT_FOUND`.
/// When a hook passes, libbright asks the next one, and after the last one
/// does its own lookup. Hooks are asked in the order they were added.
///
/// Hooks have to be added before activation is initialized, which the first
/// call to `hk_get_factory` does. Add them from a support library's static
/// constructor, or early in `main`. After that point this returns
/// `HK_INVALID_STATE` and the hook is not added. Hooks are never removed.
///
/// A hook runs in process like any other library code, so libbright doesn't
/// refuse hooks in secure-execution processes (setuid, `AT_SECURE`). A hook
/// that reads the environment, for a development path say, must ignore it
/// there itself.
///
/// Returns `HK_OK` or `HK_INVALID_STATE`. A null hook is a contract
/// violation and aborts the process, as null out-pointers do for
/// `hk_get_factory`.
///
/// # Safety
///
/// `hook` must be a function with this contract that stays callable for the
/// life of the process.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_add_activation_hook(hook: Option<HookFn>) -> Status {
    let Some(hook) = hook else {
        std::process::abort();
    };
    HOOKS.add(hook)
}

/// Activates a class in process.
///
/// Finds the library that provides `class_name` at `abi_version`, loads it
/// if it isn't loaded yet, and writes an owned reference to the class's
/// factory to `*factory`.
///
/// Returns `HK_OK`, or one of the activation statuses in [`errors`]: not
/// found, not at that ABI version, load failed, not a library, or factory
/// failed. "Not found" also covers a library that is listed for the class
/// but doesn't provide it.
///
/// On failure `*factory` is null and `*error` is an owned error, never
/// null. Normally the error is in the `Hikari.Activation` domain with the
/// status as its code, and for "factory failed" its cause is the
/// component's own error. If activation itself broke, the status is
/// `HK_UNEXPECTED` and the error is `Hikari.Runtime`'s `Unexpected`. A
/// failing hook's status and error are passed on as they are.
///
/// # Safety
///
/// `class_name` must be null or a live string; `factory` and `error` must be
/// valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_get_factory(
    class_name: HkString,
    abi_version: u32,
    factory: *mut *mut IObject,
    error: *mut *mut HkError,
) -> Status {
    if factory.is_null() || error.is_null() {
        std::process::abort();
    }
    // SAFETY: valid for writes (checked non-null; caller's contract).
    unsafe { factory.write(core::ptr::null_mut()) };
    let result = catch_unwind(AssertUnwindSafe(|| {
        let name = std::str::from_utf8(string_bytes(class_name)).unwrap_or("");
        if name.is_empty() {
            return Err(failure(
                codes::NOT_FOUND,
                name,
                abi_version,
                "the class name is empty".to_owned(),
            ));
        }
        let hooks = HOOKS.frozen();
        configuration_frozen();
        if let Some(answer) = ask_hooks(hooks, class_name, name, abi_version) {
            return answer;
        }
        activate(name, class_name, abi_version)
    }));
    match result {
        Ok(Ok(object)) => {
            // SAFETY: as above.
            unsafe { factory.write(object) };
            status::OK
        }
        Ok(Err((code, object))) => {
            // SAFETY: as above.
            unsafe { error.write(object) };
            code
        }
        Err(_) => {
            let e = Report::new(domain::RUNTIME, runtime::UNEXPECTED)
                .message("activation panicked")
                .finish();
            // SAFETY: as above.
            unsafe { error.write(e) };
            status::UNEXPECTED
        }
    }
}

/// Gives the runtime the application's manifest, in its compiled `.hkmf`
/// form.
///
/// This is for a host whose main image isn't the application itself, such
/// as an interpreter. The manifest replaces the bundle's or the
/// executable's. Only its `Library` entries and development settings are
/// used. Image paths and development paths in it are relative to
/// `base_dir`. An empty `base_dir` means the executable's directory, and a
/// relative one is made absolute at the time of this call.
///
/// Call it at most once, before activation is initialized by the first
/// [`hk_get_factory`].
///
/// Returns `HK_OK` on success, and `HK_INVALID_DATA` if the bytes aren't an
/// application manifest. Returns `HK_INVALID_STATE` if activation is
/// already initialized, if a manifest was already given, or if the process
/// is running with elevated privileges (secure execution), where a host
/// manifest is always refused.
///
/// # Safety
///
/// `manifest` must be valid for reads of `length` bytes; `base_dir` must be
/// null or a live string.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_set_application_manifest(
    manifest: *const u8,
    length: usize,
    base_dir: HkString,
) -> Status {
    let result = catch_unwind(AssertUnwindSafe(|| {
        let bytes = if length == 0 || manifest.is_null() {
            &[][..]
        } else {
            // SAFETY: guaranteed by the caller.
            unsafe { std::slice::from_raw_parts(manifest, length) }
        };
        if let Err(why) = manifest::parse_application(bytes) {
            debug!("hk_set_application_manifest: refused: {why}");
            return status::INVALID_DATA;
        }
        let Ok(base) = std::str::from_utf8(string_bytes(base_dir)) else {
            return status::INVALID_DATA;
        };
        let base = if base.is_empty() {
            executable()
                .as_deref()
                .and_then(Path::parent)
                .map(Path::to_path_buf)
                .unwrap_or_default()
        } else {
            match std::path::absolute(base) {
                Ok(base) => base,
                Err(_) => return status::INVALID_DATA,
            }
        };
        if secure_execution() {
            debug!("hk_set_application_manifest: refused in a secure-execution process");
            return status::INVALID_STATE;
        }
        let mut pending = PENDING.lock().unwrap_or_else(PoisonError::into_inner);
        if pending.frozen || pending.manifest.is_some() {
            return status::INVALID_STATE;
        }
        pending.manifest = Some((bytes.to_vec(), base));
        status::OK
    }));
    result.unwrap_or(status::UNEXPECTED)
}

/// Returns the absolute path of the process's main bundle, which is what
/// `hikari-bundle:main` names.
///
/// The executable is in a bundle when its real path is
/// `<bundle>/Contents/bin/<tuple>/<name>`. If it isn't in one, this returns
/// null. The string is borrowed, and is the same one for the life of the
/// process. A host's manifest (`hk_set_application_manifest`) doesn't
/// change the answer.
///
/// This function isn't settled yet and may change.
#[unsafe(no_mangle)]
pub extern "C" fn hk_main_bundle_path() -> HkString {
    /// The string, made once and never released.
    struct Main(HkString);
    // SAFETY: an immutable string, never released, is shareable.
    unsafe impl Send for Main {}
    // SAFETY: as above.
    unsafe impl Sync for Main {}
    static MAIN: OnceLock<Main> = OnceLock::new();
    MAIN.get_or_init(|| {
        let bundle = executable().as_deref().and_then(manifest::bundle_of);
        Main(
            bundle
                .and_then(|b| b.to_str().map(str::to_owned))
                .and_then(|b| hkstring::from_str(&b))
                .unwrap_or(std::ptr::null()),
        )
    })
    .0
}
