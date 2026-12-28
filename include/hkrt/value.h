/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * @file
 * Values: `hk_value`, the data stored in error fields and localized string
 * arguments. Included by hkrt.h, after hkrt/path.h and hkrt/time.h.
 *
 * Like `hk_error`, values aren't settled yet and may change.
 */
#ifndef HKRT_VALUE_H
#define HKRT_VALUE_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * Marks a function whose result must be used.
 *
 * It is on the `hk_*_with_*` functions, which consume their argument and
 * return what to use instead.
 */
#if defined(__GNUC__) || defined(__clang__)
#define HK_USE_RESULT __attribute__((warn_unused_result))
#else
#define HK_USE_RESULT
#endif

/** User-facing text. See hkrt/localized.h. */
typedef struct hk_localized hk_localized;

/* The kinds of a value. Data only: every kind can leave the process. */
#define HK_VALUE_NONE      0u /**< A lookup found no such key. */
#define HK_VALUE_BOOL      1u
#define HK_VALUE_I64       2u
#define HK_VALUE_U64       3u
#define HK_VALUE_F64       4u
#define HK_VALUE_STRING    5u
#define HK_VALUE_BYTES     6u
#define HK_VALUE_PATH      7u
#define HK_VALUE_DURATION  8u
#define HK_VALUE_INSTANT   9u
#define HK_VALUE_LOCALIZED 10u

/**
 * A value: `kind` names the member that holds it.
 *
 * Setting one borrows it (strings, bytes and paths are copied, localized
 * strings retained). Reading one borrows it from its holder.
 */
typedef struct hk_value {
    uint32_t kind;
    union {
        bool          boolean;
        int64_t       i64;
        uint64_t      u64;
        double        f64;
        hk_string     string;
        hk_bytes      bytes;
        hk_path       path;
        hk_duration   duration;
        hk_instant    instant;
        hk_localized* localized;
    } as;
} hk_value;

/**
 * Releases what an owned value holds and makes it NONE.
 *
 * An owned value is one an interface method wrote; what it holds is its
 * string, bytes, path or localized string. Null is ignored.
 *
 * @warning Values borrowed from the C readers (`hk_error_field`,
 *          `hk_localized_argument`) must not be released.
 */
void hk_value_release(hk_value* value);

#ifdef __cplusplus
}
#endif

#endif /* HKRT_VALUE_H */
