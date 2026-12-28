/* SPDX-License-Identifier: MIT OR Apache-2.0 */

/**
 * @file
 * The runtime's thread pools and reactor. Included by hkrt.h, after
 * bytes.h.
 *
 * One reactor and two pools per process, owned by the runtime and not
 * pluggable. Components never bring their own event loop. The reactor is
 * completion-based: io_uring on Linux where the kernel allows it, else
 * epoll on Linux and kqueue on Apple platforms, which wait for pipes,
 * sockets and terminals to be ready and run regular files' reads and
 * writes on the blocking pool. HKRT_REACTOR=io_uring, epoll or kqueue
 * chooses explicitly; the choice is made once, at the first request.
 *
 * The CPU pool (one worker per core, work stealing, more workers added
 * while every one is blocked) runs short work; the blocking pool (grows on
 * demand, idle threads exit) runs work that waits.
 *
 * Memory: a read's buffer and a write's bytes belong to the request from
 * submission until its completion, so the kernel never writes into memory
 * that is gone, cancellation included. A read's buffer is given back
 * through the completion whatever happens.
 *
 * Completions run on the pool, never on the reactor's own thread.
 * Requests start at once (projections make them cold operations).
 */
#ifndef HKRT_REACTOR_H
#define HKRT_REACTOR_H

#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * Runs `work(context)` once, soon, on the CPU pool.
 *
 * @note This is for work that does not block. A worker that blocks holds up
 *       the work queued behind it until the pool notices (about half a
 *       second) and adds a worker.
 */
void hk_pool_submit(void (*work)(void* context), void* context);

/**
 * Runs `work(context)` once, soon, on the blocking pool.
 *
 * This is for work that waits: a blocking system call, a lock held
 * elsewhere.
 */
void hk_pool_submit_blocking(void (*work)(void* context), void* context);

/**
 * An operating system handle: a file descriptor on Unix; a HANDLE or SOCKET
 * on Windows, which are pointer-sized.
 */
typedef intptr_t hk_os_handle;

/**
 * A request's handle.
 *
 * Cancel the request with `hk_io_cancel`. Release the handle with
 * `hk_io_release`; the request still completes.
 */
typedef struct hk_io hk_io;

/** The offset meaning the current position (and for pipes and sockets). */
#define HK_IO_CURRENT UINT64_MAX

/**
 * A request's completion. Called once per request, on a pool thread.
 *
 * @param result The number of bytes transferred (0 for a timeout), or a
 *               negative errno (-ECANCELED when cancelled before it did
 *               anything).
 * @param buffer A read's buffer, owned by the callee, its length grown by
 *               what was read. Null for other requests.
 */
typedef void (*hk_io_complete)(void* context, int64_t result, hk_buffer buffer);

/**
 * Reads from `handle` at `offset` into `buffer`, after its length and up to
 * its capacity.
 *
 * The runtime never changes `handle`'s flags. With epoll or kqueue, a
 * blocking pipe, socket or terminal is read on the blocking pool once it is
 * ready, and a non-blocking one on the reactor's thread.
 *
 * @param handle Must stay open until the completion. A handle that can't be
 *               one (on Unix, negative or beyond int) completes with
 *               -EBADF.
 * @param buffer Moved in. A null buffer completes with -EINVAL.
 */
hk_io* hk_io_read(hk_os_handle handle, uint64_t offset, hk_buffer buffer,
                  hk_io_complete complete, void* context);

/**
 * Writes `data` to `handle` at `offset`.
 *
 * The result may be shorter than `data`.
 *
 * @param data An owned reference, consumed.
 */
hk_io* hk_io_write(hk_os_handle handle, uint64_t offset, hk_bytes data,
                   hk_io_complete complete, void* context);

/** Completes with 0 after `nanoseconds`. */
hk_io* hk_io_timeout(uint64_t nanoseconds, hk_io_complete complete,
                     void* context);

/**
 * Asks a request to stop.
 *
 * Cancellation is cooperative: the request completes as soon as the kernel
 * lets it, with -ECANCELED or with whatever it reached first. This does
 * nothing once the request has completed.
 */
void hk_io_cancel(hk_io* io);

/** Releases a request's handle. Null is ignored. */
void hk_io_release(hk_io* io);

/** The backend in use: "io_uring", "epoll" or "kqueue" (static). */
const char* hk_io_backend(void);

#ifdef __cplusplus
}
#endif

#endif /* HKRT_REACTOR_H */
