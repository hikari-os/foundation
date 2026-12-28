// SPDX-License-Identifier: MPL-2.0

//! The runtime's buffer functions.
//!
//! A buffer is writable memory with exactly one owner. You fill it in, and
//! then usually freeze it into `bytes`.
//!
//! A buffer is a [`Backed`] allocation, the same thing external `bytes`
//! use, whose header holds the buffer prefix (flags, length, data,
//! capacity). Its memory is released by calling `release(context)`. For
//! memory the runtime allocated itself, `release` is [`free_heap_data`] and
//! the context is the data pointer. That is how the runtime tells its own
//! heap memory, which it may grow and may turn back into a buffer from
//! `bytes`, from external memory. Freezing rewrites the header in place as
//! a `bytes` header.

use core::ffi::c_void;
use core::mem::size_of;
use core::ptr;
use core::sync::atomic::{AtomicU32, Ordering};

use crate::abi::buffer::BufferHeaderPrefix;
use crate::abi::string::{STRING_FLAG_EXTERNAL, make_string_header, string_header_fields};
use crate::abi::{HkBuffer, HkBytes, StringHeader};

use crate::string::{Backed, Release};

unsafe extern "C" {
    fn realloc(ptr: *mut c_void, size: usize) -> *mut c_void;
}

/// Releases heap memory a buffer allocated.
unsafe extern "C" fn free_heap_data(context: *mut c_void) {
    // SAFETY: context is the data pointer, allocated with hk_alloc.
    unsafe { crate::hk_free(context) }
}

/// Whether a buffer's memory is the runtime's own heap memory, which is the
/// case when its release function is [`free_heap_data`].
fn is_heap(release: Option<Release>) -> bool {
    release.is_some_and(|f| ptr::fn_addr_eq(f, free_heap_data as Release))
}

/// The buffer's allocation.
fn backed(buffer: HkBuffer) -> *mut Backed {
    buffer.cast::<Backed>()
}

fn prefix(buffer: HkBuffer) -> *mut BufferHeaderPrefix {
    buffer.cast::<BufferHeaderPrefix>()
}

/// Allocates a buffer's header over `data`. The allocation is a [`Backed`]
/// whose string header is overwritten with the buffer prefix.
fn new_buffer(
    data: *mut u8,
    length: u32,
    capacity: u32,
    release: Release,
    context: *mut c_void,
) -> HkBuffer {
    const { assert!(size_of::<BufferHeaderPrefix>() <= size_of::<StringHeader>()) };
    let base = crate::hk_alloc(size_of::<Backed>()).cast::<Backed>();
    // SAFETY: base is fresh memory sized and aligned for a Backed; the
    // header is zeroed, then its prefix written as a buffer prefix.
    unsafe {
        base.write(Backed {
            header: make_string_header(0, 0, ptr::null()),
            refcount: AtomicU32::new(1),
            release: Some(release),
            context,
            root: ptr::null(),
        });
        base.cast::<BufferHeaderPrefix>().write(BufferHeaderPrefix {
            flags: 0,
            length,
            data,
            capacity,
        });
    }
    base.cast()
}

/// Creates an empty buffer with room for `capacity` bytes. Returns null (the
/// empty buffer) when `capacity` is 0.
#[unsafe(no_mangle)]
pub extern "C" fn hk_buffer_create(capacity: u32) -> HkBuffer {
    if capacity == 0 {
        return ptr::null_mut();
    }
    let data = crate::hk_alloc(capacity as usize);
    new_buffer(data.cast(), 0, capacity, free_heap_data, data)
}

/// Creates a buffer over writable memory the caller owns, holding `length`
/// bytes already, with room for `capacity`. The runtime calls
/// `release(context)` exactly once, when the buffer is released (or when it
/// grows beyond `capacity` and moves to heap memory), on whichever thread
/// does it. When `capacity` is 0 it calls `release` immediately and returns
/// null. `length` greater than `capacity` aborts.
///
/// # Safety
///
/// `data` must stay valid for reads and writes of `capacity` bytes, and be
/// used by nothing else, until `release` is called. `release` must be safe
/// to call from any thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_buffer_external(
    data: *mut u8,
    length: u32,
    capacity: u32,
    release: Release,
    context: *mut c_void,
) -> HkBuffer {
    if length > capacity {
        std::process::abort();
    }
    if capacity == 0 {
        // SAFETY: the one call the contract promises.
        unsafe { release(context) };
        return ptr::null_mut();
    }
    new_buffer(data, length, capacity, release, context)
}

/// Releases a buffer and its memory. Null is ignored.
///
/// # Safety
///
/// `buffer` must be null or an owned buffer not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_buffer_release(buffer: HkBuffer) {
    if buffer.is_null() {
        return;
    }
    // SAFETY: an owned buffer is a live Backed allocation, and nothing else
    // uses it.
    let backed = unsafe { backed(buffer).read() };
    if let Some(release) = backed.release {
        // SAFETY: the one call the contract promises.
        unsafe { release(backed.context) };
    }
    // SAFETY: allocated with hk_alloc, and no longer used.
    unsafe { crate::hk_free(buffer.cast()) };
}

/// Returns a pointer to the buffer's memory, and writes its length and
/// capacity through any non-null pointers. The empty buffer gives a valid
/// pointer, length 0 and capacity 0.
///
/// # Safety
///
/// `buffer` must be null or live; `length` and `capacity` must each be null
/// or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_buffer_data(
    buffer: HkBuffer,
    length: *mut u32,
    capacity: *mut u32,
) -> *mut u8 {
    let (data, len, cap) = if buffer.is_null() {
        (ptr::NonNull::<u8>::dangling().as_ptr(), 0, 0)
    } else {
        // SAFETY: a live buffer begins with the prefix.
        let p = unsafe { prefix(buffer).read() };
        (p.data, p.length, p.capacity)
    };
    if !length.is_null() {
        // SAFETY: guaranteed by the caller.
        unsafe { length.write(len) };
    }
    if !capacity.is_null() {
        // SAFETY: guaranteed by the caller.
        unsafe { capacity.write(cap) };
    }
    data
}

/// Sets how many bytes of the buffer's memory are in use. Bytes newly
/// included must have been written. A length beyond the capacity aborts.
///
/// # Safety
///
/// `buffer` must be null or live and owned (or exclusively borrowed) by the
/// caller.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_buffer_set_length(buffer: HkBuffer, length: u32) {
    if buffer.is_null() {
        if length != 0 {
            std::process::abort();
        }
        return;
    }
    let p = prefix(buffer);
    // SAFETY: a live buffer the caller may change.
    unsafe {
        if length > (*p).capacity {
            std::process::abort();
        }
        (*p).length = length;
    }
}

/// Ensures room for `additional` more bytes beyond the length, growing the
/// buffer (possibly moving its memory) if needed. The handle stays the same
/// unless `*buffer` was null, in which case a new buffer is written. Growth
/// beyond `u32::MAX` bytes aborts.
///
/// # Safety
///
/// `buffer` must be valid for reads and writes, holding null or a live buffer
/// owned (or exclusively borrowed) by the caller.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_buffer_reserve(buffer: *mut HkBuffer, additional: u32) {
    // SAFETY: guaranteed by the caller.
    let handle = unsafe { *buffer };
    if handle.is_null() {
        // SAFETY: guaranteed by the caller.
        unsafe { *buffer = hk_buffer_create(additional) };
        return;
    }
    let p = prefix(handle);
    // SAFETY: a live buffer the caller may change.
    let current = unsafe { *p };
    let Some(required) = current.length.checked_add(additional) else {
        std::process::abort();
    };
    if required <= current.capacity {
        return;
    }
    let capacity = required.max(current.capacity.saturating_mul(2)).max(64);
    let b = backed(handle);
    // SAFETY: a live buffer; release and context describe its memory.
    unsafe {
        if is_heap((*b).release) {
            let data = realloc((*b).context, capacity as usize);
            if data.is_null() {
                std::process::abort();
            }
            (*b).context = data;
            (*p).data = data.cast();
        } else {
            // External memory can't grow: move to the heap, and give the
            // caller's memory back.
            let data = crate::hk_alloc(capacity as usize);
            ptr::copy_nonoverlapping(current.data, data.cast(), current.length as usize);
            if let Some(release) = (*b).release {
                release((*b).context);
            }
            (*b).release = Some(free_heap_data);
            (*b).context = data;
            (*p).data = data.cast();
        }
        (*p).capacity = capacity;
    }
}

/// Turns a buffer into `bytes` in place, without copying, consuming it.
/// Returns an owned handle (null for an empty buffer, which is released).
///
/// # Safety
///
/// `buffer` must be null or an owned buffer, not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_buffer_freeze(buffer: HkBuffer) -> HkBytes {
    if buffer.is_null() {
        return ptr::null();
    }
    // SAFETY: a live, owned buffer.
    let current = unsafe { prefix(buffer).read() };
    if current.length == 0 {
        // SAFETY: owned and not used again.
        unsafe { hk_buffer_release(buffer) };
        return ptr::null();
    }
    // SAFETY: the buffer is owned, so rewriting its header (the bytes
    // header's creation) races with nothing; its reference count is 1.
    unsafe {
        (*backed(buffer)).header =
            make_string_header(STRING_FLAG_EXTERNAL, current.length, current.data);
        (*backed(buffer)).refcount.store(1, Ordering::Relaxed);
    }
    buffer.cast_const().cast()
}

/// Turns `bytes` back into a buffer without copying, if that is possible.
///
/// It is possible when nothing else holds a reference and the memory is the
/// runtime's own, which means the bytes came from freezing a heap buffer.
/// Then this consumes `bytes` and returns the buffer. Otherwise it returns
/// null and leaves `bytes` untouched. Empty `bytes` also give null, which
/// is the empty buffer.
///
/// # Safety
///
/// `bytes` must be null or an owned handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_bytes_try_unique(bytes: HkBytes) -> HkBuffer {
    if bytes.is_null() {
        return ptr::null_mut();
    }
    // SAFETY: a live handle.
    let fields = *string_header_fields(unsafe { &*bytes });
    if fields.flags != STRING_FLAG_EXTERNAL {
        return ptr::null_mut();
    }
    let b = bytes.cast_mut().cast::<Backed>();
    // SAFETY: EXTERNAL marks a Backed allocation.
    unsafe {
        if !is_heap((*b).release) || (*b).refcount.load(Ordering::Acquire) != 1 {
            return ptr::null_mut();
        }
        // The only reference is the caller's, so the memory is ours to
        // write; its capacity is its length (the rest is unknown).
        let buffer = b.cast::<BufferHeaderPrefix>();
        buffer.write(BufferHeaderPrefix {
            flags: 0,
            length: fields.length,
            data: fields.data.cast_mut(),
            capacity: fields.length,
        });
        buffer.cast()
    }
}
