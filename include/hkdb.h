/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * @file
 * libhkdb: the .hkdb file format.
 *
 * An .hkdb file is an immutable, hierarchical key-value store that is read
 * in place. The format is described in hkdb.md in the spec repo, and is
 * still a proposal. Always a shared library. The names and codes here may
 * still change, but once a function is exported its meaning and signature
 * never do (a changed one gets a new name).
 *
 * An `hkdb` is an open file. It is immutable, so any number of threads may
 * use it at once. Values read from it borrow from it, and are valid until
 * `hkdb_close`. Malformed parts of a file give `HKDB_INVALID` for the
 * lookups that reach them; nothing in a file can crash the reader.
 *
 * An `hkdb_builder` is a file's contents being changed (one thread at a
 * time), written with `hkdb_builder_write`, or changed in place under the
 * file's lock with `hkdb_update`. Files are never changed in place: a write
 * replaces the file atomically, and open readers keep the old one.
 */
#ifndef HKDB_H
#define HKDB_H

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

#define HKDB_OK           0
#define HKDB_NOT_FOUND    1 /**< No such key, child, element or file. */
#define HKDB_INVALID      2 /**< The part of the file the lookup reached is malformed. */
#define HKDB_BAD_ARGUMENT 3 /**< A null pointer, or a value of the wrong kind. */
#define HKDB_IO_ERROR     4
#define HKDB_NOT_HKDB     5 /**< Not an .hkdb file. */
#define HKDB_UNSUPPORTED  6 /**< A major version or layout this library doesn't read. */
#define HKDB_CORRUPT      7 /**< Truncated, bad checksum, or bad index. */
#define HKDB_CONFLICT     8 /**< A value where a directory is needed, or the reverse. */
#define HKDB_TOO_LARGE    9 /**< The file would be 4 GiB or more. */
#define HKDB_TOO_DEEP    10 /**< Arrays nested more than 32 deep. */

/* hkdb_open flags. */
#define HKDB_OPEN_MAP    1u /**< Map the file rather than read it (large files). */
#define HKDB_OPEN_VERIFY 2u /**< Verify the checksum (small files). */

/* Value kinds: the hk_value kinds where those exist. */
#define HKDB_KIND_DIRECTORY 0u
#define HKDB_KIND_BOOL      1u
#define HKDB_KIND_I64       2u
#define HKDB_KIND_U64       3u
#define HKDB_KIND_F64       4u
#define HKDB_KIND_STRING    5u
#define HKDB_KIND_BYTES     6u
#define HKDB_KIND_DURATION  7u /**< Nanoseconds, in i64. */
#define HKDB_KIND_INSTANT   8u /**< Nanoseconds since the Unix epoch, UTC, in i64. */
#define HKDB_KIND_ARRAY     9u

/** An open .hkdb file. Immutable, so any number of threads may use it. */
typedef struct hkdb hkdb;

/** A value read from a file, borrowing from it until `hkdb_close`. */
typedef struct hkdb_value {
    uint32_t kind; /**< `HKDB_KIND_*`. */
    /**
     * String and bytes: length. Directory and array: number of children
     * or elements.
     */
    uint32_t count;
    /**
     * Directory and array: an opaque cursor, for `hkdb_dir_*` and
     * `hkdb_array_get`.
     */
    uint64_t cursor;
    union {
        bool           boolean;
        int64_t        i64;
        uint64_t       u64;
        double         f64;
        /** String (UTF-8) and bytes; followed by a NUL either way. */
        const uint8_t* data;
    } as;
} hkdb_value;

/** The library's ABI version, for feature checks. */
uint32_t hkdb_abi_version(void);

/**
 * Opens the file at `path`.
 *
 * The file may be replaced while open; this keeps reading the old one.
 *
 * @param path  NUL-terminated; UTF-8 on Windows.
 * @param flags `HKDB_OPEN_*`.
 */
int32_t hkdb_open(const char* path, uint32_t flags, hkdb** db);
/** Opens a copy of `len` bytes. `HKDB_OPEN_MAP` is ignored. */
int32_t hkdb_open_bytes(const void* bytes, size_t len, uint32_t flags, hkdb** db);
/** Closes a file. Null is ignored. */
void hkdb_close(hkdb* db);

/**
 * Writes 16 bytes derived from the file's contents (FNV-1a 128).
 *
 * The same contents always make the same file, and different contents
 * (almost surely) a different ID.
 */
void hkdb_content_id(const hkdb* db, uint8_t id[16]);

/** The root directory. */
int32_t hkdb_root(const hkdb* db, hkdb_value* out);
/**
 * The value at `path`.
 *
 * @param path Like "/a/b"; `path_len` bytes, UTF-8.
 */
int32_t hkdb_get(const hkdb* db, const char* path, size_t path_len, hkdb_value* out);
/**
 * Child `index` of a directory, in name order.
 *
 * @param name Receives the child's name, borrowed and followed by a NUL.
 * @return `HKDB_NOT_FOUND` past the end.
 */
int32_t hkdb_dir_child(const hkdb* db, const hkdb_value* dir, uint32_t index,
                       const char** name, size_t* name_len, hkdb_value* out);
/** The child of a directory called `name`. */
int32_t hkdb_dir_get(const hkdb* db, const hkdb_value* dir, const char* name,
                     size_t name_len, hkdb_value* out);
/**
 * Element `index` of an array.
 *
 * @return `HKDB_NOT_FOUND` past the end.
 */
int32_t hkdb_array_get(const hkdb* db, const hkdb_value* array, uint32_t index,
                       hkdb_value* out);

/* --- Building and writing ---------------------------------------------- */

/**
 * A file's contents being changed, by one thread at a time.
 *
 * Write it with `hkdb_builder_write`, or use `hkdb_update` to change a file
 * under its lock.
 */
typedef struct hkdb_builder hkdb_builder;

/**
 * A value to write.
 *
 * Arrays point at `count` items; strings and bytes at `count` bytes (no NUL
 * needed; strings UTF-8).
 */
typedef struct hkdb_item {
    uint32_t kind; /**< `HKDB_KIND_*`, not DIRECTORY. */
    uint32_t count;
    union {
        bool                    boolean;
        int64_t                 i64;
        uint64_t                u64;
        double                  f64;
        const uint8_t*          data;
        const struct hkdb_item* items;
    } as;
} hkdb_item;

/** A new, empty builder. */
hkdb_builder* hkdb_builder_new(void);
/** A builder holding an open file's contents. */
int32_t hkdb_builder_from(const hkdb* db, hkdb_builder** builder);
/** Frees a builder. Null is ignored. */
void hkdb_builder_free(hkdb_builder* builder);

/** Sets the value at `path`, creating its directories. */
int32_t hkdb_builder_set(hkdb_builder* builder, const char* path, size_t path_len,
                         const hkdb_item* item);
/** Creates the directory at `path`, and its parents. */
int32_t hkdb_builder_directory(hkdb_builder* builder, const char* path, size_t path_len);
/**
 * Removes the value or directory (and everything in it) at `path`.
 *
 * @return `HKDB_NOT_FOUND` if there was none.
 */
int32_t hkdb_builder_remove(hkdb_builder* builder, const char* path, size_t path_len);

/**
 * Builds the file's bytes.
 *
 * @param bytes Receives the bytes, which are the caller's: free them with
 *              `hkdb_bytes_free`.
 */
int32_t hkdb_builder_finish(const hkdb_builder* builder, uint8_t** bytes, size_t* len);
/** Frees bytes from `hkdb_builder_finish`. */
void hkdb_bytes_free(uint8_t* bytes, size_t len);

/**
 * Writes the file to `path`, replacing any file there atomically.
 *
 * @note This takes no lock. It is for a file one writer owns (an index
 *       built at install time); use `hkdb_update` where several may write.
 * @param path NUL-terminated.
 */
int32_t hkdb_builder_write(const hkdb_builder* builder, const char* path);

/**
 * The change `hkdb_update` makes.
 *
 * @return `HKDB_OK` to write what it leaves in the builder, anything else
 *         to write nothing (`hkdb_update` returns it).
 */
typedef int32_t (*hkdb_change_fn)(hkdb_builder* builder, void* context);

/**
 * Reads the file at `path`, lets `change` edit its contents and replaces
 * the file, all under the file's lock (`path` + ".lock").
 *
 * `change` gets the current contents, or an empty builder if there's no
 * file yet. A current file that is corrupt is left alone, and the call
 * returns `HKDB_CORRUPT` or the like.
 */
int32_t hkdb_update(const char* path, hkdb_change_fn change, void* context);

#ifdef __cplusplus
}
#endif

#endif
