// SPDX-License-Identifier: MPL-2.0

/* The checks are asserts: they must run in release builds too. */
#undef NDEBUG
#include <assert.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include "hkdb.h"

#define P(s) s, strlen(s)

static int32_t bump(hkdb_builder* b, void* ctx) {
    int* calls = ctx;
    ++*calls;
    hkdb_item n = { .kind = HKDB_KIND_U64, .as.u64 = (uint64_t)*calls };
    return hkdb_builder_set(b, P("/count"), &n);
}

static int32_t refuse(hkdb_builder* b, void* ctx) {
    (void)b; (void)ctx;
    return 42;
}

int main(int argc, char** argv) {
    (void)argc;
    const char* path = argv[1];
    hkdb_builder* b = hkdb_builder_new();
    hkdb_item parts[2] = {
        { .kind = HKDB_KIND_STRING, .count = 3, .as.data = (const uint8_t*)"lib" },
        { .kind = HKDB_KIND_U64, .as.u64 = 2 },
    };
    hkdb_item arr = { .kind = HKDB_KIND_ARRAY, .count = 2, .as.items = parts };
    assert(hkdb_builder_set(b, P("/classes/Example.Thing"), &arr) == HKDB_OK);
    hkdb_item flag = { .kind = HKDB_KIND_BOOL, .as.boolean = true };
    assert(hkdb_builder_set(b, P("/classes/Example.Thing/x"), &flag) == HKDB_CONFLICT);
    assert(hkdb_builder_set(b, P("bad"), &flag) == HKDB_BAD_ARGUMENT);
    hkdb_item bad = { .kind = HKDB_KIND_STRING, .count = 1, .as.data = (const uint8_t*)"\xff" };
    assert(hkdb_builder_set(b, P("/s"), &bad) == HKDB_BAD_ARGUMENT);
    assert(hkdb_builder_directory(b, P("/empty")) == HKDB_OK);
    assert(hkdb_builder_remove(b, P("/nothing")) == HKDB_NOT_FOUND);

    uint8_t* bytes; size_t len;
    assert(hkdb_builder_finish(b, &bytes, &len) == HKDB_OK);
    hkdb* db;
    assert(hkdb_open_bytes(bytes, len, HKDB_OPEN_VERIFY, &db) == HKDB_OK);
    hkdb_bytes_free(bytes, len);
    hkdb_value v, e;
    assert(hkdb_get(db, P("/classes/Example.Thing"), &v) == HKDB_OK && v.count == 2);
    assert(hkdb_array_get(db, &v, 0, &e) == HKDB_OK && strcmp((const char*)e.as.data, "lib") == 0);
    hkdb_close(db);

    assert(hkdb_builder_write(b, path) == HKDB_OK);
    hkdb_builder_free(b);

    int calls = 0;
    for (int i = 0; i < 3; i++) assert(hkdb_update(path, bump, &calls) == HKDB_OK);
    assert(hkdb_update(path, refuse, NULL) == 42);
    assert(hkdb_open(path, HKDB_OPEN_VERIFY | HKDB_OPEN_MAP, &db) == HKDB_OK);
    assert(hkdb_get(db, P("/count"), &v) == HKDB_OK && v.as.u64 == 3);
    assert(hkdb_get(db, P("/classes/Example.Thing"), &v) == HKDB_OK);
    hkdb_builder* again;
    assert(hkdb_builder_from(db, &again) == HKDB_OK);
    assert(hkdb_builder_remove(again, P("/classes")) == HKDB_OK);
    hkdb_builder_free(again);
    hkdb_close(db);
    puts("hkdb-write-c-ok");
}
