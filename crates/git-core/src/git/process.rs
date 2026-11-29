#[cfg(windows)]
use super::windows;
use super::{POLL, quitting, spawn_error};
use crate::RepositoryError;
use std::{
    io,
    process::{Child, Command, ExitStatus},
    sync::{
        Mutex, MutexGuard, PoisonError,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

const TERMINATE_GRACE: Duration = Duration::from_secs(2);
const SHUTDOWN_GRACE: Duration = Duration::from_secs(1);
const SPAWN_POLL: Duration = Duration::from_micros(100);

/// Unix process-group IDs remain unreaped until unlisted. Windows job handles
/// retain their process trees after the original Git process exits.
struct Running {
    pid: u32,
    #[cfg(windows)]
    job: std::sync::Arc<windows::Job>,
}

static RUNNING: Mutex<Vec<Running>> = Mutex::new(Vec::new());
static STOPPING: AtomicBool = AtomicBool::new(false);
/// Commands between the `STOPPING` check and their entry in `RUNNING`.
static SPAWNING: AtomicUsize = AtomicUsize::new(0);
static HELD_INDEX_LOCKS: AtomicUsize = AtomicUsize::new(0);

pub(crate) struct HeldIndexLock;

impl HeldIndexLock {
    /// Counts the transaction before it takes the index lock, and refuses
    /// once `stop_all_git` has begun. `stop_all_git` sets `STOPPING` before
    /// it reads the count, so it either waits for this transaction or this
    /// transaction sees it quitting and takes no lock.
    pub(crate) fn begin() -> Result<Self, RepositoryError> {
        HELD_INDEX_LOCKS.fetch_add(1, Ordering::SeqCst);
        let held = Self;
        if STOPPING.load(Ordering::SeqCst) {
            return Err(quitting());
        }
        Ok(held)
    }
}

impl Drop for HeldIndexLock {
    fn drop(&mut self) {
        HELD_INDEX_LOCKS.fetch_sub(1, Ordering::SeqCst);
    }
}

fn running() -> MutexGuard<'static, Vec<Running>> {
    RUNNING.lock().unwrap_or_else(PoisonError::into_inner)
}

struct Spawning;

impl Spawning {
    fn enter() -> Self {
        SPAWNING.fetch_add(1, Ordering::SeqCst);
        Self
    }
}

impl Drop for Spawning {
    fn drop(&mut self) {
        SPAWNING.fetch_sub(1, Ordering::SeqCst);
    }
}

/// A Git command in its own process group, so a deadline or `stop_all_git`
/// stops every process it started, such as a clean filter.
pub(super) struct Group {
    pub(super) child: Child,
    #[cfg(windows)]
    pub(super) job: std::sync::Arc<windows::Job>,
    reaped: bool,
}

impl Group {
    /// Refuses to start once `stop_all_git` has begun. `stop_all_git` waits for
    /// a command that passed the check to be listed, so it reaches it.
    pub(super) fn spawn(mut command: Command) -> Result<Self, RepositoryError> {
        let spawning = Spawning::enter();
        if STOPPING.load(Ordering::SeqCst) {
            return Err(quitting());
        }
        #[cfg(unix)]
        std::os::unix::process::CommandExt::process_group(&mut command, 0);
        #[cfg(windows)]
        let job = std::sync::Arc::new(windows::Job::new().map_err(spawn_error)?);
        #[cfg(windows)]
        let child = job.spawn(&mut command).map_err(spawn_error)?;
        #[cfg(not(windows))]
        let child = command.spawn().map_err(spawn_error)?;
        running().push(Running {
            pid: child.id(),
            #[cfg(windows)]
            job: std::sync::Arc::clone(&job),
        });
        drop(spawning);
        let group = Self {
            child,
            #[cfg(windows)]
            job,
            reaped: false,
        };
        if STOPPING.load(Ordering::SeqCst) {
            group.stop();
            return Err(quitting());
        }
        Ok(group)
    }

    /// An error means the pid may no longer be this command's, so the caller
    /// must not signal it.
    pub(super) fn exited(&mut self) -> io::Result<bool> {
        if self.reaped {
            return Err(io::Error::from(io::ErrorKind::NotFound));
        }
        #[cfg(unix)]
        {
            child_exited(self.child.id())
        }
        #[cfg(not(unix))]
        {
            Ok(self.child.try_wait()?.is_some())
        }
    }

    fn exited_within(&mut self, grace: Duration) -> bool {
        let asked = Instant::now();
        loop {
            if !matches!(self.exited(), Ok(false)) {
                return true;
            }
            if asked.elapsed() >= grace {
                return false;
            }
            thread::sleep(POLL);
        }
    }

    fn signal(&mut self, signal: Signal) {
        #[cfg(windows)]
        {
            let _ = signal;
            self.job.terminate();
        }
        #[cfg(not(windows))]
        if self.exited().is_ok() {
            signal_group(self.child.id(), signal);
        }
    }

    pub(super) fn wait(mut self) -> io::Result<ExitStatus> {
        self.reap()
    }

    /// After `stop_all_git` starts, a command that exited still has its group
    /// killed, so nothing it started outlives the process.
    fn reap(&mut self) -> io::Result<ExitStatus> {
        self.unlist();
        #[cfg(windows)]
        self.job.terminate();
        if STOPPING.load(Ordering::SeqCst) {
            self.signal(Signal::Kill);
        }
        self.reaped = true;
        self.child.wait()
    }

    fn unlist(&self) {
        let pid = self.child.id();
        running().retain(|listed| listed.pid != pid);
    }

    /// Unix gives Git time to remove locks on SIGTERM before SIGKILL. Windows
    /// terminates its job immediately. Returns whether Git exited.
    fn halt(&mut self) -> bool {
        self.signal(Signal::Terminate);
        let exited = self.exited_within(TERMINATE_GRACE);
        self.signal(Signal::Kill);
        #[cfg(not(unix))]
        let _ = self.child.kill();
        exited || self.exited_within(TERMINATE_GRACE)
    }

    /// A process stuck in the kernel survives SIGKILL, so another thread
    /// reaps it.
    pub(super) fn stop(mut self) {
        if self.halt() {
            let _ = self.reap();
        } else {
            thread::spawn(move || self.wait());
        }
    }
}

/// A command dropped without `wait` or `stop`, as during a panic, is stopped
/// so it never runs outside `stop_all_git`.
impl Drop for Group {
    fn drop(&mut self) {
        if self.reaped {
            return;
        }
        if matches!(self.exited(), Ok(false)) && !self.halt() {
            self.unlist();
            return;
        }
        let _ = self.reap();
    }
}

/// Leaves the child unreaped, so its pid keeps naming its group. An error,
/// such as ECHILD after another reaper took it, means the pid is no longer
/// known to be this process's child.
#[cfg(unix)]
fn child_exited(pid: u32) -> io::Result<bool> {
    // SAFETY: `siginfo_t` is plain data that waitid(2) only writes to.
    let mut info: libc::siginfo_t = unsafe { std::mem::zeroed() };
    // SAFETY: `info` is a valid, writable `siginfo_t` for the whole call.
    let status = unsafe {
        libc::waitid(
            libc::P_PID,
            pid,
            &mut info,
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if status != 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(info.si_signo != 0)
}

#[cfg(not(any(unix, windows)))]
fn child_exited(_pid: u32) -> io::Result<bool> {
    Ok(false)
}

/// Stops every Git command L1 Git started that is still running, for a
/// process that is about to exit. A command checked before it began is
/// waited for, for up to 1 s, so it is listed and stopped. Later commands are
/// refused. Then it waits up to 1 s for index transactions to remove their
/// locks, and later transactions take none. It can block for about 3 s when a command is slow to start and
/// another ignores SIGTERM.
pub fn stop_all_git() {
    STOPPING.store(true, Ordering::SeqCst);
    let asked = Instant::now();
    while SPAWNING.load(Ordering::SeqCst) > 0 && asked.elapsed() < SHUTDOWN_GRACE {
        thread::sleep(SPAWN_POLL);
    }
    signal_listed(Signal::Terminate);
    let asked = Instant::now();
    while !running().is_empty() && asked.elapsed() < SHUTDOWN_GRACE {
        thread::sleep(POLL);
    }
    signal_listed(Signal::Kill);
    let asked = Instant::now();
    while HELD_INDEX_LOCKS.load(Ordering::SeqCst) > 0 && asked.elapsed() < SHUTDOWN_GRACE {
        thread::sleep(POLL);
    }
}

/// A listed pid is unreaped, because `Group` unlists it before reaping and
/// cannot while this holds the lock. The check also skips a child the system
/// reaped on its own.
fn signal_listed(signal: Signal) {
    for process in running().iter() {
        #[cfg(windows)]
        {
            let _ = signal;
            process.job.terminate();
        }
        #[cfg(not(windows))]
        if child_exited(process.pid).is_ok() {
            signal_group(process.pid, signal);
        }
    }
}

#[derive(Clone, Copy)]
enum Signal {
    Terminate,
    Kill,
}

/// Callers first check that the pid is still this process's unreaped child,
/// so it names the group that child leads. A group below 2 would make kill(2)
/// signal the caller's own group or every process.
#[cfg(unix)]
fn signal_group(pid: u32, signal: Signal) {
    let Ok(group @ 2..) = i32::try_from(pid) else {
        return;
    };
    let signal = match signal {
        Signal::Terminate => libc::SIGTERM,
        Signal::Kill => libc::SIGKILL,
    };
    // SAFETY: kill(2) takes no pointers.
    unsafe {
        libc::kill(-group, signal);
    }
}

#[cfg(not(any(unix, windows)))]
fn signal_group(_pid: u32, _signal: Signal) {}
