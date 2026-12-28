// SPDX-License-Identifier: MPL-2.0

/* The checks are asserts: they must run in release builds too. */
#undef NDEBUG
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "hkmf.h"

#define CORE "urn:hikari:manifest:1"
#define VENDOR "https://example.com/widgets"

static int is(hkmf_str s, const char* expected) {
    return s.data && s.len == strlen(expected) && memcmp(s.data, expected, s.len) == 0;
}

static void check(hkmf* m) {
    hkmf_str uri, prefix;
    assert(hkmf_namespace_count(m) == 3);
    assert(hkmf_get_namespace(m, 0, &uri, &prefix) == HKMF_OK && is(uri, CORE));
    assert(prefix.data && prefix.len == 0); /* the default namespace: empty, not absent */
    assert(hkmf_get_namespace(m, 3, &uri, &prefix) == HKMF_NOT_FOUND);

    hkmf_element root;
    assert(hkmf_get_element(m, 0, &root) == HKMF_OK);
    assert(is(root.ns, CORE) && is(root.name, "Library") && root.text.data == NULL);
    assert(root.next_sibling == HKMF_NONE && root.descendant_count + 1 == hkmf_element_count(m));
    hkmf_str v;
    assert(hkmf_find_attribute(m, 0, NULL, 0, "name", 4, &v) == HKMF_OK && is(v, "Example.Widgets"));
    assert(hkmf_find_attribute(m, 0, CORE, strlen(CORE), "name", 4, &v) == HKMF_NOT_FOUND);

    /* Walk the root's children by sibling links. */
    const char* names[] = {"Classes", "Palette", "FrameworkPath"};
    uint32_t n = 0;
    for (uint32_t i = root.first_child; i != HKMF_NONE; n++) {
        hkmf_element e;
        assert(hkmf_get_element(m, i, &e) == HKMF_OK && is(e.name, names[n]));
        if (n == 1) assert(is(e.ns, VENDOR) && is(e.text, "blue & <green>"));
        i = e.next_sibling;
    }
    assert(n == 3);

    /* Every Class under Classes. */
    uint32_t classes, c = HKMF_NONE, count = 0;
    assert(hkmf_find_child(m, 0, HKMF_NONE, CORE, strlen(CORE), "Classes", 7, &classes) == HKMF_OK);
    while (hkmf_find_child(m, classes, c, CORE, strlen(CORE), "Class", 5, &c) == HKMF_OK) {
        count++;
    }
    assert(count == 2);
    hkmf_attribute a;
    assert(hkmf_get_attribute(m, c, 1, &a) == HKMF_OK);
    assert(is(a.ns, VENDOR) && is(a.name, "theme") && is(a.value, "dark"));
    assert(hkmf_get_attribute(m, c, 2, &a) == HKMF_NOT_FOUND);
    assert(hkmf_get_element(m, hkmf_element_count(m), &root) == HKMF_NOT_FOUND);
}

int main(int argc, char** argv) {
    (void)argc;
    assert(hkmf_abi_version() == 1);
    hkmf* m = NULL;
    assert(hkmf_open("/nonexistent.hkmf", &m) == HKMF_NOT_FOUND);
    assert(hkmf_open(argv[1], &m) == HKMF_OK);
    check(m);

    /* The same bytes from memory, with padding after them. */
    FILE* f = fopen(argv[1], "rb");
    assert(f);
    unsigned char bytes[4096];
    size_t len = fread(bytes, 1, sizeof bytes - 8, f);
    fclose(f);
    memset(bytes + len, 0xAA, 8);
    hkmf* copy = NULL;
    assert(hkmf_open_bytes(bytes, len + 8, &copy) == HKMF_OK);
    check(copy);
    hkmf_close(copy);

    bytes[len - 1] ^= 1;
    assert(hkmf_open_bytes(bytes, len, &copy) == HKMF_BAD_CHECKSUM);
    assert(hkmf_open_bytes("nope", 4, &copy) == HKMF_NOT_HKMF);
    hkmf_close(m);
    hkmf_close(NULL);
    puts("hkmf-c-ok");
}
