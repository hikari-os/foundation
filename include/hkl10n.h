/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * @file
 * libhkl10n: locales, messages and Unicode text, built on ICU4X.
 *
 * Always a shared library. The names and codes here may still change, but
 * once a function is exported its meaning and signature never do (a changed
 * one gets a new name).
 *
 * Strings are hkrt strings (`hk_string`, from hkrt.h). Any handle works as
 * input, fast-pass ones included, and null is the empty string. Strings
 * returned through an `hk_string*` are the caller's, released with
 * `hk_string_release`. That function is libbright's, so users of libhkl10n
 * link libbright too. On failure `*out` is null.
 *
 * Locale data: the locale-independent core (normalization, case mapping,
 * grapheme clusters) is compiled in. Everything locale-dependent (plural
 * rules, number formats, CLDR's locale aliases) comes from the system data
 * file, an .hkdb that packagers make with tools/hkl10n-data. It is mapped
 * on first use. HKL10N_DATA names it (ignored in setuid programs);
 * otherwise it is `<prefix>/share/hkl10n/data-<ABI version>.hkdb`, beside
 * the library's `<prefix>/lib`. Without the file these calls behave as the
 * root locale; they don't fail. HKRT_DEBUG (any non-empty value) prints
 * what was loaded, and what is missing, on stderr.
 */
#ifndef HKL10N_H
#define HKL10N_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include <hkrt.h>

#ifdef __cplusplus
extern "C" {
#endif

#define HKL10N_OK           0
#define HKL10N_NOT_FOUND    1 /**< Negotiation: no preferred language is available. */
#define HKL10N_BAD_ARGUMENT 2 /**< A null pointer, an unknown constant. */
#define HKL10N_BAD_LOCALE   3 /**< Not a BCP 47 language tag. */
#define HKL10N_BAD_OFFSET   4 /**< Past the end, or inside a UTF-8 sequence. */

/** The library's ABI version. */
uint32_t hkl10n_abi_version(void);
/**
 * Whether the system data file was found and opened (loading it if not yet
 * tried).
 */
bool hkl10n_has_data(void);

/* ---- Locales ---- */

/**
 * The canonical form of a language tag.
 *
 * That covers the case and order of subtags and, with data, CLDR's aliases:
 * "EN-us" becomes "en-US", "iw" becomes "he".
 */
int32_t hkl10n_canonicalize(hk_string tag, hk_string* out);

/**
 * Chooses which of the available languages (a bundle's) to use for a user
 * who prefers the languages in `preferred`, in order.
 *
 * For each preference, the choice is an available language it falls back
 * to ("de-CH" to "de"), else one that falls back to it ("en" to "en-US").
 * Tags that aren't valid are skipped.
 *
 * @param index Receives the index into `available`.
 * @return `HKL10N_NOT_FOUND` if none matches.
 */
int32_t hkl10n_negotiate(const hk_string* preferred, size_t preferred_count,
                         const hk_string* available, size_t available_count, size_t* index);

/**
 * A locale, and the formatters it makes on first use.
 *
 * The process has one per canonical tag: creating "de" twice gives the same
 * locale (each create needs its free), and its formatters are made once. It
 * is immutable: any number of threads may use one at once.
 */
typedef struct hkl10n_locale hkl10n_locale;

/** Creates the locale for a language tag. See `hkl10n_locale`. */
int32_t hkl10n_locale_create(hk_string tag, hkl10n_locale** out);
/** Frees a locale. Null is ignored. */
void hkl10n_locale_free(hkl10n_locale* locale);
/** The locale's canonical tag. It is the caller's: release it. */
hk_string hkl10n_locale_tag(const hkl10n_locale* locale);
/** Whether the locale's script is written right to left. */
bool hkl10n_locale_is_rtl(const hkl10n_locale* locale);

/* ---- Messages: MessageFormat 2 ---- */

/**
 * A parsed MF2 message.
 *
 * Parsing never fails: a message that isn't valid MF2 formats as `"{\uFFFD}"`
 * (MF2's fallback), and `hkl10n_message_is_valid` says so. It is immutable:
 * any number of threads may use one at once.
 */
typedef struct hkl10n_message hkl10n_message;

/** Parses MF2 source text. See `hkl10n_message`. */
int32_t hkl10n_message_parse(hk_string source, hkl10n_message** out);
/** Frees a message. Null is ignored. */
void hkl10n_message_free(hkl10n_message* message);
/** Whether the source the message was parsed from is valid MF2. */
bool hkl10n_message_is_valid(const hkl10n_message* message);

#define HKL10N_ARG_STRING  0u /**< `value.string`. */
#define HKL10N_ARG_INT     1u /**< `value.integer`. */
#define HKL10N_ARG_DOUBLE  2u /**< `value.number`: finite. */
#define HKL10N_ARG_DECIMAL 3u /**< `value.string`: an MF2 number literal ("-1.50"). */

/** An argument to `hkl10n_message_format`. */
typedef struct hkl10n_arg {
    hk_string name; /**< Without the $. */
    uint32_t kind;  /**< `HKL10N_ARG_*`. */
    union {
        hk_string string;
        int64_t integer;
        double number;
    } value;
} hkl10n_arg;

/**
 * No bidi isolation of placeholders.
 *
 * By default each is isolated as MF2's "default" strategy says
 * (FSI/LRI/RLI ... PDI), as text for display should be; logs and terminals
 * may not want it.
 */
#define HKL10N_FORMAT_NO_ISOLATION 1u

/**
 * Formats a message in a locale with the arguments.
 *
 * It never fails on the message or the arguments. Whatever goes wrong (an
 * unknown variable or function, a bad operand or option) formats as MF2's
 * fallback ("{$name}"), counts in `*errors` and is printed under
 * HKRT_DEBUG.
 *
 * @param locale Null for the root locale.
 * @param flags  `HKL10N_FORMAT_NO_ISOLATION`, or 0.
 * @param errors Optional.
 * @return `HKL10N_BAD_ARGUMENT` for an argument of a kind this library
 *         doesn't know.
 */
int32_t hkl10n_message_format(const hkl10n_message* message, const hkl10n_locale* locale,
                              const hkl10n_arg* args, size_t arg_count, uint32_t flags,
                              hk_string* out, uint32_t* errors);

/* ---- Localized strings ---- */

/**
 * Renders an `hk_localized` (hkrt/localized.h) for a user who prefers the
 * languages in `preferred`.
 *
 * Verbatim text is given as it is. A keyed string's bundle comes from its
 * URI: hikari-bundle:main (`hk_main_bundle_path`) and file: URIs so far;
 * namespace/ and id/ need the bundle registry, not built yet, so their
 * strings show the default. A bundle's tables are
 * `<bundle>/Contents/resources/<language>/strings.hkdb`, one per language.
 * For each preferred language in order, the bundle's language it
 * negotiates to (`hkl10n_negotiate`) is tried, and used if its table has
 * the key. After those comes the string's default, formatted in the first
 * preferred language that is a locale. The message is formatted in the
 * preferred language that chose it (de-CH with a de table formats the
 * Swiss way).
 *
 * Arguments: booleans as "true"/"false", numbers, strings, paths (as
 * text), and localized strings, rendered the same way against their own
 * bundles. Bytes, durations and instants can't be formatted yet: they
 * format as MF2's fallback ("{$name}"). As with `hkl10n_message_format`,
 * what goes wrong counts in `*errors` and never fails the call.
 *
 * Bundles, tables and parsed messages are kept for the life of the
 * process.
 *
 * @param preferred BCP 47 tags, most preferred first.
 * @param flags     As for `hkl10n_message_format`
 *                  (`HKL10N_FORMAT_NO_ISOLATION`).
 * @param errors    Optional.
 * @return `HKL10N_NOT_FOUND` (and a null `*out`) for a keyed string with no
 *         translation for these languages and no default: the caller
 *         chooses what to show.
 */
int32_t hkl10n_localized_render(const hk_localized* localized, const hk_string* preferred,
                                size_t preferred_count, uint32_t flags, hk_string* out,
                                uint32_t* errors);

/* ---- Text ---- */

#define HKL10N_NFC  0u
#define HKL10N_NFD  1u
#define HKL10N_NFKC 2u
#define HKL10N_NFKD 3u

/**
 * Normalizes a string to `form` (`HKL10N_NFC` and the others).
 *
 * @param out Receives another reference to `s` itself when `s` is already
 *            normalized.
 */
int32_t hkl10n_normalize(uint32_t form, hk_string s, hk_string* out);
/** Whether a string is already normalized to `form`. */
int32_t hkl10n_is_normalized(uint32_t form, hk_string s, bool* out);

#define HKL10N_CASE_LOWER 0u
#define HKL10N_CASE_UPPER 1u
#define HKL10N_CASE_FOLD  2u /**< For case-insensitive comparison, not display. */

/**
 * Full case mapping, with the rules of the locale's language (Turkish
 * dotted i...).
 *
 * @param locale Null for no language's rules. Folding ignores the locale.
 * @param out    Receives another reference to `s` itself when nothing
 *               changes.
 */
int32_t hkl10n_case_map(uint32_t mapping, const hkl10n_locale* locale, hk_string s, hk_string* out);

/**
 * Finds the end of the grapheme cluster ("user-perceived character") that
 * starts at `offset`.
 *
 * @param offset A byte offset. It should be 0 or an earlier result; from
 *               anywhere else the result is only as good as the guess.
 * @param next   Receives the end as a byte offset. At the end of the
 *               string that is the string's length.
 */
int32_t hkl10n_next_grapheme(hk_string s, uint32_t offset, uint32_t* next);

#ifdef __cplusplus
}
#endif

#endif /* HKL10N_H */
