/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * @file
 * Async operations. Included by hkrt.h, after object.h.
 *
 * Every operation extends `IAsyncInfo`: its vtable starts with
 * `IAsyncInfo`'s, so code that starts, cancels or waits on any operation
 * needs no query. A generic operation crosses the ABI one instantiation at
 * a time: each instantiation is an ordinary interface with its own type ID,
 * passing T with the standard calling convention.
 * `HK_DECLARE_ASYNC_OPERATION` and `HK_DECLARE_RECOVERABLE_ASYNC_OPERATION`
 * declare one; the instantiations the reactor returns through projections
 * are declared in this header.
 */
#ifndef HKRT_ASYNC_H
#define HKRT_ASYNC_H

#include <stdbool.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/* AsyncStatus (a closed i32 enum). */
#define HK_ASYNC_CREATED   0 /**< Not started: operations are cold. */
#define HK_ASYNC_RUNNING   1
#define HK_ASYNC_COMPLETED 2
#define HK_ASYNC_CANCELLED 3
#define HK_ASYNC_FAILED    4

/**
 * `AsyncCompleted(status: AsyncStatus)`, the completion delegate: an object
 * with one method.
 *
 * It is called once, on whichever thread finished the operation, or on the
 * registering thread if the operation had already finished.
 */
typedef struct AsyncCompleted AsyncCompleted;
/** The vtable of `AsyncCompleted`. */
typedef struct AsyncCompletedVtbl {
    IObjectVtbl base;
    int32_t (*invoke)(AsyncCompleted* self, int32_t status, hk_error** error);
} AsyncCompletedVtbl;
struct AsyncCompleted {
    const AsyncCompletedVtbl* vtable;
};

/** What every operation has. */
typedef struct IAsyncInfo IAsyncInfo;
/** The vtable of `IAsyncInfo`, which every operation's vtable starts with. */
typedef struct IAsyncInfoVtbl {
    IObjectVtbl base;
    int32_t (*status)(IAsyncInfo* self, int32_t* result, hk_error** error);
    /** Starts the operation. Only the first call has an effect. */
    int32_t (*start)(IAsyncInfo* self, hk_error** error);
    /**
     * Asks the operation to stop. Cancellation is cooperative; before
     * start, the operation finishes Cancelled at once.
     */
    int32_t (*cancel)(IAsyncInfo* self, hk_error** error);
    /**
     * Registers the completion delegate.
     *
     * @param handler Borrowed (retained if stored).
     * @param result  Receives false if a delegate was already registered.
     */
    int32_t (*on_completed)(IAsyncInfo* self, AsyncCompleted* handler,
                            bool* result, hk_error** error);
} IAsyncInfoVtbl;
struct IAsyncInfo {
    const IAsyncInfoVtbl* vtable;
};

/** An operation producing nothing. `get_result` is taken once. */
typedef struct IAsyncAction IAsyncAction;
/** The vtable of `IAsyncAction`. */
typedef struct IAsyncActionVtbl {
    IAsyncInfoVtbl base;
    int32_t (*get_result)(IAsyncAction* self, hk_error** error);
} IAsyncActionVtbl;
struct IAsyncAction {
    const IAsyncActionVtbl* vtable;
};

/**
 * Declares `IAsyncOperation<T>` as `NAME`.
 *
 * Its `get_result` writes the result, owned, on success. The result is
 * taken once; later calls fail with `HK_INVALID_STATE`.
 */
#define HK_DECLARE_ASYNC_OPERATION(NAME, T)                                  \
    typedef struct NAME NAME;                                                \
    typedef struct NAME##Vtbl {                                              \
        IAsyncInfoVtbl base;                                                 \
        int32_t (*get_result)(NAME* self, T* result, hk_error** error);        \
    } NAME##Vtbl;                                                            \
    struct NAME {                                                            \
        const NAME##Vtbl* vtable;                                            \
    }

/**
 * Declares `IRecoverableAsyncOperation<T>` as `NAME`.
 *
 * Its `get_result` writes the value whatever the status: the result, the
 * value given back with the error, or T's empty value (null for a buffer)
 * once taken.
 */
#define HK_DECLARE_RECOVERABLE_ASYNC_OPERATION(NAME, T)                      \
    HK_DECLARE_ASYNC_OPERATION(NAME, T)

HK_DECLARE_ASYNC_OPERATION(IAsyncOperation_u32, uint32_t);
HK_DECLARE_RECOVERABLE_ASYNC_OPERATION(IRecoverableAsyncOperation_buffer, hk_buffer);

/* Type IDs, checked against the Rust projection by
 * tests/hkrt-tests/tests/reactor.rs in the hkrt repo. */

/** The type ID of `IAsyncInfo`. */
#define HK_IASYNCINFO_ID_INIT                                                \
    {{ 0xb1, 0x54, 0xb8, 0x62, 0xee, 0xfd, 0x5f, 0x95,                       \
       0x97, 0x76, 0xbc, 0x4d, 0xe5, 0x3b, 0x43, 0xa1 }}
/** The type ID of `IAsyncAction`. */
#define HK_IASYNCACTION_ID_INIT                                              \
    {{ 0x82, 0xec, 0x00, 0xf4, 0x55, 0xa3, 0x5d, 0x73,                       \
       0x89, 0xb1, 0x6d, 0xca, 0x5a, 0xb4, 0x5e, 0x59 }}
/** The type ID of `IAsyncOperation<u32>`. */
#define HK_IASYNCOPERATION_U32_ID_INIT                                       \
    {{ 0xfb, 0x66, 0x09, 0x68, 0x58, 0x43, 0x5d, 0xb3,                       \
       0x9d, 0x14, 0x5b, 0xdb, 0xab, 0x9d, 0x3c, 0x94 }}
/** The type ID of `IRecoverableAsyncOperation<buffer>`. */
#define HK_IRECOVERABLEASYNCOPERATION_BUFFER_ID_INIT                         \
    {{ 0x9d, 0x04, 0x1b, 0xef, 0x1b, 0x6e, 0x5f, 0xce,                       \
       0x9f, 0x4d, 0x14, 0x8a, 0x6d, 0x0a, 0xf4, 0xf3 }}
/** The type ID of `AsyncCompleted`. */
#define HK_ASYNCCOMPLETED_ID_INIT                                            \
    {{ 0x68, 0xff, 0x35, 0xa3, 0xac, 0x4c, 0x57, 0x5d,                       \
       0x9a, 0xe5, 0xd5, 0xe4, 0xb0, 0x7a, 0x06, 0x95 }}

#ifdef __cplusplus
}
#endif

#endif /* HKRT_ASYNC_H */
