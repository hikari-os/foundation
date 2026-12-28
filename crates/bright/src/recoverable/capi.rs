// SPDX-License-Identifier: MPL-2.0

//! The C functions of [`super`] (`hkrt/recoverable.h`).

use super::*;

/// Creates a recoverable error that composes `error` and has no actions
/// yet. Returns an owned reference.
///
/// `error` is consumed. It is taken over as it is if it is plain and
/// uniquely held, and copied otherwise.
///
/// # Safety
///
/// `error` must be an owned reference.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_recoverable_error_create(
    error: *mut HkError,
) -> *mut HkRecoverableError {
    if error.is_null() {
        std::process::abort();
    }
    // SAFETY: a valid class; the object is written before anyone sees it.
    unsafe {
        let object = crate::object::capi::hk_object_alloc(&CLASS).cast::<Recoverable>();
        object.write(Recoverable {
            vtable: &VTBL.vtable,
            error: ptr::null_mut(),
            actions: Vec::new(),
        });
        let e = hk_error_compose(object.cast(), error);
        (*object).error = e;
        crate::error::set_container(e, object.cast());
        object.cast()
    }
}

/// Appends a recovery action. `name` and `action` are retained, and neither
/// may be null.
///
/// Consumes `r` and returns the recoverable error to use from now on. That
/// is `r` itself, changed in place, if the caller held the only reference
/// and it isn't composed. Otherwise it is a standalone copy.
///
/// # Safety
///
/// `r` must be an owned reference; `name` and `action` live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_recoverable_error_with_action(
    r: *mut HkRecoverableError,
    name: *mut HkLocalized,
    action: *mut IObject,
) -> *mut HkRecoverableError {
    let me = as_recoverable(r);
    if name.is_null() || action.is_null() {
        std::process::abort();
    }
    retain_localized(name);
    // SAFETY: guaranteed by the caller.
    unsafe { retain_object(action) };
    // SAFETY: guaranteed by the caller.
    let target = if unsafe { is_unique(r.cast()) } {
        r
    } else {
        // SAFETY: live; the copy holds its own references.
        unsafe {
            let copy = hk_recoverable_error_create(hk_error_retain(me.error));
            let actions = &mut (*copy.cast::<Recoverable>()).actions;
            for &(n, a) in &me.actions {
                retain_localized(n);
                retain_object(a);
                actions.push((n, a));
            }
            hk_object_release(r.cast());
            copy
        }
    };
    // SAFETY: uniquely held now.
    unsafe { (*target.cast::<Recoverable>()).actions.push((name, action)) };
    target
}

/// Adds a reference and returns `r`. Null returns null.
///
/// # Safety
///
/// `r` must be null or live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_recoverable_error_retain(
    r: *mut HkRecoverableError,
) -> *mut HkRecoverableError {
    if !r.is_null() {
        as_recoverable(r);
        // SAFETY: live and managed.
        unsafe { hk_object_retain(r.cast()) };
    }
    r
}

/// Drops a reference. Dropping the last one frees the recoverable error,
/// its error and its actions. A reference to a composed recoverable error
/// is a reference to its outer object. Null is ignored.
///
/// # Safety
///
/// `r` must be null or an owned reference, not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_recoverable_error_release(r: *mut HkRecoverableError) {
    if !r.is_null() {
        as_recoverable(r);
        // SAFETY: an owned reference.
        unsafe { hk_object_release(r.cast()) };
    }
}

/// The error `r` composes. It is borrowed, and valid as long as `r` is.
///
/// # Safety
///
/// `r` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_recoverable_error_error(r: *const HkRecoverableError) -> *mut HkError {
    as_recoverable(r).error
}

/// The recoverable error that `error` is composed into, or null if it
/// isn't composed into one. The result is borrowed, and valid as long as
/// `error` is. The runtime knows the answer itself, so this never calls
/// into anyone else's code.
///
/// # Safety
///
/// `error` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_recoverable_error_from_error(
    error: *const HkError,
) -> *mut HkRecoverableError {
    crate::error::container(error).cast()
}

/// The number of recovery actions.
///
/// # Safety
///
/// `r` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_recoverable_error_action_count(r: *const HkRecoverableError) -> u32 {
    as_recoverable(r).actions.len() as u32
}

/// Action `index`'s name, borrowed. An index past the end aborts.
///
/// # Safety
///
/// `r` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_recoverable_error_action_name(
    r: *const HkRecoverableError,
    index: u32,
) -> *mut HkLocalized {
    action_at(r, index).0
}

/// Action `index`, borrowed. An index past the end aborts.
///
/// # Safety
///
/// `r` must be live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_recoverable_error_action(
    r: *const HkRecoverableError,
    index: u32,
) -> *mut IObject {
    action_at(r, index).1
}
