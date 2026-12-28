// SPDX-License-Identifier: MPL-2.0

//! Buffer ABI types. A buffer is uniquely owned, writable memory.

use core::ffi::c_void;
use core::mem::size_of;

/// A buffer's header: four pointer-sized words, allocated only by the
/// runtime. It begins with the same documented prefix as a string header
/// (flags, length, data), followed by the capacity.
#[repr(C)]
#[derive(Debug)]
pub struct BufferHeader {
    pub reserved: [*mut c_void; 4],
}

/// A buffer handle. A buffer has one owner, who may write to it. Null is
/// the empty buffer, which has no capacity.
pub type HkBuffer = *mut BufferHeader;

/// The documented prefix of a buffer header. Owners may read it in place,
/// but only the runtime's functions change it.
#[repr(C)]
#[derive(Clone, Copy, Debug)]
pub struct BufferHeaderPrefix {
    pub flags: u32,
    pub length: u32,
    pub data: *mut u8,
    pub capacity: u32,
}

const _: () = assert!(size_of::<BufferHeaderPrefix>() <= size_of::<BufferHeader>());

/// Reads a buffer header's documented fields.
///
/// # Safety
///
/// `header` must point to a live buffer header.
pub unsafe fn buffer_header_prefix(header: *const BufferHeader) -> BufferHeaderPrefix {
    // SAFETY: every buffer header begins with the prefix (guaranteed by the
    // caller), and the prefix fits inside the header (asserted above).
    unsafe { header.cast::<BufferHeaderPrefix>().read() }
}
