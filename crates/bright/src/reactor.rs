// SPDX-License-Identifier: MPL-2.0

//! The runtime's reactor, which does asynchronous reads, writes and
//! timeouts.
//!
//! There is one reactor per process. You submit a request with a callback,
//! and the callback is called once with the result when the request
//! completes. The reactor can't be replaced with another implementation.
//!
//! # Backends
//!
//! On Linux the reactor uses `io_uring` where the kernel allows it.
//!
//! Otherwise it uses a readiness backend, built on `epoll` on Linux and on
//! `kqueue` on Apple platforms. Its thread waits in `epoll_wait` or
//! `kevent` for pipes, sockets and terminals to become ready. Timeouts use
//! a `timerfd` or an `EVFILT_TIMER`, and wake-ups an `eventfd` or an
//! `EVFILT_USER`. The thread does the reads and writes of non-blocking
//! descriptors itself. The runtime only makes its own descriptors
//! non-blocking, so a descriptor a caller passed in may still block, and
//! its reads and writes run on the blocking pool instead, one at a time per
//! direction. Regular files always count as ready, so their reads and
//! writes run on the blocking pool too. On Linux a file read first tries
//! `preadv2(RWF_NOWAIT)`, which succeeds at once when the pages are cached.
//!
//! Setting `HKRT_REACTOR` to `io_uring` or `epoll` (on Linux) or `kqueue`
//! (on Apple platforms) picks a backend explicitly. The choice is made
//! once, at the first submission.
//!
//! # Memory
//!
//! A read's buffer and a write's `bytes` belong to the request from
//! submission until the completion is delivered. That way the kernel never
//! writes into memory that has gone away, even when a request is cancelled.
//! A read's buffer always comes back through the completion, whatever
//! happened.
//!
//! # Completions
//!
//! Completions always run on the thread pool (`pool.rs`), never on the
//! reactor's own thread.

pub mod capi;

use core::ffi::{c_char, c_int, c_void};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use crate::abi::{HkBuffer, HkBytes};

use crate::buffer::{hk_buffer_data, hk_buffer_release, hk_buffer_set_length};
use crate::bytes::{hk_bytes_data, hk_bytes_release};
use crate::pool;

/// An operating system handle (`hk_os_handle` in C, an `intptr_t`).
///
/// On Unix it is a file descriptor. On Windows it is a `HANDLE` or a
/// `SOCKET`, which are pointer-sized. On Unix a value that doesn't fit in
/// an `int` is never a descriptor.
pub type HkOsHandle = isize;

/// The `offset` that means "at the file's current position". Pipes and
/// sockets have no positions, so they always use it.
pub const HK_IO_CURRENT: u64 = u64::MAX;

/// A request's completion callback. It is called once per request, on a
/// pool thread.
///
/// `result` is the number of bytes transferred (0 for a timeout), or a
/// negative `errno`. A request that was cancelled before it did anything
/// gets `-ECANCELED`.
///
/// For a read, `buffer` is the buffer that was passed in, with its length
/// grown by what was read. It is given back whatever happened. For other
/// requests it is null.
pub type HkIoComplete = unsafe extern "C" fn(context: *mut c_void, result: i64, buffer: HkBuffer);

/// What a request does, together with the memory it owns while it runs.
enum Op {
    Read {
        fd: c_int,
        offset: u64,
        buffer: HkBuffer,
    },
    Write {
        fd: c_int,
        offset: u64,
        data: HkBytes,
    },
    Timeout {
        deadline: Instant,
        #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
        duration: Duration,
    },
    /// The request has completed and its memory has been handed on.
    Done,
}

/// One submitted request. It is shared through an `Arc`: the caller's
/// handle holds one reference and the reactor another.
pub struct Request {
    op: Mutex<Op>,
    complete: HkIoComplete,
    context: *mut c_void,
    cancelled: AtomicBool,
    finished: AtomicBool,
    /// Set when the runtime opened the descriptor itself, which lets the
    /// readiness backends make it non-blocking. It is never set for
    /// descriptors that come in through the C API. Those belong to the
    /// caller and keep their flags.
    owned: bool,
    /// Storage for an `io_uring` timeout. The kernel reads it after the
    /// submission, so it has to live as long as the request.
    #[cfg(target_os = "linux")]
    timespec: uring::Timespec,
}

// SAFETY: the raw handles are owned by the request; `context` is promised
// to be usable from any thread by the submitter.
unsafe impl Send for Request {}
// SAFETY: as above; the mutable parts are behind a mutex or atomics.
unsafe impl Sync for Request {}

/// The opaque handle C sees.
pub type HkIo = Request;

impl Request {
    fn new(op: Op, complete: HkIoComplete, context: *mut c_void) -> Arc<Request> {
        #[cfg(target_os = "linux")]
        let timespec = match &op {
            Op::Timeout { duration, .. } => uring::Timespec::from(*duration),
            _ => uring::Timespec::default(),
        };
        Arc::new(Request {
            op: Mutex::new(op),
            complete,
            context,
            cancelled: AtomicBool::new(false),
            finished: AtomicBool::new(false),
            owned: false,
            #[cfg(target_os = "linux")]
            timespec,
        })
    }

    fn op(&self) -> std::sync::MutexGuard<'_, Op> {
        self.op.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Delivers the completion. Only the first call does anything.
    ///
    /// Before the callback runs, a read's buffer has its length grown by
    /// the `result` bytes that were read, and a write's `bytes` are
    /// released.
    fn finish(self: Arc<Self>, result: i64) {
        if self.finished.swap(true, Ordering::AcqRel) {
            return;
        }
        let op = std::mem::replace(&mut *self.op(), Op::Done);
        let buffer = match op {
            Op::Read { buffer, .. } => {
                if result > 0 && !buffer.is_null() {
                    let mut len = 0u32;
                    // SAFETY: the request owns the buffer; the kernel wrote
                    // `result` bytes after its length, within its capacity.
                    unsafe {
                        hk_buffer_data(buffer, &mut len, core::ptr::null_mut());
                        hk_buffer_set_length(buffer, len + result as u32);
                    }
                }
                buffer
            }
            Op::Write { data, .. } => {
                // SAFETY: the request owned this reference.
                unsafe { hk_bytes_release(data) };
                core::ptr::null_mut()
            }
            Op::Timeout { .. } | Op::Done => core::ptr::null_mut(),
        };
        let buffer = SendBuffer(buffer);
        pool::spawn(move || {
            let buffer = buffer;
            // SAFETY: the submitter's callback and context; the buffer is
            // handed over.
            unsafe { (self.complete)(self.context, result, buffer.0) }
        });
    }

    /// The lane this request belongs in, if it reads or writes at its
    /// descriptor's own cursor (see the `lane` module).
    ///
    /// A lane is a descriptor and a direction, because a socket's read and
    /// write sides are independent streams. Requests at an explicit offset
    /// and timeouts have no lane.
    #[cfg_attr(not(target_os = "linux"), allow(dead_code))]
    fn lane_key(&self) -> Option<(c_int, bool)> {
        match &*self.op() {
            Op::Read { fd, offset, .. } if *offset == HK_IO_CURRENT => Some((*fd, true)),
            Op::Write { fd, offset, .. } if *offset == HK_IO_CURRENT => Some((*fd, false)),
            _ => None,
        }
    }

    /// What a read or write transfers: the descriptor, the offset, where
    /// the memory starts, how many bytes, and whether it is a read.
    fn transfer(&self) -> Option<(c_int, u64, *mut u8, u32, bool)> {
        match &*self.op() {
            Op::Read { fd, offset, buffer } => {
                let (mut len, mut cap) = (0u32, 0u32);
                // SAFETY: the request owns the buffer.
                let data = unsafe { hk_buffer_data(*buffer, &mut len, &mut cap) };
                // SAFETY: within the buffer's allocation (cap ≥ len).
                Some((
                    *fd,
                    *offset,
                    unsafe { data.add(len as usize) },
                    cap - len,
                    true,
                ))
            }
            Op::Write { fd, offset, data } => {
                let mut len = 0u32;
                // SAFETY: the request owns a reference to the bytes.
                let ptr = unsafe { hk_bytes_data(*data, &mut len) };
                Some((*fd, *offset, ptr.cast_mut(), len, false))
            }
            _ => None,
        }
    }
}

impl Drop for Request {
    fn drop(&mut self) {
        // The request still has its memory, so it was never submitted or
        // the reactor gave it up. Release the memory here.
        match std::mem::replace(
            self.op.get_mut().unwrap_or_else(|e| e.into_inner()),
            Op::Done,
        ) {
            // SAFETY: the request owned them.
            Op::Read { buffer, .. } => unsafe { hk_buffer_release(buffer) },
            Op::Write { data, .. } => unsafe { hk_bytes_release(data) },
            _ => {}
        }
    }
}

struct SendBuffer(HkBuffer);
// SAFETY: a buffer has one owner, which may be on any thread.
unsafe impl Send for SendBuffer {}

// --- Backend selection ---------------------------------------------------------------

enum Backend {
    #[cfg(target_os = "linux")]
    Uring(uring::Uring),
    Readiness(&'static readiness::Readiness),
}

/// The process's backend, chosen and started on first use. Panics if
/// `HKRT_REACTOR` names a backend this platform doesn't have, or if none can
/// start.
fn backend() -> &'static Backend {
    static BACKEND: OnceLock<Backend> = OnceLock::new();
    BACKEND.get_or_init(|| {
        let wanted = std::env::var("HKRT_REACTOR").unwrap_or_default();
        #[cfg(target_os = "linux")]
        if wanted.is_empty() || wanted == "io_uring" {
            match uring::Uring::start() {
                Ok(ring) => return Backend::Uring(ring),
                // io_uring was asked for by name, so say why it isn't
                // available instead of falling back.
                Err(e) if wanted == "io_uring" => panic!("HKRT_REACTOR=io_uring: {e}"),
                Err(_) => {}
            }
        }
        let name = readiness::NAME.to_str().unwrap_or_default();
        if !wanted.is_empty() && wanted != name {
            #[cfg(target_os = "linux")]
            let known = "`io_uring` or `epoll`";
            #[cfg(not(target_os = "linux"))]
            let known = "`kqueue`";
            panic!("HKRT_REACTOR={wanted}: not a backend here (this platform has {known})");
        }
        match readiness::Readiness::start() {
            Ok(reactor) => Backend::Readiness(reactor),
            Err(e) => panic!("the runtime's reactor ({name}) cannot start: {e}"),
        }
    })
}

fn submit(request: Arc<Request>) {
    match backend() {
        #[cfg(target_os = "linux")]
        Backend::Uring(ring) => ring.submit(request),
        Backend::Readiness(reactor) => reactor.submit(request),
    }
}

/// Marks a request cancelled and tells the backend. Does nothing if it has
/// already finished.
fn cancel(request: &Arc<Request>) {
    if request.finished.load(Ordering::Acquire) {
        return;
    }
    request.cancelled.store(true, Ordering::Release);
    match backend() {
        #[cfg(target_os = "linux")]
        Backend::Uring(ring) => ring.cancel(request),
        Backend::Readiness(reactor) => reactor.cancel(request),
    }
}

/// Does a read or write now, on the calling thread. Returns the number of
/// bytes transferred, or a negative errno.
fn transfer_now(request: &Request) -> i64 {
    let Some((fd, offset, data, len, read)) = request.transfer() else {
        return -(libc::EINVAL as i64);
    };
    let len = len as usize;
    // SAFETY: the request owns `len` bytes at `data` until it finishes.
    let n = unsafe {
        match (read, offset == HK_IO_CURRENT) {
            (true, true) => libc::read(fd, data.cast(), len),
            (true, false) => libc::pread(fd, data.cast(), len, offset as libc::off_t),
            (false, true) => libc::write(fd, data.cast(), len),
            (false, false) => libc::pwrite(fd, data.cast(), len, offset as libc::off_t),
        }
    };
    if n < 0 { -(errno() as i64) } else { n as i64 }
}

fn errno() -> c_int {
    std::io::Error::last_os_error()
        .raw_os_error()
        .unwrap_or(libc::EIO)
}

fn would_block(result: i64) -> bool {
    result == -(libc::EAGAIN as i64) || result == -(libc::EWOULDBLOCK as i64)
}

/// Keeps requests on the same stream in order.
///
/// Requests that use a descriptor's own cursor have to take effect in the
/// order they were submitted. `io_uring` runs independent submissions in
/// any order, so a backend like that keeps one lane per stream. The request
/// at the head of a lane is in flight, and the rest wait their turn.
#[cfg_attr(not(any(target_os = "linux", test)), allow(dead_code))]
mod lane;

/// The readiness backend. It waits for descriptors to become ready, using
/// `epoll` or `kqueue`, and then does the transfers itself or on the
/// blocking pool.
mod readiness;

/// What the readiness backend waits with on Apple platforms.
#[cfg(not(target_os = "linux"))]
mod kqueue;

/// What the readiness backend waits with on Linux, without io_uring.
#[cfg(target_os = "linux")]
mod epoll;

/// The io_uring backend. It uses its own small binding to the kernel
/// interface ([`uring::ring`]).
#[cfg(target_os = "linux")]
mod uring;

// --- Submitting requests ------------------------------------------------------------

/// Submits a request and returns the caller's handle, which is a second
/// reference to it.
fn start(request: Arc<Request>) -> *mut HkIo {
    let caller = request.clone();
    submit(request);
    Arc::into_raw(caller).cast_mut()
}

/// Like [`capi::hk_io_read`], but can mark the descriptor as `owned`.
///
/// `owned` means the runtime opened the descriptor itself, so the readiness
/// backends may make it non-blocking. This is meant for the runtime's own
/// file and socket types (`Hikari.IO`, which doesn't exist yet). It can't
/// be reached from the C API.
///
/// # Safety
///
/// The same as [`capi::hk_io_read`]. If `owned` is set, the runtime must own
/// `fd`.
#[cfg_attr(not(test), allow(dead_code))]
pub(crate) unsafe fn read(
    fd: c_int,
    offset: u64,
    buffer: HkBuffer,
    owned: bool,
    complete: HkIoComplete,
    context: *mut c_void,
) -> *mut HkIo {
    let mut request = Request::new(Op::Read { fd, offset, buffer }, complete, context);
    Arc::get_mut(&mut request).expect("not shared yet").owned = owned;
    if buffer.is_null() {
        // Nothing to read into.
        return refuse(request, libc::EINVAL);
    }
    start(request)
}

/// Completes `request` with `-errno` straight away, without submitting it.
fn refuse(request: Arc<Request>, errno: c_int) -> *mut HkIo {
    let caller = request.clone();
    request.finish(-(errno as i64));
    Arc::into_raw(caller).cast_mut()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc;

    unsafe extern "C" fn sent(context: *mut c_void, result: i64, buffer: HkBuffer) {
        let send = unsafe { &*context.cast::<mpsc::Sender<(i64, usize)>>() };
        send.send((result, buffer as usize)).unwrap();
    }

    /// With kqueue or epoll, a descriptor the runtime owns is made
    /// non-blocking and the reactor waits on it. Reads still work.
    #[test]
    fn owned_descriptors_are_made_non_blocking() {
        let mut fds = [0; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        let (send, recv) = mpsc::channel::<(i64, usize)>();
        let send = Box::into_raw(Box::new(send));
        let buffer = crate::buffer::hk_buffer_create(16);
        // SAFETY: our own pipe; the context outlives the completion.
        let io = unsafe { read(fds[0], HK_IO_CURRENT, buffer, true, sent, send.cast()) };
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(
            unsafe { libc::write(fds[1], b"owned".as_ptr().cast(), 5) },
            5
        );
        let (result, back) = recv.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(result, 5);
        let readiness = matches!(backend(), Backend::Readiness(_));
        let nonblocking = unsafe { libc::fcntl(fds[0], libc::F_GETFL) } & libc::O_NONBLOCK != 0;
        assert_eq!(nonblocking, readiness);
        unsafe {
            capi::hk_io_release(io);
            hk_buffer_release(back as HkBuffer);
            drop(Box::from_raw(send));
            libc::close(fds[0]);
            libc::close(fds[1]);
        }
    }

    // The rest are end-to-end tests through the C interface. They use
    // whichever backend this process has, so run them once each with
    // HKRT_REACTOR=io_uring, epoll and kqueue.

    type Done = (i64, usize);

    struct Completions {
        recv: mpsc::Receiver<Done>,
        send: *mut mpsc::Sender<Done>,
    }

    impl Completions {
        fn new() -> Completions {
            let (send, recv) = mpsc::channel();
            Completions {
                recv,
                send: Box::into_raw(Box::new(send)),
            }
        }

        fn context(&self) -> *mut c_void {
            self.send.cast()
        }

        fn next(&self) -> Done {
            self.recv
                .recv_timeout(Duration::from_secs(10))
                .expect("a completion within 10 s")
        }
    }

    impl Drop for Completions {
        fn drop(&mut self) {
            // SAFETY: ours; every completion that uses it has arrived.
            drop(unsafe { Box::from_raw(self.send) });
        }
    }

    fn pipe() -> [c_int; 2] {
        let mut fds = [0; 2];
        assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
        fds
    }

    fn close(fds: &[c_int]) {
        for &fd in fds {
            unsafe { libc::close(fd) };
        }
    }

    /// Copies out a buffer's contents and releases the buffer.
    fn contents(buffer: usize) -> Vec<u8> {
        let buffer = buffer as HkBuffer;
        let mut len = 0u32;
        let data = unsafe { hk_buffer_data(buffer, &mut len, core::ptr::null_mut()) };
        let bytes = unsafe { core::slice::from_raw_parts(data, len as usize) }.to_vec();
        unsafe { hk_buffer_release(buffer) };
        bytes
    }

    fn bytes(data: &[u8]) -> HkBytes {
        unsafe { crate::bytes::hk_bytes_create(data.as_ptr(), data.len() as u32) }
    }

    #[test]
    fn the_backend_is_the_one_asked_for() {
        let name = unsafe { core::ffi::CStr::from_ptr(capi::hk_io_backend()) };
        match std::env::var("HKRT_REACTOR") {
            Ok(wanted) if !wanted.is_empty() => assert_eq!(name.to_str(), Ok(wanted.as_str())),
            _ => {}
        }
    }

    #[test]
    fn a_timeout_completes_after_its_duration() {
        let done = Completions::new();
        let start = Instant::now();
        let io = unsafe { capi::hk_io_timeout(30_000_000, sent, done.context()) };
        assert_eq!(done.next(), (0, 0));
        assert!(start.elapsed() >= Duration::from_millis(30));
        unsafe { capi::hk_io_release(io) };
    }

    #[test]
    fn a_cancelled_timeout_completes_with_ecanceled() {
        let done = Completions::new();
        let start = Instant::now();
        let io = unsafe { capi::hk_io_timeout(60_000_000_000, sent, done.context()) };
        unsafe { capi::hk_io_cancel(io) };
        assert_eq!(done.next(), (-(libc::ECANCELED as i64), 0));
        assert!(start.elapsed() < Duration::from_secs(5));
        // Once completed, cancelling again does nothing.
        unsafe { capi::hk_io_cancel(io) };
        unsafe { capi::hk_io_release(io) };
    }

    #[test]
    fn many_timeouts_at_once_all_complete() {
        // This is more than the io_uring submission queue holds (256).
        const N: usize = 1000;
        let done = Completions::new();
        let ios: Vec<_> = (0..N)
            .map(|i| unsafe {
                capi::hk_io_timeout((i % 10) as u64 * 1_000_000, sent, done.context())
            })
            .collect();
        for _ in 0..N {
            assert_eq!(done.next().0, 0);
        }
        for io in ios {
            unsafe { capi::hk_io_release(io) };
        }
    }

    #[test]
    fn a_read_waits_for_data_on_a_pipe() {
        let fds = pipe();
        let done = Completions::new();
        let buffer = crate::buffer::hk_buffer_create(16);
        let io = unsafe {
            capi::hk_io_read(
                fds[0] as HkOsHandle,
                HK_IO_CURRENT,
                buffer,
                sent,
                done.context(),
            )
        };
        std::thread::sleep(Duration::from_millis(20));
        assert_eq!(
            unsafe { libc::write(fds[1], b"hello".as_ptr().cast(), 5) },
            5
        );
        let (result, back) = done.next();
        assert_eq!(result, 5);
        assert_eq!(contents(back), b"hello");
        unsafe { capi::hk_io_release(io) };
        close(&fds);
    }

    #[test]
    fn a_write_reaches_the_pipe() {
        let fds = pipe();
        let done = Completions::new();
        let io = unsafe {
            capi::hk_io_write(
                fds[1] as HkOsHandle,
                HK_IO_CURRENT,
                bytes(b"abc"),
                sent,
                done.context(),
            )
        };
        assert_eq!(done.next(), (3, 0));
        let mut out = [0u8; 8];
        assert_eq!(unsafe { libc::read(fds[0], out.as_mut_ptr().cast(), 8) }, 3);
        assert_eq!(&out[..3], b"abc");
        unsafe { capi::hk_io_release(io) };
        close(&fds);
    }

    #[test]
    fn cursor_writes_land_in_submission_order() {
        let fds = pipe();
        let done = Completions::new();
        let parts: Vec<Vec<u8>> = (0..50).map(|i| format!("<{i}>").into_bytes()).collect();
        let ios: Vec<_> = parts
            .iter()
            .map(|p| unsafe {
                capi::hk_io_write(
                    fds[1] as HkOsHandle,
                    HK_IO_CURRENT,
                    bytes(p),
                    sent,
                    done.context(),
                )
            })
            .collect();
        for _ in &parts {
            assert!(done.next().0 > 0);
        }
        let expected = parts.concat();
        let mut out = vec![0u8; expected.len()];
        let mut got = 0;
        while got < out.len() {
            let n = unsafe { libc::read(fds[0], out[got..].as_mut_ptr().cast(), out.len() - got) };
            assert!(n > 0);
            got += n as usize;
        }
        assert_eq!(out, expected);
        for io in ios {
            unsafe { capi::hk_io_release(io) };
        }
        close(&fds);
    }

    #[test]
    fn positioned_reads_and_writes_use_the_offset() {
        let path = std::env::temp_dir().join(format!("hkrt-reactor-{}", std::process::id()));
        std::fs::write(&path, b"0123456789").unwrap();
        use std::os::fd::AsRawFd;
        let file = std::fs::OpenOptions::new()
            .read(true)
            .write(true)
            .open(&path)
            .unwrap();
        let fd = file.as_raw_fd();
        let done = Completions::new();
        let io =
            unsafe { capi::hk_io_write(fd as HkOsHandle, 4, bytes(b"ab"), sent, done.context()) };
        assert_eq!(done.next(), (2, 0));
        unsafe { capi::hk_io_release(io) };
        let buffer = crate::buffer::hk_buffer_create(4);
        let io = unsafe { capi::hk_io_read(fd as HkOsHandle, 3, buffer, sent, done.context()) };
        let (result, back) = done.next();
        assert_eq!(result, 4);
        assert_eq!(contents(back), b"3ab6");
        unsafe { capi::hk_io_release(io) };
        drop(file);
        std::fs::remove_file(&path).unwrap();
    }

    /// On Unix a handle that doesn't fit in an `int` is not a descriptor.
    /// It must not be truncated into one that might happen to be open.
    #[test]
    fn a_handle_that_cannot_be_a_descriptor_is_refused() {
        let done = Completions::new();
        let not_a_descriptor = libc::STDOUT_FILENO as HkOsHandle + (1 << 32);
        let buffer = crate::buffer::hk_buffer_create(16);
        let read = unsafe {
            capi::hk_io_read(
                not_a_descriptor,
                HK_IO_CURRENT,
                buffer,
                sent,
                done.context(),
            )
        };
        let (result, back) = done.next();
        assert_eq!(result, -(libc::EBADF as i64));
        assert_eq!(back, buffer as usize);
        let write = unsafe {
            capi::hk_io_write(
                not_a_descriptor,
                HK_IO_CURRENT,
                bytes(b"x"),
                sent,
                done.context(),
            )
        };
        assert_eq!(done.next().0, -(libc::EBADF as i64));
        unsafe {
            capi::hk_io_release(read);
            capi::hk_io_release(write);
        }
    }

    #[test]
    fn a_cancelled_read_gives_its_buffer_back() {
        let fds = pipe();
        let done = Completions::new();
        let buffer = crate::buffer::hk_buffer_create(16);
        let io = unsafe {
            capi::hk_io_read(
                fds[0] as HkOsHandle,
                HK_IO_CURRENT,
                buffer,
                sent,
                done.context(),
            )
        };
        std::thread::sleep(Duration::from_millis(20));
        unsafe { capi::hk_io_cancel(io) };
        let (result, back) = done.next();
        assert_eq!(result, -(libc::ECANCELED as i64));
        assert_eq!(back, buffer as usize);
        assert_eq!(contents(back), b"");
        unsafe { capi::hk_io_release(io) };
        close(&fds);
    }
}
