// SPDX-License-Identifier: MPL-2.0

/* Rendering hk_localized from string tables, through the C ABIs. The
 * executable is built inside a bundle (Test.app/Contents/bin/<tuple>/), so
 * hikari-bundle:main is that bundle; it writes the bundle's tables
 * (Contents/resources/<language>/strings.hkdb) with libhkdb before the
 * first render. No locale data (HKL10N_DATA points nowhere): numbers
 * format as root. */
#include <hkdb.h>
#include <hkl10n.h>
#include <stdarg.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>

static int failures;

#define CHECK(cond)                                                    \
    do {                                                               \
        if (!(cond)) {                                                 \
            fprintf(stderr, "%s:%d: failed: %s\n", __FILE__, __LINE__, #cond); \
            failures++;                                                \
        }                                                              \
    } while (0)

/* A fast-pass string over s (borrowed), from a ring of headers. */
static hk_string S(const char* s) {
    static hk_string_header headers[64];
    static unsigned next;
    return hk_string_create_reference(&headers[next++ % 64], s, (uint32_t)strlen(s));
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

static void set(hkdb_builder* b, const char* path, const hkdb_item* item) {
    if (hkdb_builder_set(b, path, strlen(path), item) != HKDB_OK) {
        fprintf(stderr, "can't set %s\n", path);
        exit(2);
    }
}

/* Writes a table: pairs of key and MF2 source, then NULL. */
static void table(const char* bundle, const char* language, ...) {
    char dir[2200];
    snprintf(dir, sizeof dir, "%s/Contents", bundle);
    mkdir(dir, 0755);
    snprintf(dir, sizeof dir, "%s/Contents/resources", bundle);
    mkdir(dir, 0755);
    snprintf(dir, sizeof dir, "%s/Contents/resources/%s", bundle, language);
    mkdir(dir, 0755);

    hkdb_builder* b = hkdb_builder_new();
    hkdb_item format = {.kind = HKDB_KIND_U64, .as.u64 = 1};
    set(b, "/format", &format);
    va_list ap;
    va_start(ap, language);
    for (const char* key; (key = va_arg(ap, const char*));) {
        const char* source = va_arg(ap, const char*);
        char path[256];
        snprintf(path, sizeof path, "/strings/%s", key);
        hkdb_item item = {.kind = HKDB_KIND_STRING, .count = (uint32_t)strlen(source),
                          .as.data = (const uint8_t*)source};
        set(b, path, &item);
    }
    va_end(ap);
    char file[2300];
    snprintf(file, sizeof file, "%s/strings.hkdb", dir);
    if (hkdb_builder_write(b, file) != HKDB_OK) {
        fprintf(stderr, "can't write %s\n", file);
        exit(2);
    }
    hkdb_builder_free(b);
}

static hk_localized* keyed(const char* bundle, const char* key) {
    return hk_localized_create(S(bundle), S(key));
}

static hk_localized* with_string(hk_localized* l, const char* name, const char* value) {
    hk_value v = {.kind = HK_VALUE_STRING, .as.string = S(value)};
    return hk_localized_with_argument(l, S(name), &v);
}

static hk_localized* with_i64(hk_localized* l, const char* name, int64_t value) {
    hk_value v = {.kind = HK_VALUE_I64, .as.i64 = value};
    return hk_localized_with_argument(l, S(name), &v);
}

/* Renders l (released) for the preferences, without isolation. */
static int32_t render(hk_localized* l, const char* const* preferred, size_t count, hk_string* out,
                      uint32_t* errors) {
    hk_string tags[8];
    for (size_t i = 0; i < count; i++) {
        tags[i] = S(preferred[i]);
    }
    int32_t status = hkl10n_localized_render(l, tags, count, HKL10N_FORMAT_NO_ISOLATION, out, errors);
    hk_localized_release(l);
    return status;
}

int main(void) {
    hk_string main_bundle = hk_main_bundle_path();
    CHECK(main_bundle != NULL);
    if (!main_bundle) {
        return 1;
    }
    uint32_t len = 0;
    const char* data = hk_string_buffer(main_bundle, &len);
    char bundle[2048];
    snprintf(bundle, sizeof bundle, "%.*s", (int)len, data);
    CHECK(len > 9 && len < sizeof bundle && strcmp(bundle + len - 9, "/Test.app") == 0);
    CHECK(hk_main_bundle_path() == main_bundle);

    table(bundle, "en",
          "greeting", "Hello, {$name}!",
          "files", ".input {$n :integer}\n.match $n\n1 {{one file}}\n* {{{$n} files}}",
          "open.failed", "Couldn't open {$document}.",
          "untitled", "Untitled",
          "only.en", "English only",
          NULL);
    table(bundle, "de",
          "greeting", "Hallo, {$name}!",
          "open.failed", "{$document} konnte nicht ge\xc3\xb6" "ffnet werden.",
          "untitled", "Unbenannt",
          NULL);
    /* A language directory without a table isn't a language the bundle has. */
    char fr[2100];
    snprintf(fr, sizeof fr, "%s/Contents/resources/fr", bundle);
    mkdir(fr, 0755);

    const char* de_ch[] = {"de-CH", "en"};
    const char* de_en[] = {"de", "en"};
    const char* en[] = {"en"};
    const char* french[] = {"fr"};
    hk_string out = NULL;
    uint32_t errors = 99;

    /* The first preference its table has. */
    CHECK(render(with_string(keyed("hikari-bundle:main", "greeting"), "name", "Ana"), de_ch, 2, &out,
                 &errors) == HKL10N_OK && is(out, "Hallo, Ana!") && errors == 0);
    /* Not in de: on to en. */
    CHECK(render(keyed("hikari-bundle:main", "only.en"), de_en, 2, &out, NULL) == HKL10N_OK &&
          is(out, "English only"));
    /* No table for fr, no default. */
    out = S("unchanged");
    CHECK(render(keyed("hikari-bundle:main", "greeting"), french, 1, &out, NULL) == HKL10N_NOT_FOUND &&
          out == NULL);
    /* No table for fr: the default. */
    hk_localized* d = hk_localized_with_default(keyed("hikari-bundle:main", "greeting"), S("Hi {$name}"));
    CHECK(render(with_string(d, "name", "Ana"), french, 1, &out, NULL) == HKL10N_OK && is(out, "Hi Ana"));
    /* Selection, and numbers. */
    CHECK(render(with_i64(keyed("hikari-bundle:main", "files"), "n", 1), en, 1, &out, NULL) == HKL10N_OK &&
          is(out, "one file"));
    CHECK(render(with_i64(keyed("hikari-bundle:main", "files"), "n", 3), en, 1, &out, NULL) == HKL10N_OK &&
          is(out, "3 files"));
    /* A localized argument, rendered in the same languages. */
    hk_localized* untitled = keyed("hikari-bundle:main", "untitled");
    hk_value doc = {.kind = HK_VALUE_LOCALIZED, .as.localized = untitled};
    hk_localized* failed = hk_localized_with_argument(keyed("hikari-bundle:main", "open.failed"),
                                                      S("document"), &doc);
    hk_localized_release(untitled);
    hk_localized_retain(failed);
    CHECK(render(failed, de_en, 2, &out, NULL) == HKL10N_OK &&
          is(out, "Unbenannt konnte nicht ge\xc3\xb6" "ffnet werden."));
    CHECK(render(failed, en, 1, &out, NULL) == HKL10N_OK && is(out, "Couldn't open Untitled."));
    /* Verbatim text is never a template. */
    CHECK(render(hk_localized_verbatim(S("{$x} stays")), en, 1, &out, NULL) == HKL10N_OK &&
          is(out, "{$x} stays"));
    /* The same bundle by file: URI. */
    char uri[2100];
    snprintf(uri, sizeof uri, "file://%s", bundle);
    CHECK(render(keyed(uri, "untitled"), de_en, 2, &out, NULL) == HKL10N_OK && is(out, "Unbenannt"));
    /* A form not resolved yet: the default, or nothing. */
    CHECK(render(hk_localized_with_default(keyed("hikari-bundle:id/com.example", "untitled"), S("Untitled")),
                 en, 1, &out, NULL) == HKL10N_OK && is(out, "Untitled"));
    CHECK(render(keyed("hikari-bundle:id/com.example", "untitled"), en, 1, &out, NULL) == HKL10N_NOT_FOUND);
    /* A key no table can have. */
    CHECK(render(hk_localized_with_default(keyed("hikari-bundle:main", "a/b"), S("default")), en, 1, &out,
                 NULL) == HKL10N_OK && is(out, "default"));
    /* An argument kind messages can't use yet: MF2's fallback. */
    hk_value bytes = {.kind = HK_VALUE_BYTES, .as.bytes = hk_string_as_bytes(S("xyz"))};
    hk_localized* b = hk_localized_with_argument(keyed("hikari-bundle:main", "greeting"), S("name"), &bytes);
    CHECK(render(b, en, 1, &out, &errors) == HKL10N_OK && is(out, "Hello, {$name}!") && errors == 1);
    /* Isolation by default. */
    hk_localized* iso = with_string(keyed("hikari-bundle:main", "greeting"), "name", "Ana");
    hk_string tags[] = {S("en")};
    CHECK(hkl10n_localized_render(iso, tags, 1, 0, &out, NULL) == HKL10N_OK &&
          is(out, "Hello, \xe2\x81\xa8" "Ana\xe2\x81\xa9!"));
    hk_localized_release(iso);
    /* Bad arguments. */
    CHECK(hkl10n_localized_render(NULL, tags, 1, 0, &out, NULL) == HKL10N_BAD_ARGUMENT && out == NULL);

    if (failures) {
        fprintf(stderr, "%d failed\n", failures);
        return 1;
    }
    puts("ok");
    return 0;
}
