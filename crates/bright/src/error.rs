// SPDX-License-Identifier: MPL-2.0

//! `hk_error`, the runtime's error primitive.
//!
//! An error is a domain and a code, plus optional parts: hint flags, texts,
//! a bag of data fields and a cause. All of it is plain data, so a whole
//! error can cross a process boundary. Errors are atomically reference
//! counted, and only this module reads them, so reading an error never runs
//! anyone else's code and never fails. Every method's error parameter is an
//! `hk_error**`. The errors the runtime reports itself are in the domains
//! of `crate::abi::error::domain`.
//!
//! # Changing an error
//!
//! An error is changed only while it is uniquely held. The
//! `hk_error_with_*` functions consume a reference and return the error to
//! use. If the caller held the only reference, they change the error in
//! place. Otherwise they copy it, change the copy and release the original.
//! Nobody else can retain an error you hold the only reference to, so an
//! error that another thread can see is never changed. Cycles can't form
//! either: a chain that contains an error holds a reference to it, so the
//! error isn't unique, and is copied.
//!
//! `capi::hk_error_create` returns one shared, immortal instance for each
//! combination of domain, code and hints. Errors used for control flow
//! therefore allocate nothing after the first, and the first change to one
//! copies it.
//!
//! # What an error holds
//!
//! A text is either literal or localized (`hk_localized`), and only the
//! user-facing kinds can be localized. When a user-facing text is absent,
//! it is looked up by domain and code at the time the error is presented.
//! The Foundation library does that, so plain errors need no texts.
//!
//! Fields are plain data (`value.rs`), so they always cross a process
//! boundary. HIDL may declare the fields a code is expected to have, but
//! nothing here enforces that. Domains and field keys compare by value,
//! never by pointer.
//!
//! # Failure
//!
//! Nothing here fails. Contract violations abort, and so does allocation
//! failure, as everywhere in the runtime. Releasing walks the cause chain
//! in a loop, so no chain is too long to free.
//!
//! # Errors as objects
//!
//! An error is also an object (`bridge.rs`). Its first field is the vtable
//! of the error interface (`crate::abi::error::ErrorVtbl`), so an
//! `hk_error*` is an `IObject*`. The C functions accept only errors the
//! runtime made, which they check by that vtable pointer, and abort on
//! anything else.
//!
//! Only the runtime implements the error interface. A custom error class
//! composes an error instead (`capi::hk_error_compose`). A composed error belongs
//! to a runtime-managed outer object, which is either a custom class or a
//! `RecoverableError`. Its count and identity are the outer object's. It
//! always counts as shared, so changing it copies it out.
//! `capi::hk_error_portable` replaces composed errors with plain copies.
//!
//! This design is newer than the ABI specification. It isn't settled yet
//! and may change.

pub mod capi;

use core::ptr;
use core::sync::atomic::{AtomicPtr, AtomicU32, Ordering, fence};
use std::collections::HashMap;
use std::sync::{LazyLock, Mutex};

use core::ffi::c_void;

use crate::abi::error::{ERROR_CLASS_NAME, ERROR_INTERFACE_ID, ErrorVtbl, text};
use crate::abi::{
    HkError, HkLocalized, HkString, IObject, IObjectVtbl, Status, TypeId, Value, status,
};

use crate::localized::{release_localized, retain_localized};
use crate::string::{duplicate, release as release_string};
use crate::value::{Bag, bytes, check_key, own};

/// The reference count of a shared instance. Retain and release leave such
/// an error alone.
const IMMORTAL: u32 = u32::MAX;

/// Reference counts above this abort, as `Arc` does.
const MAX_REFCOUNT: u32 = i32::MAX as u32;

/// The number of texts (`text::MESSAGE` ..= `text::HELP`).
const TEXTS: usize = 5;

/// One of an error's texts. Owned.
#[derive(Clone, Copy)]
enum Text {
    Absent,
    Literal(HkString),
    Localized(*mut HkLocalized),
}

impl Text {
    /// Releases the string or localized string the text holds, if any.
    ///
    /// # Safety
    ///
    /// The text must be owned and not used again.
    unsafe fn release(self) {
        // SAFETY: guaranteed by the caller.
        unsafe {
            match self {
                Text::Absent => {}
                Text::Literal(s) => release_string(s),
                Text::Localized(l) => release_localized(l),
            }
        }
    }

    /// Another owned copy.
    ///
    /// # Safety
    ///
    /// The text must be live.
    unsafe fn copy(self) -> Text {
        match self {
            Text::Absent => Text::Absent,
            // SAFETY: guaranteed by the caller.
            Text::Literal(s) => Text::Literal(unsafe { duplicate(s) }),
            Text::Localized(l) => {
                retain_localized(l);
                Text::Localized(l)
            }
        }
    }
}

/// What an `*mut HkError` points at.
#[repr(C)]
struct Error {
    /// Always [`ERROR_VTBL`]. It comes first so that the error is also an
    /// object.
    vtable: *const ErrorVtbl,
    refcount: AtomicU32,
    flags: u32,
    code: i32,
    /// Owned, and never empty.
    domain: HkString,
    /// Indexed by `text::*`.
    texts: [Text; TEXTS],
    fields: Bag,
    /// An owned reference, or null. `release_error` releases it rather
    /// than `drop`, so that long chains don't recurse.
    cause: *mut Error,
    /// For a composed error, the identity of the outermost object, which
    /// is runtime-managed and holds the count in place of `refcount`. Null
    /// otherwise. It is set only while the composition is being built,
    /// when the error is still uniquely held.
    outer: AtomicPtr<IObject>,
    /// For an error composed directly into a `RecoverableError`, that
    /// object, so that its actions can be found without asking a custom
    /// outer object. Null otherwise.
    container: AtomicPtr<c_void>,
}

impl Drop for Error {
    fn drop(&mut self) {
        // SAFETY: the error owns all of these.
        unsafe {
            release_string(self.domain);
            for t in self.texts {
                t.release();
            }
        }
    }
}

// SAFETY: shared errors are never changed; their strings and localized
// strings are reference counted atomically.
unsafe impl Send for Error {}
unsafe impl Sync for Error {}

impl Error {
    /// The outer object's identity when composed, else null.
    fn outer(&self) -> *mut IObject {
        self.outer.load(Ordering::Relaxed)
    }
}

/// A shared instance's key: the domain's bytes, the code and the hints.
type SharedKey = (Box<[u8]>, i32, u32);

/// The shared instances, stored as addresses so that the map is `Sync`.
/// Only errors created in this process enter it, never ones received from
/// elsewhere.
static SHARED: LazyLock<Mutex<HashMap<SharedKey, usize>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

/// The error behind a handle. Aborts if the handle is null or points at an
/// object that isn't an error the runtime made.
fn as_error<'a>(error: *const HkError) -> &'a Error {
    if error.is_null() {
        std::process::abort();
    }
    // SAFETY: callers pass live objects (the functions' contracts), whose
    // first field is a vtable pointer; only ours may be read further.
    let e = unsafe { &*error.cast::<Error>() };
    if !ptr::eq(e.vtable, &ERROR_VTBL) {
        std::process::abort();
    }
    e
}

/// Adds a reference. A composed error retains its outer object instead,
/// and a shared, immortal instance is left alone.
fn retain_error(error: &Error) {
    let outer = error.outer();
    if !outer.is_null() {
        // SAFETY: a composed error's outer is live while the error is.
        unsafe { crate::object::capi::hk_object_retain(outer) };
        return;
    }
    if error.refcount.load(Ordering::Relaxed) == IMMORTAL {
        return;
    }
    if error.refcount.fetch_add(1, Ordering::Relaxed) > MAX_REFCOUNT {
        std::process::abort();
    }
}

/// Releases a reference, freeing the error and, in a loop, every cause whose
/// last reference it held.
///
/// # Safety
///
/// `error` must be null or an owned reference, not used again.
unsafe fn release_error(mut error: *mut Error) {
    while !error.is_null() {
        // SAFETY: an owned reference to a live error.
        let e = unsafe { &*error };
        let outer = e.outer();
        if !outer.is_null() {
            // A reference to a composed error is a reference to its outer
            // object, which destroys the error along with itself
            // (`destroy_composed`).
            // SAFETY: an owned reference.
            unsafe { crate::object::capi::hk_object_release(outer) };
            return;
        }
        if e.refcount.load(Ordering::Relaxed) == IMMORTAL
            || e.refcount.fetch_sub(1, Ordering::Release) != 1
        {
            return;
        }
        fence(Ordering::Acquire);
        // SAFETY: the last reference: nothing else reads it. It came from
        // Box::into_raw in `allocate`.
        let mut owned = unsafe { Box::from_raw(error) };
        error = core::mem::replace(&mut owned.cause, ptr::null_mut());
        drop(owned);
    }
}

fn allocate(error: Error) -> *mut Error {
    Box::into_raw(Box::new(error))
}

/// A new, uniquely held copy of `e` that is plain (not composed). It has
/// `e`'s domain, code, hints, texts and fields, and a retained reference to
/// its cause.
fn copy(e: &Error) -> Error {
    if !e.cause.is_null() {
        retain_error(as_error(e.cause.cast::<HkError>()));
    }
    Error {
        vtable: &ERROR_VTBL,
        refcount: AtomicU32::new(1),
        flags: e.flags,
        code: e.code,
        // SAFETY: the error's strings are live.
        domain: unsafe { duplicate(e.domain) },
        // SAFETY: as above.
        texts: e.texts.map(|t| unsafe { t.copy() }),
        fields: e.fields.duplicate(),
        cause: e.cause,
        outer: AtomicPtr::new(ptr::null_mut()),
        container: AtomicPtr::new(ptr::null_mut()),
    }
}

/// Makes `error` safe to change. Returns `error` itself if the caller's
/// reference is the only one. Otherwise returns a uniquely held copy and
/// releases the caller's reference to the original. A composed error is
/// always copied, because it is part of its outer object, and that
/// object's count says nothing about who holds the error.
///
/// # Safety
///
/// `error` must be an owned reference.
unsafe fn unique<'a>(error: *mut HkError) -> &'a mut Error {
    let e = as_error(error);
    // Acquire, so that we see every change made by whoever released the
    // other references before we change the error ourselves. This is what
    // `Arc::get_mut` does.
    if e.outer().is_null() && e.refcount.load(Ordering::Acquire) == 1 {
        // SAFETY: the only reference, and it's ours.
        return unsafe { &mut *error.cast::<Error>() };
    }
    let fresh = allocate(copy(e));
    // SAFETY: the caller's reference, consumed here.
    unsafe { release_error(error.cast::<Error>()) };
    // SAFETY: just allocated; the only reference.
    unsafe { &mut *fresh }
}

/// Replaces the text of the given kind with `text`, which is owned. The
/// caller has already checked `kind`.
///
/// # Safety
///
/// `error` must be an owned reference.
unsafe fn set_text(error: *mut HkError, kind: u32, text: Text) -> *mut HkError {
    // SAFETY: guaranteed by the caller.
    let e = unsafe { unique(error) };
    let old = core::mem::replace(&mut e.texts[kind as usize], text);
    // SAFETY: the error owned it.
    unsafe { old.release() };
    ptr::from_mut(e).cast::<HkError>()
}

fn text_at(error: *const HkError, kind: u32) -> Text {
    match as_error(error).texts.get(kind as usize) {
        Some(&t) => t,
        None => Text::Absent,
    }
}

/// Points a composed error at its outermost object.
///
/// # Safety
///
/// `error` must be a uniquely held error, being composed.
pub(crate) unsafe fn set_outer(error: *mut HkError, outer: *mut IObject) {
    as_error(error).outer.store(outer, Ordering::Relaxed);
}

/// Records the `RecoverableError` an error is composed directly into.
pub(crate) fn set_container(error: *mut HkError, container: *mut c_void) {
    as_error(error)
        .container
        .store(container, Ordering::Relaxed);
}

/// The `RecoverableError` an error is composed directly into, or null.
pub(crate) fn container(error: *const HkError) -> *mut c_void {
    as_error(error).container.load(Ordering::Relaxed)
}

/// Frees a composed error when its outer object is destroyed. This frees
/// its data and releases its cause, which frees as much of the cause chain
/// as that was the last reference to.
///
/// # Safety
///
/// `error` must be composed into an object being destroyed.
pub(crate) unsafe fn destroy_composed(error: *mut HkError) {
    as_error(error);
    // SAFETY: from `allocate`; nothing else refers to it now.
    let mut owned = unsafe { Box::from_raw(error.cast::<Error>()) };
    let cause = core::mem::replace(&mut owned.cause, ptr::null_mut());
    drop(owned);
    // SAFETY: the error owned it.
    unsafe { release_error(cause) };
}

// --- Errors the runtime reports ---------------------------------------------

/// Builds an error the runtime itself reports (`crate::abi::error::domain`).
pub(crate) struct Report(pub(crate) *mut HkError);

/// An owned string with `text`'s bytes.
fn owned(text: &str) -> HkString {
    // SAFETY: a `str` is UTF-8 and readable.
    unsafe { crate::string::hk_string_create_unchecked(text.as_ptr(), text.len() as u32) }
}

impl Report {
    /// Starts from the shared error for `domain` and `code`, with no hints.
    pub(crate) fn new(domain: &str, code: i32) -> Self {
        let d = owned(domain);
        // SAFETY: a live domain, borrowed for the call.
        let e = unsafe { capi::hk_error_create(d, code, 0) };
        // SAFETY: owned, not used again.
        unsafe { release_string(d) };
        Report(e)
    }

    /// Sets the developer-facing message.
    pub(crate) fn message(self, text: &str) -> Self {
        let t = owned(text);
        // SAFETY: an owned error; `t` live, copied.
        let e = unsafe { capi::hk_error_with_text(self.0, text::MESSAGE, t) };
        // SAFETY: owned, not used again.
        unsafe { release_string(t) };
        Report(e)
    }

    /// Sets the field `key` to a string.
    pub(crate) fn string(self, key: &str, value: &str) -> Self {
        let v = owned(value);
        let r = self.field(
            key,
            Value {
                kind: crate::abi::value::kind::STRING,
                data: crate::abi::value::ValueData { handle: v },
            },
        );
        // SAFETY: owned, not used again (the field copied it).
        unsafe { release_string(v) };
        r
    }

    /// Sets the field `key` to a `u64`.
    pub(crate) fn unsigned(self, key: &str, value: u64) -> Self {
        self.field(
            key,
            Value {
                kind: crate::abi::value::kind::U64,
                data: crate::abi::value::ValueData { u64: value },
            },
        )
    }

    fn field(self, key: &str, value: Value) -> Self {
        let k = owned(key);
        // SAFETY: an owned error; key and value live, copied.
        let e = unsafe { capi::hk_error_with_field(self.0, k, &value) };
        // SAFETY: owned, not used again.
        unsafe { release_string(k) };
        Report(e)
    }

    /// Sets the cause, consuming the caller's reference to it.
    pub(crate) fn cause(self, cause: *mut HkError) -> Self {
        // SAFETY: an owned error; `cause` null or owned, retained by the
        // call, then the caller's reference dropped.
        unsafe {
            let e = capi::hk_error_with_cause(self.0, cause);
            capi::hk_error_release(cause);
            Report(e)
        }
    }

    /// The finished error, as an owned reference.
    pub(crate) fn finish(self) -> *mut HkError {
        self.0
    }
}

// --- The object face (toll-free bridging) ----------------------------------

static CLASS_NAME: LazyLock<usize> =
    LazyLock::new(|| crate::bridge::make_class_name(ERROR_CLASS_NAME));

/// Every error's vtable. `IObject`'s slots come first, then `[noerror]`
/// wrappers around the readers, which return owned results.
static ERROR_VTBL: ErrorVtbl = ErrorVtbl {
    base: IObjectVtbl {
        query: object_query,
        retain: object_retain,
        release: object_release,
        type_ids: object_type_ids,
        class_name: object_class_name,
    },
    domain: method_domain,
    code: method_code,
    flags: method_flags,
    text: method_text,
    localized_text: method_localized_text,
    field: method_field,
    field_count: method_field_count,
    field_at: method_field_at,
    cause: method_cause,
    portable: method_portable,
};

// The `IObject` slots. A composed error forwards each of them to its outer
// object, which has the count and the identity.

unsafe extern "C" fn object_query(
    this: *mut IObject,
    id: *const TypeId,
    out: *mut *mut c_void,
) -> bool {
    let e = as_error(this.cast());
    let outer = e.outer();
    if !outer.is_null() {
        // SAFETY: the slot's contract; the outer is live.
        return unsafe { crate::object::capi::hk_object_query(outer, id, out) };
    }
    // SAFETY: the slot's contract.
    unsafe { crate::bridge::query(this, id, &ERROR_INTERFACE_ID, out, || retain_error(e)) }
}

unsafe extern "C" fn object_retain(this: *mut IObject) -> u32 {
    let e = as_error(this.cast());
    if !e.outer().is_null() {
        // SAFETY: the outer is live.
        return unsafe { crate::object::capi::hk_object_retain(e.outer()) };
    }
    retain_error(e);
    e.refcount.load(Ordering::Relaxed)
}

unsafe extern "C" fn object_release(this: *mut IObject) -> u32 {
    let outer = as_error(this.cast()).outer();
    if !outer.is_null() {
        // SAFETY: the slot's contract: an owned reference.
        return unsafe { crate::object::capi::hk_object_release(outer) };
    }
    // The count is for debugging only, so a racy read is fine.
    let before = as_error(this.cast()).refcount.load(Ordering::Relaxed);
    // SAFETY: the slot's contract: an owned reference.
    unsafe { release_error(this.cast()) };
    if before == IMMORTAL {
        IMMORTAL
    } else {
        before.saturating_sub(1)
    }
}

unsafe extern "C" fn object_type_ids(this: *mut IObject, count: *mut u32) -> *mut TypeId {
    let outer = as_error(this.cast()).outer();
    if !outer.is_null() {
        // SAFETY: the slot's contract; the outer is live.
        return unsafe { crate::object::capi::hk_object_type_ids(outer, count) };
    }
    // SAFETY: the slot's contract.
    unsafe { crate::bridge::type_ids(ERROR_INTERFACE_ID, count) }
}

unsafe extern "C" fn object_class_name(this: *mut IObject) -> HkString {
    let outer = as_error(this.cast()).outer();
    if !outer.is_null() {
        // SAFETY: the outer is live.
        return unsafe { crate::object::capi::hk_object_class_name(outer) };
    }
    crate::bridge::class_name(&CLASS_NAME)
}

// The methods. The ABI guarantees that `this` is live and the
// out-parameters are writable. Results are owned.

unsafe extern "C" fn method_domain(this: *mut HkError, out: *mut HkString) -> Status {
    // SAFETY: as above.
    unsafe { out.write(duplicate(capi::hk_error_domain(this))) };
    status::OK
}

unsafe extern "C" fn method_code(this: *mut HkError, out: *mut i32) -> Status {
    // SAFETY: as above.
    unsafe { out.write(capi::hk_error_code(this)) };
    status::OK
}

unsafe extern "C" fn method_flags(this: *mut HkError, out: *mut u32) -> Status {
    // SAFETY: as above.
    unsafe { out.write(capi::hk_error_flags(this)) };
    status::OK
}

unsafe extern "C" fn method_text(this: *mut HkError, kind: u32, out: *mut HkString) -> Status {
    // SAFETY: as above.
    unsafe { out.write(duplicate(capi::hk_error_text(this, kind))) };
    status::OK
}

unsafe extern "C" fn method_localized_text(
    this: *mut HkError,
    kind: u32,
    out: *mut *mut HkLocalized,
) -> Status {
    // SAFETY: as above.
    let l = unsafe { capi::hk_error_localized_text(this, kind) };
    if !l.is_null() {
        retain_localized(l);
    }
    // SAFETY: as above.
    unsafe { out.write(l) };
    status::OK
}

unsafe extern "C" fn method_field(this: *mut HkError, key: HkString, out: *mut Value) -> Status {
    // SAFETY: as above; `key` is live.
    unsafe {
        let found = as_error(this).fields.get(key).unwrap_or(Value::NONE);
        out.write(crate::value::copy(found));
    }
    status::OK
}

unsafe extern "C" fn method_field_count(this: *mut HkError, out: *mut u32) -> Status {
    // SAFETY: as above.
    unsafe { out.write(as_error(this).fields.len()) };
    status::OK
}

unsafe extern "C" fn method_field_at(
    this: *mut HkError,
    index: u32,
    key: *mut HkString,
    value: *mut Value,
) -> Status {
    let fields = &as_error(this).fields;
    if index >= fields.len() {
        return status::INVALID_DATA;
    }
    let (k, v) = fields.at(index);
    // SAFETY: as above.
    unsafe {
        key.write(duplicate(k));
        value.write(crate::value::copy(v));
    }
    status::OK
}

unsafe extern "C" fn method_cause(this: *mut HkError, out: *mut *mut HkError) -> Status {
    // SAFETY: as above.
    unsafe { out.write(capi::hk_error_retain(capi::hk_error_cause(this))) };
    status::OK
}

unsafe extern "C" fn method_portable(this: *mut HkError, out: *mut *mut HkError) -> Status {
    // SAFETY: as above.
    unsafe { out.write(capi::hk_error_portable(this)) };
    status::OK
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::abi::StringHeader;
    use crate::abi::error::ERROR_CLASS_NAME;
    use crate::abi::error::{ERROR_CANCELLED, ERROR_TRANSIENT};
    use crate::abi::value::{Span, ValueData, kind};
    use crate::localized::capi::{hk_localized_create, hk_localized_release};
    use crate::localized::tests::{string, text_of};
    use crate::object::tests::{FIRST, Log, SECOND, count, query_for, widget};

    fn create(domain: &str, code: i32) -> *mut HkError {
        // SAFETY: a live domain.
        unsafe { capi::hk_error_create(string(domain), code, 0) }
    }

    fn refcount(e: *mut HkError) -> u32 {
        as_error(e).refcount.load(Ordering::SeqCst)
    }

    fn val(kind: u32, data: ValueData) -> Value {
        Value { kind, data }
    }

    fn field(e: *mut HkError, key: &str) -> Option<Value> {
        let mut out = Value::NONE;
        // SAFETY: live; `out` writable.
        let found = unsafe { capi::hk_error_field(e, string(key), &mut out) };
        assert_eq!(found, out.kind != kind::NONE);
        found.then_some(out)
    }

    #[test]
    fn domain_code_flags_and_texts() {
        let domain = string("Example.Errors");
        let message = string("no such widget: 7");
        // SAFETY: live throughout.
        unsafe {
            let mut e = capi::hk_error_create(domain, 3, ERROR_TRANSIENT);
            e = capi::hk_error_with_text(e, text::MESSAGE, message);
            e = capi::hk_error_with_text(e, text::HELP, string("hikari-help:com.example/widgets"));
            assert_eq!(text_of(capi::hk_error_domain(e)), "Example.Errors");
            assert_eq!(capi::hk_error_code(e), 3);
            assert_eq!(capi::hk_error_flags(e), ERROR_TRANSIENT);
            assert!(capi::hk_error_is(e, domain, 3));
            assert!(!capi::hk_error_is(e, domain, 4));
            assert!(!capi::hk_error_is(e, string("Example.Other"), 3));
            assert_eq!(
                text_of(capi::hk_error_text(e, text::MESSAGE)),
                "no such widget: 7"
            );
            assert_eq!(
                text_of(capi::hk_error_text(e, text::HELP)),
                "hikari-help:com.example/widgets"
            );
            assert!(capi::hk_error_text(e, text::DESCRIPTION).is_null());
            assert!(capi::hk_error_text(e, 99).is_null());
            assert!(capi::hk_error_localized_text(e, 99).is_null());
            // The error copied what it keeps.
            release_string(message);
            assert_eq!(
                text_of(capi::hk_error_text(e, text::MESSAGE)),
                "no such widget: 7"
            );
            // Replacing and removing a text.
            e = capi::hk_error_with_text(e, text::MESSAGE, string("replaced"));
            assert_eq!(text_of(capi::hk_error_text(e, text::MESSAGE)), "replaced");
            e = capi::hk_error_with_text(e, text::MESSAGE, ptr::null());
            assert!(capi::hk_error_text(e, text::MESSAGE).is_null());
            capi::hk_error_release(e);
        }
    }

    #[test]
    fn user_facing_texts_may_be_localized() {
        // SAFETY: live throughout.
        unsafe {
            let l = hk_localized_create(string("hikari-bundle:main"), string("save.failed"));
            let mut e = capi::hk_error_with_localized_text(
                create("Example.Errors", 4),
                text::DESCRIPTION,
                l,
            );
            assert_eq!(capi::hk_error_localized_text(e, text::DESCRIPTION), l);
            // Exactly one of the two readers answers.
            assert!(capi::hk_error_text(e, text::DESCRIPTION).is_null());
            // Literal replaces localized, releasing it.
            e = capi::hk_error_with_text(e, text::DESCRIPTION, string("Couldn't save."));
            assert!(capi::hk_error_localized_text(e, text::DESCRIPTION).is_null());
            assert_eq!(
                text_of(capi::hk_error_text(e, text::DESCRIPTION)),
                "Couldn't save."
            );
            hk_localized_release(l);
            capi::hk_error_release(e);
        }
    }

    #[test]
    fn domains_compare_by_value() {
        let a = string("Example.Errors");
        let b = string("Example.Errors");
        assert_ne!(a, b);
        // SAFETY: live.
        unsafe { assert!(capi::hk_error_is(capi::hk_error_create(a, 1, 0), b, 1)) };
    }

    #[test]
    fn plain_errors_are_shared_and_immortal() {
        let domain = string("Example.Shared");
        // SAFETY: live throughout.
        unsafe {
            let a = capi::hk_error_create(domain, 1, 0);
            assert_eq!(a, create("Example.Shared", 1));
            assert_ne!(a, create("Example.Shared", 2));
            assert_ne!(a, capi::hk_error_create(domain, 1, ERROR_CANCELLED));
            for _ in 0..10 {
                capi::hk_error_release(a);
            }
            assert_eq!(capi::hk_error_retain(a), a);
            // The caller's domain isn't held.
            release_string(domain);
            assert_eq!(text_of(capi::hk_error_domain(a)), "Example.Shared");
        }
    }

    #[test]
    fn changing_a_shared_instance_copies_it_once() {
        // SAFETY: live throughout.
        unsafe {
            let shared = create("Example.Cow", 1);
            let a = capi::hk_error_with_text(shared, text::MESSAGE, string("one"));
            assert_ne!(a, shared);
            assert_eq!(refcount(a), 1);
            // Uniquely held now: changed in place.
            let b = capi::hk_error_with_text(a, text::REASON, string("two"));
            assert_eq!(b, a);
            // The shared instance is untouched.
            assert!(capi::hk_error_text(shared, text::MESSAGE).is_null());
            capi::hk_error_release(b);
        }
    }

    #[test]
    fn changing_a_held_error_copies_it() {
        // SAFETY: live throughout.
        unsafe {
            let e =
                capi::hk_error_with_text(create("Example.Cow", 2), text::MESSAGE, string("one"));
            let other = capi::hk_error_retain(e);
            let changed = capi::hk_error_with_text(e, text::MESSAGE, string("two"));
            assert_ne!(changed, e);
            // The other holder sees no change, and now holds the only
            // reference to the original.
            assert_eq!(text_of(capi::hk_error_text(other, text::MESSAGE)), "one");
            assert_eq!(refcount(other), 1);
            assert_eq!(text_of(capi::hk_error_text(changed, text::MESSAGE)), "two");
            capi::hk_error_release(other);
            capi::hk_error_release(changed);
        }
    }

    #[test]
    fn a_fast_pass_domain_is_copied() {
        let mut header = core::mem::MaybeUninit::<StringHeader>::uninit();
        let text = String::from("Example.FastPass");
        // SAFETY: header writable, bytes UTF-8 and live for the calls.
        let e = unsafe {
            let domain = crate::string::hk_string_create_reference(
                header.as_mut_ptr(),
                text.as_ptr(),
                text.len() as u32,
            );
            capi::hk_error_create(domain, 1, 0)
        };
        drop(text);
        // SAFETY: live.
        unsafe { assert_eq!(text_of(capi::hk_error_domain(e)), "Example.FastPass") };
    }

    #[test]
    fn swallowing_an_error_releases_its_cause() {
        // SAFETY: live throughout.
        unsafe {
            let inner =
                capi::hk_error_with_text(create("Example.Inner", 1), text::MESSAGE, string("i"));
            let mut outer = capi::hk_error_with_cause(create("Example.Outer", 2), inner);
            outer = capi::hk_error_with_text(outer, text::MESSAGE, string("wrapped"));
            assert_eq!(refcount(inner), 2);
            assert_eq!(capi::hk_error_cause(outer), inner);
            capi::hk_error_release(outer);
            assert_eq!(refcount(inner), 1);
            capi::hk_error_release(inner);
        }
    }

    #[test]
    fn an_error_cannot_become_its_own_cause() {
        // SAFETY: live throughout.
        unsafe {
            let e =
                capi::hk_error_with_text(create("Example.Cycle", 1), text::MESSAGE, string("e"));
            // Its own cause: retained first, so not unique, so copied.
            let wrapped = capi::hk_error_with_cause(e, e);
            assert_ne!(wrapped, e);
            assert_eq!(capi::hk_error_cause(wrapped), e);
            assert!(capi::hk_error_cause(e).is_null());

            // A cause whose chain contains the error: likewise.
            let a =
                capi::hk_error_with_text(create("Example.Cycle", 2), text::MESSAGE, string("a"));
            let b = capi::hk_error_with_cause(create("Example.Cycle", 3), a);
            let a2 = capi::hk_error_with_cause(a, b);
            assert_ne!(a2, a);
            assert!(capi::hk_error_cause(a).is_null());
            capi::hk_error_release(b);
            capi::hk_error_release(a2);
            capi::hk_error_release(wrapped);
        }
    }

    #[test]
    fn long_chains_release_without_recursion() {
        let message = string("level");
        let mut e: *mut HkError = ptr::null_mut();
        // SAFETY: each new error holds its own reference to the last.
        unsafe {
            for i in 0..200_000 {
                let next =
                    capi::hk_error_with_text(create("Example.Deep", i % 7), text::MESSAGE, message);
                let next = capi::hk_error_with_cause(next, e);
                capi::hk_error_release(e);
                e = next;
            }
            capi::hk_error_release(e);
        }
    }

    #[test]
    fn portable_replaces_composed_errors() {
        let log = Log::default();
        // SAFETY: live throughout.
        unsafe {
            let root =
                capi::hk_error_with_text(create("Example.Root", 1), text::MESSAGE, string("root"));
            let custom = widget(&log, 1);
            let middle = capi::hk_error_compose(
                custom,
                capi::hk_error_with_cause(create("Example.Middle", 2), root),
            );
            let mut top = capi::hk_error_with_cause(create("Example.Top", 3), middle);
            top = capi::hk_error_with_text(top, text::DESCRIPTION, string("Couldn't save."));
            // `top` holds the custom error, so the custom object.
            assert_eq!(count(custom), 2);

            let p = capi::hk_error_portable(top);
            assert_ne!(p, top);
            assert_eq!(
                text_of(capi::hk_error_text(p, text::DESCRIPTION)),
                "Couldn't save."
            );
            let m = capi::hk_error_cause(p);
            assert_ne!(m, middle);
            assert_eq!(capi::hk_error_code(m), 2);
            assert!(as_error(m).outer().is_null());
            // The root wasn't composed: shared, not copied.
            assert_eq!(capi::hk_error_cause(m), root);
            // The original is untouched.
            assert_eq!(capi::hk_error_cause(top), middle);

            // Nothing composed: the same error, retained.
            let same = capi::hk_error_portable(root);
            assert_eq!(same, root);
            capi::hk_error_release(same);

            capi::hk_error_release(p);
            capi::hk_error_release(top);
            assert!(log.deinits().is_empty());
            // The custom object's last reference takes its error with it,
            // and that error's reference to the root.
            assert_eq!(refcount(root), 2);
            crate::object::capi::hk_object_release(custom);
            assert_eq!(log.deinits(), [1]);
            assert_eq!(refcount(root), 1);
            capi::hk_error_release(root);
        }
    }

    #[test]
    fn shared_errors_cross_threads_unchanged() {
        // SAFETY: live throughout; the main thread holds a reference.
        let e = unsafe {
            capi::hk_error_with_text(
                create("Example.Threads", 1),
                text::MESSAGE,
                string("shared"),
            )
        } as usize;
        let handles: Vec<_> = (0..8)
            .map(|_| {
                std::thread::spawn(move || {
                    for _ in 0..2_000 {
                        // SAFETY: the main thread holds a reference.
                        unsafe {
                            let r = capi::hk_error_retain(e as *mut HkError);
                            // Shared: changing it copies, never touches `e`.
                            let c = capi::hk_error_with_text(r, text::REASON, string("mine"));
                            assert_ne!(c as usize, e);
                            capi::hk_error_release(c);
                        }
                    }
                })
            })
            .collect();
        for h in handles {
            h.join().unwrap();
        }
        let error = e as *mut HkError;
        assert_eq!(refcount(error), 1);
        // SAFETY: live; the last reference.
        unsafe {
            assert!(capi::hk_error_text(error, text::REASON).is_null());
            capi::hk_error_release(error);
        }
    }

    #[test]
    fn fields_hold_every_kind() {
        let span = Span { secs: -5, nanos: 7 };
        // SAFETY: live throughout; each read matches the kind written.
        unsafe {
            let doc = hk_localized_create(string("hikari-bundle:main"), string("untitled"));
            let mut e = create("Example.Fields", 1);
            let set = |e, key: &str, v: Value| capi::hk_error_with_field(e, string(key), &v);
            e = set(e, "flag", val(kind::BOOL, ValueData { boolean: 7 }));
            e = set(e, "signed", val(kind::I64, ValueData { i64: -42 }));
            e = set(e, "unsigned", val(kind::U64, ValueData { u64: u64::MAX }));
            e = set(e, "ratio", val(kind::F64, ValueData { f64: 0.5 }));
            e = set(
                e,
                "name",
                val(
                    kind::STRING,
                    ValueData {
                        handle: string("widget"),
                    },
                ),
            );
            e = set(
                e,
                "blob",
                val(
                    kind::BYTES,
                    ValueData {
                        handle: string("\u{1}\u{2}"),
                    },
                ),
            );
            e = set(
                e,
                "path",
                val(
                    kind::PATH,
                    ValueData {
                        handle: string("/tmp/x"),
                    },
                ),
            );
            e = set(e, "timeout", val(kind::DURATION, ValueData { span }));
            e = set(e, "at", val(kind::INSTANT, ValueData { span }));
            e = set(
                e,
                "document",
                val(kind::LOCALIZED, ValueData { localized: doc }),
            );
            hk_localized_release(doc);

            assert_eq!(field(e, "flag").unwrap().data.boolean, 1);
            assert_eq!(field(e, "signed").unwrap().data.i64, -42);
            assert_eq!(field(e, "unsigned").unwrap().data.u64, u64::MAX);
            assert_eq!(field(e, "ratio").unwrap().data.f64, 0.5);
            assert_eq!(text_of(field(e, "name").unwrap().data.handle), "widget");
            assert_eq!(bytes(field(e, "blob").unwrap().data.handle), &[1, 2]);
            assert_eq!(text_of(field(e, "path").unwrap().data.handle), "/tmp/x");
            assert_eq!(field(e, "timeout").unwrap().kind, kind::DURATION);
            assert_eq!(field(e, "at").unwrap().data.span, span);
            assert_eq!(field(e, "document").unwrap().data.localized, doc);
            assert!(field(e, "missing").is_none());

            // In the order first set.
            assert_eq!(capi::hk_error_field_count(e), 10);
            let mut key = ptr::null();
            let mut v = Value::NONE;
            capi::hk_error_field_at(e, 4, &mut key, &mut v);
            assert_eq!(text_of(key), "name");
            assert_eq!(v.kind, kind::STRING);
            capi::hk_error_field_at(e, 0, ptr::null_mut(), ptr::null_mut());
            capi::hk_error_release(e);
        }
    }

    #[test]
    fn setting_a_field_again_replaces_it_and_null_removes_it() {
        // SAFETY: live throughout.
        unsafe {
            let n = |x: i64| val(kind::I64, ValueData { i64: x });
            let mut e = create("Example.Fields", 2);
            e = capi::hk_error_with_field(e, string("a"), &n(1));
            e = capi::hk_error_with_field(e, string("b"), &n(2));
            // A different handle with the same bytes is the same key.
            let text = val(
                kind::STRING,
                ValueData {
                    handle: string("now text"),
                },
            );
            e = capi::hk_error_with_field(e, string("a"), &text);
            assert_eq!(capi::hk_error_field_count(e), 2);
            assert_eq!(text_of(field(e, "a").unwrap().data.handle), "now text");
            e = capi::hk_error_with_field(e, string("a"), ptr::null());
            assert_eq!(capi::hk_error_field_count(e), 1);
            assert!(field(e, "a").is_none());
            assert_eq!(field(e, "b").unwrap().data.i64, 2);
            // Removing a missing field is nothing.
            e = capi::hk_error_with_field(e, string("zzz"), ptr::null());
            assert_eq!(capi::hk_error_field_count(e), 1);
            capi::hk_error_release(e);
        }
    }

    #[test]
    fn fields_are_copied_and_portable() {
        let log = Log::default();
        // SAFETY: live throughout.
        unsafe {
            let shared = create("Example.Fields", 3);
            let name = string("widget");
            let v = val(kind::STRING, ValueData { handle: name });
            let e = capi::hk_error_with_field(shared, string("name"), &v);
            // The caller's handle isn't held; the shared instance is untouched.
            release_string(name);
            assert_eq!(text_of(field(e, "name").unwrap().data.handle), "widget");
            assert_eq!(capi::hk_error_field_count(shared), 0);

            // A copy has its own; a portable error keeps them.
            let other = capi::hk_error_retain(e);
            let nine = val(kind::U64, ValueData { u64: 9 });
            let copy = capi::hk_error_with_field(e, string("extra"), &nine);
            assert_eq!(capi::hk_error_field_count(other), 1);
            assert_eq!(capi::hk_error_field_count(copy), 2);
            let custom = widget(&log, 1);
            let composed = capi::hk_error_compose(custom, copy);
            let p = capi::hk_error_portable(composed);
            assert_ne!(p, composed);
            assert_eq!(text_of(field(p, "name").unwrap().data.handle), "widget");
            assert_eq!(field(p, "extra").unwrap().data.u64, 9);
            capi::hk_error_release(p);
            crate::object::capi::hk_object_release(custom);
            capi::hk_error_release(other);
        }
        assert_eq!(log.deinits(), [1]);
    }

    #[test]
    fn the_value_layout_matches_the_header() {
        // `hk_value` in hkrt/value.h, checked against a C compiler.
        assert_eq!(core::mem::size_of::<Value>(), 24);
        assert_eq!(core::mem::offset_of!(Value, data), 8);
    }

    fn vtable(e: *mut HkError) -> &'static ErrorVtbl {
        // SAFETY: a live error's first field is its vtable.
        unsafe { &**e.cast::<*const ErrorVtbl>() }
    }

    #[test]
    fn an_error_is_an_object() {
        // SAFETY: live throughout; owned results released.
        unsafe {
            let mut e =
                capi::hk_error_with_text(create("Example.Bridge", 5), text::MESSAGE, string("m"));
            let n = val(kind::U64, ValueData { u64: 7 });
            e = capi::hk_error_with_field(e, string("n"), &n);
            let o = e.cast::<IObject>();
            let base = &vtable(e).base;

            // `query`: the same pointer for IObject and the error interface,
            // retained; nothing for anything else.
            let mut out = ptr::null_mut();
            assert!((base.query)(o, &IObject::ID, &mut out));
            assert_eq!(out, o.cast());
            assert!((base.query)(o, &ERROR_INTERFACE_ID, &mut out));
            assert_eq!(refcount(e), 3);
            assert!(!(base.query)(
                o,
                &crate::abi::localized::LOCALIZED_INTERFACE_ID,
                &mut out
            ));
            assert!(out.is_null());
            assert_eq!((base.release)(o), 2);
            assert_eq!((base.release)(o), 1);

            let mut count = 0;
            let ids = (base.type_ids)(o, &mut count);
            assert_eq!((count, *ids), (1, ERROR_INTERFACE_ID));
            crate::hk_free(ids.cast());
            let class = (base.class_name)(o);
            assert_eq!(text_of(class), ERROR_CLASS_NAME);
            release_string(class);

            // The methods return owned results.
            let v = vtable(e);
            let mut domain = ptr::null();
            assert_eq!((v.domain)(e, &mut domain), status::OK);
            assert_eq!(text_of(domain), "Example.Bridge");
            release_string(domain);
            let mut code = 0;
            (v.code)(e, &mut code);
            assert_eq!(code, 5);
            let mut message = ptr::null();
            (v.text)(e, text::MESSAGE, &mut message);
            assert_eq!(text_of(message), "m");
            release_string(message);
            let mut value = Value::NONE;
            (v.field)(e, string("n"), &mut value);
            assert_eq!(value.data.u64, 7);
            crate::value::capi::hk_value_release(&mut value);
            assert_eq!(value.kind, kind::NONE);
            let mut key = ptr::null();
            assert_eq!(
                (v.field_at)(e, 1, &mut key, &mut value),
                status::INVALID_DATA
            );
            let mut cause = ptr::null_mut();
            (v.cause)(e, &mut cause);
            assert!(cause.is_null());

            // Released through the object face like any object.
            (base.release)(o);
        }
    }

    #[test]
    fn shared_errors_are_immortal_objects() {
        let e = create("Example.Bridge", 6);
        let base = &vtable(e).base;
        // SAFETY: live; immortal.
        unsafe {
            assert_eq!((base.retain)(e.cast()), IMMORTAL);
            assert_eq!((base.release)(e.cast()), IMMORTAL);
            assert_eq!(capi::hk_error_code(e), 6);
        }
    }

    #[test]
    fn a_composed_error_is_part_of_its_outer_object() {
        let log = Log::default();
        let custom = widget(&log, 1);
        // SAFETY: live until the custom object's last reference.
        unsafe {
            // A uniquely held plain template is taken over.
            let template =
                capi::hk_error_with_text(create("Example.Custom", 7), text::MESSAGE, string("m"));
            let e = capi::hk_error_compose(custom, template);
            assert_eq!(e, template);
            // Read through the C functions, like any error.
            assert_eq!(capi::hk_error_code(e), 7);
            assert_eq!(text_of(capi::hk_error_text(e, text::MESSAGE)), "m");

            // The outer answers for the error interface with the error; the
            // error answers for IObject with the outer. One count.
            assert_eq!(query_for(custom, ERROR_INTERFACE_ID), e.cast());
            assert_eq!(query_for(e.cast(), IObject::ID), custom.cast());
            assert_eq!(capi::hk_error_retain(e), e);
            assert_eq!(count(custom), 4);
            for _ in 0..3 {
                capi::hk_error_release(e);
            }
            assert_eq!(count(custom), 1);
            let mut n = 0;
            let ids = (vtable(e).base.type_ids)(e.cast(), &mut n);
            assert_eq!(
                core::slice::from_raw_parts(ids, n as usize),
                [FIRST, SECOND, ERROR_INTERFACE_ID]
            );
            crate::hk_free(ids.cast());
            let class = (vtable(e).base.class_name)(e.cast());
            assert_eq!(text_of(class), "Example.Widget");
            release_string(class);

            // Changing it copies it out, plain; the outer keeps its own.
            let changed =
                capi::hk_error_with_text(capi::hk_error_retain(e), text::MESSAGE, string("n"));
            assert_ne!(changed, e);
            assert_eq!(refcount(changed), 1);
            assert!(as_error(changed).outer().is_null());
            assert_eq!(count(custom), 1);
            assert_eq!(text_of(capi::hk_error_text(e, text::MESSAGE)), "m");
            capi::hk_error_release(changed);

            // The last reference, through the error: the outer's deinit,
            // then the error.
            capi::hk_error_release(e);
        }
        assert_eq!(log.deinits(), [1]);
    }

    #[test]
    fn a_shared_template_is_copied_into_the_composition() {
        let log = Log::default();
        let custom = widget(&log, 1);
        let shared = create("Example.Custom", 8);
        // SAFETY: live; immortal template.
        unsafe {
            let e = capi::hk_error_compose(custom, shared);
            assert_ne!(e, shared);
            assert!(capi::hk_error_is(e, string("Example.Custom"), 8));
            crate::object::capi::hk_object_release(custom);
            assert_eq!(capi::hk_error_code(shared), 8);
        }
    }
}
