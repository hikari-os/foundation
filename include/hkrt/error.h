/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * @file
 * Errors: `hk_error`. Included by hkrt.h, after hkrt/object.h, hkrt/value.h
 * and hkrt/localized.h.
 */
#ifndef HKRT_ERROR_H
#define HKRT_ERROR_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * The runtime's error type.
 *
 * An error is a domain (a string naming a code space, "Example.IOErrors")
 * and a code within it, plus optional parts: hint flags, texts, a bag of
 * data fields and a cause. It is data only, so all of it can cross a
 * process boundary. It is opaque and reference counted, and changed only
 * while uniquely held (see `hk_error_with_text`). Only the runtime creates,
 * reads and frees it, so reading an error never runs anyone else's code and
 * never fails. Domains and field keys compare by value, never by pointer.
 *
 * An `hk_error*` is also an `IObject*` (toll-free bridged): its vtable is
 * the error interface's, class "Hikari.Foundation.Error", so it can be
 * stored and passed wherever an object can, and its reference count is the
 * object's. The `hk_error_*` functions accept only errors the runtime made,
 * and abort on any other object.
 *
 * Only the runtime implements the error interface: a custom error class is
 * a runtime-managed object (hkrt/object.h) that composes an error with
 * `hk_error_compose`, and so is `hk_recoverable_error`. A composed error's
 * count and identity are its outer object's; changing one copies it out.
 *
 * This design is newer than the ABI specification, which still describes
 * IError. It isn't settled yet and may change.
 */
typedef struct hk_error hk_error;

/*
 * The domains the runtime reports itself, and their codes. They are
 * defined here for now: the Hikari.Foundation library's IDL will declare
 * them as errors domains. Fields named here are keys of the error's field
 * bag.
 */
#define HK_ERROR_DOMAIN_RUNTIME    "Hikari.Runtime"    /**< The call itself. */
#define HK_ERROR_DOMAIN_ACTIVATION "Hikari.Activation" /**< See activation.h. */
#define HK_ERROR_DOMAIN_FOUNDATION "Hikari.Foundation" /**< General, for any library. */

#define HK_RUNTIME_CANCELLED      1
#define HK_RUNTIME_UNEXPECTED     2
#define HK_RUNTIME_DISCONNECTED   3
#define HK_RUNTIME_INVALID_DATA   4
#define HK_RUNTIME_INVALID_STATE  5
#define HK_RUNTIME_INVALID_RESULT 6
#define HK_RUNTIME_PANICKED       7
#define HK_RUNTIME_FOREIGN        8 /**< Fields "code" (i64), "facility". */

#define HK_FOUNDATION_INVALID_ARGUMENT  1 /**< Field "argument". */
#define HK_FOUNDATION_NOT_FOUND         2
#define HK_FOUNDATION_ALREADY_EXISTS    3
#define HK_FOUNDATION_PERMISSION_DENIED 4
#define HK_FOUNDATION_TIMEOUT           5
#define HK_FOUNDATION_UNSUPPORTED       6
#define HK_FOUNDATION_OUT_OF_RANGE      7
#define HK_FOUNDATION_CLOSED            8

/* Hint flags. */
#define HK_ERROR_CANCELLED (1u << 0) /**< The user cancelled: present nothing. */
#define HK_ERROR_TRANSIENT (1u << 1) /**< Retrying later may work. */
#define HK_ERROR_BUG       (1u << 2) /**< A programmer error: report it. */

/* An error's texts. Each is literal (hk_error_text) or, for the user-facing
 * ones, localized (hk_error_localized_text). A presenter looks absent
 * user-facing texts up in the domain's string table, by domain and code
 * (Foundation), so plain errors need none. */
#define HK_ERROR_TEXT_MESSAGE     0u /**< For developers and logs, never localized. */
#define HK_ERROR_TEXT_DESCRIPTION 1u /**< User-facing: what failed. */
#define HK_ERROR_TEXT_REASON      2u /**< User-facing: why. */
#define HK_ERROR_TEXT_SUGGESTION  3u /**< User-facing: what the user can do. */
#define HK_ERROR_TEXT_HELP        4u /**< Where to read more: a hikari-help: URI. */

/**
 * Creates an error.
 *
 * The result is the shared, immortal instance for `domain`, `code` and the
 * hint `flags`, so plain errors allocate nothing after the first. This
 * never returns null and never fails.
 *
 * @param domain Borrowed. An empty domain aborts.
 * @return An owned reference.
 */
hk_error* hk_error_create(hk_string domain, int32_t code, uint32_t flags);

/**
 * Sets a text (`HK_ERROR_TEXT_*`) to literal text, shown as it is.
 *
 * Like every `hk_error_with_*` function, this consumes a reference to
 * `error` and returns the error to use from now on (as realloc does).
 * Holding the only reference, the error is changed in place; otherwise it
 * is copied, the copy changed and the original released. So an error anyone
 * else holds is never changed, and no error can become its own cause.
 *
 * @code
 * hk_error* e = hk_error_create(domain, code, 0);
 * e = hk_error_with_text(e, HK_ERROR_TEXT_MESSAGE, message);
 * e = hk_error_with_cause(e, underlying);
 * @endcode
 *
 * Strings given to these functions are borrowed (copied); objects and
 * causes are retained.
 *
 * @param kind An unknown kind aborts.
 * @param text Null removes the text.
 */
HK_USE_RESULT
hk_error* hk_error_with_text(hk_error* error, uint32_t kind, hk_string text);

/**
 * Sets a user-facing text (DESCRIPTION, REASON or SUGGESTION) to a
 * localized string.
 *
 * Consumes `error` and returns the error to use, as `hk_error_with_text`
 * does.
 *
 * @param kind Other kinds abort: the message is for developers, and help is
 *             a URI.
 * @param text Retained. Null removes the text.
 */
HK_USE_RESULT
hk_error* hk_error_with_localized_text(hk_error* error, uint32_t kind,
                                       hk_localized* text);

/**
 * Sets the cause.
 *
 * Consumes `error` and returns the error to use, as `hk_error_with_text`
 * does.
 *
 * @param cause Retained. Null removes the cause.
 */
HK_USE_RESULT
hk_error* hk_error_with_cause(hk_error* error, hk_error* cause);

/**
 * Sets the field `key` to `*value`, replacing any value it had.
 *
 * Fields keep the order they were first set in. Consumes `error` and
 * returns the error to use, as `hk_error_with_text` does.
 *
 * @param key   Must not be empty.
 * @param value Borrowed: a string, bytes or path is copied. Null removes
 *              the field.
 * @warning An unknown or NONE kind, or an unnormalized duration or instant,
 *          aborts.
 */
HK_USE_RESULT
hk_error* hk_error_with_field(hk_error* error, hk_string key,
                              const hk_value* value);

/** Adds a reference and returns `error`; null returns null. */
hk_error* hk_error_retain(hk_error* error);

/**
 * Drops a reference.
 *
 * The last one frees the error, and its causes as their last references
 * go. A reference to a composed error is one to its outer object. Null is
 * ignored.
 */
void hk_error_release(hk_error* error);

/**
 * The error's domain.
 *
 * @return Borrowed: valid until the error is released or changed. Never
 *         empty.
 */
hk_string hk_error_domain(const hk_error* error);
/** The error's code within its domain. */
int32_t   hk_error_code(const hk_error* error);
/** The error's hint flags (`HK_ERROR_CANCELLED` and the others). */
uint32_t  hk_error_flags(const hk_error* error);

/** Whether the error is `code` in `domain` (compared by value). */
bool hk_error_is(const hk_error* error, hk_string domain, int32_t code);

/**
 * A literal text (`HK_ERROR_TEXT_*`).
 *
 * For a text that is present, exactly one of this and
 * `hk_error_localized_text` answers.
 *
 * @return Borrowed: valid until the error is released or changed. Null when
 *         the text is absent, is localized, or the kind is unknown.
 */
hk_string     hk_error_text(const hk_error* error, uint32_t kind);
/**
 * A localized text (`HK_ERROR_TEXT_*`).
 *
 * @return Borrowed, as `hk_error_text`. Null when the text is absent, is
 *         literal, or the kind is unknown.
 */
hk_localized* hk_error_localized_text(const hk_error* error, uint32_t kind);

/** The underlying error, borrowed; null at the end of the chain. */
hk_error* hk_error_cause(const hk_error* error);

/**
 * Looks up a field.
 *
 * @param out Receives the value, borrowed (valid until the error is
 *            released or changed), or a NONE value.
 * @return Whether the error has the field.
 */
bool hk_error_field(const hk_error* error, hk_string key, hk_value* out);

/**
 * The number of fields.
 *
 * Together with `hk_error_field_at` this walks the fields in order, for
 * presenters, loggers and serializers.
 */
uint32_t hk_error_field_count(const hk_error* error);
/**
 * Writes field `index`'s key and value, both borrowed.
 *
 * Either out pointer may be null.
 *
 * @warning An index past the end aborts.
 */
void     hk_error_field_at(const hk_error* error, uint32_t index,
                           hk_string* key, hk_value* value);

/**
 * The error as it may leave the process.
 *
 * That is its data, with every composed error in its chain replaced by a
 * plain copy (the outer objects stay behind).
 *
 * @return An owned reference. It is `error` itself, retained, when nothing
 *         in its chain is composed.
 */
hk_error* hk_error_portable(hk_error* error);

/**
 * Composes an error into `outer`, with `template_error`'s data.
 *
 * @param outer          A runtime-managed object being constructed:
 *                       uniquely held, not composed, and without a base
 *                       yet. Anything else aborts.
 * @param template_error Consumed: taken over if uniquely held and plain,
 *                       else copied.
 * @return The composed error, borrowed (valid as long as `outer`). It is
 *         what `outer` answers query with for the error interface.
 */
hk_error* hk_error_compose(IObject* outer, hk_error* template_error);

#ifdef __cplusplus
}
#endif

#endif /* HKRT_ERROR_H */
