// SPDX-License-Identifier: MPL-2.0

//! The runtime's string functions.
//!
//! The representation itself lives in the hkstring crate, because `bytes`,
//! frozen buffers and the other foundation libraries all share it. Only
//! libbright exports these functions.

use core::ptr;

pub(crate) use hkstring::{
    Backed, Release, data, duplicate, new_backed, new_heap_string, release, slice,
};

use crate::abi::string::fast_pass_header;
use crate::abi::{HkString, Status, StringHeader, status};

/// Creates a heap string by copying `length` bytes, which must be valid
/// UTF-8. On success writes an owned handle (null for an empty string) to
/// `*out` and returns `HK_OK`. Returns `HK_INVALID_DATA` for invalid UTF-8,
/// leaving `*out` null.
///
/// # Safety
///
/// `bytes` must be valid for reads of `length` bytes (it may be null when
/// `length` is 0). `out` must be valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_string_create(
    bytes: *const u8,
    length: u32,
    out: *mut HkString,
) -> Status {
    if out.is_null() {
        std::process::abort();
    }
    let slice = if length == 0 {
        &[][..]
    } else {
        // SAFETY: guaranteed by the caller.
        unsafe { core::slice::from_raw_parts(bytes, length as usize) }
    };
    if core::str::from_utf8(slice).is_err() {
        // SAFETY: out is valid for writes (checked non-null above).
        unsafe { out.write(ptr::null()) };
        return status::INVALID_DATA;
    }
    // SAFETY: slice covers exactly these bytes; out is valid for writes.
    unsafe { out.write(new_heap_string(slice.as_ptr(), length)) };
    status::OK
}

/// Creates a heap string by copying `length` bytes without checking them.
/// Returns an owned handle (null for an empty string).
///
/// # Safety
///
/// `bytes` must be valid for reads of `length` bytes and **must be valid
/// UTF-8**. Everything that reads a string relies on that without checking.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_string_create_unchecked(bytes: *const u8, length: u32) -> HkString {
    // SAFETY: guaranteed by the caller.
    unsafe { new_heap_string(bytes, length) }
}

/// Initialises a fast-pass string in caller-provided `header`, pointing at
/// borrowed `bytes` (which need not be NUL-terminated), and returns its
/// handle. Returns null, leaving `header` untouched, for an empty string.
///
/// The handle is valid only as a borrowed input parameter while `header` and
/// `bytes` live and are not modified. Nothing is allocated, and the bytes are
/// not checked.
///
/// # Safety
///
/// `header` must be valid for writes. `bytes` must be valid for reads of
/// `length` bytes and must be valid UTF-8.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_string_create_reference(
    header: *mut StringHeader,
    bytes: *const u8,
    length: u32,
) -> HkString {
    if length == 0 {
        return ptr::null();
    }
    // SAFETY: bytes is valid for `length` reads (guaranteed by the caller).
    let slice = unsafe { core::slice::from_raw_parts(bytes, length as usize) };
    // SAFETY: header is valid for writes (guaranteed by the caller). This is
    // the header's creation, the only time it is ever written.
    unsafe { header.write(fast_pass_header(slice)) };
    header
}

/// Returns an owned handle to the same text: retains a heap string, or
/// copies a fast-pass string into a new heap string. Null (the empty string)
/// returns null.
///
/// # Safety
///
/// `string` must be null or a live string handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_string_duplicate(string: HkString) -> HkString {
    // SAFETY: guaranteed by the caller.
    unsafe { duplicate(string) }
}

/// Releases an owned handle. Null and fast-pass handles are ignored (a
/// fast-pass string is never owned by the runtime).
///
/// # Safety
///
/// `string` must be null, a fast-pass handle, or an owned heap handle that is
/// not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_string_release(string: HkString) {
    // SAFETY: guaranteed by the caller.
    unsafe { release(string) }
}

/// Returns a pointer to the string's bytes and, if `length` is not null,
/// writes their length to it. The empty string (null handle, or any string of
/// length 0) yields a pointer to a NUL byte and length 0.
///
/// The bytes are valid UTF-8, but they are not necessarily followed by a
/// NUL. Call [`hk_string_terminated`] first if you need a C string.
///
/// # Safety
///
/// `string` must be null or a live string handle; `length` must be null or
/// valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_string_buffer(string: HkString, length: *mut u32) -> *const u8 {
    // SAFETY: guaranteed by the caller.
    let (data, len) = unsafe { data(string) };
    if !length.is_null() {
        // SAFETY: guaranteed by the caller.
        unsafe { length.write(len) };
    }
    data
}

/// Returns an owned handle to the same text whose bytes are followed by a
/// NUL. If the string is already terminated it is retained, and otherwise
/// it is copied. Null returns null, which is still fine as a C string,
/// since `hk_string_buffer(NULL)` is `""`.
///
/// # Safety
///
/// `string` must be null or a live string handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_string_terminated(string: HkString) -> HkString {
    // SAFETY: guaranteed by the caller.
    unsafe { hkstring::terminated(string) }
}

/// Returns an owned slice of `length` bytes starting at byte `start`. A
/// slice of a heap string shares its bytes, and a slice of a fast-pass
/// string is a copy. Both ends must lie within the string and on code point
/// boundaries. Anything else is a contract violation and aborts.
///
/// # Safety
///
/// `string` must be null or a live string handle.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_string_slice(string: HkString, start: u32, length: u32) -> HkString {
    // SAFETY: guaranteed by the caller.
    let (data, total) = unsafe { data(string) };
    let is_boundary = |at: u32| {
        // UTF-8 continuation bytes are 0b10xx_xxxx.
        // SAFETY: at < total, so in range.
        at == 0 || at >= total || unsafe { *data.add(at as usize) } & 0xC0 != 0x80
    };
    if !is_boundary(start) || !is_boundary(start.saturating_add(length)) {
        std::process::abort();
    }
    // SAFETY: guaranteed by the caller; bounds are checked inside.
    unsafe { slice(string, start, length) }
}
