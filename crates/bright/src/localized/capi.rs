// SPDX-License-Identifier: MPL-2.0

//! The C functions of [`super`] (`hkrt/localized.h`).

use super::*;

/// Creates a keyed string. It stands for `key` in the string table of the
/// bundle that the URI `bundle` names (`hikari-bundle:main`,
/// `hikari-bundle:namespace/...`, `hikari-bundle:id/...` or `file:...`).
/// Returns an owned reference.
///
/// Both strings are copied. The only check on `bundle` is that it starts
/// with a URI scheme, because the registry is what knows the forms. A
/// `bundle` without a scheme aborts, and so does an empty `key`.
///
/// # Safety
///
/// `bundle` and `key` must be null or live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_localized_create(bundle: HkString, key: HkString) -> *mut HkLocalized {
    // SAFETY: guaranteed by the caller.
    unsafe {
        if !is_uri(crate::value::bytes(bundle)) {
            std::process::abort();
        }
        check_key(key);
        new(duplicate(bundle), duplicate(key), ptr::null())
    }
}

/// Creates a verbatim string, which is shown as it is and never treated as
/// a template. `text` is copied and may be empty. Returns an owned
/// reference.
///
/// # Safety
///
/// `text` must be null or live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_localized_verbatim(text: HkString) -> *mut HkLocalized {
    // SAFETY: guaranteed by the caller.
    new(ptr::null(), ptr::null(), unsafe { duplicate(text) })
}

/// Sets a keyed string's default, the development-language text that is
/// rendered when the bundle or key can't be resolved. It is a template like
/// the entries in the string table. `text` is copied, and null removes the
/// default. A verbatim string aborts.
///
/// Consumes `l` and returns the string to use from now on. That is `l`
/// itself, changed in place, if it was uniquely held, and a copy otherwise.
///
/// # Safety
///
/// `l` must be an owned reference; `text` null or live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_localized_with_default(
    l: *mut HkLocalized,
    text: HkString,
) -> *mut HkLocalized {
    keyed(as_localized(l));
    // SAFETY: guaranteed by the caller.
    let text = unsafe { duplicate(text) };
    // SAFETY: guaranteed by the caller.
    let s = unsafe { unique(l) };
    let old = core::mem::replace(&mut s.default, text);
    // SAFETY: the string owned it.
    unsafe { release_string(old) };
    ptr::from_mut(s).cast::<HkLocalized>()
}

/// Sets the argument `key` to `value`, replacing any value it had. A null
/// `value` removes the argument. `key` must not be empty. `value` is
/// borrowed: a string in it is copied and a localized string is retained.
///
/// A verbatim string aborts. So does a value that `hk_error_with_field`
/// would reject, and nesting deeper than `HK_LOCALIZED_MAX_DEPTH`.
///
/// Consumes `l` and returns the string to use from now on, like
/// [`hk_localized_with_default`].
///
/// # Safety
///
/// `l` must be an owned reference; `key` null or live; `value` null or
/// valid, its handle or localized string live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_localized_with_argument(
    l: *mut HkLocalized,
    key: HkString,
    value: *const Value,
) -> *mut HkLocalized {
    keyed(as_localized(l));
    // SAFETY: guaranteed by the caller. The value is owned, and so retained,
    // before the uniqueness check. That way a string given itself as an
    // argument is no longer unique, and is copied.
    let value = unsafe {
        check_key(key);
        (!value.is_null()).then(|| own(&*value))
    };
    // SAFETY: guaranteed by the caller.
    let s = unsafe { unique(l) };
    // SAFETY: checked above.
    unsafe { s.arguments.set(key, value) };
    s.depth = 1 + s.arguments.depth();
    ptr::from_mut(s).cast::<HkLocalized>()
}

/// Adds a reference and returns `l`. Null returns null.
///
/// # Safety
///
/// `l` must be null or live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_localized_retain(l: *mut HkLocalized) -> *mut HkLocalized {
    if !l.is_null() {
        retain_localized(l);
    }
    l
}

/// Drops a reference. Dropping the last one frees the string. Null is
/// ignored.
///
/// # Safety
///
/// `l` must be null or an owned reference, not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_localized_release(l: *mut HkLocalized) {
    // SAFETY: guaranteed by the caller.
    unsafe { release_localized(l) }
}

/// Whether the string is verbatim text rather than a key.
///
/// # Safety
///
/// `l` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_localized_is_verbatim(l: *const HkLocalized) -> bool {
    as_localized(l).bundle.is_null()
}

/// The bundle URI, or null when the string is verbatim. It is borrowed,
/// and valid until the string is released or changed.
///
/// # Safety
///
/// `l` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_localized_bundle(l: *const HkLocalized) -> HkString {
    as_localized(l).bundle
}

/// The key, borrowed, or null when the string is verbatim.
///
/// # Safety
///
/// `l` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_localized_key(l: *const HkLocalized) -> HkString {
    as_localized(l).key
}

/// The verbatim text, or a keyed string's default, which is null when it
/// has none. Borrowed.
///
/// # Safety
///
/// `l` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_localized_default(l: *const HkLocalized) -> HkString {
    as_localized(l).default
}

/// Looks up an argument. If it exists, writes its value, borrowed, and
/// returns true. Otherwise writes a `NONE` value and returns false.
///
/// # Safety
///
/// `l` must be live, `key` null or live, and `out` valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_localized_argument(
    l: *const HkLocalized,
    key: HkString,
    out: *mut Value,
) -> bool {
    // SAFETY: guaranteed by the caller.
    let found = unsafe { as_localized(l).arguments.get(key) };
    // SAFETY: guaranteed by the caller.
    unsafe { out.write(found.unwrap_or(Value::NONE)) };
    found.is_some()
}

/// The number of arguments.
///
/// # Safety
///
/// `l` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_localized_argument_count(l: *const HkLocalized) -> u32 {
    as_localized(l).arguments.len()
}

/// Reads argument `index`, counting in the order the arguments were first
/// set. Writes its key and value, both borrowed. Either pointer may be
/// null to skip that part. An index past the end aborts.
///
/// # Safety
///
/// `l` must be live, and `key` and `value` null or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_localized_argument_at(
    l: *const HkLocalized,
    index: u32,
    key: *mut HkString,
    value: *mut Value,
) {
    let (k, v) = as_localized(l).arguments.at(index);
    // SAFETY: guaranteed by the caller.
    unsafe {
        if !key.is_null() {
            key.write(k);
        }
        if !value.is_null() {
            value.write(v);
        }
    }
}
