//! Linux readiness wait used by the staged event-driven native runtime.

#![cfg_attr(not(test), allow(dead_code))]

use std::io;
use std::os::fd::{AsRawFd, BorrowedFd, FromRawFd, OwnedFd, RawFd};
use std::sync::Arc;
use std::time::{Duration, Instant};

const EVENTFD_VALUE_SIZE: usize = std::mem::size_of::<u64>();
const NANOS_PER_MILLI: u128 = 1_000_000;

/// Readiness reported for the borrowed evdev descriptor.
///
/// `poll(2)` can report readable data together with a terminal condition, so
/// these flags deliberately are not represented as a mutually exclusive enum.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct InputReadiness {
    pub(crate) readable: bool,
    pub(crate) error: bool,
    pub(crate) hung_up: bool,
    pub(crate) invalid: bool,
}

impl InputReadiness {
    fn from_revents(revents: libc::c_short) -> Self {
        Self {
            readable: revents & libc::POLLIN != 0,
            error: revents & libc::POLLERR != 0,
            hung_up: revents & libc::POLLHUP != 0,
            invalid: revents & libc::POLLNVAL != 0,
        }
    }

    fn any(self) -> bool {
        self.readable || self.error || self.hung_up || self.invalid
    }
}

/// All readiness observed in one bounded `poll(2)` pass.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) struct RuntimeReady {
    pub(crate) input: InputReadiness,
    pub(crate) notified: bool,
    pub(crate) deadline_elapsed: bool,
    pub(crate) power: Option<InputReadiness>,
}

/// Single-consumer readiness wait over evdev and a coalescing eventfd.
#[derive(Debug)]
pub(crate) struct RuntimeWait {
    input_fd: RawFd,
    notification_fd: Arc<OwnedFd>,
}

/// Cloneable producer handle for waking [`RuntimeWait`].
///
/// Notifications carry no payload. Producers must publish shared state before
/// calling `notify`; the consumer re-reads that authoritative state after wake.
#[derive(Clone, Debug)]
pub(crate) struct RuntimeNotifier {
    notification_fd: Arc<OwnedFd>,
}

impl RuntimeWait {
    /// Create a waiter borrowing `input_fd` for the lifetime of the waiter.
    ///
    /// The caller retains ownership and must keep the descriptor open. Closing
    /// it is reported as `InputReadiness::invalid` on a later wait.
    pub(crate) fn new(input_fd: RawFd) -> io::Result<(Self, RuntimeNotifier)> {
        let notification_fd = Arc::new(create_eventfd()?);
        validate_fd(input_fd)?;

        let notifier = RuntimeNotifier {
            notification_fd: Arc::clone(&notification_fd),
        };
        Ok((
            Self {
                input_fd,
                notification_fd,
            },
            notifier,
        ))
    }

    /// Block until input, notification, or the optional monotonic deadline.
    ///
    /// `None` waits indefinitely. Interruptions retry after recomputing the
    /// remaining timeout; an interrupted wait is not itself a shutdown event.
    pub(crate) fn wait(&self, deadline: Option<Instant>) -> io::Result<RuntimeReady> {
        self.wait_with_poll(deadline, None, system_poll)
    }

    /// Give Kindle power readiness priority over input, frames and deadlines.
    pub(crate) fn wait_for_session(
        &self,
        power: BorrowedFd<'_>,
        deadline: Option<Instant>,
    ) -> io::Result<RuntimeReady> {
        self.wait_with_poll(deadline, Some(power), system_poll)
    }

    fn wait_with_poll<P>(
        &self,
        deadline: Option<Instant>,
        power: Option<BorrowedFd<'_>>,
        mut poll: P,
    ) -> io::Result<RuntimeReady>
    where
        P: FnMut(&mut [libc::pollfd; 3], libc::c_int) -> io::Result<libc::c_int>,
    {
        loop {
            let mut descriptors = [
                libc::pollfd {
                    fd: self.input_fd,
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: self.notification_fd.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                },
                libc::pollfd {
                    fd: power.map_or(-1, |fd| fd.as_raw_fd()),
                    events: libc::POLLIN,
                    revents: 0,
                },
            ];

            let timeout = poll_timeout(deadline, Instant::now());
            let ready_count = match poll(&mut descriptors, timeout) {
                Ok(ready_count) => ready_count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };

            if ready_count == 0 {
                if deadline.is_some_and(|deadline| Instant::now() >= deadline) {
                    return Ok(RuntimeReady {
                        deadline_elapsed: true,
                        ..RuntimeReady::default()
                    });
                }

                // A clamped very-long timeout or an unexpectedly early timeout
                // is not a deadline event. Recompute rather than busy-dispatch.
                continue;
            }

            let power = InputReadiness::from_revents(descriptors[2].revents);
            if power.any() {
                return Ok(RuntimeReady {
                    power: Some(power),
                    ..RuntimeReady::default()
                });
            }

            let input = InputReadiness::from_revents(descriptors[0].revents);
            let notified = self.take_notification(descriptors[1].revents)?;

            let deadline_elapsed = deadline.is_some_and(|deadline| Instant::now() >= deadline);
            if input.any() || notified || deadline_elapsed {
                return Ok(RuntimeReady {
                    input,
                    notified,
                    deadline_elapsed,
                    power: None,
                });
            }
        }
    }
    fn take_notification(&self, revents: libc::c_short) -> io::Result<bool> {
        check_notification_errors(revents)?;
        let notified = revents & libc::POLLIN != 0;
        if notified {
            consume_notification(self.notification_fd.as_raw_fd())?;
        }
        Ok(notified)
    }
}

impl RuntimeNotifier {
    /// Wake the waiter without blocking or allocating on the success path.
    ///
    /// A saturated eventfd already represents pending work, so `EAGAIN` is a
    /// successful coalesced notification rather than an error or retry loop.
    pub(crate) fn notify(&self) -> io::Result<()> {
        let value = 1_u64;
        loop {
            // SAFETY: eventfd requires one aligned native-endian u64. The
            // descriptor remains open through the shared `OwnedFd`.
            let written = unsafe {
                libc::write(
                    self.notification_fd.as_raw_fd(),
                    (&value as *const u64).cast::<libc::c_void>(),
                    EVENTFD_VALUE_SIZE,
                )
            };
            if written == EVENTFD_VALUE_SIZE as libc::ssize_t {
                return Ok(());
            }
            if written == -1 {
                let error = io::Error::last_os_error();
                match error.kind() {
                    io::ErrorKind::Interrupted => continue,
                    io::ErrorKind::WouldBlock => return Ok(()),
                    _ => return Err(error),
                }
            }
            return Err(io::Error::new(
                io::ErrorKind::WriteZero,
                format!("short eventfd notification write: {written} bytes"),
            ));
        }
    }

    /// Borrow the notification descriptor for a future signal-safe writer.
    ///
    /// The raw descriptor is valid while any waiter or notifier clone remains
    /// alive. The caller must not close it.
    pub(crate) fn raw_fd(&self) -> RawFd {
        self.notification_fd.as_raw_fd()
    }
}

fn create_eventfd() -> io::Result<OwnedFd> {
    // SAFETY: no pointers are involved. Flags request nonblocking, close-on-exec
    // ownership from the moment the returned descriptor is wrapped below.
    let raw_fd = unsafe { libc::eventfd(0, libc::EFD_NONBLOCK | libc::EFD_CLOEXEC) };
    if raw_fd == -1 {
        return Err(io::Error::last_os_error());
    }

    // SAFETY: a successful `eventfd` returns a new owned descriptor exactly
    // once; `OwnedFd` closes it on every later initialization failure.
    Ok(unsafe { OwnedFd::from_raw_fd(raw_fd) })
}

fn validate_fd(fd: RawFd) -> io::Result<()> {
    if fd < 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "runtime input descriptor must be nonnegative",
        ));
    }

    loop {
        // SAFETY: `F_GETFD` reads descriptor flags and takes no third argument.
        let result = unsafe { libc::fcntl(fd, libc::F_GETFD) };
        if result >= 0 {
            return Ok(());
        }
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::Interrupted {
            return Err(error);
        }
    }
}

fn system_poll(
    descriptors: &mut [libc::pollfd; 3],
    timeout: libc::c_int,
) -> io::Result<libc::c_int> {
    // SAFETY: both pollfd entries remain live and writable for this call.
    let result = unsafe {
        libc::poll(
            descriptors.as_mut_ptr(),
            descriptors.len() as libc::nfds_t,
            timeout,
        )
    };
    if result == -1 {
        Err(io::Error::last_os_error())
    } else {
        Ok(result)
    }
}

fn poll_timeout(deadline: Option<Instant>, now: Instant) -> libc::c_int {
    let Some(deadline) = deadline else {
        return -1;
    };
    if deadline <= now {
        return 0;
    }
    duration_to_poll_timeout(deadline.duration_since(now))
}

fn duration_to_poll_timeout(remaining: Duration) -> libc::c_int {
    let nanos = remaining.as_nanos();
    let millis = nanos / NANOS_PER_MILLI + u128::from(nanos % NANOS_PER_MILLI != 0);
    millis.min(libc::c_int::MAX as u128) as libc::c_int
}

fn check_notification_errors(revents: libc::c_short) -> io::Result<()> {
    if revents & libc::POLLNVAL != 0 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "runtime notification descriptor became invalid",
        ));
    }
    if revents & libc::POLLHUP != 0 {
        return Err(io::Error::new(
            io::ErrorKind::BrokenPipe,
            "runtime notification descriptor hung up",
        ));
    }
    if revents & libc::POLLERR != 0 {
        return Err(io::Error::other(
            "runtime notification descriptor reported an error",
        ));
    }
    Ok(())
}

fn consume_notification(fd: RawFd) -> io::Result<()> {
    let mut value = 0_u64;
    loop {
        // SAFETY: eventfd returns one native-endian u64 into this live buffer.
        let read = unsafe {
            libc::read(
                fd,
                (&mut value as *mut u64).cast::<libc::c_void>(),
                EVENTFD_VALUE_SIZE,
            )
        };
        if read == EVENTFD_VALUE_SIZE as libc::ssize_t {
            return Ok(());
        }
        if read == -1 {
            let error = io::Error::last_os_error();
            return match error.kind() {
                io::ErrorKind::Interrupted => continue,
                // A notification racing just after this read remains readable
                // for the next wait; a spurious readiness is harmless.
                io::ErrorKind::WouldBlock => Ok(()),
                _ => Err(error),
            };
        }
        if read == 0 {
            return Err(io::Error::new(
                io::ErrorKind::UnexpectedEof,
                "runtime notification descriptor reached EOF",
            ));
        }
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!("short eventfd notification read: {read} bytes"),
        ));
    }
}

#[cfg(test)]
mod tests;
