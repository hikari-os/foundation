// SPDX-License-Identifier: MPL-2.0

//! The runtime's two thread pools.
//!
//! Each process has one CPU pool and one blocking pool. They work the same
//! way on every platform and can't be replaced with other implementations.
//!
//! # The CPU pool
//!
//! The CPU pool runs short pieces of work: futures that were woken and need
//! polling again, and the reactor's completions. It has one worker per
//! core. Each worker has its own deque, which it uses as a stack for work
//! it submits itself, while idle workers steal from the other end. Work
//! submitted from other threads goes through a global injector.
//!
//! A monitor thread, like .NET's gate thread, watches for queued work that
//! makes no progress, which happens when every worker is blocked. While
//! that lasts it adds one worker every [`Config::monitor_interval`]. The
//! added workers retire once they are idle.
//!
//! # The blocking pool
//!
//! The blocking pool runs work that blocks: the reactor's reads and writes
//! of regular files, and whatever comes in through
//! `capi::hk_pool_submit_blocking`. It grows on demand up to [`BLOCKING_MAX`]
//! threads, and an idle thread exits after [`Config::idle_timeout`]. This
//! is how Tokio's `spawn_blocking` behaves.
//!
//! # Threads
//!
//! On every platform the threads are our own, not GCD's or the operating
//! system's pool. They are named, they have [`STACK_SIZE`] stacks, and on
//! Apple platforms they run at [`QOS_CLASS`].
//!
//! TODO: hill climbing (adjusting the CPU pool's size by throughput, as
//! .NET does); per-request priorities.

pub mod capi;

use core::ffi::c_void;
use std::cell::RefCell;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::atomic::{AtomicU64, AtomicUsize, Ordering};
use std::sync::{Condvar, Mutex, MutexGuard, OnceLock, RwLock};
use std::time::Duration;

use crossbeam_deque::{Injector, Steal, Stealer, Worker};

type Job = Box<dyn FnOnce() + Send>;

/// The stack size of every thread the runtime starts.
pub(crate) const STACK_SIZE: usize = 2 * 1024 * 1024;

/// The QoS class of the runtime's threads on Apple platforms.
///
/// Both pools and the reactor use the default class. The user interface
/// waits on work these threads do, so `utility` would be wrong for file
/// reads, because the kernel throttles its disk IO. Anything higher than
/// the default would outrank the main thread.
#[cfg(target_vendor = "apple")]
const QOS_CLASS: libc::qos_class_t = libc::qos_class_t::QOS_CLASS_DEFAULT;

/// The most threads the blocking pool grows to.
pub(crate) const BLOCKING_MAX: usize = 512;

/// The most workers the starvation monitor adds to the CPU pool.
const EXTRA_MAX: usize = 256;

/// A pool's settings. The process's pools always use the same values, and
/// tests make their own.
#[derive(Clone, Copy)]
pub(crate) struct Config {
    /// How many permanent workers the CPU pool has.
    pub workers: usize,
    /// How often the monitor checks for starvation.
    pub monitor_interval: Duration,
    /// How long an added CPU worker or a blocking thread waits for work
    /// before it exits.
    pub idle_timeout: Duration,
    /// The prefix of the thread names (`hkrt-pool-0`, `hkrt-pool-x1`,
    /// `hkrt-block-2`).
    pub name: &'static str,
}

impl Config {
    fn process() -> Config {
        Config {
            workers: std::thread::available_parallelism()
                .map(|n| n.get())
                .unwrap_or(4),
            monitor_interval: Duration::from_millis(500),
            idle_timeout: Duration::from_secs(10),
            name: "hkrt",
        }
    }
}

/// Starts one of the runtime's threads, with the given name, a
/// [`STACK_SIZE`] stack and, on Apple platforms, the QoS class.
pub(crate) fn spawn_thread(name: String, f: impl FnOnce() + Send + 'static) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name(name)
        .stack_size(STACK_SIZE)
        .spawn(move || {
            #[cfg(target_vendor = "apple")]
            // SAFETY: sets the calling thread's own class.
            unsafe {
                libc::pthread_set_qos_class_self_np(QOS_CLASS, 0);
            }
            f()
        })
        .map(drop)
}

/// Locks a mutex, carrying on with the data if another thread panicked
/// while holding it.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// Runs a job. A panic in the job is caught, so that it doesn't take the
/// thread down with it.
fn run(job: Job) {
    let _ = catch_unwind(AssertUnwindSafe(job));
}

// --- The CPU pool --------------------------------------------------------------------

struct Sleep {
    /// Workers waiting for work.
    idle: usize,
    /// Workers the monitor added that have not retired.
    extras: usize,
    /// How many extra workers were ever started. Used to name them.
    started: usize,
    /// Set while the monitor is waiting for work to be queued.
    monitor_parked: bool,
}

pub(crate) struct CpuPool {
    config: Config,
    injector: Injector<Job>,
    /// Every live worker's stealer, by worker id.
    stealers: RwLock<Vec<(usize, Stealer<Job>)>>,
    sleep: Mutex<Sleep>,
    work: Condvar,
    monitor: Condvar,
    /// How many jobs have finished. The monitor uses this to tell whether
    /// the pool is making progress.
    completed: AtomicU64,
    next_id: AtomicUsize,
}

thread_local! {
    /// The CPU pool this thread works for, and its deque.
    static LOCAL: RefCell<Option<(&'static CpuPool, Worker<Job>)>> = const { RefCell::new(None) };
}

impl CpuPool {
    /// Starts a pool with its workers and its monitor thread. The pool is
    /// leaked, because it lives for the rest of the process. Panics if the
    /// threads can't be started.
    pub(crate) fn start(config: Config) -> &'static CpuPool {
        let pool: &'static CpuPool = Box::leak(Box::new(CpuPool {
            config,
            injector: Injector::new(),
            stealers: RwLock::new(Vec::new()),
            sleep: Mutex::new(Sleep {
                idle: 0,
                extras: 0,
                started: 0,
                monitor_parked: false,
            }),
            work: Condvar::new(),
            monitor: Condvar::new(),
            completed: AtomicU64::new(0),
            next_id: AtomicUsize::new(0),
        }));
        for i in 0..config.workers.max(1) {
            pool.start_worker(format!("{}-pool-{i}", config.name), false)
                .expect("the runtime's thread pool needs its threads");
        }
        spawn_thread(format!("{}-monitor", config.name), move || pool.monitor())
            .expect("the runtime's thread pool needs its monitor");
        pool
    }

    /// Starts a worker thread and registers its stealer. If the thread can't
    /// be started, the stealer is taken out again.
    fn start_worker(&'static self, name: String, extra: bool) -> std::io::Result<()> {
        let id = self.next_id.fetch_add(1, Ordering::Relaxed);
        let local = Worker::new_lifo();
        self.stealers
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .push((id, local.stealer()));
        let started = spawn_thread(name, move || self.work(id, local, extra));
        if started.is_err() {
            self.retire(id);
        }
        started
    }

    /// Queues `job`. If the calling thread is one of this pool's workers
    /// the job goes on its own deque, and otherwise on the injector.
    pub(crate) fn spawn(&'static self, job: Job) {
        let job = LOCAL.with(|local| match &*local.borrow() {
            Some((pool, worker)) if core::ptr::eq(*pool, self) => {
                worker.push(job);
                None
            }
            _ => Some(job),
        });
        if let Some(job) = job {
            self.injector.push(job);
        }
        // The job was pushed before taking this lock, and a worker checks
        // for work under the lock before it sleeps, so no wake-up is lost.
        let sleep = lock(&self.sleep);
        if sleep.idle > 0 {
            self.work.notify_one();
        }
        if sleep.monitor_parked {
            self.monitor.notify_one();
        }
    }

    fn has_work(&self) -> bool {
        !self.injector.is_empty()
            || self
                .stealers
                .read()
                .unwrap_or_else(|e| e.into_inner())
                .iter()
                .any(|(_, s)| !s.is_empty())
    }

    /// Finds the next job for worker `id`. It looks in the worker's own
    /// deque first, then the injector, then the other workers' deques.
    fn find(&self, id: usize) -> Option<Job> {
        let own = LOCAL.with(|local| {
            let local = local.borrow();
            let (_, worker) = local.as_ref()?;
            worker.pop().or_else(|| {
                loop {
                    match self.injector.steal_batch_and_pop(worker) {
                        Steal::Success(job) => break Some(job),
                        Steal::Empty => break None,
                        Steal::Retry => {}
                    }
                }
            })
        });
        if own.is_some() {
            return own;
        }
        let stealers = self.stealers.read().unwrap_or_else(|e| e.into_inner());
        // Start with the worker after this one, so that thieves spread
        // out over the victims.
        let start = stealers.iter().position(|(i, _)| *i == id).unwrap_or(0);
        let n = stealers.len();
        loop {
            let mut retry = false;
            for k in 1..=n {
                let (i, stealer) = &stealers[(start + k) % n];
                if *i == id {
                    continue;
                }
                match stealer.steal() {
                    Steal::Success(job) => return Some(job),
                    Steal::Retry => retry = true,
                    Steal::Empty => {}
                }
            }
            if !retry {
                return None;
            }
        }
    }

    /// A worker's loop. An extra worker returns once it has been idle for
    /// `idle_timeout`, and a permanent one never returns.
    fn work(&'static self, id: usize, local: Worker<Job>, extra: bool) {
        LOCAL.with(|l| *l.borrow_mut() = Some((self, local)));
        loop {
            if let Some(job) = self.find(id) {
                run(job);
                self.completed.fetch_add(1, Ordering::Relaxed);
                continue;
            }
            let mut sleep = lock(&self.sleep);
            if self.has_work() {
                continue;
            }
            sleep.idle += 1;
            if extra {
                let (guard, waited) = self
                    .work
                    .wait_timeout(sleep, self.config.idle_timeout)
                    .unwrap_or_else(|e| e.into_inner());
                sleep = guard;
                sleep.idle -= 1;
                if waited.timed_out() && !self.has_work() {
                    // Nothing is lost by retiring. This worker's deque is
                    // empty: it found nothing above, and nobody else pushes
                    // there.
                    sleep.extras -= 1;
                    drop(sleep);
                    self.retire(id);
                    LOCAL.with(|l| *l.borrow_mut() = None);
                    return;
                }
            } else {
                sleep = self.work.wait(sleep).unwrap_or_else(|e| e.into_inner());
                sleep.idle -= 1;
            }
        }
    }

    /// Removes a worker's stealer, so that nobody tries to steal from it.
    fn retire(&self, id: usize) {
        self.stealers
            .write()
            .unwrap_or_else(|e| e.into_inner())
            .retain(|(i, _)| *i != id);
    }

    /// The monitor thread's loop.
    ///
    /// It adds a worker whenever there was queued work for a whole
    /// interval, no job finished in that time and no worker was idle. That
    /// means every worker is blocked, or has been busy for that long.
    fn monitor(&'static self) {
        loop {
            let mut sleep = lock(&self.sleep);
            while !self.has_work() {
                sleep.monitor_parked = true;
                sleep = self.monitor.wait(sleep).unwrap_or_else(|e| e.into_inner());
                sleep.monitor_parked = false;
            }
            drop(sleep);
            let before = self.completed.load(Ordering::Relaxed);
            std::thread::sleep(self.config.monitor_interval);
            let mut sleep = lock(&self.sleep);
            let starved = self.has_work()
                && self.completed.load(Ordering::Relaxed) == before
                && sleep.idle == 0;
            if starved && sleep.extras < EXTRA_MAX {
                sleep.extras += 1;
                sleep.started += 1;
                let name = format!("{}-pool-x{}", self.config.name, sleep.started);
                drop(sleep);
                if self.start_worker(name, true).is_err() {
                    lock(&self.sleep).extras -= 1;
                }
            }
        }
    }

    #[cfg(test)]
    fn extras(&self) -> usize {
        lock(&self.sleep).extras
    }
}

// --- The blocking pool ---------------------------------------------------------------

struct Blocking {
    queue: VecDeque<Job>,
    threads: usize,
    idle: usize,
    /// How many idle threads have already been woken for queued jobs.
    notified: usize,
    started: usize,
}

pub(crate) struct BlockingPool {
    config: Config,
    state: Mutex<Blocking>,
    ready: Condvar,
}

impl BlockingPool {
    /// Makes a pool with no threads. They are started as work arrives. The
    /// pool is leaked, because it lives for the rest of the process.
    pub(crate) fn new(config: Config) -> &'static BlockingPool {
        Box::leak(Box::new(BlockingPool {
            config,
            state: Mutex::new(Blocking {
                queue: VecDeque::new(),
                threads: 0,
                idle: 0,
                notified: 0,
                started: 0,
            }),
            ready: Condvar::new(),
        }))
    }

    /// Queues `job`, and wakes an idle thread or starts a new one for it.
    pub(crate) fn spawn(&'static self, job: Job) {
        let mut state = lock(&self.state);
        state.queue.push_back(job);
        if state.idle > state.notified {
            state.notified += 1;
            self.ready.notify_one();
        } else if state.threads < BLOCKING_MAX {
            state.threads += 1;
            state.started += 1;
            let name = format!("{}-block-{}", self.config.name, state.started);
            drop(state);
            if spawn_thread(name, move || self.work()).is_err() {
                // The job stays queued, and one of the existing threads
                // will take it.
                lock(&self.state).threads -= 1;
            }
        }
    }

    /// A blocking thread's loop. It returns once it has been idle for
    /// `idle_timeout` with nothing queued.
    fn work(&'static self) {
        let mut state = lock(&self.state);
        loop {
            if let Some(job) = state.queue.pop_front() {
                drop(state);
                run(job);
                state = lock(&self.state);
                continue;
            }
            state.idle += 1;
            let (guard, waited) = self
                .ready
                .wait_timeout(state, self.config.idle_timeout)
                .unwrap_or_else(|e| e.into_inner());
            state = guard;
            state.idle -= 1;
            if state.notified > 0 {
                state.notified -= 1;
            } else if waited.timed_out() && state.queue.is_empty() {
                state.threads -= 1;
                return;
            }
        }
    }

    #[cfg(test)]
    fn threads(&self) -> usize {
        lock(&self.state).threads
    }
}

// --- The process's pools -------------------------------------------------------------

/// The process's CPU pool, started on first use.
fn cpu() -> &'static CpuPool {
    static POOL: OnceLock<&'static CpuPool> = OnceLock::new();
    POOL.get_or_init(|| CpuPool::start(Config::process()))
}

/// The process's blocking pool, created on first use.
fn blocking() -> &'static BlockingPool {
    static POOL: OnceLock<&'static BlockingPool> = OnceLock::new();
    POOL.get_or_init(|| BlockingPool::new(Config::process()))
}

/// Runs `job` on the CPU pool.
pub(crate) fn spawn(job: impl FnOnce() + Send + 'static) {
    cpu().spawn(Box::new(job));
}

/// Runs `job`, which may block, on the blocking pool.
pub(crate) fn spawn_blocking(job: impl FnOnce() + Send + 'static) {
    blocking().spawn(Box::new(job));
}

/// The function type of work submitted through [`capi::hk_pool_submit`] and
/// [`capi::hk_pool_submit_blocking`].
pub type HkWork = unsafe extern "C" fn(context: *mut c_void);

struct SendPtr(*mut c_void);
// SAFETY: the submitter promises `context` may be used from another thread.
unsafe impl Send for SendPtr {}

/// Wraps a C work function and its context as a job.
fn call(work: HkWork, context: *mut c_void) -> impl FnOnce() + Send + 'static {
    let context = SendPtr(context);
    move || {
        let context = context;
        // SAFETY: guaranteed by the submitter.
        unsafe { work(context.0) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicBool;
    use std::sync::{Arc, Barrier, mpsc};
    use std::time::Instant;

    fn config(workers: usize) -> Config {
        Config {
            workers,
            monitor_interval: Duration::from_millis(50),
            idle_timeout: Duration::from_millis(200),
            name: "test",
        }
    }

    fn eventually(what: &str, check: impl Fn() -> bool) {
        let start = Instant::now();
        while !check() {
            assert!(start.elapsed() < Duration::from_secs(10), "never: {what}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn name() -> String {
        std::thread::current().name().unwrap_or_default().to_owned()
    }

    /// Work a worker submits goes on its own deque. While that worker is
    /// blocked, the others steal it.
    #[test]
    fn idle_workers_steal_a_blocked_workers_work() {
        let pool = CpuPool::start(config(2));
        let (send, recv) = mpsc::channel();
        pool.spawn(Box::new(move || {
            let parent = name();
            let (done, wait) = mpsc::channel();
            for _ in 0..8 {
                let done = done.clone();
                pool.spawn(Box::new(move || done.send(name()).unwrap()));
            }
            let ran: Vec<String> = (0..8)
                .map(|_| wait.recv_timeout(Duration::from_secs(10)).unwrap())
                .collect();
            send.send((parent, ran)).unwrap();
        }));
        let (parent, ran) = recv.recv_timeout(Duration::from_secs(20)).unwrap();
        assert!(ran.iter().all(|n| *n != parent), "{parent}: {ran:?}");
    }

    #[test]
    fn the_monitor_relieves_starvation_and_extra_workers_retire() {
        let pool = CpuPool::start(config(2));
        let release = Arc::new(AtomicBool::new(false));
        let blocked = Arc::new(AtomicUsize::new(0));
        for _ in 0..2 {
            let (release, blocked) = (release.clone(), blocked.clone());
            pool.spawn(Box::new(move || {
                blocked.fetch_add(1, Ordering::SeqCst);
                while !release.load(Ordering::SeqCst) {
                    std::thread::sleep(Duration::from_millis(5));
                }
            }));
        }
        // Both workers are blocked, so only an added worker can run the
        // next job.
        eventually("both workers block", || blocked.load(Ordering::SeqCst) == 2);
        let (send, recv) = mpsc::channel();
        let flag = release.clone();
        pool.spawn(Box::new(move || {
            flag.store(true, Ordering::SeqCst);
            send.send(name()).unwrap();
        }));
        let ran_on = recv.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(ran_on.starts_with("test-pool-x"), "{ran_on}");
        eventually("extra workers retire", || pool.extras() == 0);
    }

    #[test]
    fn the_blocking_pool_grows_and_shrinks() {
        let pool = BlockingPool::new(config(0));
        let barrier = Arc::new(Barrier::new(9));
        for _ in 0..8 {
            let barrier = barrier.clone();
            pool.spawn(Box::new(move || {
                barrier.wait();
            }));
        }
        // Nobody gets past the barrier unless eight threads are running
        // at once.
        barrier.wait();
        assert_eq!(pool.threads(), 8);
        eventually("idle threads exit", || pool.threads() == 0);
        // And it grows again.
        let (send, recv) = mpsc::channel();
        pool.spawn(Box::new(move || send.send(name()).unwrap()));
        let name = recv.recv_timeout(Duration::from_secs(10)).unwrap();
        assert!(name.starts_with("test-block-"), "{name}");
    }

    #[test]
    fn panics_do_not_kill_workers() {
        let pool = CpuPool::start(config(1));
        let (send, recv) = mpsc::channel();
        let first = send.clone();
        pool.spawn(Box::new(move || {
            first.send(name()).unwrap();
            panic!("a job's panic");
        }));
        pool.spawn(Box::new(move || send.send(name()).unwrap()));
        let a = recv.recv_timeout(Duration::from_secs(10)).unwrap();
        let b = recv.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(a, b, "the same worker ran both");

        let blocking = BlockingPool::new(config(0));
        let (send, recv) = mpsc::channel();
        let first = send.clone();
        blocking.spawn(Box::new(move || {
            first.send(name()).unwrap();
            panic!("a blocking job's panic");
        }));
        let a = recv.recv_timeout(Duration::from_secs(10)).unwrap();
        eventually("the thread waits for work again", || {
            lock(&blocking.state).idle == 1
        });
        blocking.spawn(Box::new(move || send.send(name()).unwrap()));
        let b = recv.recv_timeout(Duration::from_secs(10)).unwrap();
        assert_eq!(a, b, "the same thread ran both");
    }
}
