use super::*;

#[test]
fn startup_retry_wait_is_interruptible_without_polling() {
    let stopping = Arc::new(StopSignal::default());
    let barrier = Arc::new(std::sync::Barrier::new(2));
    let (result_tx, result_rx) = mpsc::channel();
    let worker_stopping = Arc::clone(&stopping);
    let worker_barrier = Arc::clone(&barrier);
    let worker = std::thread::spawn(move || {
        worker_barrier.wait();
        result_tx
            .send(worker_stopping.wait_retry(Duration::from_secs(10)))
            .expect("send retry result");
    });

    barrier.wait();
    stopping.request();
    assert!(
        !result_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("startup retry did not wake")
    );
    worker.join().expect("startup retry worker panicked");
}

#[test]
fn startup_retry_wait_reaches_real_deadline() {
    let stopping = StopSignal::default();
    let started = Instant::now();
    assert!(stopping.wait_retry(Duration::from_millis(10)));
    assert!(started.elapsed() >= Duration::from_millis(10));
}

#[cfg(target_os = "linux")]
#[test]
fn terminal_startup_failure_wakes_before_main_thread_promotion() {
    let (_input, _input_guard, waiter, runtime_wake) = runtime_wake_pair();
    let mut paperspoon = Paperspoon::start_with_pixel_formats(
        || Err(anyhow::anyhow!("injected terminal startup failure")),
        None,
        TEST_VIEWPORT,
        V2PixelFormats::MONO1,
        runtime_wake,
    );

    wait_for_runtime_notification(&waiter);
    assert!(paperspoon.startup_rx.is_some());
    paperspoon.promote_startup();
    assert!(paperspoon.startup_rx.is_none());
    assert!(!paperspoon.is_connected());
}

#[cfg(target_os = "linux")]
#[test]
fn startup_success_wakes_before_connection_state_is_promoted() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let addr = listener.local_addr().expect("listener address");
    let (_input, _input_guard, waiter, runtime_wake) = runtime_wake_pair();
    let mut paperspoon = Paperspoon::start_with_pixel_formats(
        move || connect_stream(addr).map(|stream| (addr, stream)),
        None,
        TEST_VIEWPORT,
        V2PixelFormats::MONO1,
        runtime_wake,
    );

    wait_for_runtime_notification(&waiter);
    assert!(paperspoon.startup_rx.is_some());
    let mut peer = accept_before(&listener, Duration::from_secs(2));
    assert!(paperspoon.is_connected());
    read_expected_hello(&mut peer, TEST_VIEWPORT);
}

#[test]
fn background_start_rejects_pointer_and_drop_is_nonblocking() {
    let (started_tx, started_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();
    let (finished_tx, finished_rx) = mpsc::channel();
    let mut paperspoon = Paperspoon::start_with(
        move || {
            started_tx.send(()).expect("announce resolver start");
            let _ = release_rx.recv();
            finished_tx.send(()).expect("announce resolver finish");
            Err(anyhow::anyhow!("injected delayed startup"))
        },
        None,
        TEST_VIEWPORT,
    );
    started_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("startup worker did not run");

    assert!(
        paperspoon
            .send_pointer(V2PointerPhase::Down, 1, 2)
            .expect_err("pending startup must not accept pointer input")
            .to_string()
            .contains("PaperSpoon not connected")
    );

    let (dropped_tx, dropped_rx) = mpsc::channel();
    let dropper = std::thread::spawn(move || {
        drop(paperspoon);
        dropped_tx.send(()).expect("announce drop");
    });
    dropped_rx
        .recv_timeout(Duration::from_millis(500))
        .expect("drop waited for unresolved startup");

    release_tx.send(()).expect("release startup worker");
    finished_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("startup worker did not finish");
    dropper.join().expect("dropper join");
}

#[test]
fn background_start_drop_cancels_scheduled_retry() {
    let (attempt_tx, attempt_rx) = mpsc::channel();
    let paperspoon = Paperspoon::start_with(
        move || {
            attempt_tx.send(()).expect("announce startup attempt");
            Err(anyhow::anyhow!("injected retryable failure"))
        },
        Some(Duration::from_millis(100)),
        TEST_VIEWPORT,
    );
    attempt_rx
        .recv_timeout(Duration::from_secs(2))
        .expect("first startup attempt did not run");
    let update = paperspoon
        .startup_rx
        .as_ref()
        .expect("startup receiver")
        .recv_timeout(Duration::from_secs(2))
        .expect("first failure update");
    assert!(matches!(update, StartupUpdate::Failed { .. }));

    drop(paperspoon);
    assert!(
        attempt_rx.recv_timeout(Duration::from_millis(250)).is_err(),
        "startup retried after drop"
    );
}

#[test]
fn background_start_promotes_connected_transport() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let addr = listener.local_addr().expect("addr");
    let mut paperspoon = Paperspoon::start_with(
        move || connect_stream(addr).map(|stream| (addr, stream)),
        None,
        TEST_VIEWPORT,
    );
    let mut peer = accept_before(&listener, Duration::from_secs(2));
    peer.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set peer timeout");
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        match paperspoon.send_pointer(V2PointerPhase::Down, 123, 456) {
            Ok(()) => break,
            Err(error) if error.to_string().contains("PaperSpoon not connected") => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "startup result was not promoted"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("unexpected pointer error: {error:#}"),
        }
    }
    read_expected_hello(&mut peer, TEST_VIEWPORT);
    read_expected_pointer(&mut peer, V2Pointer::new(V2PointerPhase::Down, 123, 456));
}

#[test]
fn background_start_retries_then_promotes_connection() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let addr = listener.local_addr().expect("addr");
    let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let worker_attempts = Arc::clone(&attempts);
    let mut paperspoon = Paperspoon::start_with(
        move || {
            if worker_attempts.fetch_add(1, Ordering::AcqRel) == 0 {
                return Err(anyhow::anyhow!("injected first-attempt failure"));
            }
            connect_stream(addr).map(|stream| (addr, stream))
        },
        Some(Duration::from_millis(20)),
        TEST_VIEWPORT,
    );

    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while attempts.load(Ordering::Acquire) < 2 {
        paperspoon.promote_startup();
        assert!(
            std::time::Instant::now() < deadline,
            "startup was not retried"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    let mut peer = accept_before(&listener, Duration::from_secs(2));
    peer.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set peer timeout");
    loop {
        match paperspoon.send_pointer(V2PointerPhase::Up, 321, 654) {
            Ok(()) => break,
            Err(error) if error.to_string().contains("PaperSpoon not connected") => {
                assert!(
                    std::time::Instant::now() < deadline,
                    "retried startup result was not promoted"
                );
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("unexpected pointer error: {error:#}"),
        }
    }
    read_expected_hello(&mut peer, TEST_VIEWPORT);
    read_expected_pointer(&mut peer, V2Pointer::new(V2PointerPhase::Up, 321, 654));
    assert_eq!(attempts.load(Ordering::Acquire), 2);
}

#[test]
fn background_start_failure_remains_disconnected() {
    let mut paperspoon = Paperspoon::start_with(
        || Err(anyhow::anyhow!("injected startup failure")),
        None,
        TEST_VIEWPORT,
    );
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while paperspoon.startup_rx.is_some() {
        paperspoon.promote_startup();
        assert!(
            std::time::Instant::now() < deadline,
            "startup failure was not collected"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    assert!(
        paperspoon
            .send_pointer(V2PointerPhase::Down, 1, 2)
            .expect_err("failed startup must remain disconnected")
            .to_string()
            .contains("PaperSpoon not connected")
    );
}

#[test]
fn explicit_host_resolves_directly() {
    let addr = paperspoon_addr(Some("127.0.0.1"), 6000).expect("explicit host must resolve");
    assert_eq!(addr, SocketAddr::from(([127, 0, 0, 1], 6000)));
}

#[test]
fn connected_transport_has_bounded_write_timeout() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let paperspoon = Paperspoon::connect_to(listener.local_addr().expect("addr"), TEST_VIEWPORT)
        .expect("connect");
    let _peer = accept_before(&listener, Duration::from_secs(2));
    assert_transport_write_timeout_is_bounded(&paperspoon);
}
