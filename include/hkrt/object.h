/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * @file
 * The object model: `IObject`, and objects the runtime manages. Included by
 * hkrt.h, after `hk_type_id` is defined.
 */
#ifndef HKRT_OBJECT_H
#define HKRT_OBJECT_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * The namespace UUID that type IDs are derived from, with UUIDv5.
 *
 * Changing it changes every type ID. The value isn't settled yet and may
 * change.
 */
#define HK_TYPE_ID_NAMESPACE_INIT                                            \
    {{ 0x27, 0xec, 0xfc, 0xfc, 0x4f, 0x9a, 0x4d, 0xf5,                       \
       0xbd, 0x9b, 0x23, 0x15, 0xbe, 0xd5, 0x22, 0xc1 }}

/**
 * The type ID of `IObject`.
 *
 * It is UUIDv5(namespace, "interface Hikari.Foundation.IObject@1{}"). The
 * signature grammar isn't settled yet, so this may change too.
 */
#define HK_IOBJECT_ID_INIT                                                   \
    {{ 0x49, 0x65, 0x00, 0xfa, 0x26, 0x66, 0x5a, 0x38,                       \
       0x88, 0x4e, 0xa3, 0xb8, 0xb7, 0xdc, 0xfc, 0xf0 }}

typedef struct IObject IObject;

/**
 * The five slots every vtable starts with.
 *
 * They cannot fail and do not follow the status convention.
 */
typedef struct IObjectVtbl {
    /**
     * Asks the object for one of its interfaces.
     *
     * An object answers for every interface it implements and every base
     * those extend (an interface's later versions extend its earlier ones).
     *
     * @param out Receives an owned reference on success, otherwise null.
     * @return Whether the object has the interface.
     */
    bool (*query)(IObject* self, const hk_type_id* id, void** out);
    uint32_t (*retain)(IObject* self);   /**< The count is for debugging only. */
    uint32_t (*release)(IObject* self);  /**< The count is for debugging only. */
    /**
     * Lists the object's most derived interfaces, without their bases and
     * without `IObject`.
     *
     * @return A newly allocated array of `*count` IDs; free it with
     *         `hk_free`. May be null when `*count` is 0.
     */
    hk_type_id* (*type_ids)(IObject* self, uint32_t* count);
    /**
     * The name of the object's class.
     *
     * @return An owned string; empty (null) for objects that are not class
     *         instances.
     */
    hk_string (*class_name)(IObject* self);
} IObjectVtbl;

/**
 * The base interface.
 *
 * Every interface pointer points at a structure whose first field is its
 * vtable pointer, and every vtable starts with `IObjectVtbl`.
 */
struct IObject {
    const IObjectVtbl* vtable;
};

/*
 * Runtime-managed objects. This part isn't settled yet and may change.
 *
 * A class can let the runtime implement IObject for it:
 *
 *   - its vtables are static data whose five IObject slots are the
 *     hk_object_* functions below, each vtable immediately preceded by an
 *     hk_vtable_prefix (put both in one struct and point at the vtable);
 *   - its instances come from hk_object_alloc, which puts the runtime's
 *     header (the reference count) in front of the object.
 *
 * Counting and identity are then the runtime's; the only code of the
 * class's that runs for them is its hooks (deinit, and the optional query
 * fallback and describe). Consumers see an ordinary object.
 */

/** One interface a runtime-managed class implements. */
typedef struct hk_interface_entry {
    hk_type_id id;  /**< A listed interface; `query` answers exactly these. */
    size_t offset;  /**< Of the interface's vtable pointer in the object. */
} hk_interface_entry;

/**
 * The static description of a runtime-managed class.
 *
 * See `hk_object_alloc` for making instances.
 */
typedef struct hk_class_info {
    uint32_t size;             /**< `sizeof(hk_class_info)`. */
    uint32_t interface_count;  /**< At least 1; the first entry is the identity. */
    const uint8_t* name;       /**< UTF-8, not terminated. */
    size_t name_len;
    size_t object_size;
    size_t object_align;       /**< A power of two. */
    const hk_interface_entry* interfaces;
    /**
     * Required. Runs once, when the last reference goes, before the base
     * (if composed) is destroyed and the storage freed.
     *
     * It may retain and release the object briefly, but not keep a
     * reference: that is reported on stderr, and aborts in debug builds
     * (release builds leak the object rather than free it).
     */
    void (*deinit)(void* object);
    /**
     * Optional. Answers `query` for an ID that isn't listed (a tear-off).
     *
     * @return A borrowed pointer whose `IObject` slots act on this object,
     *         or null. Such IDs are not in `type_ids`.
     */
    void* (*query)(void* object, const hk_type_id* id);
    const void* trace;         /**< Reserved: null. */
    /** Optional. A developer-facing description, owned. */
    hk_string (*describe)(void* object);
} hk_class_info;

/** What immediately precedes each vtable of a runtime-managed class. */
typedef struct hk_vtable_prefix {
    const hk_class_info* class_info;
    size_t offset;  /**< This vtable pointer's offset in the object. */
} hk_vtable_prefix;

/**
 * Allocates zeroed storage for an instance, with a count of 1 and the
 * runtime's header in front.
 *
 * Write the object (vtable pointers first) before anyone sees it.
 *
 * @warning An invalid description aborts.
 */
void* hk_object_alloc(const hk_class_info* class_info);
/** Frees an instance whose construction failed, without its deinit. */
void  hk_object_abandon(const hk_class_info* class_info, void* object);

/** The `query` slot of every runtime-managed object. */
bool        hk_object_query(IObject* self, const hk_type_id* id, void** out);
/** The `retain` slot of every runtime-managed object. */
uint32_t    hk_object_retain(IObject* self);
/** The `release` slot of every runtime-managed object. */
uint32_t    hk_object_release(IObject* self);
/** The `type_ids` slot of every runtime-managed object. */
hk_type_id* hk_object_type_ids(IObject* self, uint32_t* count);
/** The `class_name` slot of every runtime-managed object. */
hk_string   hk_object_class_name(IObject* self);
/** The describe hook's answer, else the class name. Owned. */
hk_string   hk_object_describe(IObject* self);

/**
 * Composition: makes `base` the base of `outer`.
 *
 * From then on `base`'s `IObject` slots act on the outermost object, which
 * answers query for the base's interfaces and destroys it after its own
 * deinit.
 *
 * @param outer Must be managed and still being constructed: uniquely held,
 *              not composed, and without a base yet.
 * @param base  Must be managed, uniquely held and not composed. Consumed.
 * @warning Anything else aborts.
 */
void hk_object_compose(IObject* outer, IObject* base);

#ifdef __cplusplus
}
#endif

#endif /* HKRT_OBJECT_H */
