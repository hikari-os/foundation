// SPDX-License-Identifier: MPL-2.0

/* Activation hooks through the C ABI: asked in order before the registry,
 * passing with HK_ACTIVATION_NOT_FOUND, and refused once the first
 * hk_get_factory has initialized activation. Run with the user and system
 * registries pointed at empty directories (CTest does). */

#include <hkrt.h>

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

/* A static factory: counting is enough to see references come and go. */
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

static int first_calls, second_calls;

/* Passes on everything. */
static hk_status first_hook(hk_string class_name, uint32_t abi_version,
                            IObject** factory, hk_error** error) {
    (void)class_name;
    (void)abi_version;
    (void)factory;
    (void)error;
    first_calls++;
    return HK_ACTIVATION_NOT_FOUND;
}

/* Answers Example.Hooked at ABI version 2; passes on the rest. */
static hk_status second_hook(hk_string class_name, uint32_t abi_version,
                             IObject** factory, hk_error** error) {
    (void)error;
    second_calls++;
    uint32_t length = 0;
    const char* name = hk_string_buffer(class_name, &length);
    if (abi_version == 2 && length == strlen("Example.Hooked") &&
        memcmp(name, "Example.Hooked", length) == 0) {
        fake.vtable->retain(&fake);
        *factory = &fake;
        return HK_OK;
    }
    return HK_ACTIVATION_NOT_FOUND;
}

static hk_status get(const char* name, uint32_t abi_version, IObject** factory) {
    hk_string string = hk_string_create_unchecked(name, (uint32_t)strlen(name));
    hk_error* error = NULL;
    hk_status status = hk_get_factory(string, abi_version, factory, &error);
    if (status != HK_OK) {
        CHECK(error != NULL);
        CHECK(*factory == NULL);
        hk_error_release(error);
    }
    hk_string_release(string);
    return status;
}

int main(void) {
    CHECK(hk_add_activation_hook(first_hook) == HK_OK);
    CHECK(hk_add_activation_hook(second_hook) == HK_OK);

    IObject* factory = NULL;
    CHECK(get("Example.Hooked", 2, &factory) == HK_OK);
    CHECK(factory == &fake);
    CHECK(references == 1);
    CHECK(first_calls == 1 && second_calls == 1);
    if (factory) {
        factory->vtable->release(factory);
    }

    /* Both hooks pass: the registry (empty here) has the last word. */
    CHECK(get("Example.Hooked", 1, &factory) == HK_ACTIVATION_NOT_FOUND);
    CHECK(get("Example.Nowhere", 2, &factory) == HK_ACTIVATION_NOT_FOUND);
    CHECK(first_calls == 3 && second_calls == 3);

    /* Activation is initialized: no more hooks. */
    CHECK(hk_add_activation_hook(first_hook) == HK_INVALID_STATE);
    CHECK(get("Example.Hooked", 2, &factory) == HK_OK);
    CHECK(first_calls == 4);
    if (factory) {
        factory->vtable->release(factory);
    }
    CHECK(references == 0);

    if (failures) {
        fprintf(stderr, "%d check(s) failed\n", failures);
        return 1;
    }
    printf("hooks: ok\n");
    return 0;
}
