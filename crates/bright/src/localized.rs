// SPDX-License-Identifier: MPL-2.0

//! `hk_localized`, user-facing text.
//!
//! A localized string is either keyed or verbatim. A keyed string is a key
//! in a bundle's string table, with arguments and an optional default in
//! the development language. The bundle is named by a URI, whose forms are
//! listed in `crate::abi::localized`. A verbatim string is text that is
//! shown as it is, such as a file name or a chat message, and is never
//! treated as a template.
//!
//! libbright only stores and carries these strings. Rendering is the
//! framework registry's job. It happens late, in the languages of whoever
//! presents the string, and falls back to the default.
//!
//! Localized strings are reference counted and, like `hk_error`, changed
//! only while uniquely held. The `hk_localized_with_*` functions copy a
//! shared string before changing it.
//!
//! Arguments are a bag of values (`value.rs`). A value can itself be a
//! localized string, as in "Couldn't open {document}" with "Untitled".
//! Nesting is capped at `LOCALIZED_MAX_DEPTH`, so releasing never recurses
//! deeply. A string can't become its own argument either: the argument is
//! retained before the uniqueness check, so the string is copied instead.
//!
//! Bundle URIs are relative to the process that made them.
//! `hikari-bundle:main` is that process's app, and `namespace/...` resolves
//! through its app's class map. When a string leaves the process, the
//! sending runtime rewrites those into the `file:` URI of the bundle that
//! was meant ([`with_bundle`]). The receiver gets a URI that resolves
//! without context, against the very copy it came from. The origin isn't
//! recorded separately, because a sender gains nothing by lying about it:
//! it could send verbatim text saying anything. Nothing does this rewriting
//! yet, since there is no IPC yet.
//!
//! Like `hk_error`, none of this is settled yet, and it may change.

pub mod capi;

use core::ffi::c_void;
use core::ptr;
use core::sync::atomic::{AtomicU32, Ordering, fence};
use std::sync::LazyLock;

use crate::abi::localized::{LOCALIZED_CLASS_NAME, LOCALIZED_INTERFACE_ID, LocalizedVtbl};
use crate::abi::{HkLocalized, HkString, IObject, IObjectVtbl, Status, TypeId, Value, status};

use crate::string::{duplicate, release as release_string};
use crate::value::{Bag, check_key, own};

/// Reference counts above this abort, as `Arc` does.
const MAX_REFCOUNT: u32 = i32::MAX as u32;

/// What an `*mut HkLocalized` points at. The strings are owned, and null
/// when absent.
#[repr(C)]
struct Localized {
    /// Always [`LOCALIZED_VTBL`]. It comes first so that the string is also
    /// an object (toll-free bridged, see `bridge.rs`).
    vtable: *const LocalizedVtbl,
    refcount: AtomicU32,
    /// 1 + the deepest localized argument's depth.
    depth: u32,
    /// The bundle URI. Null when verbatim.
    bundle: HkString,
    /// Null when verbatim.
    key: HkString,
    /// The verbatim text, or the keyed string's dev-language default.
    default: HkString,
    arguments: Bag,
}

impl Drop for Localized {
    fn drop(&mut self) {
        // SAFETY: owned (the struct's invariant).
        unsafe {
            for s in [self.bundle, self.key, self.default] {
                release_string(s);
            }
        }
    }
}

/// The string behind a handle. Aborts if the handle is null or points at an
/// object that isn't a localized string the runtime made.
fn as_localized<'a>(l: *const HkLocalized) -> &'a Localized {
    if l.is_null() {
        std::process::abort();
    }
    // SAFETY: callers pass live objects (the functions' contracts), whose
    // first field is a vtable pointer; only ours may be read further.
    let s = unsafe { &*l.cast::<Localized>() };
    if !ptr::eq(s.vtable, &LOCALIZED_VTBL) {
        std::process::abort();
    }
    s
}

fn allocate(l: Localized) -> *mut HkLocalized {
    Box::into_raw(Box::new(l)).cast::<HkLocalized>()
}

/// Adds a reference. Aborts on null, on anything that isn't a localized
/// string, and if the count overflows.
pub(crate) fn retain_localized(l: *mut HkLocalized) {
    if as_localized(l).refcount.fetch_add(1, Ordering::Relaxed) > MAX_REFCOUNT {
        std::process::abort();
    }
}

/// Drops a reference, and frees the string if it was the last. Null is
/// ignored.
///
/// # Safety
///
/// `l` must be null or an owned reference, not used again.
pub(crate) unsafe fn release_localized(l: *mut HkLocalized) {
    if l.is_null() || as_localized(l).refcount.fetch_sub(1, Ordering::Release) != 1 {
        return;
    }
    fence(Ordering::Acquire);
    // SAFETY: the last reference; from Box::into_raw in `allocate`.
    drop(unsafe { Box::from_raw(l.cast::<Localized>()) });
}

/// How deeply localized strings nest in `l`, counting `l` itself. A string
/// with no localized arguments has depth 1.
pub(crate) fn depth_of(l: *mut HkLocalized) -> u32 {
    as_localized(l).depth
}

/// Gives the caller a string it can change, the same way `hk_error` does.
/// That is the caller's own string if it is uniquely held. Otherwise it is
/// a uniquely held copy, and the caller's reference is released.
///
/// # Safety
///
/// `l` must be an owned reference.
unsafe fn unique<'a>(l: *mut HkLocalized) -> &'a mut Localized {
    let s = as_localized(l);
    if s.refcount.load(Ordering::Acquire) == 1 {
        // SAFETY: the only reference, and it's ours.
        return unsafe { &mut *l.cast::<Localized>() };
    }
    // SAFETY: the string's parts are live.
    let fresh = allocate(unsafe {
        Localized {
            vtable: &LOCALIZED_VTBL,
            refcount: AtomicU32::new(1),
            depth: s.depth,
            bundle: duplicate(s.bundle),
            key: duplicate(s.key),
            default: duplicate(s.default),
            arguments: s.arguments.duplicate(),
        }
    });
    // SAFETY: the caller's reference, consumed here.
    unsafe { release_localized(l) };
    // SAFETY: just allocated; the only reference.
    unsafe { &mut *fresh.cast::<Localized>() }
}

fn new(bundle: HkString, key: HkString, default: HkString) -> *mut HkLocalized {
    allocate(Localized {
        vtable: &LOCALIZED_VTBL,
        refcount: AtomicU32::new(1),
        depth: 1,
        bundle,
        key,
        default,
        arguments: Bag::default(),
    })
}

/// Returns `l` if it is a keyed string, and aborts if it is verbatim.
fn keyed(l: &Localized) -> &Localized {
    if l.bundle.is_null() {
        std::process::abort();
    }
    l
}

/// Whether `text` starts with a URI scheme (RFC 3986: a letter, then
/// letters, digits, `+`, `-` or `.`, then `:`).
fn is_uri(text: &[u8]) -> bool {
    let Some(colon) = text.iter().position(|&b| b == b':') else {
        return false;
    };
    let scheme = &text[..colon];
    scheme.first().is_some_and(u8::is_ascii_alphabetic)
        && scheme
            .iter()
            .all(|&b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'-' | b'.'))
}

/// Replaces a keyed string's bundle URI. The runtime does this when a
/// string leaves the process, to turn a process-relative URI into a `file:`
/// one. It isn't exported, because code names the bundle when it creates
/// the string.
///
/// Consumes `l`, like [`capi::hk_localized_with_default`]. A verbatim string
/// aborts, and so does a `bundle` that isn't a URI.
///
/// # Safety
///
/// `l` must be an owned reference, and `bundle` must be live.
#[allow(dead_code)] // until IPC exists
pub(crate) unsafe fn with_bundle(l: *mut HkLocalized, bundle: HkString) -> *mut HkLocalized {
    keyed(as_localized(l));
    // SAFETY: guaranteed by the caller.
    let bundle = unsafe {
        if !is_uri(crate::value::bytes(bundle)) {
            std::process::abort();
        }
        duplicate(bundle)
    };
    // SAFETY: guaranteed by the caller.
    let s = unsafe { unique(l) };
    let old = core::mem::replace(&mut s.bundle, bundle);
    // SAFETY: the string owned it.
    unsafe { release_string(old) };
    ptr::from_mut(s).cast::<HkLocalized>()
}

// --- The object face (toll-free bridging) ----------------------------------

static CLASS_NAME: LazyLock<usize> =
    LazyLock::new(|| crate::bridge::make_class_name(LOCALIZED_CLASS_NAME));

/// Every localized string's vtable. `IObject`'s slots come first, then
/// `[noerror]` wrappers around the readers, which return owned results.
static LOCALIZED_VTBL: LocalizedVtbl = LocalizedVtbl {
    base: IObjectVtbl {
        query: object_query,
        retain: object_retain,
        release: object_release,
        type_ids: object_type_ids,
        class_name: object_class_name,
    },
    is_verbatim: method_is_verbatim,
    bundle: method_bundle,
    key: method_key,
    default: method_default,
    argument: method_argument,
    argument_count: method_argument_count,
    argument_at: method_argument_at,
};

unsafe extern "C" fn object_query(
    this: *mut IObject,
    id: *const TypeId,
    out: *mut *mut c_void,
) -> bool {
    let l = this.cast::<HkLocalized>();
    as_localized(l);
    // SAFETY: the slot's contract.
    unsafe {
        crate::bridge::query(this, id, &LOCALIZED_INTERFACE_ID, out, || {
            retain_localized(l)
        })
    }
}

unsafe extern "C" fn object_retain(this: *mut IObject) -> u32 {
    let l = this.cast::<HkLocalized>();
    retain_localized(l);
    as_localized(l).refcount.load(Ordering::Relaxed)
}

unsafe extern "C" fn object_release(this: *mut IObject) -> u32 {
    let l = this.cast::<HkLocalized>();
    // For debugging only, so a racy read is fine.
    let before = as_localized(l).refcount.load(Ordering::Relaxed);
    // SAFETY: the slot's contract: an owned reference.
    unsafe { release_localized(l) };
    before.saturating_sub(1)
}

unsafe extern "C" fn object_type_ids(_: *mut IObject, count: *mut u32) -> *mut TypeId {
    // SAFETY: the slot's contract.
    unsafe { crate::bridge::type_ids(LOCALIZED_INTERFACE_ID, count) }
}

unsafe extern "C" fn object_class_name(_: *mut IObject) -> HkString {
    crate::bridge::class_name(&CLASS_NAME)
}

// The methods. The ABI guarantees that `this` is live and the
// out-parameters are writable. Results are owned.

unsafe extern "C" fn method_is_verbatim(this: *mut HkLocalized, out: *mut bool) -> Status {
    // SAFETY: as above.
    unsafe { out.write(capi::hk_localized_is_verbatim(this)) };
    status::OK
}

unsafe extern "C" fn method_bundle(this: *mut HkLocalized, out: *mut HkString) -> Status {
    // SAFETY: as above.
    unsafe { out.write(duplicate(as_localized(this).bundle)) };
    status::OK
}

unsafe extern "C" fn method_key(this: *mut HkLocalized, out: *mut HkString) -> Status {
    // SAFETY: as above.
    unsafe { out.write(duplicate(as_localized(this).key)) };
    status::OK
}

unsafe extern "C" fn method_default(this: *mut HkLocalized, out: *mut HkString) -> Status {
    // SAFETY: as above.
    unsafe { out.write(duplicate(as_localized(this).default)) };
    status::OK
}

unsafe extern "C" fn method_argument(
    this: *mut HkLocalized,
    key: HkString,
    out: *mut Value,
) -> Status {
    // SAFETY: as above; `key` is live.
    unsafe {
        let found = as_localized(this).arguments.get(key).unwrap_or(Value::NONE);
        out.write(crate::value::copy(found));
    }
    status::OK
}

unsafe extern "C" fn method_argument_count(this: *mut HkLocalized, out: *mut u32) -> Status {
    // SAFETY: as above.
    unsafe { out.write(as_localized(this).arguments.len()) };
    status::OK
}

unsafe extern "C" fn method_argument_at(
    this: *mut HkLocalized,
    index: u32,
    key: *mut HkString,
    value: *mut Value,
) -> Status {
    let arguments = &as_localized(this).arguments;
    if index >= arguments.len() {
        return status::INVALID_DATA;
    }
    let (k, v) = arguments.at(index);
    // SAFETY: as above.
    unsafe {
        key.write(duplicate(k));
        value.write(crate::value::copy(v));
    }
    status::OK
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::abi::localized::LOCALIZED_MAX_DEPTH;
    use crate::abi::value::{ValueData, kind};
    use crate::string::hk_string_create_unchecked;
    use crate::value::bytes;

    pub(crate) fn string(text: &str) -> HkString {
        // SAFETY: valid UTF-8, readable.
        unsafe { hk_string_create_unchecked(text.as_ptr(), text.len() as u32) }
    }

    pub(crate) fn text_of<'a>(s: HkString) -> &'a str {
        // SAFETY: test strings are live and UTF-8.
        core::str::from_utf8(unsafe { bytes(s) }).unwrap()
    }

    fn refcount(l: *mut HkLocalized) -> u32 {
        as_localized(l).refcount.load(Ordering::SeqCst)
    }

    fn localized_value(l: *mut HkLocalized) -> Value {
        Value {
            kind: kind::LOCALIZED,
            data: ValueData { localized: l },
        }
    }

    #[test]
    fn keyed_and_verbatim() {
        // SAFETY: live throughout.
        unsafe {
            let mut k = capi::hk_localized_create(
                string("hikari-bundle:id/com.example.app"),
                string("save.failed"),
            );
            k = capi::hk_localized_with_default(k, string("Couldn't save {name}."));
            assert!(!capi::hk_localized_is_verbatim(k));
            assert_eq!(
                text_of(capi::hk_localized_bundle(k)),
                "hikari-bundle:id/com.example.app"
            );
            assert_eq!(text_of(capi::hk_localized_key(k)), "save.failed");
            assert_eq!(
                text_of(capi::hk_localized_default(k)),
                "Couldn't save {name}."
            );

            let v = capi::hk_localized_verbatim(string("report {final}.txt"));
            assert!(capi::hk_localized_is_verbatim(v));
            assert!(capi::hk_localized_bundle(v).is_null());
            assert!(capi::hk_localized_key(v).is_null());
            assert_eq!(text_of(capi::hk_localized_default(v)), "report {final}.txt");
            capi::hk_localized_release(k);
            capi::hk_localized_release(v);
        }
    }

    #[test]
    fn bundles_are_named_by_uri() {
        for ok in [
            "hikari-bundle:main",
            "hikari-bundle:namespace/Acme.Charts",
            "hikari-bundle:id/com.acme.charts",
            "file:///home/me/Downloads/Foo.app",
            "x-later+form.v2:anything",
        ] {
            assert!(is_uri(ok.as_bytes()), "{ok}");
        }
        for bad in [
            "",
            "main",
            ":main",
            "1x:main",
            "hikari bundle:main",
            "com.acme.charts",
        ] {
            assert!(!is_uri(bad.as_bytes()), "{bad}");
        }
        // SAFETY: live throughout.
        unsafe {
            let ns = capi::hk_localized_create(
                string("hikari-bundle:namespace/Acme.Charts"),
                string("axis"),
            );
            // Copies keep it.
            let other = capi::hk_localized_retain(ns);
            let copy = capi::hk_localized_with_default(ns, string("Axis"));
            assert_ne!(copy, other);
            assert_eq!(
                text_of(capi::hk_localized_bundle(copy)),
                "hikari-bundle:namespace/Acme.Charts"
            );
            capi::hk_localized_release(other);
            capi::hk_localized_release(copy);
        }
    }

    #[test]
    fn arguments_nest_and_copy_on_write() {
        // SAFETY: live throughout.
        unsafe {
            let untitled =
                capi::hk_localized_create(string("hikari-bundle:main"), string("untitled"));
            let mut s =
                capi::hk_localized_create(string("hikari-bundle:main"), string("open.failed"));
            s = capi::hk_localized_with_argument(s, string("document"), &localized_value(untitled));
            s = capi::hk_localized_with_argument(
                s,
                string("count"),
                &Value {
                    kind: kind::U64,
                    data: ValueData { u64: 3 },
                },
            );
            assert_eq!(refcount(untitled), 2);
            assert_eq!(depth_of(s), 2);
            assert_eq!(capi::hk_localized_argument_count(s), 2);
            let mut out = Value::NONE;
            assert!(capi::hk_localized_argument(s, string("document"), &mut out));
            assert_eq!(out.data.localized, untitled);
            assert!(!capi::hk_localized_argument(s, string("missing"), &mut out));
            assert_eq!(out.kind, kind::NONE);

            // Shared: changing copies; the other holder sees nothing.
            let other = capi::hk_localized_retain(s);
            let changed = capi::hk_localized_with_argument(s, string("count"), ptr::null());
            assert_ne!(changed, s);
            assert_eq!(capi::hk_localized_argument_count(other), 2);
            assert_eq!(capi::hk_localized_argument_count(changed), 1);
            assert_eq!(refcount(untitled), 3);
            capi::hk_localized_release(other);
            capi::hk_localized_release(changed);
            assert_eq!(refcount(untitled), 1);
            capi::hk_localized_release(untitled);
        }
    }

    #[test]
    fn a_string_cannot_become_its_own_argument() {
        // SAFETY: live throughout.
        unsafe {
            let s = capi::hk_localized_create(string("hikari-bundle:main"), string("loop"));
            let t = capi::hk_localized_with_argument(s, string("self"), &localized_value(s));
            assert_ne!(t, s);
            assert_eq!(capi::hk_localized_argument_count(s), 0);
            let mut out = Value::NONE;
            assert!(capi::hk_localized_argument(t, string("self"), &mut out));
            assert_eq!(out.data.localized, s);
            capi::hk_localized_release(t);
        }
    }

    #[test]
    fn nesting_up_to_the_limit() {
        // SAFETY: live throughout.
        unsafe {
            let mut inner = capi::hk_localized_create(string("hikari-bundle:main"), string("leaf"));
            for _ in 1..LOCALIZED_MAX_DEPTH {
                let outer = capi::hk_localized_create(string("hikari-bundle:main"), string("wrap"));
                let outer =
                    capi::hk_localized_with_argument(outer, string("x"), &localized_value(inner));
                capi::hk_localized_release(inner);
                inner = outer;
            }
            assert_eq!(depth_of(inner), LOCALIZED_MAX_DEPTH);
            capi::hk_localized_release(inner);
        }
    }

    #[test]
    fn leaving_the_process_rewrites_the_bundle() {
        // SAFETY: live throughout.
        unsafe {
            let s = capi::hk_localized_create(
                string("hikari-bundle:namespace/Acme.Charts"),
                string("axis"),
            );
            // Shared, as a string being sent usually is: rewriting copies.
            let held = capi::hk_localized_retain(s);
            let sent = with_bundle(
                s,
                string(
                    "file:///Applications/Example.app/Contents/Frameworks/Acme.Charts.framework",
                ),
            );
            assert_ne!(sent, held);
            assert_eq!(
                text_of(capi::hk_localized_bundle(sent)),
                "file:///Applications/Example.app/Contents/Frameworks/Acme.Charts.framework"
            );
            assert_eq!(
                text_of(capi::hk_localized_bundle(held)),
                "hikari-bundle:namespace/Acme.Charts"
            );
            assert_eq!(text_of(capi::hk_localized_key(sent)), "axis");
            capi::hk_localized_release(sent);
            capi::hk_localized_release(held);
        }
    }

    #[test]
    fn a_localized_string_is_an_object() {
        // SAFETY: live throughout; owned results released.
        unsafe {
            let doc = capi::hk_localized_verbatim(string("Report"));
            let mut s = capi::hk_localized_create(string("hikari-bundle:main"), string("open"));
            s = capi::hk_localized_with_argument(s, string("doc"), &localized_value(doc));
            let o = s.cast::<IObject>();
            let v = &**s.cast::<*const LocalizedVtbl>();
            let mut out = core::ptr::null_mut();
            assert!((v.base.query)(o, &LOCALIZED_INTERFACE_ID, &mut out));
            assert_eq!(out, o.cast());
            assert_eq!((v.base.release)(o), 1);
            assert!(!(v.base.query)(
                o,
                &crate::abi::error::ERROR_INTERFACE_ID,
                &mut out
            ));
            let class = (v.base.class_name)(o);
            assert_eq!(text_of(class), LOCALIZED_CLASS_NAME);
            crate::string::release(class);

            let mut verbatim = true;
            (v.is_verbatim)(s, &mut verbatim);
            assert!(!verbatim);
            let mut key = core::ptr::null();
            (v.key)(s, &mut key);
            assert_eq!(text_of(key), "open");
            crate::string::release(key);
            let mut value = Value::NONE;
            (v.argument)(s, string("doc"), &mut value);
            assert_eq!(value.data.localized, doc);
            assert_eq!(refcount(doc), 3);
            crate::value::capi::hk_value_release(&mut value);
            assert_eq!(refcount(doc), 2);
            assert_eq!(
                (v.argument_at)(s, 1, &mut key, &mut value),
                status::INVALID_DATA
            );

            (v.base.release)(o);
            assert_eq!(refcount(doc), 1);
            capi::hk_localized_release(doc);
        }
    }
}
