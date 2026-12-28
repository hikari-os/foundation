// SPDX-License-Identifier: MPL-2.0

// hk_string_literal (hkrt/hstring.h), C++'s HK_STRING_LITERAL, through
// libhkl10n: a constexpr string for the program, and temporaries as
// borrowed inputs.
#include <hkl10n.h>

#include <cstdio>
#include <cstring>

namespace {

int failures;

#define CHECK(cond)                                                              \
    do {                                                                         \
        if (!(cond)) {                                                           \
            std::fprintf(stderr, "%s:%d: failed: %s\n", __FILE__, __LINE__, #cond); \
            failures++;                                                          \
        }                                                                        \
    } while (0)

// Built at compile time: in read-only data, no call.
constexpr hk_string_literal_header LANGUAGE = hk_string_literal("EN-us");
static_assert(LANGUAGE.length == 5, "the length, without the NUL");
static_assert(LANGUAGE.flags == HK_STRING_FLAG_REFERENCE, "a fast-pass string");

// Whether s holds want; releases s.
bool is(hk_string s, const char* want) {
    uint32_t len = 0;
    const char* data = hk_string_buffer(s, &len);
    bool ok = len == std::strlen(want) && std::memcmp(data, want, len) == 0;
    if (!ok) {
        std::fprintf(stderr, "got \"%.*s\", want \"%s\"\n", static_cast<int>(len), data, want);
    }
    hk_string_release(s);
    return ok;
}

}  // namespace

int main() {
    hk_string out = nullptr;
    CHECK(hkl10n_canonicalize(LANGUAGE, &out) == HKL10N_OK && is(out, "en-US"));
    CHECK(hkl10n_canonicalize(hk_string_literal("de-ch"), &out) == HKL10N_OK && is(out, "de-CH"));
    uint32_t len = 0;
    CHECK(std::memcmp(hk_string_buffer(hk_string_literal("abc"), &len), "abc", 3) == 0 && len == 3);
    if (failures) {
        std::fprintf(stderr, "%d failed\n", failures);
        return 1;
    }
    std::printf("ok\n");
    return 0;
}
