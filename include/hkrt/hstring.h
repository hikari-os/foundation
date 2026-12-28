/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * @file
 * Strings: `hk_string`. Included by hkrt.h.
 */
#ifndef HKRT_HSTRING_H
#define HKRT_HSTRING_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * The string header.
 *
 * Callers allocate one to build a fast-pass string, which borrows the
 * caller's bytes instead of copying them. It begins with the documented
 * prefix, `hk_string_header_prefix`, which anyone may read in place. The
 * remaining words are private to the runtime.
 */
typedef struct hk_string_header {
    void* reserved[4];
} hk_string_header;

/** The documented start of every string header. */
typedef struct hk_string_header_prefix {
    uint32_t       flags;
    uint32_t       length;
    const uint8_t* data;
} hk_string_header_prefix;

/**
 * A string handle: immutable, reference counted, valid UTF-8.
 *
 * The null handle is the empty string. Lengths are in bytes and fit in 32
 * bits.
 *
 * Strings are not necessarily NUL-terminated. Call `hk_string_terminated`
 * when you need a C string. Fast-pass strings point at bytes the caller
 * owns, and are valid only as borrowed input parameters.
 */
typedef const hk_string_header* hk_string;

/**
 * Creates a heap string by copying `length` bytes, which must be valid UTF-8.
 *
 * @param bytes May be null when `length` is 0.
 * @param out   Receives an owned handle (null for an empty string), or null
 *              on failure. Must not be null.
 * @return `HK_OK`, or `HK_INVALID_DATA` for invalid UTF-8.
 */
hk_status hk_string_create(const char* bytes, uint32_t length, hk_string* out);

/**
 * Creates a heap string by copying `length` bytes without checking them.
 *
 * @warning The bytes MUST be valid UTF-8; every consumer relies on it.
 * @return An owned handle (null for an empty string).
 */
hk_string hk_string_create_unchecked(const char* bytes, uint32_t length);

/**
 * Initialises a fast-pass string in `header`, pointing at `bytes`, without
 * allocating or checking them.
 *
 * The bytes must be valid UTF-8 and need not be NUL-terminated.
 *
 * The handle is valid only as a borrowed input parameter while `header` and
 * `bytes` live and are not modified. Never release it.
 *
 * @return The handle, or null (leaving `header` untouched) when `length` is
 *         0.
 */
hk_string hk_string_create_reference(hk_string_header* header,
                                     const char* bytes,
                                     uint32_t length);

/** The prefix's flags for a fast-pass string (part of the frozen prefix). */
#define HK_STRING_FLAG_REFERENCE 1u

/**
 * A header with the fast-pass prefix filled in and the private words zero.
 *
 * This is what `HK_STRING_LITERAL` and `hk_string_literal` build. It has the
 * same size and layout as `hk_string_header`, and in C++ it converts to the
 * handle.
 */
typedef struct hk_string_literal_header {
    uint32_t    flags;
    uint32_t    length;
    const char* data;
    void*       reserved[sizeof(void*) == 8 ? 2 : 1];
#ifdef __cplusplus
    operator hk_string() const noexcept { return reinterpret_cast<hk_string>(this); }
#endif
} hk_string_literal_header;
#ifdef __cplusplus
static_assert(sizeof(hk_string_literal_header) == sizeof(hk_string_header),
              "hk_string_literal_header is a hk_string_header");
#else
_Static_assert(sizeof(hk_string_literal_header) == sizeof(hk_string_header),
               "hk_string_literal_header is a hk_string_header");

/**
 * A fast-pass string for a string literal, built without a call.
 *
 * It works only on a literal, because the length is taken from its sizeof.
 * The macro expands to a compound literal holding the header. Inside a
 * function that lives until the end of the enclosing block, so pass it as a
 * borrowed input. At file scope it lives for the whole program and can
 * initialize static handles:
 *
 * @code
 * static const hk_string greeting = HK_STRING_LITERAL("hello");
 * hkl10n_canonicalize(HK_STRING_LITERAL("EN-us"), &out);
 * @endcode
 *
 * The literal must be valid UTF-8. Never release it. In C++, use
 * `hk_string_literal`.
 */
#define HK_STRING_LITERAL(lit)                                              \
    ((hk_string) & (const hk_string_literal_header){                        \
        HK_STRING_FLAG_REFERENCE, (uint32_t)(sizeof("" lit "") - 1), ("" lit ""), {0}})
#endif

/**
 * Returns an owned handle to the same text.
 *
 * It retains a heap string, or copies a fast-pass string into a new heap
 * string. Call this to keep a string beyond a call.
 */
hk_string hk_string_duplicate(hk_string string);

/** Releases an owned handle. Null and fast-pass handles are ignored. */
void hk_string_release(hk_string string);

/**
 * Returns a pointer to the string's bytes.
 *
 * The bytes are not necessarily NUL-terminated. The empty string yields a
 * pointer to "" and length 0.
 *
 * @param length If not null, receives the length in bytes.
 */
const char* hk_string_buffer(hk_string string, uint32_t* length);

/**
 * Returns an owned handle to the same text whose bytes are followed by a NUL,
 * so `hk_string_buffer` on it gives a C string.
 *
 * It retains the string if it already is terminated, and otherwise copies
 * it.
 */
hk_string hk_string_terminated(hk_string string);

/**
 * Returns an owned slice of `length` bytes at byte `start`.
 *
 * The slice shares a heap string's bytes, and copies a fast-pass string's.
 *
 * @warning The bounds must lie within the string and on code point
 *          boundaries; anything else aborts.
 */
hk_string hk_string_slice(hk_string string, uint32_t start, uint32_t length);

#ifdef __cplusplus
}

/**
 * The C++ counterpart of `HK_STRING_LITERAL`.
 *
 * It returns the header for a string literal, built at compile time, which
 * converts to the handle. A constexpr variable is a constant string for the
 * whole program. A temporary is a borrowed input for the call it is passed
 * to. As with std::string_view, don't keep the handle of a temporary:
 *
 * @code
 * static constexpr hk_string_literal_header greeting = hk_string_literal("hello");
 * hkl10n_canonicalize(hk_string_literal("EN-us"), &out);
 * @endcode
 *
 * The literal must be valid UTF-8. Never release it.
 */
template <size_t N>
constexpr hk_string_literal_header hk_string_literal(const char (&lit)[N]) noexcept {
    static_assert(N >= 1 && N - 1 <= 0xFFFFFFFFu, "a string literal of at most 4 GiB");
    return hk_string_literal_header{HK_STRING_FLAG_REFERENCE, static_cast<uint32_t>(N - 1), lit, {}};
}
#endif

#endif /* HKRT_HSTRING_H */
