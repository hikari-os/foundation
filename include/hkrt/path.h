/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * @file
 * Paths: `hk_path` (Hikari.Foundation.Path). Included by hkrt.h.
 *
 * A path is a bag of bytes, not a string: the platform's own on Unix
 * (anything but NUL) and WTF-8 on Windows (UTF-8 extended to keep unpaired
 * surrogates, so any UTF-16 name survives). Operations follow Rust's
 * std::path, so drive letters, UNC paths and `\\?\` behave the same in
 * every language.
 *
 * These are the members of the struct Hikari.Foundation.Path; the same
 * operations are on the factory's IPathStatics interface, for languages
 * that only know metadata.
 *
 * `hk_path` is opaque to projections but not to C, so every function
 * validates the paths it receives (no NUL, and on Windows valid WTF-8) and
 * returns `HK_INVALID_DATA` for one that isn't; so must anything that makes
 * a system call with a path built here. Results are written through
 * out-parameters, and owned: release a path with `hk_path_release`, text
 * with `hk_string_release`.
 */
#ifndef HKRT_PATH_H
#define HKRT_PATH_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * A path: its bytes.
 *
 * Copy one with `hk_path_duplicate`, release it with `hk_path_release`. The
 * all-zero value is the empty path.
 */
typedef struct hk_path {
    hk_bytes bytes;
} hk_path;

/** The first error of PathErrors: the bytes aren't a path. */
#define HK_PATH_INVALID_PATH 1

/**
 * A path from text, sharing its bytes.
 *
 * @return `HK_PATH_INVALID_PATH` (writing the empty path) if the text holds
 *         a NUL.
 */
hk_status hk_path_from_string(hk_string s, hk_path* out);

/**
 * A path from the platform's own bytes, sharing them.
 *
 * @return `HK_PATH_INVALID_PATH` (writing the empty path) if they hold a
 *         NUL, or on Windows aren't valid WTF-8.
 */
hk_status hk_path_from_bytes(hk_bytes bytes, hk_path* out);

/** The path's bytes, sharing them. */
hk_status hk_path_as_bytes(const hk_path* path, hk_bytes* out);

/**
 * `other` appended to `base` after a separator.
 *
 * If `other` is absolute, it replaces `base` (as std::path::Path::join).
 */
hk_status hk_path_join(const hk_path* base, const hk_path* other,
                       hk_path* out);

/**
 * Everything before the last component, sharing the path's bytes.
 *
 * @param present Receives false (and `*out` the empty path) for a root or
 *                an empty path.
 */
hk_status hk_path_parent(const hk_path* path, hk_path* out, bool* present);

/**
 * The last component, sharing the path's bytes.
 *
 * @param present Receives false for a root, `..` and an empty path.
 */
hk_status hk_path_file_name(const hk_path* path, hk_path* out, bool* present);

/**
 * What follows the last `.` of the file name, without it.
 *
 * @param present Receives false without one, for a name that only starts
 *                with one (.profile), and when it isn't valid Unicode.
 */
hk_status hk_path_extension(const hk_path* path, hk_string* out,
                            bool* present);

/** Whether the path names a location regardless of the working directory. */
hk_status hk_path_is_absolute(const hk_path* path, bool* out);

/**
 * The path as text.
 *
 * @param present Receives false if the path isn't valid Unicode.
 */
hk_status hk_path_to_string(const hk_path* path, hk_string* out,
                            bool* present);

/** The path as text, anything that isn't valid Unicode replaced by U+FFFD. */
hk_status hk_path_to_string_lossy(const hk_path* path, hk_string* out);

/** A copy of `src`, sharing its bytes. */
void hk_path_duplicate(const hk_path* src, hk_path* out);

/** Releases the path's bytes and leaves it empty. Null is ignored. */
void hk_path_release(hk_path* path);

#ifdef __cplusplus
}
#endif

#endif /* HKRT_PATH_H */
