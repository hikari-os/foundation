/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * @file
 * libhkmf: the compiled manifest format (.hkmf; magic `"HKMF\r\n\x1a\n"`).
 *
 * A manifest is compiled XML, embedded in an image or at the root of a
 * bundle. This library reads manifests; writing them is the SDK's job.
 * Always a shared library. The names and codes here may still change, but
 * once a function is exported its meaning and signature never do (a
 * changed one gets a new name).
 *
 * An `hkmf` is an open manifest, checked against every rule of the format
 * when it is opened, so nothing after that can fail on bad data. It is
 * immutable: any number of threads may use it at once. Strings read from it
 * borrow from it, and are valid until `hkmf_close`.
 *
 * The document is a tree of elements, numbered in document order (preorder;
 * 0 is the root). Elements are walked with first_child and next_sibling, or
 * looked up with `hkmf_find_child`. Names are a namespace URI (absent for
 * no namespace) and a local name. Which namespaces a reader must understand
 * is the vocabulary's business, not the format's: a reader sees every
 * element and attribute, including those of vocabularies it doesn't know.
 */
#ifndef HKMF_H
#define HKMF_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define HKMF_OK           0
#define HKMF_NOT_FOUND    1 /**< No such file, element, attribute or namespace. */
#define HKMF_BAD_ARGUMENT 2 /**< A null pointer. */
#define HKMF_IO_ERROR     3
/* Not a valid manifest: */
#define HKMF_NOT_HKMF               10 /**< Bad magic. */
#define HKMF_UNSUPPORTED_VERSION    11
#define HKMF_UNSUPPORTED_FLAGS      12
#define HKMF_TRUNCATED              13
#define HKMF_BAD_LENGTH             14 /**< Lengths inconsistent, or padding not zero. */
#define HKMF_TOO_LARGE              15 /**< Over 16 MiB. */
#define HKMF_BAD_CHECKSUM           16
#define HKMF_BAD_STRING             17 /**< Malformed string table, bad UTF-8, or a character XML forbids. */
#define HKMF_BAD_INDEX              18
#define HKMF_BAD_STRUCTURE          19 /**< Not one tree, or attributes out of element order. */
#define HKMF_NO_ROOT                20
#define HKMF_TOO_DEEP               21 /**< Elements nested deeper than 64. */
#define HKMF_TOO_MANY_ATTRIBUTES    22 /**< More than 256 on an element. */
#define HKMF_MIXED_CONTENT          23 /**< An element with children and text. */
#define HKMF_BAD_NAME               24
#define HKMF_BAD_NAMESPACE          25 /**< Empty, reserved or repeated URI, or a repeated prefix. */
#define HKMF_DUPLICATE_ATTRIBUTE    26

/** No element (a missing first child or next sibling). */
#define HKMF_NONE UINT32_MAX

/** An open manifest. Immutable, so any number of threads may use it. */
typedef struct hkmf hkmf;

/**
 * A borrowed UTF-8 string, NOT NUL-terminated.
 *
 * `data` is null when the string is absent (no namespace, no text), which
 * is not the same as empty.
 */
typedef struct hkmf_str {
    const char* data;
    size_t len;
} hkmf_str;

/** An element of the document. */
typedef struct hkmf_element {
    hkmf_str ns;   /**< Namespace URI; absent for none. */
    hkmf_str name; /**< Local name. */
    hkmf_str text; /**< Absent when it has none (an element with children has none). */
    uint32_t attribute_count;
    /**
     * Elements below it: the next element outside its subtree is
     * index + 1 + descendant_count.
     */
    uint32_t descendant_count;
    uint32_t first_child;  /**< `HKMF_NONE` if none. */
    uint32_t next_sibling; /**< `HKMF_NONE` if none. */
} hkmf_element;

/** An attribute of an element. */
typedef struct hkmf_attribute {
    hkmf_str ns; /**< Namespace URI; absent for none (as unprefixed attributes are). */
    hkmf_str name;
    hkmf_str value;
} hkmf_attribute;

/** The library's ABI version. */
uint32_t hkmf_abi_version(void);

/**
 * Opens the manifest in the file at `path`: a bundle's or a plugin's.
 *
 * Bytes after the manifest are ignored.
 *
 * @param path NUL-terminated; UTF-8 on Windows.
 */
int32_t hkmf_open(const char* path, hkmf** m);
/**
 * Opens a copy of the manifest in `len` bytes.
 *
 * Bytes after the manifest are ignored, so this can take an image's
 * embedded manifest with an ELF note's padding after it.
 */
int32_t hkmf_open_bytes(const void* bytes, size_t len, hkmf** m);
/** Closes a manifest. Null is ignored. */
void hkmf_close(hkmf* m);

/** The number of namespaces the document uses. */
uint32_t hkmf_namespace_count(const hkmf* m);
/**
 * Namespace `index` of the document.
 *
 * @param uri    Receives the namespace URI.
 * @param prefix Receives the prefix it was written with (empty for the
 *               default namespace). The prefix is cosmetic.
 */
int32_t hkmf_get_namespace(const hkmf* m, uint32_t index, hkmf_str* uri, hkmf_str* prefix);

/** The number of elements. At least 1. */
uint32_t hkmf_element_count(const hkmf* m);
/** Element `index`, in document order (0 is the root). */
int32_t hkmf_get_element(const hkmf* m, uint32_t index, hkmf_element* out);
/** Attribute `i` of an element, in document order. */
int32_t hkmf_get_attribute(const hkmf* m, uint32_t element, uint32_t i, hkmf_attribute* out);
/**
 * The value of an element's attribute called `name` in `ns`.
 *
 * @param ns Null for no namespace.
 */
int32_t hkmf_find_attribute(const hkmf* m, uint32_t element, const char* ns, size_t ns_len,
                            const char* name, size_t name_len, hkmf_str* value);
/**
 * The first child of `parent` called `name` in `ns` that comes after the
 * child `after`.
 *
 * Pass the last index found back as `after` to visit every such child.
 *
 * @param after `HKMF_NONE` to start from the first child.
 * @param ns    Null for no namespace.
 */
int32_t hkmf_find_child(const hkmf* m, uint32_t parent, uint32_t after, const char* ns,
                        size_t ns_len, const char* name, size_t name_len, uint32_t* index);

#ifdef __cplusplus
}
#endif

#endif /* HKMF_H */
