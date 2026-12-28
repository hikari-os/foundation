// SPDX-License-Identifier: MPL-2.0

//! `RecoverableError`: an error offering recovery actions.
//!
//! This is a runtime class that composes an error (`hk_error_compose`). It
//! has the error's data plus a list of recovery actions. Each action is a
//! name (a button title, localized or verbatim) and an action object. The
//! action object will be an `IErrorRecoveryAction` once that interface is
//! declared, and is a plain object until then. The class is runtime-managed
//! (`object.rs`), so its count and identity are the runtime's, and custom
//! classes may compose it in turn.
//!
//! Like an error, a recoverable error is changed only while uniquely held.
//! `capi::hk_recoverable_error_with_action` consumes a reference and returns the
//! one to use. If the recoverable error is shared or composed, that is a
//! standalone copy.
//!
//! The composed error points back at its recoverable error, so
//! `capi::hk_recoverable_error_from_error` never has to ask a custom outer
//! object.
//!
//! A recoverable error stays in its process. To cross a process boundary,
//! call `hk_error_portable` on its error, which sends the data only.
//!
//! None of this is settled yet, and it may change.

pub mod capi;

use core::ffi::c_void;
use core::ptr;

use crate::abi::recoverable::{
    HkRecoverableError, RECOVERABLE_ERROR_CLASS_NAME, RECOVERABLE_ERROR_INTERFACE_ID,
    RecoverableErrorVtbl,
};
use crate::abi::{
    ClassInfo, HkError, HkLocalized, IObject, IObjectVtbl, InterfaceEntry, Prefixed, Status,
    VtablePrefix, status,
};

use crate::error::capi::{hk_error_compose, hk_error_retain};
use crate::localized::{release_localized, retain_localized};
use crate::object::capi::{
    hk_object_class_name, hk_object_query, hk_object_release, hk_object_retain, hk_object_type_ids,
};
use crate::object::is_unique;

/// What an `*mut HkRecoverableError` points at.
#[repr(C)]
struct Recoverable {
    /// Always `VTBL.vtable`.
    vtable: *const RecoverableErrorVtbl,
    /// The composed error. It is part of this object, so it is borrowed.
    error: *mut HkError,
    /// Owned names (never null) and actions.
    actions: Vec<(*mut HkLocalized, *mut IObject)>,
}

unsafe extern "C" fn deinit(object: *mut c_void) {
    // SAFETY: a Recoverable, being destroyed (the error goes after, with the
    // runtime's base).
    unsafe {
        let r = &mut *object.cast::<Recoverable>();
        for (name, action) in core::mem::take(&mut r.actions) {
            release_localized(name);
            release_object(action);
        }
        ptr::drop_in_place(r);
    }
}

static INTERFACES: [InterfaceEntry; 1] = [InterfaceEntry {
    id: RECOVERABLE_ERROR_INTERFACE_ID,
    offset: 0,
}];

static CLASS: ClassInfo = ClassInfo {
    size: size_of::<ClassInfo>() as u32,
    interface_count: 1,
    name: RECOVERABLE_ERROR_CLASS_NAME.as_ptr(),
    name_len: RECOVERABLE_ERROR_CLASS_NAME.len(),
    object_size: size_of::<Recoverable>(),
    object_align: align_of::<Recoverable>(),
    interfaces: INTERFACES.as_ptr(),
    deinit,
    query: None,
    trace: ptr::null(),
    describe: None,
};

static VTBL: Prefixed<RecoverableErrorVtbl> = Prefixed {
    prefix: VtablePrefix {
        class: &CLASS,
        offset: 0,
    },
    vtable: RecoverableErrorVtbl {
        base: IObjectVtbl {
            query: hk_object_query,
            retain: hk_object_retain,
            release: hk_object_release,
            type_ids: hk_object_type_ids,
            class_name: hk_object_class_name,
        },
        error: method_error,
        action_count: method_action_count,
        action_name: method_action_name,
        action: method_action,
    },
};

/// The object behind a handle. Aborts if the handle is null or points at an
/// object whose vtable isn't the runtime's recoverable error vtable.
fn as_recoverable<'a>(r: *const HkRecoverableError) -> &'a Recoverable {
    if r.is_null() {
        std::process::abort();
    }
    // SAFETY: callers pass live objects, whose first field is a vtable
    // pointer; only ours may be read further.
    let me = unsafe { &*r.cast::<Recoverable>() };
    if !ptr::eq(me.vtable, &VTBL.vtable) {
        std::process::abort();
    }
    me
}

/// Adds a reference through the object's own `retain` slot.
///
/// # Safety
///
/// `object` must be live.
unsafe fn retain_object(object: *mut IObject) {
    // SAFETY: guaranteed by the caller.
    unsafe { ((*(*object).vtable).retain)(object) };
}

/// Drops a reference through the object's own `release` slot.
///
/// # Safety
///
/// `object` must be an owned reference, not used again.
unsafe fn release_object(object: *mut IObject) {
    // SAFETY: guaranteed by the caller.
    unsafe { ((*(*object).vtable).release)(object) };
}

/// Action `index`'s name and object, borrowed. An index past the end
/// aborts.
fn action_at(r: *const HkRecoverableError, index: u32) -> (*mut HkLocalized, *mut IObject) {
    match as_recoverable(r).actions.get(index as usize) {
        Some(&entry) => entry,
        None => std::process::abort(),
    }
}

// The interface's methods. `this` is live and the out-parameters are
// writable. Results are owned.

unsafe extern "C" fn method_error(this: *mut HkRecoverableError, out: *mut *mut HkError) -> Status {
    // SAFETY: as above.
    unsafe { out.write(hk_error_retain(as_recoverable(this).error)) };
    status::OK
}

unsafe extern "C" fn method_action_count(this: *mut HkRecoverableError, out: *mut u32) -> Status {
    // SAFETY: as above.
    unsafe { out.write(as_recoverable(this).actions.len() as u32) };
    status::OK
}

unsafe extern "C" fn method_action_name(
    this: *mut HkRecoverableError,
    index: u32,
    out: *mut *mut HkLocalized,
) -> Status {
    let Some(&(name, _)) = as_recoverable(this).actions.get(index as usize) else {
        return status::INVALID_DATA;
    };
    retain_localized(name);
    // SAFETY: as above.
    unsafe { out.write(name) };
    status::OK
}

unsafe extern "C" fn method_action(
    this: *mut HkRecoverableError,
    index: u32,
    out: *mut *mut IObject,
) -> Status {
    let Some(&(_, action)) = as_recoverable(this).actions.get(index as usize) else {
        return status::INVALID_DATA;
    };
    // SAFETY: as above; held by the error, so live.
    unsafe {
        retain_object(action);
        out.write(action);
    }
    status::OK
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::error::{ERROR_INTERFACE_ID, text};
    use crate::error::capi::{
        hk_error_code, hk_error_create, hk_error_portable, hk_error_release, hk_error_with_text,
    };
    use crate::localized::capi::{
        hk_localized_default, hk_localized_release, hk_localized_verbatim,
    };
    use crate::localized::tests::{string, text_of};
    use crate::object::tests::{FIRST, Log, SECOND, count, query_for, widget};

    /// An object's own `IObject` slots. The tests call these because an
    /// error's slots aren't the runtime's exported functions, which accept
    /// only managed objects.
    fn slots(o: *mut IObject) -> &'static IObjectVtbl {
        // SAFETY: live objects start with their vtable pointer.
        unsafe { &*(*o).vtable }
    }

    fn error(code: i32) -> *mut HkError {
        // SAFETY: live strings.
        unsafe {
            hk_error_with_text(
                hk_error_create(string("Example.Recoverable"), code, 0),
                text::MESSAGE,
                string("m"),
            )
        }
    }

    /// A recoverable error with one action, "Try Again" (a widget logging
    /// to `log`).
    fn with_retry(log: &Log, code: i32) -> (*mut HkRecoverableError, *mut IObject) {
        let action = widget(log, 100);
        // SAFETY: live; the caller's references released here.
        unsafe {
            let name = hk_localized_verbatim(string("Try Again"));
            let r = capi::hk_recoverable_error_with_action(
                capi::hk_recoverable_error_create(error(code)),
                name,
                action,
            );
            hk_localized_release(name);
            hk_object_release(action);
            (r, action)
        }
    }

    #[test]
    fn a_recoverable_error_holds_its_actions() {
        let log = Log::default();
        let (r, action) = with_retry(&log, 1);
        // SAFETY: live until released.
        unsafe {
            let e = capi::hk_recoverable_error_error(r);
            assert_eq!(hk_error_code(e), 1);
            assert_eq!(capi::hk_recoverable_error_from_error(e), r);
            assert_eq!(capi::hk_recoverable_error_action_count(r), 1);
            assert_eq!(
                text_of(hk_localized_default(
                    capi::hk_recoverable_error_action_name(r, 0)
                )),
                "Try Again"
            );
            assert_eq!(capi::hk_recoverable_error_action(r, 0), action);
            assert_eq!(count(action), 1);
            // A plain error belongs to no recoverable error.
            let plain = error(2);
            assert!(capi::hk_recoverable_error_from_error(plain).is_null());
            hk_error_release(plain);

            // One object: the error's identity is the recoverable error's.
            assert_eq!(query_for(e.cast(), IObject::ID), r.cast());
            assert_eq!(query_for(r.cast(), ERROR_INTERFACE_ID), e.cast());
            assert_eq!(
                query_for(e.cast(), RECOVERABLE_ERROR_INTERFACE_ID),
                r.cast()
            );
            assert_eq!(count(r.cast()), 4);
            for _ in 0..3 {
                capi::hk_recoverable_error_release(r);
            }
            let mut n = 0;
            let ids = (slots(e.cast()).type_ids)(e.cast(), &mut n);
            assert_eq!(
                core::slice::from_raw_parts(ids, n as usize),
                [RECOVERABLE_ERROR_INTERFACE_ID, ERROR_INTERFACE_ID]
            );
            crate::hk_free(ids.cast());
            let class = (slots(e.cast()).class_name)(e.cast());
            assert_eq!(text_of(class), RECOVERABLE_ERROR_CLASS_NAME);
            crate::string::release(class);

            // Leaving the process: data only.
            let p = hk_error_portable(e);
            assert_ne!(p, e);
            assert!(capi::hk_recoverable_error_from_error(p).is_null());
            hk_error_release(p);

            // The last reference, through the error: actions released.
            hk_error_release(e);
        }
        assert_eq!(log.deinits(), [100]);
    }

    #[test]
    fn adding_an_action_to_a_held_one_copies_it() {
        let log = Log::default();
        let (r, action) = with_retry(&log, 3);
        // SAFETY: live until released.
        unsafe {
            let other = capi::hk_recoverable_error_retain(r);
            let name = hk_localized_verbatim(string("Again"));
            let copy = capi::hk_recoverable_error_with_action(r, name, action);
            hk_localized_release(name);
            assert_ne!(copy, other);
            assert_eq!(capi::hk_recoverable_error_action_count(other), 1);
            assert_eq!(capi::hk_recoverable_error_action_count(copy), 2);
            assert_eq!(count(action), 3);
            assert_eq!(hk_error_code(capi::hk_recoverable_error_error(copy)), 3);
            assert_ne!(
                capi::hk_recoverable_error_error(copy),
                capi::hk_recoverable_error_error(other)
            );
            // Uniquely held now: in place.
            let name = hk_localized_verbatim(string("Once more"));
            let same = capi::hk_recoverable_error_with_action(copy, name, action);
            hk_localized_release(name);
            assert_eq!(same, copy);
            capi::hk_recoverable_error_release(same);
            capi::hk_recoverable_error_release(other);
        }
        assert_eq!(log.deinits(), [100]);
    }

    #[test]
    fn a_custom_class_composes_a_recoverable_error() {
        let log = Log::default();
        let actions = Log::default();
        let custom = widget(&log, 1);
        let (r, _) = with_retry(&actions, 4);
        // SAFETY: live until the custom object's last reference.
        unsafe {
            crate::object::capi::hk_object_compose(custom, r.cast());
            let e = capi::hk_recoverable_error_error(r);
            // Three levels, one object: the custom one.
            assert_eq!(query_for(custom, ERROR_INTERFACE_ID), e.cast());
            assert_eq!(query_for(custom, RECOVERABLE_ERROR_INTERFACE_ID), r.cast());
            assert_eq!(query_for(e.cast(), IObject::ID), custom.cast());
            assert_eq!(capi::hk_recoverable_error_from_error(e), r);
            assert_eq!(count(custom), 4);
            for _ in 0..3 {
                hk_error_release(e);
            }
            let mut n = 0;
            let ids = hk_object_type_ids(r.cast(), &mut n);
            assert_eq!(
                core::slice::from_raw_parts(ids, n as usize),
                [
                    FIRST,
                    SECOND,
                    RECOVERABLE_ERROR_INTERFACE_ID,
                    ERROR_INTERFACE_ID
                ]
            );
            crate::hk_free(ids.cast());

            // Composed, so adding an action copies it out, standalone.
            let again = widget(&actions, 200);
            let name = hk_localized_verbatim(string("Again"));
            let copy = capi::hk_recoverable_error_with_action(
                capi::hk_recoverable_error_retain(r),
                name,
                again,
            );
            hk_localized_release(name);
            hk_object_release(again);
            assert_eq!(query_for(copy.cast(), IObject::ID), copy.cast());
            assert_eq!(count(copy.cast()), 2);
            assert_eq!(count(custom), 1);
            capi::hk_recoverable_error_release(copy);
            capi::hk_recoverable_error_release(copy);
            assert_eq!(actions.deinits(), [200]);

            // The custom object's deinit, then the recoverable error's (its
            // actions), then the error.
            hk_object_release(custom);
        }
        assert_eq!(log.deinits(), [1]);
        assert_eq!(actions.deinits(), [200, 100]);
    }
}
