// SPDX-License-Identifier: MPL-2.0

//! `Hikari.Foundation.Path`: the `hk_path_*` functions.
//!
//! These are the functions themselves. Languages that only work from
//! metadata reach them through the `IPathStatics` factory, which belongs to
//! the `Hikari.Foundation` library and isn't here.
//!
//! A path is a bag of bytes. On Unix they are the platform's own bytes,
//! which can be anything but NUL. On Windows they are WTF-8. That is also
//! how Rust's `OsStr` holds paths, so the operations here are
//! `std::path`'s. Drive letters, UNC paths and `\\?\` behave on Windows
//! the way Rust's standard library says they do, and every language gets
//! that same behaviour. The Windows code is behind `cfg(windows)` and isn't
//! tested by CI, because there is no CI for Windows yet. The Unix behaviour
//! is the tested one.
//!
//! Language projections treat the struct as opaque, but C code can see its
//! field and put anything there. So every function validates the paths it
//! receives, and fails with `HK_INVALID_DATA` for one that holds a NUL or,
//! on Windows, isn't valid WTF-8. The constructors fail with
//! `HK_PATH_INVALID_PATH` instead, which is the first error of
//! `PathErrors`.

pub mod capi;

use std::ffi::OsStr;
use std::path::Path;

use crate::abi::{HkBytes, HkString, Status, status};

use crate::bytes::hk_bytes_slice;
use crate::bytes::{hk_bytes_create, hk_bytes_data, hk_bytes_duplicate, hk_bytes_release};
use crate::string::hk_string_create_unchecked;

/// The status the constructors return for bytes that aren't a valid path.
pub const HK_PATH_INVALID_PATH: Status = 1;

/// A path, which is just its bytes. This is `hk_path` in `hkrt/path.h`,
/// and its layout is part of the ABI.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct HkPath {
    pub bytes: HkBytes,
}

// --- The operations, on bytes --------------------------------------------------------

/// Whether `bytes` are WTF-8.
///
/// WTF-8 is UTF-8 that may also hold unpaired surrogates, as three-byte
/// sequences. It never holds a high surrogate followed by a low one,
/// because that pair has to be written as one four-byte sequence. Only
/// Windows needs this, but it is compiled everywhere so that it can be
/// tested everywhere.
pub(crate) fn is_wtf8(bytes: &[u8]) -> bool {
    let mut i = 0;
    let mut after_high = false;
    while i < bytes.len() {
        let lead = bytes[i];
        let (len, mut cp) = match lead {
            0x00..=0x7F => (1, u32::from(lead)),
            0xC2..=0xDF => (2, u32::from(lead & 0x1F)),
            0xE0..=0xEF => (3, u32::from(lead & 0x0F)),
            0xF0..=0xF4 => (4, u32::from(lead & 0x07)),
            _ => return false,
        };
        if i + len > bytes.len() {
            return false;
        }
        for &next in &bytes[i + 1..i + len] {
            if next & 0xC0 != 0x80 {
                return false;
            }
            cp = (cp << 6) | u32::from(next & 0x3F);
        }
        let min = [0, 0, 0x80, 0x800, 0x1_0000][len];
        if cp < min || cp > 0x10_FFFF {
            return false;
        }
        let high = (0xD800..0xDC00).contains(&cp);
        let low = (0xDC00..0xE000).contains(&cp);
        if after_high && low {
            return false;
        }
        after_high = high;
        i += len;
    }
    true
}

/// Whether `bytes` can be a path: no NUL, and on Windows valid WTF-8.
pub(crate) fn is_valid(bytes: &[u8]) -> bool {
    !bytes.contains(&0) && (cfg!(not(windows)) || is_wtf8(bytes))
}

/// `bytes` as the platform's string type.
///
/// # Safety
///
/// `bytes` must satisfy [`is_valid`].
unsafe fn os(bytes: &[u8]) -> &OsStr {
    // SAFETY: valid per platform (the caller's contract): any bytes without
    // NUL on Unix, WTF-8 on Windows, which is what `OsStr` encodes.
    unsafe { OsStr::from_encoded_bytes_unchecked(bytes) }
}

/// Where `part` lies in `whole`, as a start and a length. `part` must be a
/// sub-slice of `whole`.
fn range_in(whole: &[u8], part: &[u8]) -> (u32, u32) {
    // An empty part has no meaningful address.
    if part.is_empty() {
        return (0, 0);
    }
    let start = part.as_ptr() as usize - whole.as_ptr() as usize;
    debug_assert!(start + part.len() <= whole.len());
    (start as u32, part.len() as u32)
}

/// A path's bytes, borrowed from `path`, if it is valid.
///
/// # Safety
///
/// `path` must be null or point to a path whose bytes are live.
unsafe fn checked<'a>(path: *const HkPath) -> Option<&'a [u8]> {
    if path.is_null() {
        return None;
    }
    // SAFETY: guaranteed by the caller.
    let bytes = unsafe { (*path).bytes };
    // SAFETY: a live handle (null is empty); the data lives as long as it.
    let slice = unsafe {
        let mut len = 0;
        let data = hk_bytes_data(bytes, &mut len);
        core::slice::from_raw_parts(data, len as usize)
    };
    is_valid(slice).then_some(slice)
}

/// Converts a length to `u32`, aborting the process if it doesn't fit.
fn length(len: usize) -> u32 {
    u32::try_from(len).unwrap_or_else(|_| std::process::abort())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn wtf8_accepts_surrogates_but_not_pairs() {
        assert!(is_wtf8(b"plain"));
        assert!(is_wtf8("héllo \u{1F600}".as_bytes()));
        // A lone high surrogate (U+D800), a lone low one (U+DC00).
        assert!(is_wtf8(&[0xED, 0xA0, 0x80]));
        assert!(is_wtf8(&[0xED, 0xB0, 0x80]));
        // Low then high is fine; high then low is a pair, which must be
        // the four-byte form.
        assert!(is_wtf8(&[0xED, 0xB0, 0x80, 0xED, 0xA0, 0x80]));
        assert!(!is_wtf8(&[0xED, 0xA0, 0x80, 0xED, 0xB0, 0x80]));
        assert!(is_wtf8(&[0xF0, 0x90, 0x80, 0x80]));
        // Overlong, truncated, out of range, stray continuation.
        assert!(!is_wtf8(&[0xC0, 0x80]));
        assert!(!is_wtf8(&[0xE0, 0x80, 0x80]));
        assert!(!is_wtf8(&[0xE2, 0x82]));
        assert!(!is_wtf8(&[0xF4, 0x90, 0x80, 0x80]));
        assert!(!is_wtf8(&[0x80]));
        assert!(!is_wtf8(&[0xFF]));
    }

    #[test]
    fn paths_have_no_nul() {
        assert!(is_valid(b""));
        assert!(is_valid(b"/usr/lib"));
        assert!(!is_valid(b"a\0b"));
        // Bytes that aren't UTF-8 are paths on Unix.
        #[cfg(unix)]
        assert!(is_valid(&[b'a', 0xFF, 0xFE]));
        #[cfg(windows)]
        assert!(!is_valid(&[b'a', 0xFF, 0xFE]));
    }
}
