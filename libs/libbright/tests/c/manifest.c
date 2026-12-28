// SPDX-License-Identifier: MPL-2.0

/* Activation through the executable's embedded manifest
 * (crates/bright/fixtures/embedded.hkmf, written by the bright crate's
 * the_c_tests_manifest_is_current): a Library entry for
 * Example.Listed.Gadget in Example.Listed.image beside the executable, and
 * a development LibraryPath, probe/, holding Example.Probe.<so|dylib>.
 * Run with the user and system registries empty. */

#include <hkrt.h>

#include <stdio.h>
#include <string.h>

/* The manifest, as the build embeds one: an ELF note (name "Hikari", type
 * 1) or the Mach-O section __DATA_CONST,__hkrt_manifest. */
#if defined(__APPLE__)
__asm__(".section __DATA_CONST,__hkrt_manifest,regular,no_dead_strip\n"
        ".p2align 2\n"
        "hkrt_test_manifest:\n"
        ".incbin \"" HKRT_TEST_MANIFEST "\"\n"
        "hkrt_test_manifest_end:\n"
        ".text\n");
#else
__asm__(".pushsection .note.hikari.manifest,\"a\",%note\n"
        ".balign 4\n"
        ".long 7\n"
        ".long hkrt_test_manifest_end - hkrt_test_manifest\n"
        ".long 1\n"
        ".asciz \"Hikari\"\n"
        ".balign 4\n"
        ".globl hkrt_test_manifest\n"
        ".hidden hkrt_test_manifest\n"
        ".globl hkrt_test_manifest_end\n"
        ".hidden hkrt_test_manifest_end\n"
        "hkrt_test_manifest:\n"
        ".incbin \"" HKRT_TEST_MANIFEST "\"\n"
        "hkrt_test_manifest_end:\n"
        ".balign 4\n"
        ".popsection\n");
#endif
/* Hidden, so C reaches them directly rather than through the GOT. */
extern const uint8_t hkrt_test_manifest[] __asm__("hkrt_test_manifest")
    __attribute__((visibility("hidden")));
extern const uint8_t hkrt_test_manifest_end[] __asm__("hkrt_test_manifest_end")
    __attribute__((visibility("hidden")));

static int failures;

#define CHECK(cond)                                                    \
    do {                                                               \
        if (!(cond)) {                                                 \
            fprintf(stderr, "%s:%d: failed: %s\n", __FILE__, __LINE__, #cond); \
            failures++;                                                \
        }                                                              \
    } while (0)

static hk_status get(const char* name, uint32_t abi_version) {
    hk_string string = hk_string_create_unchecked(name, (uint32_t)strlen(name));
    hk_error* error = NULL;
    IObject* factory = NULL;
    hk_status status = hk_get_factory(string, abi_version, &factory, &error);
    if (status == HK_OK) {
        CHECK(factory != NULL);
        factory->vtable->release(factory);
    } else {
        CHECK(error != NULL);
        CHECK(factory == NULL);
        hk_error_release(error);
    }
    hk_string_release(string);
    return status;
}

int main(void) {
    size_t length = (size_t)(hkrt_test_manifest_end - hkrt_test_manifest);
    CHECK(length > 0 && length % 4 == 0);
    /* Not a manifest: refused, and nothing is given. */
    CHECK(hk_set_application_manifest((const uint8_t*)"nope", 4, NULL) == HK_INVALID_DATA);

    /* The Library entry, at its ABI version only. */
    CHECK(get("Example.Listed.Gadget", 1) == HK_OK);
    CHECK(get("Example.Listed.Gadget", 2) == HK_ACTIVATION_ABI_VERSION_NOT_FOUND);
    /* Probed: probe/Example.Probe.*, at any ABI version. */
    CHECK(get("Example.Probe.Widget", 7) == HK_OK);
    /* Probed past Example.Probe.Deep (missing) to Example.Probe, which
     * doesn't provide it, and Example (missing): not found. */
    CHECK(get("Example.Probe.Deep.Thing", 1) == HK_ACTIVATION_NOT_FOUND);
    CHECK(get("Example.Nowhere.Thing", 1) == HK_ACTIVATION_NOT_FOUND);

    /* Activation has started: too late for a host's manifest. */
    CHECK(hk_set_application_manifest(hkrt_test_manifest, length, NULL) == HK_INVALID_STATE);

    if (failures) {
        fprintf(stderr, "%d check(s) failed\n", failures);
        return 1;
    }
    printf("manifest: ok\n");
    return 0;
}
