/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * @file
 * In-process activation. Included by hkrt.h, after hstring.h, object.h and
 * error.h.
 *
 * A class is looked up in this order, and the first match wins:
 *
 *   1. activation hooks;
 *   2. the application's manifest (the bundle's Contents/manifest, the
 *      executable's embedded one, or a host's from
 *      `hk_set_application_manifest`): its Library entries, then its
 *      frameworks', then probing by namespace;
 *   3. the user scope;
 *   4. the system scope.
 *
 * Libraries are loaded once per file and never unloaded. Factories are
 * cached per (class, ABI version). The names and codes here aren't settled
 * yet and may change.
 */
#ifndef HKRT_ACTIVATION_H
#define HKRT_ACTIVATION_H

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* The statuses hk_get_factory returns: also the codes of its error, in the
 * "Hikari.Activation" domain (HK_ERROR_DOMAIN_ACTIVATION). */
#define HK_ACTIVATION_NOT_FOUND              1 /**< No scope has the class, or its library doesn't. */
#define HK_ACTIVATION_ABI_VERSION_NOT_FOUND  2 /**< The class is known, but not at that ABI version. */
#define HK_ACTIVATION_LOAD_FAILED            3 /**< The library could not be loaded. */
#define HK_ACTIVATION_NOT_A_LIBRARY          4 /**< The image has no `hk_component_get_factory`. */
#define HK_ACTIVATION_FACTORY_FAILED         5 /**< The library's entry point failed. */

/**
 * The one entry point a library exports, `hk_component_get_factory`.
 *
 * Activation asks the library the registry names; programs export nothing.
 *
 * @return `HK_OK` and an owned factory, or a non-zero status (1 for a class
 *         the library does not provide) with `*error` written.
 */
typedef hk_status (*hk_component_get_factory_fn)(hk_string class_name,
                                                 IObject** factory,
                                                 hk_error** error);

/**
 * Activates `class_name` in-process at `abi_version`.
 *
 * @param factory Receives an owned reference to the class's factory, or
 *                null on failure.
 * @param error   On failure, receives an owned error, never null. Usually
 *                it is in the activation domain, with the status as its
 *                code and the fields "class" and "abi_version", plus
 *                "library" once a library is named. For
 *                `HK_ACTIVATION_FACTORY_FAILED` the component's own error
 *                is its cause. The other case is `HK_UNEXPECTED`, with a
 *                "Hikari.Runtime" Unexpected error.
 * @return `HK_OK`, one of the `HK_ACTIVATION_*` statuses, or
 *         `HK_UNEXPECTED`.
 */
hk_status hk_get_factory(hk_string class_name, uint32_t abi_version,
                         IObject** factory, hk_error** error);

/**
 * An activation hook, with the signature and contract of `hk_get_factory`.
 *
 * @return `HK_OK` and an owned factory to answer; another status and an
 *         owned error to fail; or `HK_ACTIVATION_NOT_FOUND` to pass (any
 *         error it wrote is released).
 */
typedef hk_status (*hk_activation_hook_fn)(hk_string class_name, uint32_t abi_version,
                                           IObject** factory, hk_error** error);

/**
 * Adds an activation hook.
 *
 * Hooks are asked before the registry on every `hk_get_factory`, in the
 * order they were added. Runtime support libraries use them for what the
 * runtime doesn't do itself, such as a development path of libraries built
 * without packaging tooling.
 *
 * Hooks must be added before activation is initialized by the first
 * `hk_get_factory` (from a static constructor, or early in main). Hooks are
 * never removed.
 *
 * @note libbright doesn't refuse hooks in secure-execution processes: a
 *       hook reading the environment must ignore it there.
 * @param hook A null hook aborts.
 * @return `HK_OK`, or `HK_INVALID_STATE` once activation is initialized.
 */
hk_status hk_add_activation_hook(hk_activation_hook_fn hook);

/**
 * Gives the application's compiled manifest (.hkmf), for a host whose main
 * image isn't the application (an interpreter).
 *
 * Only the manifest's Library entries and development settings are
 * honoured. It replaces the bundle's or the executable's manifest. Call
 * this before the first `hk_get_factory`, at most once.
 *
 * @param base_dir What images and development paths are relative to. If it
 *                 is empty, they are relative to the executable's
 *                 directory.
 * @return `HK_OK`; `HK_INVALID_DATA` if the bytes aren't an application
 *         manifest; `HK_INVALID_STATE` if activation has started, a
 *         manifest was already given, or the process runs with elevated
 *         privileges (refused there).
 */
hk_status hk_set_application_manifest(const uint8_t* manifest, size_t length,
                                      hk_string base_dir);

/**
 * The process's main bundle, which is what hikari-bundle:main names.
 *
 * When the executable's real path is
 * `<bundle>/Contents/bin/<tuple>/<name>`, this is the bundle's directory as
 * an absolute path. A host's manifest doesn't change it. This function
 * isn't settled yet and may change.
 *
 * @return Borrowed: the same string for the life of the process. Null when
 *         the executable isn't in a bundle.
 */
hk_string hk_main_bundle_path(void);

#ifdef __cplusplus
}
#endif

#endif /* HKRT_ACTIVATION_H */
