// SPDX-License-Identifier: MPL-2.0

//! The C functions of [`super`] (`hkrt/object.h`).

use super::*;

/// Allocates an instance of `class`. The result is zeroed storage for the
/// object, with the runtime's header in front and a count of 1. The caller
/// writes the object, vtable pointers first, before anyone else sees it.
/// An invalid description aborts.
///
/// # Safety
///
/// `class` must point at a description that lives as long as the process,
/// and the vtables of its interfaces must be prefixed with it.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_object_alloc(class: *const ClassInfo) -> *mut c_void {
    if class.is_null() {
        std::process::abort();
    }
    // SAFETY: guaranteed by the caller.
    let class = unsafe { &*class };
    check_class(class);
    let layout = layout(class);
    // SAFETY: never zero-sized (the header).
    let block = unsafe { std::alloc::alloc_zeroed(layout) };
    if block.is_null() {
        std::alloc::handle_alloc_error(layout);
    }
    // SAFETY: the block holds the header, then the object.
    unsafe {
        block.cast::<Header>().write(Header {
            count: AtomicU32::new(1),
            outer: ptr::null_mut(),
            base: Base::None,
        });
        block.add(header_span(class.object_align)).cast()
    }
}

/// Frees an instance whose construction failed, without running its
/// `deinit`. If it already has a base, the base is destroyed. This is for
/// the generated code of a constructor that throws.
///
/// # Safety
///
/// `object` must come from `hk_object_alloc(class)`, be uniquely held and
/// not composed, and not be used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_object_abandon(class: *const ClassInfo, object: *mut c_void) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let class = &*class;
        let h = header(object, class);
        let base = (*h).base;
        std::alloc::dealloc(h.cast(), layout(class));
        match base {
            Base::None => {}
            Base::Error(e) => crate::error::destroy_composed(e),
            Base::Managed(o, c) => destroy(o, &*c),
        }
    }
}

/// Composes two objects by making `base` the base of `outer`.
///
/// From then on `base` forwards its `IObject` slots to `outer`'s outermost
/// object. `outer` answers `query` for `base`'s interfaces, and destroys
/// `base` after its own `deinit`.
///
/// Both must be managed objects that are uniquely held and not composed
/// into anything, and `outer` must not have a base yet. Aborts if either
/// doesn't qualify. `base` is consumed.
///
/// # Safety
///
/// Both must be live. `base` must be an owned reference, and must not be
/// used again except through `outer`.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_object_compose(outer: *mut IObject, base: *mut IObject) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let (object, class) = locate(base);
        if !is_unique(base) || object == locate(outer).0 {
            std::process::abort();
        }
        attach(outer, Base::Managed(object, class));
    }
}

/// `IObject::query` for runtime-managed objects. For `IObject` it answers
/// with the object's identity. For anything else it looks in the class's
/// interfaces, then its base's, then asks the class's `query` fallback.
/// Whatever it finds, the reference it adds is to the outermost object.
///
/// # Safety
///
/// As the slot requires: `this` must be live and managed, `id` readable
/// and `out` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_object_query(
    this: *mut IObject,
    id: *const TypeId,
    out: *mut *mut c_void,
) -> bool {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let (object, class) = outermost(this);
        let id = &*id;
        let found = if *id == IObject::ID {
            identity(object, class).cast()
        } else {
            lookup(object, class, id)
        };
        if !found.is_null() {
            hk_object_retain(identity(object, class));
        }
        out.write(found);
        !found.is_null()
    }
}

/// `IObject::retain` for runtime-managed objects.
///
/// # Safety
///
/// `this` must be live and managed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_object_retain(this: *mut IObject) -> u32 {
    // SAFETY: guaranteed by the caller.
    let count = unsafe {
        let (object, class) = outermost(this);
        &(*header(object, class)).count
    };
    let before = count.fetch_add(1, Ordering::Relaxed);
    if before > MAX_REFCOUNT && !(DEINITIALIZING..u32::MAX).contains(&before) {
        std::process::abort();
    }
    before + 1
}

/// `IObject::release` for runtime-managed objects. Releasing the last
/// reference runs `deinit`, destroys the base and frees the object.
/// Retaining and releasing the object during `deinit` is fine, but keeping
/// a reference isn't (see [`escaped`]).
///
/// # Safety
///
/// `this` must be an owned reference to a managed object.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_object_release(this: *mut IObject) -> u32 {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let (object, class) = outermost(this);
        let before = (*header(object, class))
            .count
            .fetch_sub(1, Ordering::Release);
        match before {
            // Over-released: the object may already be gone.
            0 => std::process::abort(),
            1 => {
                fence(Ordering::Acquire);
                destroy(object, class);
            }
            _ => {}
        }
        before - 1
    }
}

/// `IObject::type_ids` for runtime-managed objects. It lists the class's
/// interfaces, then its bases', in an array allocated with `hk_alloc`.
///
/// # Safety
///
/// `this` must be live and managed, and `count` writable.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_object_type_ids(this: *mut IObject, count: *mut u32) -> *mut TypeId {
    let mut ids = Vec::new();
    // SAFETY: guaranteed by the caller.
    unsafe {
        let (object, class) = outermost(this);
        collect_ids(object, class, &mut ids);
        let out = crate::hk_alloc(ids.len() * size_of::<TypeId>()).cast::<TypeId>();
        ptr::copy_nonoverlapping(ids.as_ptr(), out, ids.len());
        count.write(ids.len() as u32);
        out
    }
}

/// `IObject::class_name` for runtime-managed objects. It returns the name
/// of the outermost class.
///
/// # Safety
///
/// `this` must be live and managed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_object_class_name(this: *mut IObject) -> HkString {
    // SAFETY: guaranteed by the caller; the name was checked to be UTF-8.
    unsafe {
        let (_, class) = outermost(this);
        hk_string_create_unchecked(class.name, class.name_len as u32)
    }
}

/// An owned, developer-facing description of a runtime-managed object. It
/// comes from the outermost class's `describe` hook, or is the class name
/// if the class has no hook.
///
/// # Safety
///
/// `this` must be live and managed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_object_describe(this: *mut IObject) -> HkString {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let (object, class) = outermost(this);
        match class.describe {
            Some(hook) => hook(object),
            None => hk_object_class_name(this),
        }
    }
}
