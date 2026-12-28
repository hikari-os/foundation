// SPDX-License-Identifier: MPL-2.0

/* The checks are asserts: they must run in release builds too. */
#undef NDEBUG
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "hkdb.h"

#define GET(db, p, out) hkdb_get(db, p, strlen(p), out)

int main(int argc, char** argv) {
    (void)argc;
    assert(hkdb_abi_version() == 1);
    hkdb* db = NULL;
    assert(hkdb_open("/nonexistent.hkdb", 0, &db) == HKDB_NOT_FOUND);
    for (uint32_t flags = 0; flags < 4; flags++) {
        assert(hkdb_open(argv[1], flags | HKDB_OPEN_VERIFY, &db) == HKDB_OK);
        hkdb_value v;
        assert(GET(db, "/window/width", &v) == HKDB_OK && v.kind == HKDB_KIND_I64 && v.as.i64 == 800);
        assert(GET(db, "/window/height", &v) == HKDB_NOT_FOUND);
        assert(GET(db, "/classes/Example.Widgets.Button", &v) == HKDB_OK && v.kind == HKDB_KIND_ARRAY && v.count == 2);
        hkdb_value e;
        assert(hkdb_array_get(db, &v, 0, &e) == HKDB_OK && e.kind == HKDB_KIND_STRING);
        assert(strcmp((const char*)e.as.data, "/usr/lib/libwidgets.so") == 0 && e.count == 22);
        assert(hkdb_array_get(db, &v, 2, &e) == HKDB_NOT_FOUND);
        assert(hkdb_dir_child(db, &v, 0, NULL, NULL, &e) == HKDB_BAD_ARGUMENT);
        hkdb_value root;
        assert(hkdb_root(db, &root) == HKDB_OK && root.count == 4);
        const char* name; size_t len;
        assert(hkdb_dir_child(db, &root, 3, &name, &len, &e) == HKDB_OK && strcmp(name, "window") == 0);
        assert(hkdb_dir_get(db, &e, "scale", 5, &v) == HKDB_OK && v.as.f64 == 1.5);
        assert(hkdb_dir_child(db, &root, 4, &name, &len, &e) == HKDB_NOT_FOUND);
        uint8_t id[16]; hkdb_content_id(db, id);
        assert(id[0] == 7 && id[15] == 7);
        hkdb_close(db);
    }
    puts("hkdb-c-ok");
}
