// SPDX-License-Identifier: MPL-2.0

/* libhkl10n with locale data: the --l10n_data file (libs/libhkl10n/xmake.lua). */
#include <hkl10n.h>
#include <stdio.h>
#include <string.h>

static int failures;

#define CHECK(cond)                                                    \
    do {                                                               \
        if (!(cond)) {                                                 \
            fprintf(stderr, "%s:%d: failed: %s\n", __FILE__, __LINE__, #cond); \
            failures++;                                                \
        }                                                              \
    } while (0)

/* A fast-pass string over s (borrowed: nothing to release), from a ring
 * of headers, enough for any one call. */
static hk_string S(const char* s) {
    static hk_string_header headers[32];
    static unsigned next;
    return hk_string_create_reference(&headers[next++ % 32], s, (uint32_t)strlen(s));
}

/* Whether s holds want; releases s. */
static int is(hk_string s, const char* want) {
    uint32_t len = 0;
    const char* data = hk_string_buffer(s, &len);
    int ok = len == strlen(want) && memcmp(data, want, len) == 0;
    if (!ok) {
        fprintf(stderr, "got \"%.*s\", want \"%s\"\n", (int)len, data, want);
    }
    hk_string_release(s);
    return ok;
}

static hkl10n_locale* locale(const char* tag) {
    hkl10n_locale* l = NULL;
    CHECK(hkl10n_locale_create(S(tag), &l) == HKL10N_OK);
    return l;
}

/* Formats source in tag with $n = the decimal literal n. */
static int format(const char* tag, const char* source, const char* n, const char* want) {
    hkl10n_locale* l = locale(tag);
    hkl10n_message* m = NULL;
    CHECK(hkl10n_message_parse(S(source), &m) == HKL10N_OK);
    hkl10n_arg arg = {S("n"), HKL10N_ARG_DECIMAL, {.string = S(n)}};
    hk_string out;
    uint32_t errors = 99;
    int ok = hkl10n_message_format(m, l, &arg, 1, HKL10N_FORMAT_NO_ISOLATION, &out, &errors) == HKL10N_OK
             && errors == 0;
    ok = is(out, want) && ok;
    hkl10n_message_free(m);
    hkl10n_locale_free(l);
    return ok;
}

static const char* PLURAL = ".input {$n :number}\n.match $n\n"
                            "one {{one}}\ntwo {{two}}\nfew {{few}}\nmany {{many}}\n* {{other}}";
static const char* ORDINAL = ".input {$n :number select=ordinal}\n.match $n\n"
                             "one {{st}}\ntwo {{nd}}\nfew {{rd}}\n* {{th}}";

int main(void) {
    CHECK(hkl10n_has_data());

    /* Plural rules. */
    CHECK(format("en", PLURAL, "1", "one"));
    CHECK(format("en", PLURAL, "2", "other"));
    CHECK(format("en", PLURAL, "1.0", "one")); /* shown as "1" */
    /* Shown as "1.0": visible fraction digits count. */
    CHECK(format("en", ".input {$n :number minimumFractionDigits=1}\n.match $n\none {{one}}\n* {{other}}", "1",
                 "other"));
    CHECK(format("ru", PLURAL, "1", "one"));
    CHECK(format("ru", PLURAL, "3", "few"));
    CHECK(format("ru", PLURAL, "5", "many"));
    CHECK(format("ru", PLURAL, "21", "one"));
    CHECK(format("ar", PLURAL, "2", "two"));
    CHECK(format("en", ORDINAL, "22", "nd"));
    CHECK(format("en", ORDINAL, "13", "th"));
    /* By fallback: en-AU → en-001 → en. */
    CHECK(format("en-AU", PLURAL, "1", "one"));

    /* Numbers. */
    CHECK(format("en", "{$n :number}", "1234567.891", "1,234,567.891"));
    CHECK(format("de", "{$n :number}", "1234567.891", "1.234.567,891"));
    CHECK(format("fr", "{$n :number}", "1234.5", "1\xE2\x80\xAF" "234,5")); /* narrow no-break space */
    CHECK(format("es", "{$n :number}", "1234", "1234"));                /* es groups from 5 digits */
    CHECK(format("ar-EG", "{$n :integer}", "12", "\xD9\xA1\xD9\xA2"));  /* Arabic-Indic digits */

    /* Aliases, and direction from likely subtags. */
    hk_string out;
    CHECK(hkl10n_canonicalize(S("iw"), &out) == HKL10N_OK && is(out, "he"));
    hkl10n_locale* pa = locale("pa");
    hkl10n_locale* pa_pk = locale("pa-PK"); /* likely: pa-Arab-PK */
    CHECK(!hkl10n_locale_is_rtl(pa));
    CHECK(hkl10n_locale_is_rtl(pa_pk));
    hkl10n_locale_free(pa);
    hkl10n_locale_free(pa_pk);

    if (failures) {
        fprintf(stderr, "%d failed\n", failures);
        return 1;
    }
    printf("ok\n");
    return 0;
}
