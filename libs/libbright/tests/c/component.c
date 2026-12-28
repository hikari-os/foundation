// SPDX-License-Identifier: MPL-2.0

/* A test component for manifest.c: answers Example.Listed.Gadget and
 * Example.Probe.Widget with a static factory, and says it doesn't provide
 * anything else. The build puts it in probe/Example.Probe.<so|dylib> and
 * copies it to Example.Listed.image beside the test. */

#include <hkrt.h>

#include <string.h>

static int references;

static bool fake_query(IObject* self, const hk_type_id* id, void** out) {
    (void)self;
    (void)id;
    *out = NULL;
    return false;
}
static uint32_t fake_retain(IObject* self) {
    (void)self;
    return (uint32_t)++references;
}
static uint32_t fake_release(IObject* self) {
    (void)self;
    return (uint32_t)--references;
}
static hk_type_id* fake_type_ids(IObject* self, uint32_t* count) {
    (void)self;
    *count = 0;
    return NULL;
}
static hk_string fake_class_name(IObject* self) {
    (void)self;
    return NULL;
}
static const IObjectVtbl fake_vtable = {
    fake_query, fake_retain, fake_release, fake_type_ids, fake_class_name,
};
static IObject fake = {&fake_vtable};

static bool is(hk_string string, const char* expected) {
    uint32_t length = 0;
    const char* data = hk_string_buffer(string, &length);
    return length == strlen(expected) && memcmp(data, expected, length) == 0;
}

__attribute__((visibility("default")))
hk_status hk_component_get_factory(hk_string class_name, IObject** factory,
                                   hk_error** error) {
    (void)error;
    if (is(class_name, "Example.Listed.Gadget") || is(class_name, "Example.Probe.Widget")) {
        fake.vtable->retain(&fake);
        *factory = &fake;
        return HK_OK;
    }
    return HK_ACTIVATION_NOT_FOUND;
}
