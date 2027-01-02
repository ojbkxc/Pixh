//! Linux trusted-child stdio custody. Process groups are not an OS sandbox:
//! deliberately escaped descendants are not proven contained. Keep the
//! original leader unreaped until group signal, preventing numeric PID/PGID
//! reuse. Nonblocking owned pipes never depend on a descendant closing FDs.
use std::{
    io,
    os::{fd::AsRawFd, unix::process::CommandExt},
    process::{Child, ChildStdin, ChildStdout, Command, ExitStatus},
    sync::atomic::{AtomicBool, Ordering},
    thread,
    time::{Duration, Instant},
};

static CLEANUP_UNCONFIRMED: AtomicBool = AtomicBool::new(false);
const EXIT_POLL: Duration = Duration::from_millis(5);

pub(super) fn configure(command: &mut Command) -> io::Result<()> {
    if CLEANUP_UNCONFIRMED.load(Ordering::Acquire) {
        return Err(io::Error::other("prior LSP cleanup unconfirmed"));
    }
    command.process_group(0);
    Ok(())
}

fn set_nonblocking(fd: libc::c_int) -> io::Result<()> {
    // SAFETY: Owned pipe descriptor; fcntl flags are standard Linux calls.
    let flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
    if flags < 0 || unsafe { libc::fcntl(fd, libc::F_SETFL, flags | libc::O_NONBLOCK) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

pub(super) fn prepare_pipes(stdin: &ChildStdin, stdout: &ChildStdout) -> io::Result<()> {
    set_nonblocking(stdin.as_raw_fd())?;
    set_nonblocking(stdout.as_raw_fd())
}

/// Deadline covers both pipe directions. No reader/writer thread is left
/// blocked by an inherited descriptor. HUP/ERR wake the actual read/write,
/// which determines EOF or the specific I/O error.
pub(super) fn wait_pipes(
    stdin: Option<&ChildStdin>,
    stdout: Option<&ChildStdout>,
    deadline: Instant,
) -> io::Result<(bool, bool)> {
    let mut fds = [
        libc::pollfd {
            fd: stdin.map_or(-1, AsRawFd::as_raw_fd),
            events: libc::POLLOUT,
            revents: 0,
        },
        libc::pollfd {
            fd: stdout.map_or(-1, AsRawFd::as_raw_fd),
            events: libc::POLLIN,
            revents: 0,
        },
    ];
    loop {
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            return Ok((false, false));
        };
        let ms = remaining.as_millis().max(1).min(i32::MAX as u128) as i32;
        // SAFETY: Two valid pollfd entries; negative descriptors are ignored.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), fds.len() as libc::nfds_t, ms) };
        if n < 0 {
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            return Err(e);
        }
        if n == 0 {
            return Ok((false, false));
        }
        return Ok((fds[0].revents != 0, fds[1].revents != 0));
    }
}

/// Observe exit without reaping the process-group leader. The PID is still
/// owned even if it is a zombie, so the group identifier cannot be reused.
pub(super) fn exited(child: &Child) -> io::Result<bool> {
    let mut info = std::mem::MaybeUninit::<libc::siginfo_t>::zeroed();
    // SAFETY: Exact owned child PID, WNOWAIT retains waitable identity.
    let result = unsafe {
        libc::waitid(
            libc::P_PID,
            child.id(),
            info.as_mut_ptr(),
            libc::WEXITED | libc::WNOHANG | libc::WNOWAIT,
        )
    };
    if result < 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: waitid initialized siginfo; zero-initialized if no exit.
    Ok(unsafe { info.assume_init().si_pid() } == child.id() as libc::pid_t)
}

fn group_kill(child: &mut Child) -> io::Result<()> {
    let pid = i32::try_from(child.id()).map_err(|_| io::Error::other("invalid child PID"))?;
    // SAFETY: Group assigned by process_group(0), original leader not
    // yet reaped. Never signal unrelated or ambient process groups.
    let group = unsafe { libc::kill(-pid, libc::SIGKILL) };
    let group_err = (group < 0).then(io::Error::last_os_error);
    // Retain direct kill as a fallback if the leader moved out of group.
    let _ = child.kill();
    if let Some(err) = group_err {
        if err.raw_os_error() != Some(libc::ESRCH) {
            return Err(err);
        }
    }
    Ok(())
}

/// Never block an app caller indefinitely in wait. If the kernel does not
/// positively confirm exit within the cleanup bound, quarantine further
/// LSP starts for this process and transfer the exact child to a reaper.
/// This is explicitly not a successful cleanup receipt.
fn quarantine(mut child: Child) {
    CLEANUP_UNCONFIRMED.store(true, Ordering::Release);
    // A best-effort wait-only reaper owns the exact Child, no pipes/requests.
    // If thread creation itself fails cleanup remains unconfirmed and all
    // future starts refuse. The direct child has already been signalled.
    let _ = thread::Builder::new()
        .name("pixh-lsp-unconfirmed-reaper".into())
        .spawn(move || {
            let _ = child.wait();
        });
}

/// Signal the group before reaping its leader; only wait after positive
/// non-reaping exit evidence. A signal error cannot be called success.
pub(super) fn kill_and_reap(mut child: Child, deadline: Instant) -> io::Result<ExitStatus> {
    // First ensure the original child is still kernel-waitable. The
    // caller exclusively owns/reaps this Child; do not signal a stale PID
    // if that ownership has already been lost.
    loop {
        match exited(&child) {
            Ok(_) => break,
            Err(err) if err.kind() == io::ErrorKind::Interrupted && Instant::now() < deadline => {
                continue
            }
            Err(err) => {
                CLEANUP_UNCONFIRMED.store(true, Ordering::Release);
                return Err(err);
            }
        }
    }
    let signal = group_kill(&mut child);
    loop {
        match exited(&child) {
            Ok(true) => {
                let status = child.wait();
                if status.is_err() || signal.is_err() {
                    CLEANUP_UNCONFIRMED.store(true, Ordering::Release);
                }
                return signal.and(status);
            }
            Ok(false) => {}
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) => {
                quarantine(child);
                return Err(err);
            }
        }
        let Some(remaining) = deadline.checked_duration_since(Instant::now()) else {
            quarantine(child);
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                "LSP cleanup unconfirmed",
            ));
        };
        thread::sleep(remaining.min(EXIT_POLL));
    }
}
