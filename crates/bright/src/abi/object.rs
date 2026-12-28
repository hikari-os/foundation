// SPDX-License-Identifier: MPL-2.0

//! Object model ABI types.
//!
//! An object reference is a pointer to a structure whose first field is a
//! pointer to a vtable, and every vtable starts with [`IObjectVtbl`]. So any
//! interface pointer is also a valid `*mut IObject` for the first five slots.

use core::ffi::c_void;

use crate::abi::{HkString, TypeId};

/// The namespace UUID that type IDs are derived from with UUIDv5.
///
/// The final value hasn't been chosen yet. This one was generated randomly,
/// and changing it changes every type ID.
pub const TYPE_ID_NAMESPACE: TypeId = TypeId {
    bytes: [
        0x27, 0xec, 0xfc, 0xfc, 0x4f, 0x9a, 0x4d, 0xf5, 0xbd, 0x9b, 0x23, 0x15, 0xbe, 0xd5, 0x22,
        0xc1,
    ],
};

/// The base interface. Every interface pointer points at one of these, a
/// structure whose first field is its vtable pointer.
#[repr(C)]
pub struct IObject {
    pub vtable: *const IObjectVtbl,
}

impl IObject {
    /// The canonical signature that `IObject`'s type ID is derived from.
    /// Like every named type's, its name carries the ABI version of the
    /// library that declares it, here the foundation library's
    /// ([`FOUNDATION_ABI_VERSION`](crate::abi::type_id::FOUNDATION_ABI_VERSION)).
    ///
    /// The signature grammar isn't settled yet, so this may change.
    pub const SIGNATURE: &'static str = "interface Hikari.Foundation.IObject@1{}";

    /// UUIDv5(TYPE_ID_NAMESPACE, SIGNATURE), in RFC 4122 byte order,
    /// computed at compile time.
    pub const ID: TypeId = crate::abi::type_id::type_id_of(Self::SIGNATURE);
}

/// The five slots every vtable starts with. Unlike other methods they
/// don't return a status, and they cannot fail.
#[repr(C)]
pub struct IObjectVtbl {
    /// Looks up another interface on the same object. On success writes an
    /// owned reference to `*out` and returns `true`. Otherwise writes null
    /// and returns `false`. Querying for [`IObject::ID`] always succeeds and
    /// always returns the same pointer for the same object, which is the
    /// object's identity.
    pub query:
        unsafe extern "C" fn(this: *mut IObject, id: *const TypeId, out: *mut *mut c_void) -> bool,

    /// Adds a reference. The returned count is for debugging only.
    pub retain: unsafe extern "C" fn(this: *mut IObject) -> u32,

    /// Drops a reference, freeing the object when it was the last. The
    /// returned count is for debugging only.
    pub release: unsafe extern "C" fn(this: *mut IObject) -> u32,

    /// The type IDs of the interfaces the object implements, excluding
    /// `IObject`, as a newly allocated array the caller frees with `hk_free`.
    /// May return null when `*count` is 0.
    pub type_ids: unsafe extern "C" fn(this: *mut IObject, count: *mut u32) -> *mut TypeId,

    /// The fully-qualified class name as an owned string. It is empty
    /// (null) for objects that are not class instances.
    pub class_name: unsafe extern "C" fn(this: *mut IObject) -> HkString,
}

// --- Runtime-managed objects ------------------------------------------------
//
// A class may let the runtime implement `IObject` for it. Its vtables are
// then static data whose five `IObject` slots are the runtime's exported
// `hk_object_query`, `hk_object_retain`, `hk_object_release`,
// `hk_object_type_ids` and `hk_object_class_name`, and each vtable is
// preceded by a [`VtablePrefix`]. Its instances come from
// `hk_object_alloc`, which puts the runtime's header (the reference count)
// in front of the object. Consumers see an ordinary object.
//
// This isn't in the ABI specification yet and may change.

/// One interface of a runtime-managed class.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct InterfaceEntry {
    /// The interface's type ID. `query` answers only for the IDs that are
    /// listed, so list every base the interface extends as well, most
    /// derived first.
    pub id: TypeId,
    /// The offset of the interface's vtable pointer within the object.
    pub offset: usize,
}

/// A runtime-managed class. This is static data that every vtable prefix of
/// the class points at. Nothing has to be registered, because the runtime
/// finds it through the prefix.
#[repr(C)]
pub struct ClassInfo {
    /// `size_of::<ClassInfo>()`, so the description can grow.
    pub size: u32,
    /// The number of entries in `interfaces`, at least 1. The first entry's
    /// pointer is the object's identity.
    pub interface_count: u32,
    /// The class name, UTF-8, not terminated.
    pub name: *const u8,
    pub name_len: usize,
    /// The object's size and alignment (a power of two). The runtime's
    /// header comes in front of it.
    pub object_size: usize,
    pub object_align: usize,
    pub interfaces: *const InterfaceEntry,
    /// Required. Runs once, when the last reference goes, before the
    /// runtime destroys the base (if composed) and frees the storage.
    pub deinit: unsafe extern "C" fn(object: *mut c_void),
    /// Optional. Returns an interface pointer for an ID that isn't in
    /// `interfaces`, or null. This is for tear-offs and for generic
    /// interfaces known only at run time. The pointer is borrowed: the
    /// runtime does the retaining, so its `IObject` slots must forward to
    /// this object. `type_ids` doesn't list these interfaces.
    pub query: Option<unsafe extern "C" fn(object: *mut c_void, id: *const TypeId) -> *mut c_void>,
    /// Reserved for a cycle collector, which would use it to find the
    /// object's strong references. Must be null.
    pub trace: *const c_void,
    /// Optional. Returns an owned, developer-facing description of the
    /// object, for debuggers.
    pub describe: Option<unsafe extern "C" fn(object: *mut c_void) -> HkString>,
}

// SAFETY: static, immutable data.
unsafe impl Sync for ClassInfo {}

/// What sits immediately in front of every vtable of a runtime-managed
/// class, much like the offset-to-top in the Itanium C++ ABI. With it the
/// runtime gets from any interface pointer to the object and its class in
/// two loads.
#[repr(C)]
pub struct VtablePrefix {
    pub class: *const ClassInfo,
    /// The offset of this vtable's pointer within the object (its
    /// [`InterfaceEntry::offset`]).
    pub offset: usize,
}

// SAFETY: static, immutable data.
unsafe impl Sync for VtablePrefix {}

/// A vtable with its prefix in front. Objects point at `vtable`.
#[repr(C)]
pub struct Prefixed<V> {
    pub prefix: VtablePrefix,
    pub vtable: V,
}

const _: () = {
    assert!(core::mem::size_of::<TypeId>() == 16);
    assert!(core::mem::size_of::<IObject>() == core::mem::size_of::<*const c_void>());
    assert!(core::mem::size_of::<IObjectVtbl>() == 5 * core::mem::size_of::<*const c_void>());
    // The C header's layouts (`hkrt/object.h`; all targets are 64-bit).
    assert!(core::mem::size_of::<ClassInfo>() == 80);
    assert!(core::mem::size_of::<InterfaceEntry>() == 24);
    // No padding between a prefix and its vtable.
    assert!(
        core::mem::offset_of!(Prefixed<IObjectVtbl>, vtable)
            == core::mem::size_of::<VtablePrefix>()
    );
};
