/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * @file
 * User-facing text: `hk_localized`. Included by hkrt.h, after hkrt/value.h.
 *
 * An `hk_localized` is text meant for a user, in one of two forms:
 *
 * - keyed: a key in the string table of a bundle (named by a URI, see
 *   `hk_localized_create`), with arguments for its placeholders and an
 *   optional dev-language default;
 * - verbatim: text shown as it is (a file name, a chat message), never
 *   treated as a template.
 *
 * The runtime only stores and carries it. libhkl10n renders it
 * (`hkl10n_localized_render`) at the moment it is shown, in the languages
 * the user prefers then, falling back to the default. A localized string is
 * reference counted and data only. It is changed only while uniquely held,
 * by the `hk_localized_with_*` functions, which work like `hk_error`'s:
 * each consumes a reference and returns the string to use from now on.
 *
 * An `hk_localized*` is also an `IObject*` (toll-free bridged), class
 * "Hikari.Foundation.LocalizedString". These functions accept only strings
 * the runtime made, and abort on any other object.
 *
 * Like `hk_error`, this isn't settled yet and may change.
 */
#ifndef HKRT_LOCALIZED_H
#define HKRT_LOCALIZED_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/** How deeply localized strings may nest as each other's arguments. */
#define HK_LOCALIZED_MAX_DEPTH 16u

/**
 * Creates a keyed string: `key` in the table of the bundle that the URI
 * `bundle` names.
 *
 * The bundle URI is resolved by the framework registry. The runtime checks
 * only that it is a URI; the registry knows the forms:
 *
 * - `hikari-bundle:main` is the process's main (application) bundle, and
 *   never a registry lookup. In framework code it is still the app's; an
 *   extension's is its own. A process without a main bundle has none, so
 *   the default is shown.
 * - `hikari-bundle:namespace/Acme.Charts` is the bundle of the library
 *   owning a namespace, as for an error domain. Generated code uses this
 *   form, since a library can't know whether it ships as a framework or
 *   inside an app.
 * - `hikari-bundle:id/com.acme.charts` is a framework or another app, by
 *   ID.
 * - `file:///.../Foo.app` is one copy of a bundle exactly, mostly written
 *   by the runtime for IPC. It fails if the bundle moved, and the default
 *   is shown.
 *
 * The main and namespace forms are relative to the process that made the
 * string. As a string leaves it, the runtime rewrites them into the file:
 * URI of the bundle meant, so the receiver resolves it against the very
 * copy it came from. Nothing rewrites them yet, since there is no IPC.
 *
 * @param bundle Copied. A string without a URI scheme aborts.
 * @param key    Copied. Must not be empty.
 * @return An owned reference.
 */
hk_localized* hk_localized_create(hk_string bundle, hk_string key);

/**
 * Creates verbatim text.
 *
 * @param text Copied.
 * @return An owned reference.
 */
hk_localized* hk_localized_verbatim(hk_string text);

/**
 * Sets a keyed string's dev-language default, a template like its table
 * entries.
 *
 * Consumes `l` and returns the string to use from now on.
 *
 * @param text Null removes the default.
 * @warning Verbatim strings abort.
 */
HK_USE_RESULT
hk_localized* hk_localized_with_default(hk_localized* l, hk_string text);

/**
 * Sets the argument `key` to `*value`, replacing any value.
 *
 * Consumes `l` and returns the string to use from now on. A string given
 * itself as an argument is copied first, so there are no cycles.
 *
 * @param key   Must not be empty.
 * @param value Null removes the argument.
 * @warning Verbatim strings, invalid values (as `hk_error_with_field`) and
 *          nesting deeper than `HK_LOCALIZED_MAX_DEPTH` abort.
 */
HK_USE_RESULT
hk_localized* hk_localized_with_argument(hk_localized* l, hk_string key,
                                         const hk_value* value);

/** Adds a reference and returns `l`; null returns null. */
hk_localized* hk_localized_retain(hk_localized* l);

/** Drops a reference; the last frees it. Null is ignored. */
void hk_localized_release(hk_localized* l);

/* Readers. Results are borrowed: valid until the string is released or
 * changed. */

/** Whether the string is verbatim text rather than keyed. */
bool      hk_localized_is_verbatim(const hk_localized* l);
/** The bundle URI, borrowed. Null when verbatim. */
hk_string hk_localized_bundle(const hk_localized* l);
/** The key, borrowed. Null when verbatim. */
hk_string hk_localized_key(const hk_localized* l);
/**
 * The verbatim text, or a keyed string's default (null when none).
 * Borrowed.
 */
hk_string hk_localized_default(const hk_localized* l);

/**
 * Looks up an argument.
 *
 * @param out Receives the value, borrowed, or a NONE value when missing.
 * @return Whether the string has the argument.
 */
bool     hk_localized_argument(const hk_localized* l, hk_string key,
                               hk_value* out);
/** The number of arguments. */
uint32_t hk_localized_argument_count(const hk_localized* l);
/**
 * Writes argument `index`'s key and value, both borrowed. Arguments are in
 * order.
 *
 * Either out pointer may be null.
 *
 * @warning An index past the end aborts.
 */
void     hk_localized_argument_at(const hk_localized* l, uint32_t index,
                                  hk_string* key, hk_value* value);

#ifdef __cplusplus
}
#endif

#endif /* HKRT_LOCALIZED_H */
