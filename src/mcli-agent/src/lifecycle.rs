//! One daemon per home directory, held by a file lock rather than a pid.
//!
//! Two locks, two jobs. `run/mcli.lock` is `flock`ed to make the instance single,
//! also between two callers in one process. `run/mcli.pid` carries a `fcntl`
//! record lock, so the kernel can say which process holds it; the number written
//! in the file is for people and is never read back.

use std::collections::BTreeSet;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, Write};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::UnixListener as StdListener;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use mcli_core::{ErrorCode, McliError, McliHome};
use rustix::fs::{fcntl_lock, flock, FlockOperation};
use rustix::process::{fcntl_getlk, Flock, FlockType, Pid, Signal};
use tokio::net::UnixListener;

/// How long `running` and `stop` wait for a daemon that holds the instance lock
/// to take, or release, the record lock.
const SETTLE: Duration = Duration::from_millis(500);
/// How long `acquire` outlasts someone only probing the instance lock. A probe
/// takes microseconds, but its process can lose the CPU while it holds the lock.
/// A real daemon names itself, which ends the wait early.
const PROBED: Duration = Duration::from_secs(1);
const RETRY: Duration = Duration::from_millis(5);

/// Device and inode of the pid files this process holds. Closing any descriptor
/// of such a file would drop our record lock, so they are never reopened, and the
/// mutex is held across every open and close of a pid file.
static HELD: Mutex<BTreeSet<(u64, u64)>> = Mutex::new(BTreeSet::new());

fn held() -> MutexGuard<'static, BTreeSet<(u64, u64)>> {
    HELD.lock().unwrap_or_else(PoisonError::into_inner)
}

fn lock_path(home: &McliHome) -> PathBuf {
    home.root().join("run/mcli.lock")
}

fn pid_path(home: &McliHome) -> PathBuf {
    home.root().join("run/mcli.pid")
}

fn failed(path: &Path, error: impl std::fmt::Display) -> McliError {
    McliError::new(ErrorCode::Io, format!("{}: {error}", path.display()))
}

fn remove_if_present(path: &Path) -> Result<(), McliError> {
    match fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(failed(path, e)),
        _ => Ok(()),
    }
}

/// Proof that this process is the daemon for a home. Dropping it releases the
/// lock and removes the socket and pid file.
pub struct Instance {
    socket: PathBuf,
    pid_path: PathBuf,
    pid_file: Option<File>,
    key: (u64, u64),
    lock: File,
}

impl Instance {
    /// `Ok(None)` when another daemon holds the lock.
    pub fn acquire(home: &McliHome) -> Result<Option<Instance>, McliError> {
        home.ensure()?;
        let path = lock_path(home);
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(&path)
            .map_err(|e| failed(&path, e))?;
        let until = Instant::now() + PROBED;
        loop {
            match flock(&lock, FlockOperation::NonBlockingLockExclusive) {
                Ok(()) => break,
                // A named holder is a daemon; otherwise it may be a probe.
                Err(rustix::io::Errno::WOULDBLOCK)
                    if holder(home)?.is_none() && Instant::now() < until =>
                {
                    thread::sleep(RETRY);
                }
                Err(rustix::io::Errno::WOULDBLOCK) => return Ok(None),
                Err(e) => return Err(failed(&path, e)),
            }
        }

        let pid_path = pid_path(home);
        let mut held = held();
        remove_if_present(&pid_path)?;
        let mut pid_file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&pid_path)
            .map_err(|e| failed(&pid_path, e))?;
        fcntl_lock(&pid_file, FlockOperation::NonBlockingLockExclusive)
            .map_err(|e| failed(&pid_path, e))?;
        writeln!(pid_file, "{}", std::process::id()).map_err(|e| failed(&pid_path, e))?;
        let meta = pid_file.metadata().map_err(|e| failed(&pid_path, e))?;
        let key = (meta.dev(), meta.ino());
        held.insert(key);

        Ok(Some(Instance {
            socket: home.socket(),
            pid_path,
            pid_file: Some(pid_file),
            key,
            lock,
        }))
    }

    /// Replace any stale socket and listen, mode 0600. Call inside a Tokio
    /// runtime.
    pub fn listen(&self) -> Result<UnixListener, McliError> {
        let path = &self.socket;
        let io = |e: io::Error| failed(path, e);
        remove_if_present(path)?;
        // The 0700 directory covers the moment before the mode is set.
        let listener = StdListener::bind(path).map_err(io)?;
        fs::set_permissions(path, Permissions::from_mode(0o600)).map_err(io)?;
        listener.set_nonblocking(true).map_err(io)?;
        UnixListener::from_std(listener).map_err(io)
    }
}

impl Drop for Instance {
    fn drop(&mut self) {
        let mut held = held();
        for path in [&self.socket, &self.pid_path] {
            if let Err(e) = remove_if_present(path) {
                tracing::warn!(error = %e, "could not remove daemon file");
            }
        }
        drop(self.pid_file.take());
        held.remove(&self.key);
        // Explicit, so a descriptor copied by a concurrent fork cannot keep it.
        if let Err(e) = flock(&self.lock, FlockOperation::Unlock) {
            tracing::warn!(error = %e, "could not release the instance lock");
        }
    }
}

/// The process holding the record lock on the pid file, as the kernel reports it.
fn holder(home: &McliHome) -> Result<Option<Pid>, McliError> {
    let path = pid_path(home);
    let held = held();
    let meta = match fs::metadata(&path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(failed(&path, e)),
    };
    if held.contains(&(meta.dev(), meta.ino())) {
        return Ok(Some(rustix::process::getpid()));
    }
    let file = match File::open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(failed(&path, e)),
    };
    match fcntl_getlk(&file, &Flock::from(FlockType::WriteLock)) {
        Ok(None) => Ok(None),
        Ok(Some(lock)) => match lock.pid {
            Some(pid) => Ok(Some(pid)),
            None => Err(failed(&path, "locked by a process that has no visible pid")),
        },
        Err(e) => Err(failed(&path, e)),
    }
}

/// Whether nobody holds the instance lock. A shared lock, dropped at once, so
/// probes do not see each other.
fn unlocked(home: &McliHome) -> Result<bool, McliError> {
    let path = lock_path(home);
    let lock = match File::open(&path) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(true),
        Err(e) => return Err(failed(&path, e)),
    };
    match flock(&lock, FlockOperation::NonBlockingLockShared) {
        Ok(()) => flock(&lock, FlockOperation::Unlock)
            .map(|()| true)
            .map_err(|e| failed(&path, e)),
        Err(rustix::io::Errno::WOULDBLOCK) => Ok(false),
        Err(e) => Err(failed(&path, e)),
    }
}

/// `holder`, seeing through a daemon that is between its two locks. The pid
/// still comes only from the kernel.
fn settled_holder(home: &McliHome) -> Result<Option<Pid>, McliError> {
    let until = Instant::now() + SETTLE;
    loop {
        if let Some(pid) = holder(home)? {
            return Ok(Some(pid));
        }
        if unlocked(home)? {
            return Ok(None);
        }
        if Instant::now() >= until {
            return Err(failed(
                &lock_path(home),
                "a daemon holds the lock but is still starting or stopping",
            ));
        }
        thread::sleep(RETRY);
    }
}

/// The running daemon's pid, or `None`. A stale pid file is not a daemon.
pub fn running(home: &McliHome) -> Result<Option<u32>, McliError> {
    Ok(settled_holder(home)?.map(|pid| pid.as_raw_nonzero().get().unsigned_abs()))
}

/// Ask the running daemon to stop. Returns whether there was one.
pub fn stop(home: &McliHome) -> Result<bool, McliError> {
    // A second look covers a daemon replaced while we were looking.
    for _ in 0..3 {
        let Some(pid) = settled_holder(home)? else {
            return Ok(false);
        };
        if terminate(home, pid)? {
            return Ok(true);
        }
    }
    Ok(false)
}

fn signal_failed(error: rustix::io::Errno) -> McliError {
    McliError::new(ErrorCode::Io, format!("cannot signal the daemon: {error}"))
}

/// SIGTERM `pid` if it still holds the lock. The pidfd pins the process, so a
/// reused pid cannot be hit between the check and the signal.
#[cfg(target_os = "linux")]
fn terminate(home: &McliHome, pid: Pid) -> Result<bool, McliError> {
    use rustix::io::Errno;
    use rustix::process::{pidfd_open, pidfd_send_signal, PidfdFlags};

    let pidfd = match pidfd_open(pid, PidfdFlags::empty()) {
        Ok(fd) => fd,
        Err(Errno::SRCH) => return Ok(false),
        Err(e) => return Err(signal_failed(e)),
    };
    if holder(home)? != Some(pid) {
        return Ok(false);
    }
    match pidfd_send_signal(&pidfd, Signal::TERM) {
        Ok(()) => Ok(true),
        Err(Errno::SRCH) => Ok(false),
        Err(e) => Err(signal_failed(e)),
    }
}

/// Without pidfds the window between check and signal is as small as it gets.
#[cfg(not(target_os = "linux"))]
fn terminate(home: &McliHome, pid: Pid) -> Result<bool, McliError> {
    if holder(home)? != Some(pid) {
        return Ok(false);
    }
    match rustix::process::kill_process(pid, Signal::TERM) {
        Ok(()) => Ok(true),
        Err(rustix::io::Errno::SRCH) => Ok(false),
        Err(e) => Err(signal_failed(e)),
    }
}
