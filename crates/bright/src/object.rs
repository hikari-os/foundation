// SPDX-License-Identifier: MPL-2.0

//! Runtime-managed objects: classes that let the runtime implement
//! `IObject` for them.
//!
//! A class describes itself with a static [`ClassInfo`]. The first five
//! slots of each of its vtables are the `hk_object_*` functions below, and
//! each vtable is preceded by a [`VtablePrefix`] that names the class and
//! the vtable pointer's offset in the object. Instances come from
//! [`capi::hk_object_alloc`], which puts a [`Header`] in front of the object. The
//! header holds the reference count and the composition links.
//!
//! The runtime does the counting and decides an object's identity. The only
//! foreign code these functions run is the class's hooks: `deinit` when the
//! last reference goes, and the optional `query` fallback and `describe`.
//!
//! Objects can be composed. [`capi::hk_object_compose`] makes one managed object
//! the base of another, and `hk_error_compose` makes an error the base.
//! From then on the base has no count of its own. Its `IObject` slots act
//! on the outermost object, which also answers `query` for the base's
//! interfaces and destroys the base after its own `deinit`.
//!
//! Weak references, overrides and protected interfaces, runtime-built
//! vtables, zombies and `trace` aren't built yet. The design as a whole
//! isn't in the ABI specification yet and may change.

pub mod capi;

use core::ffi::c_void;
use core::ptr;
use core::sync::atomic::{AtomicU32, Ordering, fence};
use std::alloc::Layout;

use crate::abi::error::ERROR_INTERFACE_ID;
use crate::abi::{ClassInfo, HkError, HkString, IObject, InterfaceEntry, TypeId, VtablePrefix};

use crate::string::hk_string_create_unchecked;

/// Reference counts above this abort, as `Arc` does.
const MAX_REFCOUNT: u32 = i32::MAX as u32;

/// What the count is set to while an object's `deinit`s run. Retains and
/// releases during `deinit` move it up and back down from here, so a
/// temporary reference never takes it to zero again. That rules out a
/// second `deinit` and a double free. If the count is anywhere else when
/// the `deinit`s are done, a reference escaped or one too many was
/// released.
const DEINITIALIZING: u32 = 0xC000_0000;

/// What sits in front of every runtime-managed object. It can stay private
/// because the only thing that depends on it is its distance from the
/// object, and that is computed here.
struct Header {
    count: AtomicU32,
    /// The outermost object's identity once this object is composed into
    /// another, otherwise null. It is set only while the composition is
    /// being built, when the object is still uniquely held.
    outer: *mut IObject,
    /// Like `outer`, set only while the object is uniquely held.
    base: Base,
}

/// What an object composes. Bases are always made by the runtime, so
/// destroying and searching them never runs a class's code except its
/// hooks.
#[derive(Clone, Copy)]
pub(crate) enum Base {
    None,
    Managed(*mut c_void, *const ClassInfo),
    Error(*mut HkError),
}

/// The distance from the start of the block to the object.
fn header_span(align: usize) -> usize {
    size_of::<Header>().next_multiple_of(align.max(align_of::<Header>()))
}

/// The layout of the block an instance of `class` lives in: the header,
/// then the object. Aborts if the class's size and alignment don't make a
/// valid layout.
fn layout(class: &ClassInfo) -> Layout {
    let align = class.object_align.max(align_of::<Header>());
    match Layout::from_size_align(header_span(align) + class.object_size, align) {
        Ok(l) => l,
        Err(_) => std::process::abort(),
    }
}

/// The header in front of `object`.
///
/// # Safety
///
/// `object` must be a runtime-managed object of `class`.
unsafe fn header(object: *mut c_void, class: &ClassInfo) -> *mut Header {
    // SAFETY: the header is `header_span` in front, in the same block.
    unsafe {
        object
            .cast::<u8>()
            .sub(header_span(class.object_align))
            .cast()
    }
}

/// The class's interface table as a slice.
fn interfaces(class: &ClassInfo) -> &[InterfaceEntry] {
    // SAFETY: checked by `check_class` when the first instance was made.
    unsafe { core::slice::from_raw_parts(class.interfaces, class.interface_count as usize) }
}

/// The object's identity, which is the pointer to its first interface.
///
/// # Safety
///
/// `object` must be an object of `class`.
unsafe fn identity(object: *mut c_void, class: &ClassInfo) -> *mut IObject {
    // SAFETY: the first interface's offset is within the object.
    unsafe { object.cast::<u8>().add(interfaces(class)[0].offset).cast() }
}

/// Whether `object` is runtime-managed, which it is when its vtable's
/// `retain` slot is ours.
///
/// # Safety
///
/// `object` must be null or live.
pub(crate) unsafe fn is_managed(object: *mut IObject) -> bool {
    // SAFETY: a live object starts with its vtable pointer.
    !object.is_null()
        && unsafe {
            (*(*object).vtable).retain as usize
                == capi::hk_object_retain as unsafe extern "C" fn(*mut IObject) -> u32 as usize
        }
}

/// The object an interface pointer belongs to, and its class. Aborts unless
/// it's runtime-managed.
///
/// # Safety
///
/// `this` must be live.
unsafe fn locate(this: *mut IObject) -> (*mut c_void, &'static ClassInfo) {
    // SAFETY: guaranteed by the caller.
    if !unsafe { is_managed(this) } {
        std::process::abort();
    }
    // SAFETY: a managed object's vtable is preceded by its prefix, whose
    // class is static and whose offset leads back to the object.
    unsafe {
        let prefix = &*(*this).vtable.cast::<VtablePrefix>().sub(1);
        let object = this.cast::<u8>().sub(prefix.offset).cast::<c_void>();
        (object, &*prefix.class)
    }
}

/// The outermost object of the composition `this` belongs to, which is the
/// one that has the count and the identity. An object that isn't composed
/// is its own outermost object.
///
/// # Safety
///
/// `this` must be live and managed.
unsafe fn outermost(this: *mut IObject) -> (*mut c_void, &'static ClassInfo) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let (object, class) = locate(this);
        let outer = (*header(object, class)).outer;
        if outer.is_null() {
            (object, class)
        } else {
            locate(outer)
        }
    }
}

/// Destroys a composition. It marks the count as deinitializing, runs every
/// level's `deinit` from the outermost inwards, checks that no reference
/// escaped, then frees each block and the error base. Each step is a loop
/// rather than recursion.
///
/// # Safety
///
/// `object` must be an outermost object of `class` whose last reference
/// has just been released, and it must not be used again.
unsafe fn destroy(object: *mut c_void, class: &'static ClassInfo) {
    // SAFETY: guaranteed by the caller; the base chain is ours, and nothing
    // is freed until every `deinit` has run.
    unsafe {
        let count = &(*header(object, class)).count;
        count.store(DEINITIALIZING, Ordering::Relaxed);
        let (mut o, mut c) = (object, class);
        loop {
            (c.deinit)(o);
            match (*header(o, c)).base {
                Base::Managed(next, next_class) => (o, c) = (next, &*next_class),
                _ => break,
            }
        }
        let after = count.load(Ordering::Acquire);
        if after != DEINITIALIZING {
            return escaped(object, class, after);
        }
        let (mut o, mut c) = (object, class);
        loop {
            let h = header(o, c);
            let base = (*h).base;
            std::alloc::dealloc(h.cast(), layout(c));
            match base {
                Base::None => return,
                Base::Error(e) => return crate::error::destroy_composed(e),
                Base::Managed(next, next_class) => (o, c) = (next, &*next_class),
            }
        }
    }
}

/// Reports that a `deinit` kept a reference to its object, or released one
/// it didn't own. The report always goes to stderr. Debug builds then
/// abort, so the bug gets noticed. Release builds leak the composition
/// instead of freeing it, so whoever kept the pointer reads torn-down state
/// but never freed memory.
#[cold]
fn escaped(object: *mut c_void, class: &ClassInfo, count: u32) {
    // SAFETY: checked to be UTF-8 when the first instance was made.
    let name = unsafe {
        core::str::from_utf8_unchecked(core::slice::from_raw_parts(class.name, class.name_len))
    };
    let what = if count > DEINITIALIZING {
        format!(
            "was retained during its deinit and not released ({} reference(s) escaped)",
            count - DEINITIALIZING
        )
    } else {
        "was released during its deinit more times than it was retained".to_owned()
    };
    let then = if cfg!(debug_assertions) {
        "aborting"
    } else {
        "leaking it"
    };
    eprintln!("hkrt: an object of class {name} at {object:p} {what}; {then}");
    if cfg!(debug_assertions) {
        std::process::abort();
    }
}

/// A borrowed interface pointer for `id` from `object` or its bases, or
/// null. It looks in the class's own table first, then in its base, then
/// asks the class's `query` fallback.
///
/// # Safety
///
/// `object` must be a live object of `class`.
unsafe fn lookup(object: *mut c_void, class: &ClassInfo, id: &TypeId) -> *mut c_void {
    if let Some(entry) = interfaces(class).iter().find(|e| e.id == *id) {
        // SAFETY: the offset is within the object.
        return unsafe { object.cast::<u8>().add(entry.offset).cast() };
    }
    // SAFETY: guaranteed by the caller.
    let found = match unsafe { (*header(object, class)).base } {
        Base::None => ptr::null_mut(),
        Base::Error(e) if *id == ERROR_INTERFACE_ID => e.cast(),
        Base::Error(_) => ptr::null_mut(),
        // SAFETY: the base is live as long as the object.
        Base::Managed(o, c) => unsafe { lookup(o, &*c, id) },
    };
    if !found.is_null() {
        return found;
    }
    match class.query {
        // SAFETY: the hook's contract.
        Some(hook) => unsafe { hook(object, id) },
        None => ptr::null_mut(),
    }
}

/// The type IDs of `object` and its bases.
///
/// # Safety
///
/// `object` must be a live object of `class`.
unsafe fn collect_ids(object: *mut c_void, class: &ClassInfo, ids: &mut Vec<TypeId>) {
    for entry in interfaces(class) {
        if !ids.contains(&entry.id) {
            ids.push(entry.id);
        }
    }
    // SAFETY: guaranteed by the caller.
    match unsafe { (*header(object, class)).base } {
        Base::None => {}
        Base::Error(_) => {
            if !ids.contains(&ERROR_INTERFACE_ID) {
                ids.push(ERROR_INTERFACE_ID);
            }
        }
        // SAFETY: the base is live as long as the object.
        Base::Managed(o, c) => unsafe { collect_ids(o, &*c, ids) },
    }
}

/// Aborts unless `class` is a usable description.
fn check_class(class: &ClassInfo) {
    let ok = class.size as usize >= size_of::<ClassInfo>()
        && class.interface_count >= 1
        && !class.interfaces.is_null()
        && class.object_align.is_power_of_two()
        && class.trace.is_null()
        && !class.name.is_null()
        // SAFETY: the description's contract: `name` is readable.
        && core::str::from_utf8(unsafe { core::slice::from_raw_parts(class.name, class.name_len) })
            .is_ok()
        && interfaces(class).iter().all(|e| {
            e.offset % align_of::<*const c_void>() == 0
                && e.offset + size_of::<*const c_void>() <= class.object_size
        });
    if !ok {
        std::process::abort();
    }
}

/// Points every level of `object`'s base chain at `outer`.
///
/// # Safety
///
/// `object` must be a uniquely held object of `class`.
unsafe fn set_outer(object: *mut c_void, class: &ClassInfo, outer: *mut IObject) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        match (*header(object, class)).base {
            Base::None => {}
            Base::Error(e) => crate::error::set_outer(e, outer),
            Base::Managed(o, c) => {
                (*header(o, &*c)).outer = outer;
                set_outer(o, &*c, outer);
            }
        }
    }
}

/// Makes `base` the base of the managed object `outer`, and points the
/// whole base chain at `outer`. `outer` must be uniquely held (it is still
/// being constructed), not composed, and without a base. Anything else
/// aborts.
///
/// # Safety
///
/// `outer` must be live. `base` must be uniquely held, and is consumed.
pub(crate) unsafe fn attach(outer: *mut IObject, base: Base) {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let (object, class) = locate(outer);
        let h = header(object, class);
        if !(*h).outer.is_null()
            || !matches!((*h).base, Base::None)
            || (*h).count.load(Ordering::Acquire) != 1
        {
            std::process::abort();
        }
        (*h).base = base;
        set_outer(object, class, identity(object, class));
    }
}

/// Whether `this` is held by one reference and isn't composed into
/// anything.
///
/// # Safety
///
/// `this` must be live and managed.
pub(crate) unsafe fn is_unique(this: *mut IObject) -> bool {
    // SAFETY: guaranteed by the caller.
    unsafe {
        let (object, class) = locate(this);
        let h = header(object, class);
        (*h).outer.is_null() && (*h).count.load(Ordering::Acquire) == 1
    }
}

#[cfg(test)]
pub(crate) mod tests {
    //! A test class with two interfaces, its own state and every hook.

    use super::*;
    use crate::abi::{IObjectVtbl, Prefixed};
    use crate::localized::tests::text_of;
    use std::sync::Mutex;

    pub(crate) const FIRST: TypeId = TypeId { bytes: [1; 16] };
    pub(crate) const SECOND: TypeId = TypeId { bytes: [2; 16] };
    const TEAR_OFF: TypeId = TypeId { bytes: [3; 16] };

    pub(crate) const SLOTS: IObjectVtbl = IObjectVtbl {
        query: capi::hk_object_query,
        retain: capi::hk_object_retain,
        release: capi::hk_object_release,
        type_ids: capi::hk_object_type_ids,
        class_name: capi::hk_object_class_name,
    };

    #[repr(C)]
    struct Widget {
        first: *const IObjectVtbl,
        second: *const IObjectVtbl,
        log: *const Log,
        value: u64,
    }

    /// What a test's widgets record: each deinit, in order.
    #[derive(Default)]
    pub(crate) struct Log {
        pub(crate) deinits: Mutex<Vec<u64>>,
    }

    impl Log {
        pub(crate) fn deinits(&self) -> Vec<u64> {
            self.deinits.lock().unwrap().clone()
        }
    }

    /// Widgets with these values misbehave in `deinit`.
    const RETAINS_BRIEFLY: u64 = 900;
    const KEEPS_A_REFERENCE: u64 = 901;

    unsafe extern "C" fn deinit(object: *mut c_void) {
        // SAFETY: a Widget, whose log outlives it.
        let w = unsafe { &*object.cast::<Widget>() };
        // SAFETY: as above.
        unsafe { &*w.log }.deinits.lock().unwrap().push(w.value);
        // SAFETY: the widget is still live during its deinit.
        unsafe {
            match w.value {
                RETAINS_BRIEFLY => {
                    capi::hk_object_retain(object.cast());
                    capi::hk_object_release(object.cast());
                }
                KEEPS_A_REFERENCE => {
                    capi::hk_object_retain(object.cast());
                }
                _ => {}
            }
        }
    }

    unsafe extern "C" fn query(object: *mut c_void, id: *const TypeId) -> *mut c_void {
        // SAFETY: readable. The "tear-off" is the second interface (part of
        // the same object, so its slots act on it).
        if unsafe { *id } == TEAR_OFF {
            // SAFETY: a Widget.
            unsafe { ptr::addr_of_mut!((*object.cast::<Widget>()).second).cast() }
        } else {
            ptr::null_mut()
        }
    }

    unsafe extern "C" fn describe(object: *mut c_void) -> HkString {
        // SAFETY: a Widget.
        let text = format!("<Widget {}>", unsafe { (*object.cast::<Widget>()).value });
        // SAFETY: UTF-8.
        unsafe { hk_string_create_unchecked(text.as_ptr(), text.len() as u32) }
    }

    const NAME: &str = "Example.Widget";
    static INTERFACES: [InterfaceEntry; 2] = [
        InterfaceEntry {
            id: FIRST,
            offset: 0,
        },
        InterfaceEntry {
            id: SECOND,
            offset: 8,
        },
    ];
    static CLASS: ClassInfo = ClassInfo {
        size: size_of::<ClassInfo>() as u32,
        interface_count: 2,
        name: NAME.as_ptr(),
        name_len: NAME.len(),
        object_size: size_of::<Widget>(),
        object_align: align_of::<Widget>(),
        interfaces: INTERFACES.as_ptr(),
        deinit,
        query: Some(query),
        trace: ptr::null(),
        describe: Some(describe),
    };
    static FIRST_VTBL: Prefixed<IObjectVtbl> = Prefixed {
        prefix: VtablePrefix {
            class: &CLASS,
            offset: 0,
        },
        vtable: SLOTS,
    };
    static SECOND_VTBL: Prefixed<IObjectVtbl> = Prefixed {
        prefix: VtablePrefix {
            class: &CLASS,
            offset: 8,
        },
        vtable: SLOTS,
    };

    /// A new widget (count 1), as its identity.
    pub(crate) fn widget(log: &Log, value: u64) -> *mut IObject {
        // SAFETY: a valid class; the object is written before use.
        unsafe {
            let object = capi::hk_object_alloc(&CLASS).cast::<Widget>();
            object.write(Widget {
                first: &FIRST_VTBL.vtable,
                second: &SECOND_VTBL.vtable,
                log,
                value,
            });
            object.cast()
        }
    }

    /// `query` through the object's own slot; an owned reference or null.
    pub(crate) fn query_for(o: *mut IObject, id: TypeId) -> *mut c_void {
        let mut out = ptr::null_mut();
        // SAFETY: live.
        let found = unsafe { ((*(*o).vtable).query)(o, &id, &mut out) };
        assert_eq!(found, !out.is_null());
        out
    }

    /// The count of the composition `o` belongs to.
    pub(crate) fn count(o: *mut IObject) -> u32 {
        // SAFETY: live and managed.
        unsafe {
            let (object, class) = outermost(o);
            (*header(object, class)).count.load(Ordering::SeqCst)
        }
    }

    #[test]
    fn the_runtime_implements_iobject() {
        let log = Log::default();
        let w = widget(&log, 7);
        // SAFETY: live until the last release.
        unsafe {
            assert!(is_managed(w));
            // Identity: the first interface, from either interface.
            let second = query_for(w, SECOND).cast::<IObject>();
            assert_eq!(second, w.cast::<u8>().add(8).cast());
            assert_eq!(query_for(second, IObject::ID), w.cast());
            assert_eq!(query_for(w, FIRST), w.cast());
            assert_eq!(count(w), 4);
            // The fallback hook: answered and retained by the runtime.
            assert_eq!(query_for(w, TEAR_OFF), second.cast());
            assert!(query_for(w, TypeId { bytes: [9; 16] }).is_null());
            assert_eq!(count(w), 5);
            for _ in 0..4 {
                capi::hk_object_release(second);
            }
            assert_eq!(count(w), 1);

            // Unlisted: the fallback's interfaces.
            let mut n = 0;
            let ids = capi::hk_object_type_ids(second, &mut n);
            assert_eq!(
                core::slice::from_raw_parts(ids, n as usize),
                [FIRST, SECOND]
            );
            crate::hk_free(ids.cast());
            let name = capi::hk_object_class_name(second);
            assert_eq!(text_of(name), NAME);
            crate::string::release(name);
            let d = capi::hk_object_describe(w);
            assert_eq!(text_of(d), "<Widget 7>");
            crate::string::release(d);

            assert!(log.deinits().is_empty());
            assert_eq!(capi::hk_object_release(w), 0);
        }
        assert_eq!(log.deinits(), [7]);
    }

    #[test]
    fn objects_are_counted_across_threads() {
        let log = Log::default();
        let w = widget(&log, 1) as usize;
        std::thread::scope(|s| {
            for _ in 0..8 {
                s.spawn(|| {
                    for _ in 0..5_000 {
                        let o = w as *mut IObject;
                        // SAFETY: the test holds a reference throughout.
                        unsafe {
                            capi::hk_object_retain(o);
                            capi::hk_object_release(o);
                        }
                    }
                });
            }
        });
        // SAFETY: the last reference.
        unsafe { capi::hk_object_release(w as *mut IObject) };
        assert_eq!(log.deinits(), [1]);
    }

    #[test]
    fn managed_objects_compose_managed_objects() {
        let log = Log::default();
        let outer = widget(&log, 1);
        let inner = widget(&log, 2);
        let innermost = widget(&log, 3);
        // SAFETY: live until the last release.
        unsafe {
            // Built inside out; the links follow to the outermost.
            capi::hk_object_compose(inner, innermost);
            capi::hk_object_compose(outer, inner);
            // The bases forward to the outermost: identity, count, class.
            assert_eq!(query_for(innermost, IObject::ID), outer.cast());
            assert_eq!(count(inner), 2);
            capi::hk_object_retain(innermost);
            assert_eq!(count(outer), 3);
            let name = capi::hk_object_class_name(innermost);
            assert_eq!(text_of(name), NAME);
            crate::string::release(name);
            capi::hk_object_release(outer);
            capi::hk_object_release(outer);
            assert!(!is_unique(inner));
            assert!(is_unique(outer));
            // The last reference, through a base: outermost first.
            capi::hk_object_release(innermost);
        }
        assert_eq!(log.deinits(), [1, 2, 3]);
    }

    #[test]
    fn an_abandoned_object_runs_no_deinit() {
        let log = Log::default();
        let w = widget(&log, 1);
        // SAFETY: uniquely held, not used again.
        unsafe { capi::hk_object_abandon(&CLASS, w.cast()) };
        assert!(log.deinits().is_empty());
    }

    #[test]
    fn retaining_briefly_during_deinit_is_harmless() {
        let log = Log::default();
        let w = widget(&log, RETAINS_BRIEFLY);
        // SAFETY: the last reference.
        unsafe { capi::hk_object_release(w) };
        // Once: the brief reference's release didn't destroy it again.
        assert_eq!(log.deinits(), [RETAINS_BRIEFLY]);
    }

    /// Run only by the next test, in a child process: it aborts.
    #[test]
    #[ignore = "aborts; run by a_reference_escaping_deinit_aborts_in_debug_builds"]
    fn keeping_a_reference_in_deinit() {
        let log = Log::default();
        // SAFETY: the last reference.
        unsafe { capi::hk_object_release(widget(&log, KEEPS_A_REFERENCE)) };
    }

    #[test]
    #[cfg(debug_assertions)]
    fn a_reference_escaping_deinit_aborts_in_debug_builds() {
        let out = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "object::tests::keeping_a_reference_in_deinit",
                "--exact",
                "--ignored",
                "--test-threads=1",
                "--nocapture",
            ])
            .output()
            .unwrap();
        assert!(!out.status.success());
        let stderr = String::from_utf8_lossy(&out.stderr);
        assert!(
            stderr.contains(
                "hkrt: an object of class Example.Widget at 0x"
            ) && stderr.contains("was retained during its deinit and not released (1 reference(s) escaped); aborting"),
            "{stderr}"
        );
    }
}
