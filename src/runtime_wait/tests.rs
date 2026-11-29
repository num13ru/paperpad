use super::*;
use std::os::fd::{AsFd, AsRawFd};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::thread;

fn pipe_pair() -> (OwnedFd, OwnedFd) {
    let mut fds = [-1; 2];
    // SAFETY: `fds` provides two writable descriptor slots.
    let result = unsafe { libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC | libc::O_NONBLOCK) };
    assert_eq!(result, 0, "pipe2 failed: {}", io::Error::last_os_error());
    // SAFETY: successful pipe2 returned two distinct owned descriptors.
    unsafe { (OwnedFd::from_raw_fd(fds[0]), OwnedFd::from_raw_fd(fds[1])) }
}

fn write_byte(fd: RawFd) {
    let value = [1_u8];
    // SAFETY: the one-byte buffer is live and the test owns `fd`.
    let written = unsafe { libc::write(fd, value.as_ptr().cast(), value.len()) };
    assert_eq!(
        written,
        1,
        "pipe write failed: {}",
        io::Error::last_os_error()
    );
}

fn read_byte(fd: RawFd) {
    let mut value = [0_u8];
    // SAFETY: the one-byte buffer is live and the test owns `fd`.
    let read = unsafe { libc::read(fd, value.as_mut_ptr().cast(), value.len()) };
    assert_eq!(read, 1, "pipe read failed: {}", io::Error::last_os_error());
}

fn write_eventfd_value(fd: RawFd, value: u64) {
    // SAFETY: eventfd accepts one aligned native-endian u64 and the test
    // keeps the shared descriptor alive.
    let written = unsafe {
        libc::write(
            fd,
            (&value as *const u64).cast::<libc::c_void>(),
            EVENTFD_VALUE_SIZE,
        )
    };
    assert_eq!(
        written,
        EVENTFD_VALUE_SIZE as libc::ssize_t,
        "eventfd write failed: {}",
        io::Error::last_os_error()
    );
}

#[test]
fn idle_wait_blocks_until_notified() {
    let (input, _input_writer) = pipe_pair();
    let (waiter, notifier) = RuntimeWait::new(input.as_raw_fd()).expect("create waiter");
    let (result_tx, result_rx) = mpsc::channel();
    let worker = thread::spawn(move || result_tx.send(waiter.wait(None)).unwrap());

    assert!(
        matches!(
            result_rx.recv_timeout(Duration::from_millis(30)),
            Err(RecvTimeoutError::Timeout)
        ),
        "idle waiter returned without a source"
    );
    notifier.notify().expect("notify waiter");
    let ready = result_rx
        .recv_timeout(Duration::from_secs(1))
        .expect("waiter did not wake")
        .expect("wait failed");
    assert!(ready.notified);
    assert_eq!(ready.input, InputReadiness::default());
    assert!(!ready.deadline_elapsed);
    worker.join().expect("wait worker panicked");
}

#[test]
fn multiple_notifications_coalesce() {
    let (input, _input_writer) = pipe_pair();
    let (waiter, notifier) = RuntimeWait::new(input.as_raw_fd()).expect("create waiter");
    notifier.notify().expect("first notification");
    notifier.notify().expect("second notification");
    notifier.notify().expect("third notification");

    let ready = waiter
        .wait(Some(Instant::now() + Duration::from_secs(1)))
        .expect("wait for notifications");
    assert!(ready.notified);

    let after_drain = waiter
        .wait(Some(Instant::now() + Duration::from_millis(10)))
        .expect("wait after notification drain");
    assert!(!after_drain.notified);
    assert!(after_drain.deadline_elapsed);
}

#[test]
fn deadline_fires_without_readiness() {
    let (input, _input_writer) = pipe_pair();
    let (waiter, _notifier) = RuntimeWait::new(input.as_raw_fd()).expect("create waiter");
    let started = Instant::now();
    let ready = waiter
        .wait(Some(started + Duration::from_millis(10)))
        .expect("deadline wait");

    assert!(ready.deadline_elapsed);
    assert!(!ready.notified);
    assert_eq!(ready.input, InputReadiness::default());
    assert!(started.elapsed() >= Duration::from_millis(10));
}

#[test]
fn input_and_notification_are_reported_together() {
    let (input, input_writer) = pipe_pair();
    let (waiter, notifier) = RuntimeWait::new(input.as_raw_fd()).expect("create waiter");
    write_byte(input_writer.as_raw_fd());
    notifier.notify().expect("notify waiter");

    let ready = waiter
        .wait(Some(Instant::now() + Duration::from_secs(1)))
        .expect("wait for simultaneous readiness");
    assert!(ready.input.readable);
    assert!(!ready.input.error);
    assert!(ready.notified);
    assert!(!ready.deadline_elapsed);
}

#[test]
fn power_readiness_takes_priority_over_other_work() {
    let (input, input_writer) = pipe_pair();
    let (power, power_writer) = pipe_pair();
    let (waiter, notifier) = RuntimeWait::new(input.as_raw_fd()).expect("create waiter");
    write_byte(input_writer.as_raw_fd());
    write_byte(power_writer.as_raw_fd());
    notifier.notify().expect("notify waiter");

    let ready = waiter
        .wait_for_session(power.as_fd(), Some(Instant::now()))
        .expect("check simultaneous readiness");
    assert_eq!(
        ready,
        RuntimeReady {
            power: Some(InputReadiness {
                readable: true,
                ..InputReadiness::default()
            }),
            ..RuntimeReady::default()
        }
    );
}

#[test]
fn a_lost_power_listener_wakes_the_session() {
    let (input, _input_writer) = pipe_pair();
    let (power, power_writer) = pipe_pair();
    let (waiter, _notifier) = RuntimeWait::new(input.as_raw_fd()).expect("create waiter");
    drop(power_writer);

    let ready = waiter
        .wait_for_session(power.as_fd(), Some(Instant::now()))
        .expect("check power listener hangup");
    assert!(ready.power.expect("power readiness").hung_up);
}

#[test]
fn input_remains_ready_until_source_is_drained() {
    let (input, input_writer) = pipe_pair();
    let (waiter, _notifier) = RuntimeWait::new(input.as_raw_fd()).expect("create waiter");
    write_byte(input_writer.as_raw_fd());
    write_byte(input_writer.as_raw_fd());

    let first = waiter
        .wait(Some(Instant::now() + Duration::from_secs(1)))
        .expect("wait for first input readiness");
    assert!(first.input.readable);
    read_byte(input.as_raw_fd());

    let second = waiter
        .wait(Some(Instant::now() + Duration::from_secs(1)))
        .expect("wait for remaining input readiness");
    assert!(second.input.readable);
}

#[test]
fn simultaneous_input_error_flags_are_preserved() {
    let (input, _input_writer) = pipe_pair();
    let (waiter, _notifier) = RuntimeWait::new(input.as_raw_fd()).expect("create waiter");

    let ready = waiter
        .wait_with_poll(
            Some(Instant::now() + Duration::from_secs(1)),
            None,
            |descriptors, _timeout| {
                descriptors[0].revents = libc::POLLIN | libc::POLLERR | libc::POLLHUP;
                Ok(1)
            },
        )
        .expect("report injected input readiness");

    assert!(ready.input.readable);
    assert!(ready.input.error);
    assert!(ready.input.hung_up);
    assert!(!ready.input.invalid);
}

#[test]
fn notification_descriptor_error_is_fatal() {
    let (input, _input_writer) = pipe_pair();
    let (waiter, _notifier) = RuntimeWait::new(input.as_raw_fd()).expect("create waiter");

    let error = waiter
        .wait_with_poll(
            Some(Instant::now() + Duration::from_secs(1)),
            None,
            |descriptors, _timeout| {
                descriptors[1].revents = libc::POLLERR;
                Ok(1)
            },
        )
        .expect_err("notification error must fail the wait");

    assert_eq!(error.kind(), io::ErrorKind::Other);
}

#[test]
fn saturated_notification_coalesces_without_retrying() {
    let (input, _input_writer) = pipe_pair();
    let (waiter, notifier) = RuntimeWait::new(input.as_raw_fd()).expect("create waiter");
    write_eventfd_value(notifier.raw_fd(), u64::MAX - 1);

    notifier
        .notify()
        .expect("saturated eventfd means a wake is already pending");
    let ready = waiter
        .wait(Some(Instant::now() + Duration::from_secs(1)))
        .expect("consume saturated notification");
    assert!(ready.notified);
}

#[test]
fn input_hangup_is_observable() {
    let (input, input_writer) = pipe_pair();
    let (waiter, _notifier) = RuntimeWait::new(input.as_raw_fd()).expect("create waiter");
    drop(input_writer);

    let ready = waiter
        .wait(Some(Instant::now() + Duration::from_secs(1)))
        .expect("wait for hangup");
    assert!(ready.input.hung_up);
}

#[test]
fn closed_input_descriptor_is_observable() {
    let (input, _input_writer) = pipe_pair();
    let (waiter, _notifier) = RuntimeWait::new(input.as_raw_fd()).expect("create waiter");
    drop(input);

    let ready = waiter
        .wait(Some(Instant::now() + Duration::from_secs(1)))
        .expect("wait for invalid descriptor");
    assert!(ready.input.invalid);
}

#[test]
fn interrupted_poll_retries_and_recomputes() {
    let (input, input_writer) = pipe_pair();
    let (waiter, _notifier) = RuntimeWait::new(input.as_raw_fd()).expect("create waiter");
    let mut calls = 0;

    let ready = waiter
        .wait_with_poll(
            Some(Instant::now() + Duration::from_secs(1)),
            None,
            |descriptors, timeout| {
                calls += 1;
                if calls == 1 {
                    return Err(io::Error::from(io::ErrorKind::Interrupted));
                }
                write_byte(input_writer.as_raw_fd());
                system_poll(descriptors, timeout)
            },
        )
        .expect("wait after interruption");

    assert_eq!(calls, 2);
    assert!(ready.input.readable);
}

#[test]
fn sub_millisecond_deadlines_round_up_and_large_timeouts_clamp() {
    assert_eq!(duration_to_poll_timeout(Duration::from_nanos(1)), 1);
    assert_eq!(duration_to_poll_timeout(Duration::from_millis(1)), 1);
    assert_eq!(duration_to_poll_timeout(Duration::from_micros(1_001)), 2);
    assert_eq!(
        duration_to_poll_timeout(Duration::from_secs(u64::MAX)),
        libc::c_int::MAX
    );
}

#[test]
fn shared_descriptor_lifetime_is_independent() {
    let (input, _input_writer) = pipe_pair();
    let (waiter, notifier) = RuntimeWait::new(input.as_raw_fd()).expect("create waiter");
    let notifier_clone = notifier.clone();
    let raw_fd = notifier.raw_fd();
    assert!(raw_fd >= 0);

    drop(waiter);
    drop(notifier);
    notifier_clone
        .notify()
        .expect("notifier should keep eventfd alive");
    drop(notifier_clone);

    let (waiter, notifier) = RuntimeWait::new(input.as_raw_fd()).expect("recreate waiter");
    drop(notifier);
    let ready = waiter
        .wait(Some(Instant::now() + Duration::from_millis(1)))
        .expect("waiter should keep eventfd alive");
    assert!(ready.deadline_elapsed);
}

#[test]
fn invalid_input_is_rejected_after_eventfd_creation() {
    let error = RuntimeWait::new(-1).expect_err("negative descriptor must fail");
    assert_eq!(error.kind(), io::ErrorKind::InvalidInput);
}
