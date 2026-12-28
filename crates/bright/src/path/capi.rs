// SPDX-License-Identifier: MPL-2.0

//! The C functions of [`super`] (`hkrt/path.h`).

use super::*;

/// Writes a copy of `src`, sharing its bytes, to `out`.
///
/// # Safety
///
/// `src` must point to a path; `out` must be valid for writes.
unsafe fn duplicate_into(src: *const HkPath, out: *mut HkPath) -> Status {
    // SAFETY: guaranteed by the caller.
    unsafe {
        out.write(HkPath {
            bytes: hk_bytes_duplicate((*src).bytes),
        })
    };
    status::OK
}

/// Writes the part of `path` that `select` picks to `out`, sharing the
/// path's bytes, and sets `*present`. If `select` picks nothing, `*present`
/// is false and `out` is an empty path.
///
/// # Safety
///
/// `path` must point to a path; `out` and `present` must be valid for writes.
unsafe fn part(
    path: *const HkPath,
    out: *mut HkPath,
    present: *mut bool,
    select: for<'a> fn(&'a Path) -> Option<&'a Path>,
) -> Status {
    if out.is_null() || present.is_null() {
        std::process::abort();
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        out.write(HkPath {
            bytes: core::ptr::null(),
        });
        present.write(false);
        let Some(bytes) = checked(path) else {
            return status::INVALID_DATA;
        };
        if let Some(found) = select(Path::new(os(bytes))) {
            let (start, len) = range_in(bytes, found.as_os_str().as_encoded_bytes());
            out.write(HkPath {
                bytes: hk_bytes_slice((*path).bytes, start, len),
            });
            present.write(true);
        }
    }
    status::OK
}

/// Writes the text `select` makes of the path to `out`.
///
/// # Safety
///
/// `path` must point to a path; `out` and `present` must be valid for writes.
unsafe fn text(
    path: *const HkPath,
    out: *mut HkString,
    present: *mut bool,
    select: fn(&Path) -> Option<String>,
) -> Status {
    if out.is_null() || present.is_null() {
        std::process::abort();
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        out.write(core::ptr::null());
        present.write(false);
        let Some(bytes) = checked(path) else {
            return status::INVALID_DATA;
        };
        if let Some(text) = select(Path::new(os(bytes))) {
            out.write(hk_string_create_unchecked(
                text.as_ptr(),
                length(text.len()),
            ));
            present.write(true);
        }
    }
    status::OK
}

/// Makes a path from text, sharing its bytes. Returns `HK_PATH_INVALID_PATH`
/// (writing an empty path) if the text holds a NUL.
///
/// # Safety
///
/// `s` must be null or a live string; `out` must be valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_path_from_string(s: HkString, out: *mut HkPath) -> Status {
    // SAFETY: a string is bytes; guaranteed by the caller.
    unsafe { hk_path_from_bytes(s, out) }
}

/// Makes a path from the platform's own bytes (WTF-8 on Windows), sharing
/// them. Returns `HK_PATH_INVALID_PATH` (writing an empty path) if they hold
/// a NUL, or on Windows aren't valid WTF-8.
///
/// # Safety
///
/// `bytes` must be null or live; `out` must be valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_path_from_bytes(bytes: HkBytes, out: *mut HkPath) -> Status {
    if out.is_null() {
        std::process::abort();
    }
    // SAFETY: a live handle (guaranteed by the caller).
    let slice = unsafe {
        let mut len = 0;
        let data = hk_bytes_data(bytes, &mut len);
        core::slice::from_raw_parts(data, len as usize)
    };
    if !is_valid(slice) {
        // SAFETY: out is valid for writes.
        unsafe {
            out.write(HkPath {
                bytes: core::ptr::null(),
            })
        };
        return HK_PATH_INVALID_PATH;
    }
    // SAFETY: as above; shares heap bytes, copies fast-pass ones.
    unsafe {
        out.write(HkPath {
            bytes: hk_bytes_duplicate(bytes),
        })
    };
    status::OK
}

/// Gets a path's bytes, shared and not copied. Returns `HK_INVALID_DATA`
/// for an invalid path.
///
/// # Safety
///
/// `path` must point to a path; `out` must be valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_path_as_bytes(path: *const HkPath, out: *mut HkBytes) -> Status {
    if out.is_null() {
        std::process::abort();
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        out.write(core::ptr::null());
        if checked(path).is_none() {
            return status::INVALID_DATA;
        }
        out.write(hk_bytes_duplicate((*path).bytes));
    }
    status::OK
}

/// Joins two paths: `base`, a separator, then `other`. If `other` is
/// absolute it replaces `base`, as with `std::path::Path::join`. Returns
/// `HK_INVALID_DATA` for an invalid path.
///
/// # Safety
///
/// `base` and `other` must point to paths; `out` must be valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_path_join(
    base: *const HkPath,
    other: *const HkPath,
    out: *mut HkPath,
) -> Status {
    if out.is_null() {
        std::process::abort();
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        out.write(HkPath {
            bytes: core::ptr::null(),
        });
        let (Some(a), Some(b)) = (checked(base), checked(other)) else {
            return status::INVALID_DATA;
        };
        // Joining onto an empty path gives the other path, so share its
        // bytes.
        if a.is_empty() {
            return duplicate_into(other, out);
        }
        let joined = Path::new(os(a))
            .join(os(b))
            .into_os_string()
            .into_encoded_bytes();
        out.write(HkPath {
            bytes: hk_bytes_create(joined.as_ptr(), length(joined.len())),
        });
    }
    status::OK
}

/// Gets everything before the last component, sharing the path's bytes.
/// A root and an empty path have no parent, and for them `*present` is
/// false.
///
/// # Safety
///
/// `path` must point to a path; `out` and `present` must be valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_path_parent(
    path: *const HkPath,
    out: *mut HkPath,
    present: *mut bool,
) -> Status {
    // SAFETY: guaranteed by the caller.
    unsafe { part(path, out, present, Path::parent) }
}

/// Gets the last component, sharing the path's bytes. There is none for a
/// root, for a path ending in `..` and for an empty path, and for them
/// `*present` is false.
///
/// # Safety
///
/// `path` must point to a path; `out` and `present` must be valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_path_file_name(
    path: *const HkPath,
    out: *mut HkPath,
    present: *mut bool,
) -> Status {
    fn file_name(path: &Path) -> Option<&Path> {
        path.file_name().map(Path::new)
    }
    // SAFETY: guaranteed by the caller.
    unsafe { part(path, out, present, file_name) }
}

/// Gets the extension: what follows the last `.` of the file name, as a
/// string. `*present` is false if the name has no `.`, if its only `.` is
/// the first character, or if the extension isn't valid Unicode.
///
/// # Safety
///
/// `path` must point to a path; `out` and `present` must be valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_path_extension(
    path: *const HkPath,
    out: *mut HkString,
    present: *mut bool,
) -> Status {
    // SAFETY: guaranteed by the caller.
    unsafe {
        text(path, out, present, |p| {
            p.extension().and_then(OsStr::to_str).map(str::to_owned)
        })
    }
}

/// Gets the path as text if it is valid Unicode. Otherwise `*present` is
/// false.
///
/// # Safety
///
/// `path` must point to a path; `out` and `present` must be valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_path_to_string(
    path: *const HkPath,
    out: *mut HkString,
    present: *mut bool,
) -> Status {
    // SAFETY: guaranteed by the caller.
    unsafe { text(path, out, present, |p| p.to_str().map(str::to_owned)) }
}

/// Gets the path as text, with anything that isn't valid Unicode replaced
/// by U+FFFD.
///
/// # Safety
///
/// `path` must point to a path; `out` must be valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_path_to_string_lossy(
    path: *const HkPath,
    out: *mut HkString,
) -> Status {
    let mut present = false;
    // SAFETY: guaranteed by the caller.
    unsafe {
        text(path, out, &mut present, |p| {
            Some(p.as_os_str().to_string_lossy().into_owned())
        })
    }
}

/// Whether the path is absolute, meaning it names the same location
/// whatever the working directory is.
///
/// # Safety
///
/// `path` must point to a path; `out` must be valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_path_is_absolute(path: *const HkPath, out: *mut bool) -> Status {
    if out.is_null() {
        std::process::abort();
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        out.write(false);
        let Some(bytes) = checked(path) else {
            return status::INVALID_DATA;
        };
        out.write(Path::new(os(bytes)).is_absolute());
    }
    status::OK
}

/// Writes a copy of `src` (sharing its bytes) to `out`.
///
/// # Safety
///
/// `src` must point to a path; `out` must be valid for writes.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_path_duplicate(src: *const HkPath, out: *mut HkPath) {
    if out.is_null() || src.is_null() {
        std::process::abort();
    }
    // SAFETY: guaranteed by the caller.
    unsafe { duplicate_into(src, out) };
}

/// Releases a path's bytes and leaves it empty. Null is ignored.
///
/// # Safety
///
/// `path` must be null or point to a path this caller owns.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_path_release(path: *mut HkPath) {
    if path.is_null() {
        return;
    }
    // SAFETY: guaranteed by the caller.
    unsafe {
        hk_bytes_release((*path).bytes);
        (*path).bytes = core::ptr::null();
    }
}
