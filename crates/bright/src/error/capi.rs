// SPDX-License-Identifier: MPL-2.0

//! The C functions of [`super`] (`hkrt/error.h`).

use super::*;

/// Creates an error. The result is the shared, immortal instance for
/// `domain`, `code` and the hint `flags`. This never fails, but an empty
/// domain aborts. The domain is borrowed, and copied when the instance is
/// first made.
///
/// # Safety
///
/// `domain` must be null or live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_create(domain: HkString, code: i32, flags: u32) -> *mut HkError {
    // SAFETY: guaranteed by the caller.
    let name = unsafe { bytes(domain) };
    if name.is_empty() {
        std::process::abort();
    }
    let key = (Box::<[u8]>::from(name), code, flags);
    let mut shared = SHARED.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(&error) = shared.get(&key) {
        return error as *mut HkError;
    }
    let error = allocate(Error {
        vtable: &ERROR_VTBL,
        refcount: AtomicU32::new(IMMORTAL),
        flags,
        code,
        // SAFETY: live (guaranteed by the caller).
        domain: unsafe { duplicate(domain) },
        texts: [Text::Absent; TEXTS],
        fields: Bag::default(),
        cause: ptr::null_mut(),
        outer: AtomicPtr::new(ptr::null_mut()),
        container: AtomicPtr::new(ptr::null_mut()),
    });
    shared.insert(key, error as usize);
    error.cast::<HkError>()
}

/// Sets one of the error's texts (`HK_ERROR_TEXT_*`) to literal text, which
/// is shown as it is. `text` is copied, and null removes the text. An
/// unknown kind aborts.
///
/// Consumes `error` and returns the error to use from now on. That is the
/// same error, changed in place, if the caller held the only reference, and
/// a copy otherwise.
///
/// # Safety
///
/// `error` must be an owned reference, and `text` null or live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_with_text(
    error: *mut HkError,
    kind: u32,
    text: HkString,
) -> *mut HkError {
    if kind > text::HELP {
        std::process::abort();
    }
    let text = if text.is_null() {
        Text::Absent
    } else {
        // SAFETY: live (guaranteed by the caller).
        Text::Literal(unsafe { duplicate(text) })
    };
    // SAFETY: guaranteed by the caller.
    unsafe { set_text(error, kind, text) }
}

/// Sets a user-facing text (the description, reason or suggestion) to a
/// localized string. `text` is retained, and null removes the text. The
/// other kinds abort, because the message is for developers and help is a
/// URI.
///
/// Consumes `error` and returns the error to use from now on, like
/// [`hk_error_with_text`].
///
/// # Safety
///
/// `error` must be an owned reference, and `text` null or live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_with_localized_text(
    error: *mut HkError,
    kind: u32,
    text: *mut HkLocalized,
) -> *mut HkError {
    if !matches!(kind, text::DESCRIPTION | text::REASON | text::SUGGESTION) {
        std::process::abort();
    }
    let text = if text.is_null() {
        Text::Absent
    } else {
        retain_localized(text);
        Text::Localized(text)
    };
    // SAFETY: guaranteed by the caller.
    unsafe { set_text(error, kind, text) }
}

/// Sets the field `key` to `value`, replacing any value it had. A null
/// `value` removes the field. `key` and `value` are borrowed: the key is
/// copied, a string in the value is copied, and a localized string in it
/// is retained.
///
/// An empty key aborts. So does an invalid value: one with an unknown or
/// `NONE` kind, an unnormalized duration or instant, a null localized
/// string, or a localized string nested too deeply.
///
/// Consumes `error` and returns the error to use from now on, like
/// [`hk_error_with_text`].
///
/// # Safety
///
/// `error` must be an owned reference, and `key` null or live. `value`
/// must be null or valid, with its handle or localized string live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_with_field(
    error: *mut HkError,
    key: HkString,
    value: *const Value,
) -> *mut HkError {
    // SAFETY: guaranteed by the caller.
    let value = unsafe {
        check_key(key);
        (!value.is_null()).then(|| own(&*value))
    };
    // SAFETY: guaranteed by the caller.
    let e = unsafe { unique(error) };
    // SAFETY: checked above.
    unsafe { e.fields.set(key, value) };
    ptr::from_mut(e).cast::<HkError>()
}

/// Sets the error's cause. `cause` is retained, and null removes the cause.
///
/// Consumes `error` and returns the error to use from now on, like
/// [`hk_error_with_text`].
///
/// # Safety
///
/// `error` must be an owned reference, and `cause` null or live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_with_cause(
    error: *mut HkError,
    cause: *mut HkError,
) -> *mut HkError {
    // The cause is retained first. If its chain contains `error`, or it is
    // `error`, then `error` is no longer unique and gets copied, so a cycle
    // can't form.
    if !cause.is_null() {
        retain_error(as_error(cause));
    }
    // SAFETY: guaranteed by the caller.
    let e = unsafe { unique(error) };
    let old = core::mem::replace(&mut e.cause, cause.cast::<Error>());
    // SAFETY: the error owned it.
    unsafe { release_error(old) };
    ptr::from_mut(e).cast::<HkError>()
}

/// Adds a reference and returns `error`. Null returns null.
///
/// # Safety
///
/// `error` must be null or live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_retain(error: *mut HkError) -> *mut HkError {
    if !error.is_null() {
        retain_error(as_error(error));
    }
    error
}

/// Drops a reference. Dropping the last one frees the error, and each of
/// its causes whose last reference that was. A reference to a composed
/// error is a reference to its outer object. Null is ignored.
///
/// # Safety
///
/// `error` must be null or an owned reference, not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_release(error: *mut HkError) {
    // SAFETY: guaranteed by the caller.
    unsafe { release_error(error.cast::<Error>()) }
}

/// The error's domain, which is never empty. It is borrowed, and valid
/// until the error is released or changed, so duplicate it to keep it.
///
/// # Safety
///
/// `error` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_domain(error: *const HkError) -> HkString {
    as_error(error).domain
}

/// The error's code within its domain.
///
/// # Safety
///
/// `error` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_code(error: *const HkError) -> i32 {
    as_error(error).code
}

/// The error's hint flags (`HK_ERROR_CANCELLED`, ...).
///
/// # Safety
///
/// `error` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_flags(error: *const HkError) -> u32 {
    as_error(error).flags
}

/// Whether the error is `code` in `domain`. Domains compare by value.
///
/// # Safety
///
/// `error` must be live; `domain` null or live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_is(error: *const HkError, domain: HkString, code: i32) -> bool {
    let e = as_error(error);
    // SAFETY: both strings are live.
    e.code == code && unsafe { bytes(e.domain) == bytes(domain) }
}

/// One of the error's texts (`HK_ERROR_TEXT_*`), if it is literal. The
/// result is borrowed, and valid until the error is released or changed.
/// It is null when the text is absent, when it is localized (see
/// [`hk_error_localized_text`]), or for a kind this runtime doesn't know.
///
/// # Safety
///
/// `error` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_text(error: *const HkError, kind: u32) -> HkString {
    match text_at(error, kind) {
        Text::Literal(s) => s,
        _ => ptr::null(),
    }
}

/// One of the error's texts, if it is localized, and null otherwise. The
/// result is borrowed.
///
/// # Safety
///
/// `error` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_localized_text(
    error: *const HkError,
    kind: u32,
) -> *mut HkLocalized {
    match text_at(error, kind) {
        Text::Localized(l) => l,
        _ => ptr::null_mut(),
    }
}

/// Looks up a field. If it exists, writes its value and returns true.
/// Otherwise writes a `NONE` value and returns false. The value is
/// borrowed, and valid until the error is released or changed.
///
/// # Safety
///
/// `error` must be live, `key` null or live, and `out` valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_field(
    error: *const HkError,
    key: HkString,
    out: *mut Value,
) -> bool {
    // SAFETY: guaranteed by the caller.
    let found = unsafe { as_error(error).fields.get(key) };
    // SAFETY: guaranteed by the caller.
    unsafe { out.write(found.unwrap_or(Value::NONE)) };
    found.is_some()
}

/// The number of fields.
///
/// # Safety
///
/// `error` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_field_count(error: *const HkError) -> u32 {
    as_error(error).fields.len()
}

/// Reads field `index`, counting in the order the fields were first set.
/// Writes its key and value, both borrowed. Either pointer may be null to
/// skip that part. An index past the end aborts.
///
/// # Safety
///
/// `error` must be live, and `key` and `value` null or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_field_at(
    error: *const HkError,
    index: u32,
    key: *mut HkString,
    value: *mut Value,
) {
    let (k, v) = as_error(error).fields.at(index);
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

/// The error's cause, borrowed, or null at the end of the chain.
///
/// # Safety
///
/// `error` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_cause(error: *const HkError) -> *mut HkError {
    as_error(error).cause.cast::<HkError>()
}

/// The error in a form that can leave the process. That is its data,
/// without the outer objects of the error or of its causes, so every
/// composed error in the chain is replaced by a plain copy.
///
/// Returns an owned reference. When nothing in the chain is composed, it
/// is the same error, retained. The part of the chain past the innermost
/// composed error is shared with the original, not copied.
///
/// # Safety
///
/// `error` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_portable(error: *mut HkError) -> *mut HkError {
    // The chain, outermost first.
    let mut chain = Vec::new();
    let mut at = error.cast::<Error>();
    while !at.is_null() {
        chain.push(at);
        at = as_error(at.cast::<HkError>()).cause;
    }
    let Some(innermost) = chain
        .iter()
        .rposition(|&e| !as_error(e.cast::<HkError>()).outer().is_null())
    else {
        retain_error(as_error(error));
        return error;
    };
    // Past the innermost composed error, the chain is reused as it is.
    let mut tail = chain.get(innermost + 1).copied().unwrap_or(ptr::null_mut());
    if !tail.is_null() {
        retain_error(as_error(tail.cast::<HkError>()));
    }
    // From there outward, each error is copied onto the portable rest.
    for &original in chain[..=innermost].iter().rev() {
        let mut copy = copy(as_error(original.cast::<HkError>()));
        // SAFETY: `copy` retained the original cause; it takes the portable
        // one (an owned reference) instead.
        unsafe { release_error(copy.cause) };
        copy.cause = tail;
        tail = allocate(copy);
    }
    tail.cast::<HkError>()
}

/// Composes an error into `outer`, so that the error becomes part of that
/// object. The error has `template`'s data.
///
/// `outer` must be a runtime-managed object that is still being
/// constructed: uniquely held, not composed and without a base. Aborts if
/// it doesn't qualify. `template` is consumed. It is taken over as it is if
/// it is plain and uniquely held, and copied otherwise.
///
/// Returns the composed error, borrowed. It is valid as long as `outer`
/// is, and it is what `outer` answers `query` with for the error
/// interface.
///
/// # Safety
///
/// `outer` must be live, and `template` an owned reference.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_error_compose(
    outer: *mut IObject,
    template: *mut HkError,
) -> *mut HkError {
    // SAFETY: guaranteed by the caller.
    unsafe {
        if !crate::object::is_managed(outer) {
            std::process::abort();
        }
        let e = unique(template);
        let error = ptr::from_mut(e).cast::<HkError>();
        crate::object::attach(outer, crate::object::Base::Error(error));
        error
    }
}
