// SPDX-License-Identifier: MPL-2.0

use std::collections::{BTreeMap, HashMap, VecDeque};

use super::*;

#[cfg(target_os = "linux")]
use super::epoll::Poller;
#[cfg(not(target_os = "linux"))]
use super::kqueue::Poller;

#[cfg(target_os = "linux")]
pub const NAME: &core::ffi::CStr = c"epoll";
#[cfg(not(target_os = "linux"))]
pub const NAME: &core::ffi::CStr = c"kqueue";

/// What the poller reports.
pub enum Event {
    /// A descriptor may be ready for reading, writing or both. An error
    /// or a hang-up is reported as both, and the read or write that
    /// follows finds out what actually happened.
    Fd { fd: c_int, read: bool, write: bool },
    /// The thread was woken or the timer fired, so it should look at the
    /// commands and the timers.
    Wake,
}

enum Command {
    /// A new request. The flag is `inline`: it is set when the
    /// descriptor is non-blocking, in which case the reactor thread does
    /// the system call itself.
    Submit(Arc<Request>, bool),
    Cancel(Arc<Request>),
    /// The blocking pool has finished the request it took from `fd`'s
    /// read or write queue, so the next one in that queue may go.
    Done {
        fd: c_int,
        read: bool,
    },
}

pub struct Readiness {
    poller: Poller,
    commands: Mutex<Vec<Command>>,
}

impl Readiness {
    /// Starts the backend and its thread. It is leaked, because it lives for
    /// the rest of the process.
    pub fn start() -> std::io::Result<&'static Readiness> {
        let reactor: &'static Readiness = Box::leak(Box::new(Readiness {
            poller: Poller::new()?,
            commands: Mutex::new(Vec::new()),
        }));
        pool::spawn_thread("hkrt-reactor".into(), move || run(reactor))?;
        Ok(reactor)
    }

    /// Sends a request where its descriptor's kind says it should go. A
    /// regular file's goes straight to the blocking pool, and anything else
    /// to the reactor thread. A bad descriptor completes the request at once
    /// with its errno.
    pub fn submit(&'static self, request: Arc<Request>) {
        let fd = match &*request.op() {
            Op::Read { fd, .. } | Op::Write { fd, .. } => Some(*fd),
            _ => None,
        };
        let Some(fd) = fd else {
            return self.command(Command::Submit(request, true));
        };
        match kind(fd, request.owned) {
            Err(errno) => request.finish(-(errno as i64)),
            // A regular file. The system call blocks for as long as the
            // disk takes, so it runs on the blocking pool.
            // TODO: throttle per disk, so one slow device cannot take
            // every blocking thread.
            Ok(Kind::File) => {
                #[cfg(target_os = "linux")]
                if let Some(result) = read_nowait(&request) {
                    return request.finish(result);
                }
                pool::spawn_blocking(move || blocking_transfer(&request));
            }
            Ok(Kind::Wait { inline }) => {
                if !inline && let Some(errno) = wrong_direction(&request, fd) {
                    return request.finish(-(errno as i64));
                }
                self.command(Command::Submit(request, inline));
            }
        }
    }

    pub fn cancel(&self, request: &Arc<Request>) {
        self.command(Command::Cancel(request.clone()));
    }

    /// Queues a command for the reactor thread and wakes it.
    fn command(&self, command: Command) {
        self.commands
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(command);
        self.poller.wake();
    }
}

/// Runs a read or write that may block, unless it was cancelled first.
fn blocking_transfer(request: &Arc<Request>) {
    let result = if request.cancelled.load(Ordering::Acquire) {
        -(libc::ECANCELED as i64)
    } else {
        transfer_now(request)
    };
    request.clone().finish(result);
}

/// Tries to read a regular file without blocking, using
/// `preadv2(RWF_NOWAIT)`, which works when the pages are cached.
///
/// Returns the result, or `None` if the request has to go to the blocking
/// pool. That is the case when the pages aren't cached, when the request
/// is a write, and when the kernel or file system doesn't support
/// `RWF_NOWAIT`. In the last case the process stops trying.
#[cfg(target_os = "linux")]
fn read_nowait(request: &Request) -> Option<i64> {
    static UNSUPPORTED: AtomicBool = AtomicBool::new(false);
    if UNSUPPORTED.load(Ordering::Relaxed) || request.cancelled.load(Ordering::Acquire) {
        return None;
    }
    let (fd, offset, data, len, read) = request.transfer()?;
    if !read {
        return None;
    }
    let iov = libc::iovec {
        iov_base: data.cast(),
        iov_len: len as usize,
    };
    // An offset of -1 reads at the current position and moves it, as
    // read(2) does.
    let offset = if offset == HK_IO_CURRENT {
        -1
    } else {
        offset as libc::off_t
    };
    // SAFETY: the request owns `len` bytes at `data` until it finishes.
    let n = unsafe { libc::preadv2(fd, &iov, 1, offset, libc::RWF_NOWAIT) };
    if n >= 0 {
        return Some(n as i64);
    }
    match errno() {
        libc::EAGAIN => None,
        libc::EOPNOTSUPP | libc::ENOSYS => {
            UNSUPPORTED.store(true, Ordering::Relaxed);
            None
        }
        // EINVAL may be about the flag rather than the read itself. Let
        // the blocking read give the real answer.
        libc::EINVAL => None,
        errno => Some(-(errno as i64)),
    }
}

enum Kind {
    /// Regular files, block devices and directories. These always count
    /// as ready, so there is nothing to wait for.
    File,
    /// Pipes, sockets, terminals and other devices, which the reactor
    /// waits on until they are ready.
    ///
    /// `inline` is set when the descriptor is non-blocking, either
    /// because it is the runtime's own and was made so, or because the
    /// caller's already was. Then the reactor thread does the system
    /// call. Otherwise the descriptor is the caller's and is left
    /// blocking, and the call runs on the blocking pool once the
    /// descriptor is ready.
    Wait { inline: bool },
}

/// Works out what kind of descriptor `fd` is. Returns the errno if it is
/// not open.
///
/// An `owned` descriptor that still blocks is made non-blocking here. The
/// runtime never changes the flags of a caller's descriptor.
fn kind(fd: c_int, owned: bool) -> Result<Kind, c_int> {
    // SAFETY: fstat writes into `stat`.
    let mut stat: libc::stat = unsafe { core::mem::zeroed() };
    if unsafe { libc::fstat(fd, &mut stat) } != 0 {
        return Err(errno());
    }
    let kind = stat.st_mode & libc::S_IFMT;
    if kind == libc::S_IFREG || kind == libc::S_IFBLK || kind == libc::S_IFDIR {
        return Ok(Kind::File);
    }
    // SAFETY: F_GETFL only reads the descriptor's flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Err(errno());
    }
    if flags & libc::O_NONBLOCK != 0 {
        return Ok(Kind::Wait { inline: true });
    }
    if owned {
        // SAFETY: the runtime's own descriptor.
        if unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } != 0 {
            return Err(errno());
        }
        return Ok(Kind::Wait { inline: true });
    }
    Ok(Kind::Wait { inline: false })
}

/// Returns `EBADF` for a read from a write-only descriptor or a write to a
/// read-only one, and `None` otherwise. Without this check such a request
/// would wait forever for the descriptor to become ready.
fn wrong_direction(request: &Request, fd: c_int) -> Option<c_int> {
    let read = matches!(&*request.op(), Op::Read { .. });
    // SAFETY: F_GETFL only reads the descriptor's flags.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 {
        return Some(errno());
    }
    let mode = flags & libc::O_ACCMODE;
    let wrong = if read {
        mode == libc::O_WRONLY
    } else {
        mode == libc::O_RDONLY
    };
    wrong.then_some(libc::EBADF)
}

/// One direction's waiting requests, in submission order.
#[derive(Default)]
struct Queue {
    waiting: VecDeque<Arc<Request>>,
    /// Set while the blocking pool is running this queue's front request.
    busy: bool,
}

/// One descriptor's waiting requests.
#[derive(Default)]
struct Queues {
    reads: Queue,
    writes: Queue,
    /// The descriptor is non-blocking, so the reactor thread does the
    /// system calls itself.
    inline: bool,
    /// What the descriptor is registered for with the poller, as
    /// (read, write).
    registered: (bool, bool),
}

impl Queues {
    fn queue(&mut self, read: bool) -> &mut Queue {
        if read {
            &mut self.reads
        } else {
            &mut self.writes
        }
    }
}

/// State that only the reactor thread touches.
#[derive(Default)]
struct State {
    fds: HashMap<c_int, Queues>,
    /// Timeouts ordered by deadline. The request's address breaks ties.
    timers: BTreeMap<(Instant, usize), Arc<Request>>,
}

fn cancelled() -> i64 {
    -(libc::ECANCELED as i64)
}

/// A timeout's key in `State::timers`, or `None` for other requests.
fn timer_key(request: &Arc<Request>) -> Option<(Instant, usize)> {
    match &*request.op() {
        Op::Timeout { deadline, .. } => Some((*deadline, Arc::as_ptr(request) as usize)),
        _ => None,
    }
}

/// A read or write's descriptor, and whether it is a read.
fn fd_of(request: &Request) -> Option<(c_int, bool)> {
    match &*request.op() {
        Op::Read { fd, .. } => Some((*fd, true)),
        Op::Write { fd, .. } => Some((*fd, false)),
        _ => None,
    }
}

impl State {
    /// Takes in a request on the reactor thread. A timeout is filed under
    /// its deadline, and a read or write is either done at once or queued.
    fn submit(&mut self, reactor: &'static Readiness, request: Arc<Request>, inline: bool) {
        if request.cancelled.load(Ordering::Acquire) {
            return request.finish(cancelled());
        }
        if let Some(key) = timer_key(&request) {
            self.timers.insert(key, request);
            return;
        }
        let Some((fd, read)) = fd_of(&request) else {
            return request.finish(-(libc::EINVAL as i64));
        };
        let queues = self.fds.entry(fd).or_default();
        queues.inline = inline;
        let queue = queues.queue(read);
        // The descriptor is non-blocking and nothing is ahead of this
        // request, so try it now and only wait if it would block.
        if inline && queue.waiting.is_empty() {
            let result = transfer_now(&request);
            if !would_block(result) {
                request.finish(result);
                self.update(reactor, fd);
                return;
            }
        }
        queue.waiting.push_back(request);
        self.update(reactor, fd);
    }

    /// Completes a request with `-ECANCELED` if it is still waiting here.
    fn cancel(&mut self, reactor: &'static Readiness, request: Arc<Request>) {
        if let Some(key) = timer_key(&request) {
            if let Some(request) = self.timers.remove(&key) {
                request.finish(cancelled());
            }
            return;
        }
        // The request is either waiting in a queue here, or already done,
        // or on the blocking pool. The blocking pool checks the cancelled
        // flag itself, so only the first case needs anything.
        let Some((fd, read)) = fd_of(&request) else {
            return;
        };
        let Some(queues) = self.fds.get_mut(&fd) else {
            return;
        };
        let queue = queues.queue(read);
        if let Some(i) = queue.waiting.iter().position(|r| Arc::ptr_eq(r, &request)) {
            let request = queue.waiting.remove(i).expect("found above");
            request.finish(cancelled());
            self.update(reactor, fd);
        }
    }

    /// Runs the requests at the front of `fd`'s queues that can go now.
    fn ready(&mut self, reactor: &'static Readiness, fd: c_int, read: bool, write: bool) {
        let Some(queues) = self.fds.get_mut(&fd) else {
            return;
        };
        let inline = queues.inline;
        for (dir, go) in [(true, read), (false, write)] {
            let queue = queues.queue(dir);
            while go
                && !queue.busy
                && let Some(request) = queue.waiting.front()
            {
                if request.cancelled.load(Ordering::Acquire) {
                    queue
                        .waiting
                        .pop_front()
                        .expect("front")
                        .finish(cancelled());
                    continue;
                }
                if !inline {
                    // A blocking descriptor gets one call at a time, on
                    // the blocking pool.
                    let request = queue.waiting.pop_front().expect("front");
                    queue.busy = true;
                    pool::spawn_blocking(move || {
                        blocking_transfer(&request);
                        reactor.command(Command::Done { fd, read: dir });
                    });
                    break;
                }
                let result = transfer_now(request);
                if would_block(result) {
                    break;
                }
                queue.waiting.pop_front().expect("front").finish(result);
            }
        }
        self.update(reactor, fd);
    }

    /// Frees a queue after the blocking pool finishes its request, so that
    /// the next one can go.
    fn done(&mut self, reactor: &'static Readiness, fd: c_int, read: bool) {
        if let Some(queues) = self.fds.get_mut(&fd) {
            queues.queue(read).busy = false;
            self.update(reactor, fd);
        }
    }

    /// Brings `fd`'s registration with the poller in line with what its
    /// queues need, and forgets the descriptor once nothing is waiting or
    /// running on it.
    ///
    /// If the poller refuses the descriptor, because it is a device that
    /// can't be waited on, its requests run on the blocking pool instead.
    fn update(&mut self, reactor: &'static Readiness, fd: c_int) {
        let Some(queues) = self.fds.get_mut(&fd) else {
            return;
        };
        let wants = |q: &Queue| !q.busy && !q.waiting.is_empty();
        let wanted = (wants(&queues.reads), wants(&queues.writes));
        if wanted != queues.registered {
            if reactor
                .poller
                .register(fd, wanted, queues.registered)
                .is_err()
            {
                if queues.registered != (false, false) {
                    let _ = reactor
                        .poller
                        .register(fd, (false, false), queues.registered);
                }
                queues.registered = (false, false);
                for request in queues
                    .reads
                    .waiting
                    .drain(..)
                    .chain(queues.writes.waiting.drain(..))
                {
                    pool::spawn_blocking(move || blocking_transfer(&request));
                }
            } else {
                queues.registered = wanted;
            }
        }
        let idle = |q: &Queue| !q.busy && q.waiting.is_empty();
        if queues.registered == (false, false) && idle(&queues.reads) && idle(&queues.writes) {
            self.fds.remove(&fd);
        }
    }

    /// Finishes the timeouts that are due, and returns the next deadline
    /// if there is one.
    fn expire(&mut self) -> Option<Instant> {
        let now = Instant::now();
        while let Some(entry) = self.timers.first_entry() {
            if entry.key().0 > now {
                return Some(entry.key().0);
            }
            entry.remove().finish(0);
        }
        None
    }
}

/// The reactor thread's loop: run the queued commands, finish the timeouts
/// that are due, then wait for events.
fn run(reactor: &'static Readiness) {
    let mut state = State::default();
    let mut events = Vec::new();
    loop {
        let commands =
            std::mem::take(&mut *reactor.commands.lock().unwrap_or_else(|e| e.into_inner()));
        for command in commands {
            match command {
                Command::Submit(request, inline) => state.submit(reactor, request, inline),
                Command::Cancel(request) => state.cancel(reactor, request),
                Command::Done { fd, read } => state.done(reactor, fd, read),
            }
        }
        let next = state.expire();
        events.clear();
        reactor.poller.wait(next, &mut events);
        for event in events.drain(..) {
            if let Event::Fd { fd, read, write } = event {
                state.ready(reactor, fd, read, write);
            }
        }
    }
}
