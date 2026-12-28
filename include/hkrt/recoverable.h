/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * @file
 * `RecoverableError`: an error offering recovery actions. Included by
 * hkrt.h, after hkrt/error.h.
 */
#ifndef HKRT_RECOVERABLE_H
#define HKRT_RECOVERABLE_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * A runtime class, "Hikari.Foundation.RecoverableError", that composes an
 * `hk_error`.
 *
 * It holds the error's data plus recovery actions. Each action has a name
 * (a button title: localized, or `hk_localized_verbatim`) and an action
 * object (an IErrorRecoveryAction, passed as a plain `IObject` until that
 * interface is declared). An `hk_recoverable_error*` is an `IObject*` that
 * answers query for its own interface and the error interface. Custom
 * classes may compose it in turn (`hk_object_compose`). It is
 * process-local: `hk_error_portable` of its error sends the data only.
 *
 * This isn't settled yet and may change.
 */
typedef struct hk_recoverable_error hk_recoverable_error;

/**
 * Creates a recoverable error composing `error`, with no actions yet.
 *
 * @param error Consumed.
 * @return An owned reference.
 */
hk_recoverable_error* hk_recoverable_error_create(hk_error* error);

/**
 * Appends an action.
 *
 * Consumes `r` and returns the one to use: `r` changed in place if it is
 * uniquely held and not composed, else a standalone copy.
 *
 * @param name   Retained. Must not be null.
 * @param action Retained. Must not be null.
 */
HK_USE_RESULT
hk_recoverable_error* hk_recoverable_error_with_action(hk_recoverable_error* r,
                                                       hk_localized* name,
                                                       IObject* action);

/** Adds a reference and returns `r`; null returns null. */
hk_recoverable_error* hk_recoverable_error_retain(hk_recoverable_error* r);
/**
 * Drops a reference.
 *
 * The last one frees the recoverable error, its error and its actions. A
 * reference to a composed recoverable error is one to its outer object.
 * Null is ignored.
 */
void hk_recoverable_error_release(hk_recoverable_error* r);

/** The composed error, borrowed (valid as long as `r`). */
hk_error* hk_recoverable_error_error(const hk_recoverable_error* r);

/**
 * The recoverable error that `error` is composed into, borrowed; null if
 * none.
 *
 * This asks no one: the runtime knows.
 */
hk_recoverable_error* hk_recoverable_error_from_error(const hk_error* error);

/** The number of actions. */
uint32_t      hk_recoverable_error_action_count(const hk_recoverable_error* r);
/** The name of action `index`, borrowed. An index past the end aborts. */
hk_localized* hk_recoverable_error_action_name(const hk_recoverable_error* r,
                                               uint32_t index);
/** Action `index`, borrowed. An index past the end aborts. */
IObject*      hk_recoverable_error_action(const hk_recoverable_error* r,
                                          uint32_t index);

#ifdef __cplusplus
}
#endif

#endif /* HKRT_RECOVERABLE_H */
