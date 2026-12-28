// SPDX-License-Identifier: MPL-2.0

/* libhkl10n through its C ABI, without locale data (HKL10N_DATA points
 * nowhere): every locale behaves as root. */
#include <hkl10n.h>
#include <stdio.h>
#include <string.h>

static int failures;

/* A static handle from HK_STRING_LITERAL (file scope: lives for the
 * program). */
static const hk_string LANGUAGE = HK_STRING_LITERAL("EN-us");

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

int main(void) {
    hk_string out;
    CHECK(hkl10n_abi_version() == 0);
    CHECK(!hkl10n_has_data());

    CHECK(hkl10n_canonicalize(S("EN-us"), &out) == HKL10N_OK && is(out, "en-US"));
    CHECK(hkl10n_canonicalize(LANGUAGE, &out) == HKL10N_OK && is(out, "en-US"));
    CHECK(hkl10n_canonicalize(HK_STRING_LITERAL("de-ch"), &out) == HKL10N_OK && is(out, "de-CH"));
    uint32_t literal_len = 0;
    CHECK(memcmp(hk_string_buffer(HK_STRING_LITERAL("abc"), &literal_len), "abc", 3) == 0 && literal_len == 3);
    CHECK(hkl10n_canonicalize(S("en us"), &out) == HKL10N_BAD_LOCALE && out == NULL);

    hk_string preferred[] = {S("de-CH"), S("en")};
    hk_string available[] = {S("en"), S("de")};
    size_t index = 99;
    CHECK(hkl10n_negotiate(preferred, 2, available, 2, &index) == HKL10N_OK && index == 1);
    CHECK(hkl10n_negotiate(preferred, 1, available, 1, &index) == HKL10N_NOT_FOUND);

    hkl10n_locale* en = NULL;
    CHECK(hkl10n_locale_create(S("en"), &en) == HKL10N_OK);
    CHECK(is(hkl10n_locale_tag(en), "en"));
    CHECK(!hkl10n_locale_is_rtl(en));
    hkl10n_locale* en_again = NULL; /* the same locale, by its canonical tag */
    CHECK(hkl10n_locale_create(S("EN"), &en_again) == HKL10N_OK && en_again == en);
    hkl10n_locale_free(en_again);

    const char* source = ".input {$count :number}\n"
                         ".match $count\n"
                         "0 {{No files for {$user}.}}\n"
                         "* {{{$count} files for {$user}.}}";
    hkl10n_message* m = NULL;
    CHECK(hkl10n_message_parse(S(source), &m) == HKL10N_OK && hkl10n_message_is_valid(m));
    hkl10n_arg args[2] = {
        {S("count"), HKL10N_ARG_INT, {.integer = 1200}},
        {S("user"), HKL10N_ARG_STRING, {.string = S("ada")}},
    };
    uint32_t errors = 99;
    CHECK(hkl10n_message_format(m, en, args, 2, HKL10N_FORMAT_NO_ISOLATION, &out, &errors) == HKL10N_OK);
    CHECK(is(out, "1,200 files for ada.") && errors == 0);
    args[0].kind = HKL10N_ARG_DOUBLE;
    args[0].value.number = 0.0;
    CHECK(hkl10n_message_format(m, en, args, 2, 0, &out, &errors) == HKL10N_OK);
    CHECK(is(out, "No files for \xE2\x81\xA8" "ada\xE2\x81\xA9.") && errors == 0);
    CHECK(hkl10n_message_format(m, NULL, args, 1, HKL10N_FORMAT_NO_ISOLATION, &out, &errors) == HKL10N_OK);
    CHECK(is(out, "No files for {$user}.") && errors == 1);
    hkl10n_message_free(m);

    CHECK(hkl10n_message_parse(S("{oops"), &m) == HKL10N_OK && !hkl10n_message_is_valid(m));
    CHECK(hkl10n_message_format(m, en, NULL, 0, 0, &out, NULL) == HKL10N_OK && is(out, "{\xEF\xBF\xBD}"));
    hkl10n_message_free(m);

    CHECK(hkl10n_normalize(HKL10N_NFC, S("e\xCC\x81"), &out) == HKL10N_OK && is(out, "\xC3\xA9"));
    CHECK(hkl10n_normalize(9, S("x"), &out) == HKL10N_BAD_ARGUMENT && out == NULL);
    /* Already normalized: the same heap string back, not a copy. */
    hk_string abc = hk_string_create_unchecked("abc", 3);
    CHECK(hkl10n_normalize(HKL10N_NFC, abc, &out) == HKL10N_OK && out == abc);
    hk_string_release(out);
    hk_string_release(abc);
    bool normalized = false;
    CHECK(hkl10n_is_normalized(HKL10N_NFD, S("\xC3\xA9"), &normalized) == HKL10N_OK && !normalized);

    hkl10n_locale* tr = NULL;
    CHECK(hkl10n_locale_create(S("tr"), &tr) == HKL10N_OK);
    CHECK(hkl10n_case_map(HKL10N_CASE_UPPER, tr, S("i"), &out) == HKL10N_OK && is(out, "\xC4\xB0"));
    CHECK(hkl10n_case_map(HKL10N_CASE_UPPER, NULL, S("i"), &out) == HKL10N_OK && is(out, "I"));
    hkl10n_locale_free(tr);

    /* e + combining acute, then a flag (two regional indicators). */
    const char* text = "e\xCC\x81\xF0\x9F\x87\xA9\xF0\x9F\x87\xAA";
    uint32_t next = 0;
    CHECK(hkl10n_next_grapheme(S(text), 0, &next) == HKL10N_OK && next == 3);
    CHECK(hkl10n_next_grapheme(S(text), 3, &next) == HKL10N_OK && next == 11);
    CHECK(hkl10n_next_grapheme(S(text), 2, &next) == HKL10N_BAD_OFFSET); /* inside U+0301 */

    hkl10n_locale_free(en);
    if (failures) {
        fprintf(stderr, "%d failed\n", failures);
        return 1;
    }
    printf("ok\n");
    return 0;
}
