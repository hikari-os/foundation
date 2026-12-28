// SPDX-License-Identifier: MPL-2.0

use super::readiness::Event;
use super::*;

/// The `EVFILT_USER` and `EVFILT_TIMER` identifiers.
const WAKE: usize = 0;
const TIMER: usize = 0;

pub struct Poller {
    kq: c_int,
}

fn change(ident: usize, filter: i16, flags: u16, fflags: u32, data: isize) -> libc::kevent {
    libc::kevent {
        ident,
        filter,
        flags,
        fflags,
        data,
        udata: core::ptr::null_mut(),
    }
}

impl Poller {
    pub fn new() -> std::io::Result<Poller> {
        // SAFETY: plain system calls on our own descriptor.
        unsafe {
            let kq = libc::kqueue();
            if kq < 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::fcntl(kq, libc::F_SETFD, libc::FD_CLOEXEC);
            let wake = change(WAKE, libc::EVFILT_USER, libc::EV_ADD | libc::EV_CLEAR, 0, 0);
            if libc::kevent(kq, &wake, 1, core::ptr::null_mut(), 0, core::ptr::null()) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(Poller { kq })
        }
    }

    /// Wakes the reactor thread. Any thread may call this.
    pub fn wake(&self) {
        let trigger = change(WAKE, libc::EVFILT_USER, 0, libc::NOTE_TRIGGER, 0);
        // SAFETY: our own kqueue.
        unsafe {
            libc::kevent(
                self.kq,
                &trigger,
                1,
                core::ptr::null_mut(),
                0,
                core::ptr::null(),
            )
        };
    }

    /// Changes the filters `fd` is registered for from `had` to `wanted`.
    /// Each is a (read, write) pair. If the kernel refuses a filter, its
    /// errno is returned.
    pub fn register(
        &self,
        fd: c_int,
        wanted: (bool, bool),
        had: (bool, bool),
    ) -> Result<(), c_int> {
        let mut changes = Vec::with_capacity(2);
        for (filter, want, have) in [
            (libc::EVFILT_READ, wanted.0, had.0),
            (libc::EVFILT_WRITE, wanted.1, had.1),
        ] {
            // EV_RECEIPT makes each change report its own result.
            if want && !have {
                changes.push(change(
                    fd as usize,
                    filter,
                    libc::EV_ADD | libc::EV_RECEIPT,
                    0,
                    0,
                ));
            } else if have && !want {
                changes.push(change(
                    fd as usize,
                    filter,
                    libc::EV_DELETE | libc::EV_RECEIPT,
                    0,
                    0,
                ));
            }
        }
        if changes.is_empty() {
            return Ok(());
        }
        let mut receipts = changes.clone();
        // SAFETY: both arrays hold `changes.len()` entries.
        let n = unsafe {
            libc::kevent(
                self.kq,
                changes.as_ptr(),
                changes.len() as c_int,
                receipts.as_mut_ptr(),
                receipts.len() as c_int,
                core::ptr::null(),
            )
        };
        if n < 0 {
            return Err(errno());
        }
        for receipt in &receipts[..n as usize] {
            // Deleting a filter that is already gone, because the
            // descriptor was closed, is not an error.
            if receipt.flags & libc::EV_ERROR != 0
                && receipt.data != 0
                && receipt.data != libc::ENOENT as isize
            {
                return Err(receipt.data as c_int);
            }
        }
        Ok(())
    }

    /// Waits until something happens or `deadline` passes, and appends
    /// what happened to `events`.
    pub fn wait(&self, deadline: Option<Instant>, events: &mut Vec<Event>) {
        let mut changes = Vec::new();
        if let Some(deadline) = deadline {
            let nanos = deadline
                .saturating_duration_since(Instant::now())
                .as_nanos()
                .clamp(1, isize::MAX as u128) as isize;
            // Adding the timer again replaces the previous deadline.
            changes.push(change(
                TIMER,
                libc::EVFILT_TIMER,
                libc::EV_ADD | libc::EV_ONESHOT,
                libc::NOTE_NSECONDS,
                nanos,
            ));
        }
        let mut out: [libc::kevent; 64] = unsafe { core::mem::zeroed() };
        // SAFETY: the arrays are valid for their lengths.
        let n = unsafe {
            libc::kevent(
                self.kq,
                changes.as_ptr(),
                changes.len() as c_int,
                out.as_mut_ptr(),
                out.len() as c_int,
                core::ptr::null(),
            )
        };
        if n < 0 {
            return; // EINTR
        }
        for event in &out[..n as usize] {
            match event.filter {
                libc::EVFILT_READ | libc::EVFILT_WRITE if event.flags & libc::EV_ERROR == 0 => {
                    let read = event.filter == libc::EVFILT_READ;
                    events.push(Event::Fd {
                        fd: event.ident as c_int,
                        read,
                        write: !read,
                    });
                }
                _ => events.push(Event::Wake),
            }
        }
    }
}
