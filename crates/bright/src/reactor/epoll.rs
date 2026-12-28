// SPDX-License-Identifier: MPL-2.0

use super::readiness::Event;
use super::*;

/// The epoll tokens of the wake-up `eventfd` and the `timerfd`. Every
/// other descriptor is registered with its own number as its token.
const WAKE: u64 = u64::MAX;
const TIMER: u64 = u64::MAX - 1;

pub struct Poller {
    epoll: c_int,
    wake: c_int,
    timer: c_int,
    /// The deadline the timer is currently armed for. Only the reactor
    /// thread uses it.
    armed: Mutex<Option<Instant>>,
}

/// Turns a negative result into the last OS error.
fn check(result: c_int) -> std::io::Result<c_int> {
    if result < 0 {
        Err(std::io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

impl Poller {
    pub fn new() -> std::io::Result<Poller> {
        // SAFETY: plain system calls on our own descriptors.
        unsafe {
            let epoll = check(libc::epoll_create1(libc::EPOLL_CLOEXEC))?;
            let wake = check(libc::eventfd(0, libc::EFD_CLOEXEC | libc::EFD_NONBLOCK))?;
            let timer = check(libc::timerfd_create(
                libc::CLOCK_MONOTONIC,
                libc::TFD_CLOEXEC | libc::TFD_NONBLOCK,
            ))?;
            for (fd, token) in [(wake, WAKE), (timer, TIMER)] {
                let mut event = libc::epoll_event {
                    events: libc::EPOLLIN as u32,
                    u64: token,
                };
                check(libc::epoll_ctl(epoll, libc::EPOLL_CTL_ADD, fd, &mut event))?;
            }
            Ok(Poller {
                epoll,
                wake,
                timer,
                armed: Mutex::new(None),
            })
        }
    }

    /// Wakes the reactor thread. Any thread may call this.
    pub fn wake(&self) {
        let one = 1u64;
        // SAFETY: our own eventfd. The write can only fail when the counter
        // is full, and a full counter wakes the thread anyway.
        unsafe { libc::write(self.wake, (&raw const one).cast(), 8) };
    }

    /// Changes what `fd` is registered for from `had` to `wanted`. Each is
    /// a (read, write) pair.
    ///
    /// Returns the errno if the kernel refuses. A regular file would give
    /// `EPERM`, but regular files are never sent here.
    pub fn register(
        &self,
        fd: c_int,
        wanted: (bool, bool),
        had: (bool, bool),
    ) -> Result<(), c_int> {
        let mut events = 0;
        if wanted.0 {
            events |= libc::EPOLLIN;
        }
        if wanted.1 {
            events |= libc::EPOLLOUT;
        }
        let op = match (had != (false, false), wanted != (false, false)) {
            (false, true) => libc::EPOLL_CTL_ADD,
            (true, true) => libc::EPOLL_CTL_MOD,
            (true, false) => libc::EPOLL_CTL_DEL,
            (false, false) => return Ok(()),
        };
        let mut event = libc::epoll_event {
            events: events as u32,
            u64: fd as u64,
        };
        // SAFETY: our own epoll; `event` is valid.
        if unsafe { libc::epoll_ctl(self.epoll, op, fd, &mut event) } < 0 {
            let errno = errno();
            // Deleting a registration that is already gone, because the
            // descriptor was closed, is not an error.
            if op == libc::EPOLL_CTL_DEL && (errno == libc::ENOENT || errno == libc::EBADF) {
                return Ok(());
            }
            return Err(errno);
        }
        Ok(())
    }

    fn arm(&self, deadline: Option<Instant>) {
        let mut armed = self.armed.lock().unwrap_or_else(|e| e.into_inner());
        if *armed == deadline {
            return;
        }
        let value = match deadline {
            Some(deadline) => {
                let left = deadline.saturating_duration_since(Instant::now());
                // A value of zero would disarm the timer, so use at least
                // a nanosecond.
                let left = left.max(Duration::from_nanos(1));
                libc::timespec {
                    tv_sec: left.as_secs() as libc::time_t,
                    tv_nsec: left.subsec_nanos() as _,
                }
            }
            None => libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
        };
        let spec = libc::itimerspec {
            it_interval: libc::timespec {
                tv_sec: 0,
                tv_nsec: 0,
            },
            it_value: value,
        };
        // SAFETY: our own timerfd; relative time.
        unsafe { libc::timerfd_settime(self.timer, 0, &spec, core::ptr::null_mut()) };
        *armed = deadline;
    }

    /// Waits until something happens or `deadline` passes, and appends
    /// what happened to `events`.
    pub fn wait(&self, deadline: Option<Instant>, events: &mut Vec<Event>) {
        self.arm(deadline);
        let mut out: [libc::epoll_event; 64] = unsafe { core::mem::zeroed() };
        // SAFETY: the array is valid for its length.
        let n = unsafe { libc::epoll_wait(self.epoll, out.as_mut_ptr(), out.len() as c_int, -1) };
        if n < 0 {
            return; // EINTR
        }
        for event in &out[..n as usize] {
            let token = event.u64;
            if token == WAKE || token == TIMER {
                let fd = if token == WAKE { self.wake } else { self.timer };
                let mut count = 0u64;
                // SAFETY: our own non-blocking descriptor. Reading resets
                // it.
                unsafe { libc::read(fd, (&raw mut count).cast(), 8) };
                if token == TIMER {
                    // The timer fired, so the next wait has to arm it
                    // again.
                    *self.armed.lock().unwrap_or_else(|e| e.into_inner()) = None;
                }
                events.push(Event::Wake);
                continue;
            }
            let flags = event.events as c_int;
            let failed = flags & (libc::EPOLLERR | libc::EPOLLHUP) != 0;
            events.push(Event::Fd {
                fd: token as c_int,
                read: failed || flags & libc::EPOLLIN != 0,
                write: failed || flags & libc::EPOLLOUT != 0,
            });
        }
    }
}
