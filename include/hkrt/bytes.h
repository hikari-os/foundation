/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * @file
 * Binary data: bytes and buffers. Included by hkrt.h.
 */
#ifndef HKRT_BYTES_H
#define HKRT_BYTES_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * A release callback for memory the caller owns.
 *
 * Called exactly once, on whichever thread releases the last reference.
 */
typedef void (*hk_release_fn)(void* context);

/* --- bytes --------------------------------------------------------------- */

/**
 * Immutable, reference-counted binary data: a string without the UTF-8
 * guarantee.
 *
 * It shares the string header (`hk_string_header`), and every `hk_string`
 * is a valid `hk_bytes`. The null handle is empty. Not necessarily
 * NUL-terminated. Lengths fit in 32 bits.
 */
typedef const hk_string_header* hk_bytes;

/**
 * A string viewed as bytes.
 *
 * This is the same handle, so there is no copy and no new reference:
 * release one or the other, not both.
 */
static inline hk_bytes hk_string_as_bytes(hk_string string) {
    return (hk_bytes)string;
}

/**
 * Copies `length` bytes.
 *
 * @return An owned handle (null when `length` is 0).
 */
hk_bytes hk_bytes_create(const void* data, uint32_t length);

/**
 * Fast-pass bytes over borrowed data, built in `header`.
 *
 * The handle is valid only as a borrowed input parameter while `header` and
 * `data` both live.
 *
 * @return The handle, or null when `length` is 0.
 */
hk_bytes hk_bytes_create_reference(hk_string_header* header,
                                   const void* data, uint32_t length);

/**
 * Wraps memory the caller owns without copying.
 *
 * The memory must stay valid and unchanged until `release(context)` is
 * called.
 *
 * @return An owned handle. When `length` is 0, `release` is called at once
 *         and null returned.
 */
hk_bytes hk_bytes_external(const void* data, uint32_t length,
                           hk_release_fn release, void* context);

/** Retains heap bytes, or copies fast-pass ones. */
hk_bytes hk_bytes_duplicate(hk_bytes bytes);

/** Releases an owned handle. Null and fast-pass handles are ignored. */
void hk_bytes_release(hk_bytes bytes);

/**
 * Returns the bytes.
 *
 * Empty bytes give a valid pointer and length 0.
 *
 * @param length If not null, receives the length.
 */
const uint8_t* hk_bytes_data(hk_bytes bytes, uint32_t* length);

/**
 * Returns an owned slice of `length` bytes at `start`.
 *
 * The slice shares heap bytes, and copies fast-pass ones.
 *
 * @warning Bounds outside the value abort.
 */
hk_bytes hk_bytes_slice(hk_bytes bytes, uint32_t start, uint32_t length);

/**
 * The same bytes as a string, after checking once that they are UTF-8.
 *
 * @param out Receives an owned handle (no copy, except for fast-pass
 *            input), or null on failure.
 * @return `HK_OK`, or `HK_INVALID_DATA` if the bytes are not UTF-8.
 */
hk_status hk_bytes_to_string(hk_bytes bytes, hk_string* out);

/* --- buffers ------------------------------------------------------------- */

/**
 * A buffer's header.
 *
 * It starts with `hk_buffer_header_prefix`; the rest is private to the
 * runtime.
 */
typedef struct hk_buffer_header {
    void* reserved[4];
} hk_buffer_header;

/**
 * A buffer: uniquely owned, writable memory with a length and a capacity.
 *
 * There is no reference count and no implicit copy. The null handle is the
 * empty buffer. Buffers are only ever created by the runtime.
 */
typedef hk_buffer_header* hk_buffer;

/**
 * The documented start of every buffer header.
 *
 * A buffer's owner may read it in place. Change it only through the
 * `hk_buffer_*` functions.
 */
typedef struct hk_buffer_header_prefix {
    uint32_t flags;
    uint32_t length;
    uint8_t* data;
    uint32_t capacity;
} hk_buffer_header_prefix;

/** An empty buffer with room for `capacity` bytes (null when 0). */
hk_buffer hk_buffer_create(uint32_t capacity);

/**
 * A buffer over writable memory the caller owns, holding `length` bytes,
 * with room for `capacity`.
 *
 * `release(context)` is called once, when the buffer is released or grows
 * beyond its capacity. When `capacity` is 0, `release` is called at once
 * and null returned.
 */
hk_buffer hk_buffer_external(void* data, uint32_t length, uint32_t capacity,
                             hk_release_fn release, void* context);

/** Releases a buffer and its memory. Null is ignored. */
void hk_buffer_release(hk_buffer buffer);

/**
 * Returns the buffer's memory.
 *
 * @param length   If not null, receives the length.
 * @param capacity If not null, receives the capacity.
 */
uint8_t* hk_buffer_data(hk_buffer buffer, uint32_t* length, uint32_t* capacity);

/**
 * Sets the length.
 *
 * Bytes newly included must have been written.
 *
 * @warning A length beyond the capacity aborts.
 */
void hk_buffer_set_length(hk_buffer buffer, uint32_t length);

/**
 * Ensures room for `additional` bytes beyond the length, possibly moving the
 * memory.
 *
 * The handle is unchanged unless `*buffer` was null.
 */
void hk_buffer_reserve(hk_buffer* buffer, uint32_t additional);

/** Turns a buffer into bytes in place, without copying, consuming it. */
hk_bytes hk_buffer_freeze(hk_buffer buffer);

/**
 * Turns bytes back into a buffer without copying, when nothing else holds
 * them and their memory is a frozen heap buffer's.
 *
 * @return The buffer, having consumed `bytes`. Otherwise null, leaving
 *         `bytes` untouched.
 */
hk_buffer hk_bytes_try_unique(hk_bytes bytes);

#ifdef __cplusplus
}
#endif

#endif /* HKRT_BYTES_H */
