/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * @file
 * The C interface to the hkrt runtime.
 *
 * This header is written by hand from the ABI specification (abi-v0.md in
 * the spec repo), not generated from the Rust code. The specification
 * defines the ABI, and tests check the Rust side against this header.
 */
#ifndef HKRT_H
#define HKRT_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/** A 128-bit type ID: the UUID that names an interface or class. */
typedef struct hk_type_id {
    uint8_t bytes[16];
} hk_type_id;

/**
 * The status every ABI method returns.
 *
 * 0 is success. A positive value is one of the method's own errors,
 * numbered from 1. A negative value is one of the runtime's errors below.
 */
typedef int32_t hk_status;

#define HK_OK            0
#define HK_CANCELLED     (-1)
#define HK_UNEXPECTED    (-2)
#define HK_DISCONNECTED  (-3)
#define HK_INVALID_DATA  (-4)
#define HK_INVALID_STATE (-5)

/**
 * Allocates memory that can be handed across the ABI boundary.
 *
 * Whoever ends up owning the memory frees it with `hk_free`.
 *
 * @return The memory, or null for a zero-sized request and only then. If
 *         allocation fails, the process aborts.
 */
void* hk_alloc(size_t size);
/** Frees memory that `hk_alloc` returned. Null is ignored. */
void  hk_free(void* ptr);

#ifdef __cplusplus
}
#endif

#include "hkrt/hstring.h"
#include "hkrt/bytes.h"
#include "hkrt/path.h"
#include "hkrt/time.h"
#include "hkrt/object.h"
#include "hkrt/value.h"
#include "hkrt/localized.h"
#include "hkrt/error.h"
#include "hkrt/recoverable.h"
#include "hkrt/async.h"
#include "hkrt/activation.h"
#include "hkrt/reactor.h"

#endif /* HKRT_H */
