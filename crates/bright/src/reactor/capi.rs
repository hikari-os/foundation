// SPDX-License-Identifier: MPL-2.0

//! The C functions of [`super`] (`hkrt/reactor.h`).

use super::*;

/// Reads from `handle` at `offset` (or [`HK_IO_CURRENT`]) into `buffer`.
///
/// The buffer is moved into the request. The data is appended after the
/// buffer's current length, up to its capacity, and `complete` gets the
/// buffer back.
///
/// Returns the request's handle, which can be passed to [`hk_io_cancel`]
/// and must be released with [`hk_io_release`]. A `handle` that can't be a
/// descriptor completes with `-EBADF`, and a null `buffer` with `-EINVAL`.
///
/// # Safety
///
/// `handle` must stay open until the completion. `buffer` must be null or
/// owned (it is consumed). `complete(context, ...)` must be safe to call on
/// any thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_io_read(
    handle: HkOsHandle,
    offset: u64,
    buffer: HkBuffer,
    complete: HkIoComplete,
    context: *mut c_void,
) -> *mut HkIo {
    let Ok(fd) = c_int::try_from(handle) else {
        let op = Op::Read {
            fd: -1,
            offset,
            buffer,
        };
        return refuse(Request::new(op, complete, context), libc::EBADF);
    };
    // SAFETY: forwarded caller's contract.
    unsafe { read(fd, offset, buffer, false, complete, context) }
}

/// Writes `data` to `handle` at `offset` (or [`HK_IO_CURRENT`]).
///
/// `data` is an owned reference, and the request consumes it. A write can
/// be short: the result may be less than the length of `data`. Returns the
/// request's handle, as [`hk_io_read`] does.
///
/// # Safety
///
/// The same as [`hk_io_read`], and `data` must be null or an owned
/// reference.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_io_write(
    handle: HkOsHandle,
    offset: u64,
    data: HkBytes,
    complete: HkIoComplete,
    context: *mut c_void,
) -> *mut HkIo {
    let fd = c_int::try_from(handle).unwrap_or(-1);
    let request = Request::new(Op::Write { fd, offset, data }, complete, context);
    if fd < 0 {
        return refuse(request, libc::EBADF);
    }
    start(request)
}

/// Completes with 0 after `nanoseconds`, or `-ECANCELED` if cancelled
/// first.
///
/// # Safety
///
/// `complete(context, ...)` must be safe to call on any thread.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_io_timeout(
    nanoseconds: u64,
    complete: HkIoComplete,
    context: *mut c_void,
) -> *mut HkIo {
    let duration = Duration::from_nanos(nanoseconds);
    let deadline = Instant::now() + duration;
    start(Request::new(
        Op::Timeout { deadline, duration },
        complete,
        context,
    ))
}

/// Asks a request to stop.
///
/// Cancelling is cooperative. The request still completes, as soon as the
/// kernel lets it, either with `-ECANCELED` or with whatever result it got
/// to first. Cancelling a request that has already completed does nothing.
///
/// # Safety
///
/// `io` must be a handle not yet released.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_io_cancel(io: *mut HkIo) {
    if io.is_null() {
        return;
    }
    // SAFETY: a live handle (caller's contract); borrowed, not consumed.
    let request = core::mem::ManuallyDrop::new(unsafe { Arc::from_raw(io.cast_const()) });
    cancel(&request);
}

/// Releases a request's handle. This doesn't cancel anything: the request
/// still completes. Null is ignored.
///
/// # Safety
///
/// `io` must be null or a handle not yet released.
#[unsafe(no_mangle)]
pub unsafe extern "C" fn hk_io_release(io: *mut HkIo) {
    if !io.is_null() {
        // SAFETY: the caller's reference.
        drop(unsafe { Arc::from_raw(io.cast_const()) });
    }
}

/// Returns the name of the backend in use: `"io_uring"`, `"epoll"` or
/// `"kqueue"`. The string is static.
#[unsafe(no_mangle)]
pub extern "C" fn hk_io_backend() -> *const c_char {
    match backend() {
        #[cfg(target_os = "linux")]
        Backend::Uring(_) => c"io_uring".as_ptr(),
        Backend::Readiness(_) => readiness::NAME.as_ptr(),
    }
}
