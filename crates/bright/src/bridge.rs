// SPDX-License-Identifier: MPL-2.0

//! Toll-free bridging: libbright's reference types are also objects.
//!
//! An `hk_error*` or `hk_localized*` points at a structure whose first field
//! is a vtable pointer, so it can be used as an `IObject*` without any
//! conversion. It is one object with one reference count, and you can reach
//! it either through the C functions or through its interface. The
//! interface is `IObject`'s slots followed by `[noerror]` wrappers around
//! the C readers.
//!
//! Bridging only goes one way. The C functions accept only instances the
//! runtime made, which they check by the vtable pointer, so reading one
//! never runs anyone else's code.
//!
//! Like `hk_error` itself, this isn't settled yet and may change.

use core::ffi::c_void;
use core::ptr;
use std::sync::LazyLock;

use crate::abi::{HkString, IObject, TypeId};

use crate::string::{duplicate, hk_string_create_unchecked};

/// Makes a class name's heap string, to initialize a `LazyLock`. The string
/// is made once and kept for the life of the process, and [`class_name`]
/// hands out duplicates of it, because a string returned to a caller must
/// be an owned heap string. It's returned as an address so that the static
/// is `Sync`.
pub(crate) fn make_class_name(text: &str) -> usize {
    // SAFETY: a `str` is valid UTF-8, readable.
    unsafe { hk_string_create_unchecked(text.as_ptr(), text.len() as u32) as usize }
}

/// An owned handle to a class name made by [`make_class_name`].
pub(crate) fn class_name(name: &LazyLock<usize>) -> HkString {
    // SAFETY: kept alive for the life of the process.
    unsafe { duplicate(**name as HkString) }
}

/// Answers `query` for an object that implements only `interface` besides
/// `IObject`. For either of those IDs it calls `retain`, writes `this` to
/// `out` and returns true. For any other ID it writes null and returns
/// false.
///
/// # Safety
///
/// `id` must be readable and `out` writable.
pub(crate) unsafe fn query(
    this: *mut IObject,
    id: *const TypeId,
    interface: &TypeId,
    out: *mut *mut c_void,
    retain: impl FnOnce(),
) -> bool {
    // SAFETY: guaranteed by the caller.
    let id = unsafe { &*id };
    let found = *id == IObject::ID || id == interface;
    if found {
        retain();
    }
    // SAFETY: guaranteed by the caller.
    unsafe { out.write(if found { this.cast() } else { ptr::null_mut() }) };
    found
}

/// Answers `type_ids` with the one-element array `[interface]`, allocated
/// with `hk_alloc`.
///
/// # Safety
///
/// `count` must be writable.
pub(crate) unsafe fn type_ids(interface: TypeId, count: *mut u32) -> *mut TypeId {
    let ids = crate::hk_alloc(core::mem::size_of::<TypeId>()).cast::<TypeId>();
    // SAFETY: just allocated for one ID; `count` is writable.
    unsafe {
        ids.write(interface);
        count.write(1);
    }
    ids
}
