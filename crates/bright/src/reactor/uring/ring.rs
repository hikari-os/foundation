// SPDX-License-Identifier: MPL-2.0

//! A minimal io_uring binding.
//!
//! This covers the part of the kernel interface
//! (`include/uapi/linux/io_uring.h`) that the reactor uses and nothing
//! else: one ring set up with default parameters, and reads, writes,
//! timeouts, timeout removal and cancellation.
//!
//! The rings are memory shared with the kernel. The kernel moves the
//! submission queue's head and the completion queue's tail. We move the
//! submission queue's tail and the completion queue's head. Each side
//! publishes its index with a release store after writing the entries, and
//! the other side reads it with an acquire load before reading them.
//!
//! The caller is responsible for the concurrency rules. Only one thread may
//! push at a time (the reactor holds a lock), and only one thread may read
//! completions (the reactor's own thread). `enter` may be called from any
//! thread, because the kernel serialises it.

use core::ffi::{c_int, c_long, c_uint, c_void};
use core::ptr;
use core::sync::atomic::{AtomicU32, Ordering};
use std::io;
use std::time::Duration;

// Opcodes.
const OP_TIMEOUT: u8 = 11;
const OP_TIMEOUT_REMOVE: u8 = 12;
const OP_ASYNC_CANCEL: u8 = 14;
const OP_READ: u8 = 22;
const OP_WRITE: u8 = 23;

// mmap offsets of the rings and the submission entries.
const OFF_SQ_RING: libc::off_t = 0;
const OFF_CQ_RING: libc::off_t = 0x800_0000;
const OFF_SQES: libc::off_t = 0x1000_0000;

/// One mapping holds both rings (Linux 5.4+).
const FEAT_SINGLE_MMAP: u32 = 1;
/// `io_uring_enter`: wait for `min_complete` completions.
const ENTER_GETEVENTS: c_uint = 1;
/// A submission ring flag. It means completions have overflowed into the
/// kernel's backlog, which an enter with `ENTER_GETEVENTS` flushes.
const SQ_CQ_OVERFLOW: u32 = 2;

#[repr(C)]
#[derive(Default)]
struct SqOffsets {
    head: u32,
    tail: u32,
    ring_mask: u32,
    ring_entries: u32,
    flags: u32,
    dropped: u32,
    array: u32,
    resv1: u32,
    user_addr: u64,
}

#[repr(C)]
#[derive(Default)]
struct CqOffsets {
    head: u32,
    tail: u32,
    ring_mask: u32,
    ring_entries: u32,
    overflow: u32,
    cqes: u32,
    flags: u32,
    resv1: u32,
    user_addr: u64,
}

#[repr(C)]
#[derive(Default)]
struct Params {
    sq_entries: u32,
    cq_entries: u32,
    flags: u32,
    sq_thread_cpu: u32,
    sq_thread_idle: u32,
    features: u32,
    wq_fd: u32,
    resv: [u32; 3],
    sq_off: SqOffsets,
    cq_off: CqOffsets,
}

/// A submission queue entry (64 bytes). Where the kernel's struct has a
/// union, the field here is named for how our operations use it. Fields
/// we don't use stay zero.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct Entry {
    opcode: u8,
    flags: u8,
    ioprio: u16,
    fd: i32,
    /// `off`: the file offset, where `u64::MAX` means the current
    /// position, or a timeout's completion count.
    off: u64,
    /// `addr`: the buffer, the timespec, or the target's user data.
    addr: u64,
    len: u32,
    /// `rw_flags`, `timeout_flags`, `cancel_flags`.
    op_flags: u32,
    user_data: u64,
    buf_index: u16,
    personality: u16,
    file_index: u32,
    addr3: u64,
    pad: u64,
}

/// A completion queue entry (16 bytes).
#[repr(C)]
#[derive(Clone, Copy)]
struct Cqe {
    user_data: u64,
    res: i32,
    flags: u32,
}

/// `struct __kernel_timespec`: a timeout's duration. It must stay where it
/// is until the timeout completes.
#[repr(C)]
#[derive(Clone, Copy, Default, Debug, PartialEq, Eq)]
pub struct Timespec {
    tv_sec: i64,
    tv_nsec: i64,
}

impl From<Duration> for Timespec {
    fn from(d: Duration) -> Timespec {
        Timespec {
            tv_sec: d.as_secs() as i64,
            tv_nsec: d.subsec_nanos() as i64,
        }
    }
}

impl Entry {
    /// Reads `len` bytes into `buf` from `fd` at `offset`.
    pub fn read(fd: c_int, buf: *mut u8, len: u32, offset: u64) -> Entry {
        Entry {
            opcode: OP_READ,
            fd,
            addr: buf as u64,
            len,
            off: offset,
            ..Entry::default()
        }
    }

    /// Writes `len` bytes from `buf` to `fd` at `offset`.
    pub fn write(fd: c_int, buf: *const u8, len: u32, offset: u64) -> Entry {
        Entry {
            opcode: OP_WRITE,
            fd,
            addr: buf as u64,
            len,
            off: offset,
            ..Entry::default()
        }
    }

    /// Completes with `-ETIME` once `timespec` has passed. The completion
    /// count is 0, so nothing but time ends it.
    pub fn timeout(timespec: *const Timespec) -> Entry {
        Entry {
            opcode: OP_TIMEOUT,
            fd: -1,
            addr: timespec as u64,
            len: 1,
            ..Entry::default()
        }
    }

    /// Removes the timeout submitted with `target` as its user data.
    pub fn timeout_remove(target: u64) -> Entry {
        Entry {
            opcode: OP_TIMEOUT_REMOVE,
            fd: -1,
            addr: target,
            ..Entry::default()
        }
    }

    /// Cancels the request submitted with `target` as its user data.
    pub fn cancel(target: u64) -> Entry {
        Entry {
            opcode: OP_ASYNC_CANCEL,
            fd: -1,
            addr: target,
            ..Entry::default()
        }
    }

    pub fn user_data(mut self, user_data: u64) -> Entry {
        self.user_data = user_data;
        self
    }
}

/// One mapping of the ring's descriptor, unmapped when dropped.
struct Map {
    ptr: *mut c_void,
    len: usize,
}

impl Map {
    fn new(fd: c_int, offset: libc::off_t, len: usize) -> io::Result<Map> {
        // SAFETY: a fresh shared mapping of the ring's fd; no existing memory
        // is affected.
        let ptr = unsafe {
            libc::mmap(
                ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED | libc::MAP_POPULATE,
                fd,
                offset,
            )
        };
        if ptr == libc::MAP_FAILED {
            return Err(io::Error::last_os_error());
        }
        Ok(Map { ptr, len })
    }

    /// The `T` at `offset` bytes in.
    fn at<T>(&self, offset: u32) -> *mut T {
        // SAFETY: the kernel's offsets are within the mapping.
        unsafe { self.ptr.cast::<u8>().add(offset as usize).cast() }
    }
}

impl Drop for Map {
    fn drop(&mut self) {
        // SAFETY: our mapping; nothing points into it once the ring is gone.
        unsafe { libc::munmap(self.ptr, self.len) };
    }
}

/// One io_uring: its descriptor, its mappings and the pointers into them.
pub struct Ring {
    fd: c_int,
    // These own the mappings the pointers below point into. They are
    // dropped after the pointers' last use.
    _rings: Map,
    _cq_ring: Option<Map>,
    _sqes: Map,
    sq_head: *const AtomicU32,
    sq_tail: *const AtomicU32,
    sq_flags: *const AtomicU32,
    sq_mask: u32,
    sq_entries: u32,
    sqes: *mut Entry,
    cq_head: *const AtomicU32,
    cq_tail: *const AtomicU32,
    cq_mask: u32,
    cqes: *const Cqe,
}

// SAFETY: the pointers are into mappings the ring owns; the caller keeps
// to one pusher and one completion reader (see the module comment).
unsafe impl Send for Ring {}
// SAFETY: as above.
unsafe impl Sync for Ring {}

impl Ring {
    /// A ring of `entries` submission entries (a power of two).
    pub fn new(entries: u32) -> io::Result<Ring> {
        let mut p = Params::default();
        // SAFETY: io_uring_setup writes the parameters it was given.
        let fd = unsafe {
            libc::syscall(
                libc::SYS_io_uring_setup,
                entries as c_long,
                &mut p as *mut Params,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let fd = fd as c_int;
        let ring = Self::map(fd, &p);
        if ring.is_err() {
            // SAFETY: ours, and nothing else has it.
            unsafe { libc::close(fd) };
        }
        ring
    }

    fn map(fd: c_int, p: &Params) -> io::Result<Ring> {
        let sq_len = p.sq_off.array as usize + p.sq_entries as usize * size_of::<u32>();
        let cq_len = p.cq_off.cqes as usize + p.cq_entries as usize * size_of::<Cqe>();
        let sqes = Map::new(fd, OFF_SQES, p.sq_entries as usize * size_of::<Entry>())?;
        let (rings, cq_ring) = if p.features & FEAT_SINGLE_MMAP != 0 {
            (Map::new(fd, OFF_SQ_RING, sq_len.max(cq_len))?, None)
        } else {
            (
                Map::new(fd, OFF_SQ_RING, sq_len)?,
                Some(Map::new(fd, OFF_CQ_RING, cq_len)?),
            )
        };
        let cq = cq_ring.as_ref().unwrap_or(&rings);
        // SAFETY: the kernel filled these in, within the mapping.
        let (sq_mask, sq_entries, cq_mask) = unsafe {
            (
                *rings.at::<u32>(p.sq_off.ring_mask),
                *rings.at::<u32>(p.sq_off.ring_entries),
                *cq.at::<u32>(p.cq_off.ring_mask),
            )
        };
        // The submission array maps ring slots to entries. Fill it in
        // once with the identity, so that slot i always means entry i.
        let array = rings.at::<u32>(p.sq_off.array);
        for i in 0..sq_entries {
            // SAFETY: within the array; the kernel reads it only after a
            // tail store, which comes later.
            unsafe { array.add(i as usize).write_volatile(i) };
        }
        Ok(Ring {
            fd,
            sq_head: rings.at(p.sq_off.head),
            sq_tail: rings.at(p.sq_off.tail),
            sq_flags: rings.at(p.sq_off.flags),
            sq_mask,
            sq_entries,
            sqes: sqes.ptr.cast(),
            cq_head: cq.at(p.cq_off.head),
            cq_tail: cq.at(p.cq_off.tail),
            cq_mask,
            cqes: cq.at(p.cq_off.cqes),
            _rings: rings,
            _cq_ring: cq_ring,
            _sqes: sqes,
        })
    }

    /// Queues `entry`, unless the submission queue is full.
    ///
    /// # Safety
    ///
    /// One pusher at a time; what the entry points to must stay valid until
    /// its completion.
    pub unsafe fn push(&self, entry: &Entry) -> bool {
        // SAFETY: the ring's indices, in its mapping.
        let (head, tail) = unsafe {
            (
                (*self.sq_head).load(Ordering::Acquire),
                // Only we move the tail.
                (*self.sq_tail).load(Ordering::Relaxed),
            )
        };
        if tail.wrapping_sub(head) >= self.sq_entries {
            return false;
        }
        // SAFETY: the slot is ours until the tail moves past it; the kernel
        // has consumed it (the head is past it, or it was never used).
        unsafe {
            self.sqes.add((tail & self.sq_mask) as usize).write(*entry);
            (*self.sq_tail).store(tail.wrapping_add(1), Ordering::Release);
        }
        true
    }

    /// Hands queued entries to the kernel and, with `wait` > 0, waits for
    /// that many completions.
    pub fn enter(&self, wait: u32) -> io::Result<()> {
        // SAFETY: the ring's indices, in its mapping.
        let (pending, sq_flags) = unsafe {
            let head = (*self.sq_head).load(Ordering::Acquire);
            let tail = (*self.sq_tail).load(Ordering::Acquire);
            (
                tail.wrapping_sub(head),
                (*self.sq_flags).load(Ordering::Acquire),
            )
        };
        let mut flags = 0;
        if wait > 0 || sq_flags & SQ_CQ_OVERFLOW != 0 {
            flags |= ENTER_GETEVENTS;
        }
        // SAFETY: our ring's fd; no signal mask.
        let r = unsafe {
            libc::syscall(
                libc::SYS_io_uring_enter,
                self.fd as c_long,
                pending as c_long,
                wait as c_long,
                flags as c_long,
                ptr::null::<c_void>(),
                0 as c_long,
            )
        };
        if r < 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }

    /// Takes the completions that have arrived: (user data, result).
    ///
    /// # Safety
    ///
    /// Only one thread reads completions.
    pub unsafe fn completions(&self, into: &mut Vec<(u64, i32)>) {
        // SAFETY: the ring's indices, in its mapping.
        let (mut head, tail) = unsafe {
            (
                (*self.cq_head).load(Ordering::Relaxed),
                (*self.cq_tail).load(Ordering::Acquire),
            )
        };
        while head != tail {
            // SAFETY: the kernel wrote this entry before moving the tail.
            let cqe = unsafe { self.cqes.add((head & self.cq_mask) as usize).read() };
            into.push((cqe.user_data, cqe.res));
            head = head.wrapping_add(1);
        }
        // SAFETY: as above; the slots are the kernel's again.
        unsafe { (*self.cq_head).store(head, Ordering::Release) };
    }
}

impl Drop for Ring {
    fn drop(&mut self) {
        // SAFETY: our fd. The mappings are dropped after this.
        unsafe { libc::close(self.fd) };
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::mem::offset_of;

    /// The struct layouts match the kernel's.
    #[test]
    fn layouts_match_the_kernel() {
        assert_eq!(size_of::<Entry>(), 64);
        assert_eq!(offset_of!(Entry, fd), 4);
        assert_eq!(offset_of!(Entry, off), 8);
        assert_eq!(offset_of!(Entry, addr), 16);
        assert_eq!(offset_of!(Entry, len), 24);
        assert_eq!(offset_of!(Entry, op_flags), 28);
        assert_eq!(offset_of!(Entry, user_data), 32);
        assert_eq!(offset_of!(Entry, buf_index), 40);
        assert_eq!(offset_of!(Entry, addr3), 48);
        assert_eq!(size_of::<Cqe>(), 16);
        assert_eq!(size_of::<SqOffsets>(), 40);
        assert_eq!(size_of::<CqOffsets>(), 40);
        assert_eq!(size_of::<Params>(), 120);
        assert_eq!(offset_of!(Params, sq_off), 40);
        assert_eq!(offset_of!(Params, cq_off), 80);
        assert_eq!(size_of::<Timespec>(), 16);
    }

    /// Uses a ring on its own: pushes a timeout, enters, and reads its
    /// completion.
    #[test]
    fn a_timeout_round_trips() {
        let ring = Ring::new(4).expect("io_uring");
        let ts = Timespec::from(Duration::from_millis(1));
        assert!(unsafe { ring.push(&Entry::timeout(&ts).user_data(7)) });
        ring.enter(1).unwrap();
        let mut done = Vec::new();
        while done.is_empty() {
            unsafe { ring.completions(&mut done) };
            if done.is_empty() {
                ring.enter(1).unwrap();
            }
        }
        assert_eq!(done, [(7, -libc::ETIME)]);
    }

    /// A full submission queue refuses entries, and accepts them again
    /// after an enter.
    #[test]
    fn a_full_queue_refuses_until_submitted() {
        let ring = Ring::new(4).expect("io_uring");
        let ts = Timespec::from(Duration::from_millis(1));
        let entry = Entry::timeout(&ts);
        for i in 0..4 {
            assert!(unsafe { ring.push(&entry.user_data(i)) });
        }
        assert!(!unsafe { ring.push(&entry.user_data(4)) });
        ring.enter(0).unwrap();
        assert!(unsafe { ring.push(&entry.user_data(4)) });
        let mut done = Vec::new();
        while done.len() < 5 {
            ring.enter(1).unwrap();
            unsafe { ring.completions(&mut done) };
        }
        done.sort();
        assert_eq!(done, (0..5).map(|i| (i, -libc::ETIME)).collect::<Vec<_>>());
    }
}
