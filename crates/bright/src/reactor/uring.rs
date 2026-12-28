// SPDX-License-Identifier: MPL-2.0

/// A minimal binding to the kernel's io_uring interface.
pub mod ring;

use super::*;
pub use ring::Timespec;
use ring::{Entry, Ring};

/// The user data given to cancellation requests. Their completions are
/// ignored.
const CANCEL: u64 = 0;

type Lanes = lane::Lanes<(c_int, bool), Arc<Request>>;

/// What the reactor thread shares with submitters.
struct Shared {
    ring: Ring,
    /// Held while pushing to the submission queue, which allows only one
    /// producer at a time.
    submit: Mutex<()>,
    /// The requests that use a descriptor's cursor, in order per stream
    /// (see [`lane`]). The lock is held while a request from a lane is
    /// pushed, so that cancelling a lane's head is always pushed after
    /// the head itself.
    lanes: Mutex<Lanes>,
}

pub struct Uring {
    shared: &'static Shared,
}

impl Shared {
    fn lanes(&self) -> std::sync::MutexGuard<'_, Lanes> {
        self.lanes.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Pushes an entry and submits it. Takes the submit lock, and while the
    /// queue is full keeps handing it to the kernel until the entry fits.
    fn push(&self, entry: Entry) {
        let _guard = self.submit.lock().unwrap_or_else(|e| e.into_inner());
        // SAFETY: the lock makes this the only pusher; what the entry
        // points to belongs to its request until the completion.
        while !unsafe { self.ring.push(&entry) } {
            // The queue is full. Hand what's in it to the kernel and try
            // again.
            let _ = self.ring.enter(0);
        }
        let _ = self.ring.enter(0);
    }

    /// Hands a request to the kernel.
    fn start(&self, request: Arc<Request>) {
        let timeout = matches!(*request.op(), Op::Timeout { .. });
        let entry = if timeout {
            Entry::timeout(&request.timespec)
        } else {
            let Some((fd, offset, data, len, read)) = request.transfer() else {
                return;
            };
            if read {
                Entry::read(fd, data, len, offset)
            } else {
                Entry::write(fd, data, len, offset)
            }
        };
        // The reactor's reference travels as the user data.
        let user_data = Arc::into_raw(request) as u64;
        self.push(entry.user_data(user_data));
    }
}

impl Uring {
    /// Sets up the ring and starts the reactor thread. The shared state is
    /// leaked, because it lives for the rest of the process.
    pub fn start() -> std::io::Result<Uring> {
        let shared: &'static Shared = Box::leak(Box::new(Shared {
            ring: Ring::new(256)?,
            submit: Mutex::new(()),
            lanes: Mutex::new(Lanes::new()),
        }));
        pool::spawn_thread("hkrt-reactor".into(), move || run(shared))?;
        Ok(Uring { shared })
    }

    /// Hands a request to the kernel, unless an earlier request on the same
    /// stream is still in flight. Then it waits in its lane.
    pub fn submit(&self, request: Arc<Request>) {
        let Some(key) = request.lane_key() else {
            return self.shared.start(request);
        };
        // The kernel runs independent submissions in any order, so a
        // cursor request waits until the one before it on its stream
        // has completed.
        let mut lanes = self.shared.lanes();
        let id = Arc::as_ptr(&request) as usize;
        if lanes.enter(key, id, request.clone()) {
            self.shared.start(request);
        }
    }

    /// Cancels a request. One still waiting in a lane completes here, and
    /// one in flight is cancelled through the kernel.
    pub fn cancel(&self, request: &Arc<Request>) {
        let user_data = Arc::as_ptr(request) as u64;
        if let Some(key) = request.lane_key() {
            let mut lanes = self.shared.lanes();
            if let Some(waiting) = lanes.withdraw_waiting(&key, user_data as usize) {
                // It never started, so complete it here, which hands its
                // memory back. The requests ahead of it are unaffected.
                drop(lanes);
                waiting.finish(-(libc::ECANCELED as i64));
                return;
            }
            if !lanes.is_head(&key, user_data as usize) {
                // It completed in the meantime.
                return;
            }
            // It is in flight, so ask the kernel to cancel it. Its
            // completion (with `-ECANCELED`) starts the next request in
            // the lane.
            self.shared.push(Entry::cancel(user_data).user_data(CANCEL));
            return;
        }
        let entry = if matches!(*request.op(), Op::Timeout { .. }) {
            Entry::timeout_remove(user_data)
        } else {
            Entry::cancel(user_data)
        };
        self.shared.push(entry.user_data(CANCEL));
    }
}

/// The reactor thread's loop: wait for completions and finish their
/// requests. Panics if the ring fails.
fn run(shared: &'static Shared) {
    let ring = &shared.ring;
    let mut completions = Vec::new();
    loop {
        if let Err(e) = ring.enter(1)
            && e.raw_os_error() != Some(libc::EINTR)
            && e.raw_os_error() != Some(libc::EBUSY)
        {
            panic!("the runtime's io_uring failed: {e}");
        }
        // SAFETY: only this thread reads the completion queue.
        unsafe { ring.completions(&mut completions) };
        for (user_data, result) in completions.drain(..) {
            if user_data == CANCEL {
                continue;
            }
            // SAFETY: the reference submitted with this request.
            let request = unsafe { Arc::from_raw(user_data as *const Request) };
            if let Some(key) = request.lane_key() {
                // Whether this one succeeded, failed or was cancelled,
                // the stream's next request starts now.
                let mut lanes = shared.lanes();
                if let Some(next) = lanes.leave(&key, user_data as usize) {
                    shared.start(next);
                }
            }
            let timeout = matches!(*request.op(), Op::Timeout { .. });
            let result = match result {
                // The kernel reports an expired timeout as -ETIME. For us
                // that is success.
                r if timeout && r == -libc::ETIME => 0,
                r => r as i64,
            };
            request.finish(result);
        }
    }
}
