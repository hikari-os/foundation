// SPDX-License-Identifier: MPL-2.0

//! The runtime's `bytes` functions.
//!
//! `bytes` is immutable, reference-counted binary data. It uses the same
//! representation as strings (see `string.rs`), without the UTF-8 rule.

use core::ffi::c_void;
use core::ptr;

use crate::abi::string::{STRING_FLAG_EXTERNAL, fast_pass_header};
use crate::abi::{HkBytes, HkString, Status, StringHeader, status};

use crate::string::{self, Release};

/// Creates `bytes` by copying `length` bytes. Returns an owned handle (null
/// when `length` is 0).
///
/// # Safety
///
/// `data` must be valid for reads of `length` bytes (it may be null when
/// `length` is 0).
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_bytes_create(data: *const u8, length: u32) -> HkBytes {
    // SAFETY: guaranteed by the caller.
    unsafe { string::new_heap_string(data, length) }
}

/// Initialises fast-pass `bytes` in caller-provided `header` over borrowed
/// `data`, and returns its handle (null, leaving `header` untouched, when
/// `length` is 0). Valid only as a borrowed input parameter while `header`
/// and `data` live and are not modified.
///
/// # Safety
///
/// `header` must be valid for writes; `data` must be valid for reads of
/// `length` bytes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_bytes_create_reference(
    header: *mut StringHeader,
    data: *const u8,
    length: u32,
) -> HkBytes {
    if length == 0 {
        return ptr::null();
    }
    // SAFETY: guaranteed by the caller.
    let slice = unsafe { core::slice::from_raw_parts(data, length as usize) };
    // SAFETY: guaranteed by the caller; the header's only write.
    unsafe { header.write(fast_pass_header(slice)) };
    header
}

/// Creates `bytes` over memory the caller owns, without copying. The runtime
/// calls `release(context)` exactly once, when the last reference is
/// released, on whichever thread releases it. When `length` is 0 it calls
/// `release` immediately and returns null.
///
/// # Safety
///
/// `data` must stay valid for reads of `length` bytes, and must not change,
/// until `release` is called. `release` must be safe to call from any
/// thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_bytes_external(
    data: *const u8,
    length: u32,
    release: Release,
    context: *mut c_void,
) -> HkBytes {
    if length == 0 {
        // SAFETY: the one call the contract promises.
        unsafe { release(context) };
        return ptr::null();
    }
    string::new_backed(
        STRING_FLAG_EXTERNAL,
        data,
        length,
        Some(release),
        context,
        ptr::null(),
    )
}

/// Returns an owned handle to the same bytes: retains a heap handle, or
/// copies fast-pass bytes.
///
/// # Safety
///
/// `bytes` must be null or live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_bytes_duplicate(bytes: HkBytes) -> HkBytes {
    // SAFETY: guaranteed by the caller.
    unsafe { string::duplicate(bytes) }
}

/// Releases an owned handle. Null and fast-pass handles are ignored.
///
/// # Safety
///
/// `bytes` must be null, fast-pass, or owned and not used again.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_bytes_release(bytes: HkBytes) {
    // SAFETY: guaranteed by the caller.
    unsafe { string::release(bytes) }
}

/// Returns a pointer to the bytes and, if `length` is not null, writes their
/// length. Empty `bytes` give a valid pointer and length 0.
///
/// # Safety
///
/// `bytes` must be null or live; `length` must be null or valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_bytes_data(bytes: HkBytes, length: *mut u32) -> *const u8 {
    // SAFETY: guaranteed by the caller.
    let (data, len) = unsafe { string::data(bytes) };
    if !length.is_null() {
        // SAFETY: guaranteed by the caller.
        unsafe { length.write(len) };
    }
    data
}

/// Returns an owned slice of `length` bytes at `start`, sharing the bytes of
/// a heap handle (copying fast-pass ones). Bounds outside the value abort.
///
/// # Safety
///
/// `bytes` must be null or live.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_bytes_slice(bytes: HkBytes, start: u32, length: u32) -> HkBytes {
    // SAFETY: guaranteed by the caller.
    unsafe { string::slice(bytes, start, length) }
}

/// Views `bytes` as a string: checks that they are UTF-8 and writes an owned
/// handle to the same bytes (no copy, except for fast-pass input) to `*out`.
/// Returns `HK_INVALID_DATA`, writing null, if they are not UTF-8.
///
/// # Safety
///
/// `bytes` must be null or live; `out` must be valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_bytes_to_string(bytes: HkBytes, out: *mut HkString) -> Status {
    if out.is_null() {
        std::process::abort();
    }
    // SAFETY: guaranteed by the caller.
    let (data, length) = unsafe { string::data(bytes) };
    // SAFETY: a live handle points at `length` readable bytes.
    let slice = unsafe { core::slice::from_raw_parts(data, length as usize) };
    if core::str::from_utf8(slice).is_err() {
        // SAFETY: out is valid for writes.
        unsafe { out.write(ptr::null()) };
        return status::INVALID_DATA;
    }
    // SAFETY: bytes is live; out is valid for writes.
    unsafe { out.write(string::duplicate(bytes)) };
    status::OK
}
