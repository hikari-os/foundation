// SPDX-License-Identifier: MPL-2.0

//! How hkrt strings are represented in memory. Every foundation library
//! that takes or returns an `hk_string` shares this code.
//!
//! The crate is linked statically into each of those libraries, and only
//! libbright exports the `hk_string_*` functions. A handle that one library
//! created can still be read, retained and released by any other, because
//! they are all built from this crate and all allocate with malloc.
//!
//! A handle takes one of four forms, told apart by the flags in its header:
//!
//! - An inline heap string (no flags) is one allocation holding the header,
//!   an atomic reference count, then the bytes and a NUL. The count sits
//!   outside the header so that the header is never written after creation.
//! - A fast-pass string (`REFERENCE`) is a header the caller owns, over
//!   bytes the caller owns. The runtime never counts or frees it.
//! - A slice (`SLICE`) is a [`Backed`] allocation whose bytes belong to a
//!   root handle that it holds a reference to.
//! - An external value (`EXTERNAL`) is a [`Backed`] allocation over memory
//!   that is released through a callback. External `bytes` and frozen
//!   buffers are made this way.
//!
//! Every form the runtime allocates begins with the header and the
//! reference count, so retaining works the same way for all of them.

use core::ffi::c_void;
use core::mem::size_of;
use core::ptr;
use core::sync::atomic::{AtomicU32, Ordering, fence};

unsafe extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

/// Allocates memory that one library can create and another free. It comes
/// from malloc, like libbright's `hk_alloc`. Aborts when out of memory.
fn alloc(size: usize) -> *mut c_void {
    // SAFETY: malloc has no preconditions; callers never ask for 0 bytes.
    let p = unsafe { malloc(size) };
    if p.is_null() {
        std::process::abort();
    }
    p
}

/// The opaque string header, four pointer-sized words. Its contents are
/// private to the runtime. Callers allocate one to make a fast-pass string
/// and never read it.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct StringHeader {
    pub reserved: [*const c_void; 4],
}

// SAFETY: a header is never written after the string is created, so sharing
// or sending it between threads cannot race.
unsafe impl Send for StringHeader {}
// SAFETY: as above.
unsafe impl Sync for StringHeader {}

/// A string handle. Null is the empty string.
pub type HkString = *const StringHeader;

/// A `bytes` handle. It has the same header as a string but no guarantee
/// that the contents are UTF-8, so every string handle is also a valid
/// `bytes` handle. Null is empty.
pub type HkBytes = *const StringHeader;

// ---------------------------------------------------------------------------
// Private layout. The runtime (`libbright`) and the compile-time initializers
// in the Rust projection both use it, and must agree with each other. It is
// not part of the documented ABI, but in practice it can't change, because
// every runtime version has to read headers built by callers that were
// compiled against an older one.
// ---------------------------------------------------------------------------

/// Set when the header describes a fast-pass string, which borrows its bytes
/// and has no reference count. Without it, the header begins a heap string.
#[doc(hidden)]
pub const STRING_FLAG_REFERENCE: u32 = 1;

/// Set on a slice the runtime allocated. Its bytes belong to another string
/// or `bytes` value, which it holds a reference to.
#[doc(hidden)]
pub const STRING_FLAG_SLICE: u32 = 2;

/// Set on a handle the runtime allocated over memory that is released
/// through a callback. External `bytes` and frozen buffers have it.
#[doc(hidden)]
pub const STRING_FLAG_EXTERNAL: u32 = 4;

/// Words left over after `flags`, `length` and `data`: two on 64-bit targets,
/// one on 32-bit targets.
const RESERVED_WORDS: usize = 4 - 8 / size_of::<usize>() - 1;

/// The real layout behind [`StringHeader`].
#[doc(hidden)]
#[repr(C)]
#[derive(Clone, Copy)]
pub struct StringHeaderLayout {
    pub flags: u32,
    /// Length in bytes, not counting any NUL.
    pub length: u32,
    /// The bytes. Heap strings are NUL-terminated; fast-pass strings need not
    /// be.
    pub data: *const u8,
    pub reserved: [*const c_void; RESERVED_WORDS],
}

const _: () = assert!(size_of::<StringHeaderLayout>() == size_of::<StringHeader>());
const _: () =
    assert!(core::mem::align_of::<StringHeaderLayout>() == core::mem::align_of::<StringHeader>());
const _: () = assert!(size_of::<StringHeader>() == 4 * size_of::<usize>());

/// Builds a header from its fields.
#[doc(hidden)]
pub const fn make_string_header(flags: u32, length: u32, data: *const u8) -> StringHeader {
    let layout = StringHeaderLayout {
        flags,
        length,
        data,
        reserved: [core::ptr::null(); RESERVED_WORDS],
    };
    // SAFETY: both types are repr(C) with the same size and alignment
    // (asserted above), and every bit pattern of a pointer array is valid.
    unsafe { core::mem::transmute::<StringHeaderLayout, StringHeader>(layout) }
}

/// Builds a fast-pass header over `bytes`, without calling the runtime, so it
/// can be evaluated at compile time and placed in read-only data.
///
/// The bytes must be valid UTF-8, which nothing checks for a fast-pass
/// string, and must outlive every use of the resulting handle. Panics if
/// `bytes` is longer than `u32::MAX`.
#[doc(hidden)]
pub const fn fast_pass_header(bytes: &[u8]) -> StringHeader {
    assert!(
        bytes.len() <= u32::MAX as usize,
        "hkrt strings are limited to u32::MAX bytes"
    );
    make_string_header(STRING_FLAG_REFERENCE, bytes.len() as u32, bytes.as_ptr())
}

/// Reads a header's fields.
#[doc(hidden)]
pub fn string_header_fields(header: &StringHeader) -> &StringHeaderLayout {
    // SAFETY: same size and alignment (asserted above); both are plain data.
    unsafe { &*(header as *const StringHeader).cast::<StringHeaderLayout>() }
}

/// The fixed part of an inline heap allocation. The bytes follow it.
#[repr(C)]
struct HeapString {
    header: StringHeader,
    refcount: AtomicU32,
}

/// The callback that releases external memory.
pub type Release = unsafe extern "C" fn(context: *mut c_void);

/// A runtime-allocated handle whose bytes live elsewhere, either in a root
/// handle it is a slice of or in external memory. Buffers use the same
/// allocation, so freezing one into `bytes` happens in place.
#[repr(C)]
pub struct Backed {
    pub header: StringHeader,
    pub refcount: AtomicU32,
    /// For external memory: called with `context` when the last reference
    /// goes.
    pub release: Option<Release>,
    pub context: *mut c_void,
    /// For slices: the handle that owns the bytes.
    pub root: HkString,
}

/// Offset of the bytes from the start of an inline heap allocation.
const BYTES_OFFSET: usize = size_of::<HeapString>();

/// Reference counts above this abort, as `Arc` does, rather than risk
/// wrapping around after a leak.
const MAX_REFCOUNT: u32 = i32::MAX as u32;

/// Returned for the empty string, so callers always get a valid,
/// NUL-terminated pointer.
static EMPTY: [u8; 1] = [0];

fn flags(handle: HkString) -> u32 {
    // SAFETY: callers pass non-null handles to live strings.
    string_header_fields(unsafe { &*handle }).flags
}

fn is_reference(handle: HkString) -> bool {
    flags(handle) & STRING_FLAG_REFERENCE != 0
}

/// The data pointer and length of a non-null handle.
fn fields(handle: HkString) -> (*const u8, u32) {
    // SAFETY: callers pass non-null handles to live strings.
    let fields = string_header_fields(unsafe { &*handle });
    (fields.data, fields.length)
}

/// Copies `length` bytes into a new inline heap allocation, NUL-terminated.
/// Returns null for empty input.
///
/// # Safety
///
/// `bytes` must be valid for reads of `length` bytes (it may be dangling when
/// `length` is 0).
pub unsafe fn new_heap_string(bytes: *const u8, length: u32) -> HkString {
    if length == 0 {
        return ptr::null();
    }
    let len = length as usize;
    // Cannot overflow: len <= u32::MAX and usize is at least 32 bits, but
    // check anyway since a wrap would be a heap overflow.
    let total = BYTES_OFFSET
        .checked_add(len)
        .and_then(|n| n.checked_add(1))
        .unwrap_or_else(|| std::process::abort());

    let base = alloc(total).cast::<u8>();
    // SAFETY: base points to `total` fresh bytes, aligned for any type
    // (malloc), so the HeapString prefix and the bytes after it fit.
    unsafe {
        let data = base.add(BYTES_OFFSET);
        ptr::copy_nonoverlapping(bytes, data, len);
        data.add(len).write(0);
        base.cast::<HeapString>().write(HeapString {
            header: make_string_header(0, length, data),
            refcount: AtomicU32::new(1),
        });
    }
    base.cast::<StringHeader>()
}

/// Allocates a [`Backed`] handle with one reference.
pub fn new_backed(
    flags: u32,
    data: *const u8,
    length: u32,
    release: Option<Release>,
    context: *mut c_void,
    root: HkString,
) -> HkString {
    let base = alloc(size_of::<Backed>()).cast::<Backed>();
    // SAFETY: base points to fresh memory sized and aligned (malloc) for a
    // Backed.
    unsafe {
        base.write(Backed {
            header: make_string_header(flags, length, data),
            refcount: AtomicU32::new(1),
            release,
            context,
            root,
        });
    }
    base.cast_const().cast::<StringHeader>()
}

/// Retains a runtime-allocated handle.
pub fn retain(handle: HkString) {
    // SAFETY: every runtime-allocated form begins with a HeapString prefix.
    let heap = unsafe { &*handle.cast::<HeapString>() };
    let previous = heap.refcount.fetch_add(1, Ordering::Relaxed);
    if previous > MAX_REFCOUNT {
        std::process::abort();
    }
}

/// Retains a heap handle, or copies a fast-pass one to the heap.
///
/// # Safety
///
/// `handle` must be null or live.
pub unsafe fn duplicate(handle: HkString) -> HkString {
    if handle.is_null() {
        return ptr::null();
    }
    if is_reference(handle) {
        let (data, length) = fields(handle);
        // SAFETY: a live fast-pass header points at `length` readable bytes.
        return unsafe { new_heap_string(data, length) };
    }
    retain(handle);
    handle
}

/// Releases a handle. Null and fast-pass handles are ignored, and a
/// runtime-allocated one is freed when its last reference goes.
///
/// # Safety
///
/// `handle` must be null, fast-pass, or an owned handle not used again.
pub unsafe fn release(handle: HkString) {
    if handle.is_null() || is_reference(handle) {
        return;
    }
    // SAFETY: a runtime-allocated handle begins with a HeapString prefix.
    let heap = unsafe { &*handle.cast::<HeapString>() };
    if heap.refcount.fetch_sub(1, Ordering::Release) != 1 {
        return;
    }
    // Synchronise with every other release before freeing, as `Arc` does.
    fence(Ordering::Acquire);
    let flags = flags(handle);
    if flags & (STRING_FLAG_SLICE | STRING_FLAG_EXTERNAL) != 0 {
        // SAFETY: these flags mark a Backed allocation; this was its last
        // reference, so nothing else reads it.
        let backed = unsafe { handle.cast::<Backed>().read() };
        if let Some(release) = backed.release {
            // SAFETY: the callback and context were given together, and
            // this is the one call the contract promises.
            unsafe { release(backed.context) };
        }
        // SAFETY: the root is an owned reference this slice held.
        unsafe { self::release(backed.root) };
    }
    // SAFETY: this was the last reference, and the allocation came from
    // alloc (malloc).
    unsafe { free(handle.cast_mut().cast::<c_void>()) };
}

/// The bytes of a handle (`EMPTY` for the empty value).
///
/// # Safety
///
/// `handle` must be null or live.
pub unsafe fn data(handle: HkString) -> (*const u8, u32) {
    if handle.is_null() {
        return (EMPTY.as_ptr(), 0);
    }
    match fields(handle) {
        (_, 0) => (EMPTY.as_ptr(), 0),
        found => found,
    }
}

/// Returns a slice of `length` bytes starting at `start`. A slice of a heap
/// handle shares its bytes and holds a reference to its root. A slice of a
/// fast-pass handle is a copy. Bounds outside the handle are the caller's
/// bug, and abort.
///
/// # Safety
///
/// `handle` must be null or live.
pub unsafe fn slice(handle: HkString, start: u32, length: u32) -> HkString {
    // SAFETY: guaranteed by the caller.
    let (data, total) = unsafe { self::data(handle) };
    if start.checked_add(length).is_none_or(|end| end > total) {
        std::process::abort();
    }
    if length == 0 {
        return ptr::null();
    }
    // SAFETY: in range, checked above.
    let bytes = unsafe { data.add(start as usize) };
    if is_reference(handle) {
        // SAFETY: the bytes are readable for the call.
        return unsafe { new_heap_string(bytes, length) };
    }
    if length == total {
        retain(handle);
        return handle;
    }
    // Slices refer to the root, so chains never form.
    let root = if flags(handle) & STRING_FLAG_SLICE != 0 {
        // SAFETY: SLICE marks a Backed allocation.
        unsafe { (*handle.cast::<Backed>()).root }
    } else {
        handle
    };
    retain(root);
    new_backed(
        STRING_FLAG_SLICE,
        bytes,
        length,
        None,
        ptr::null_mut(),
        root,
    )
}

/// Returns an owned handle to the same text whose bytes are followed by a
/// NUL. A string that is already terminated is retained, and any other is
/// copied. Null returns null.
///
/// # Safety
///
/// `handle` must be null or live.
pub unsafe fn terminated(handle: HkString) -> HkString {
    if handle.is_null() {
        return ptr::null();
    }
    // Only inline heap strings are known to be terminated.
    if flags(handle) & (STRING_FLAG_REFERENCE | STRING_FLAG_SLICE | STRING_FLAG_EXTERNAL) == 0 {
        retain(handle);
        return handle;
    }
    let (data, length) = fields(handle);
    // SAFETY: a live handle points at `length` readable bytes.
    unsafe { new_heap_string(data, length) }
}

/// A string's bytes.
///
/// # Safety
///
/// `handle` must be null or live, and outlive the slice.
pub unsafe fn as_bytes<'a>(handle: HkString) -> &'a [u8] {
    // SAFETY: guaranteed by the caller.
    let (data, len) = unsafe { self::data(handle) };
    // SAFETY: a live handle points at `len` readable bytes.
    unsafe { core::slice::from_raw_parts(data, len as usize) }
}

/// A string's text.
///
/// # Safety
///
/// The same as [`as_bytes`]. The handle must also be a string and not
/// `bytes`, because the contents are taken to be valid UTF-8 unchecked.
pub unsafe fn as_str<'a>(handle: HkString) -> &'a str {
    // SAFETY: guaranteed by the caller.
    unsafe { core::str::from_utf8_unchecked(as_bytes(handle)) }
}

/// A new heap string holding `text` (null for ""). None if it is longer
/// than a string can be (`u32::MAX` bytes).
pub fn from_str(text: &str) -> Option<HkString> {
    let length = u32::try_from(text.len()).ok()?;
    // SAFETY: text is readable for its length.
    Some(unsafe { new_heap_string(text.as_ptr(), length) })
}
