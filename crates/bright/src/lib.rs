// SPDX-License-Identifier: MPL-2.0

//! libbright, the hkrt runtime.
//!
//! Everything exported from this crate is ABI that other libraries link
//! against, so it has to stay compatible forever. New functions can be
//! added, but an existing one is never removed or changed.

pub mod abi;
pub mod activation;
mod bridge;
pub mod buffer;
pub mod bytes;
pub mod error;
pub mod localized;
mod manifest;
pub mod object;
pub mod path;
pub mod pool;
pub mod reactor;
pub mod recoverable;
mod registry;
pub mod string;
pub mod time;
mod value;

use core::ffi::c_void;

unsafe extern "C" {
    fn malloc(size: usize) -> *mut c_void;
    fn free(ptr: *mut c_void);
}

/// Allocates memory that can be handed across the ABI boundary. Whoever
/// ends up owning it frees it with [`hk_free`].
///
/// Returns null only for a zero-sized request. Allocation failure aborts the
/// process.
#[unsafe(no_mangle)]
pub extern "C" fn hk_alloc(size: usize) -> *mut c_void {
    if size == 0 {
        return core::ptr::null_mut();
    }
    // SAFETY: malloc has no preconditions for a non-zero size.
    let ptr = unsafe { malloc(size) };
    if ptr.is_null() {
        std::process::abort();
    }
    ptr
}

/// Frees memory allocated by [`hk_alloc`]. Null is ignored.
///
/// # Safety
///
/// `ptr` must be null or a pointer returned by `hk_alloc` that has not been
/// freed.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_free(ptr: *mut c_void) {
    // SAFETY: guaranteed by the caller; free accepts null.
    unsafe { free(ptr) }
}
