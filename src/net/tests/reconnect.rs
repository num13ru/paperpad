use super::*;

#[cfg(target_os = "linux")]
#[test]
fn reader_disconnect_and_reconnect_each_wake_runtime() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let addr = listener.local_addr().expect("listener address");
    let (_input, _input_guard, waiter, runtime_wake) = runtime_wake_pair();
    let stream = connect_stream(addr).expect("connect initial stream");
    let mut paperspoon = Paperspoon::from_stream(
        addr,
        stream,
        FrameMailbox::with_runtime_wake(runtime_wake),
        TEST_VIEWPORT,
        V2PixelFormats::MONO1,
    )
    .expect("start notified transport");
    let mut first_peer = accept_before(&listener, Duration::from_secs(2));
    read_expected_hello(&mut first_peer, TEST_VIEWPORT);

    drop(listener);
    drop(first_peer);
    wait_for_runtime_notification(&waiter);
    assert!(!paperspoon.is_connected());

    let replacement_listener =
        std::net::TcpListener::bind(addr).expect("rebind listener for reconnect");
    let mut replacement_peer = accept_before(&replacement_listener, Duration::from_secs(5));
    read_expected_hello(&mut replacement_peer, TEST_VIEWPORT);
    wait_for_runtime_notification(&waiter);
    assert!(paperspoon.is_connected());
}

#[cfg(target_os = "linux")]
#[test]
fn writer_failure_wakes_runtime_and_disconnects_current_token() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let addr = listener.local_addr().expect("listener address");
    let stream = connect_stream(addr).expect("connect stream");
    let _peer = accept_before(&listener, Duration::from_secs(2));
    let connection = Arc::new(Mutex::new(ConnectionState::connected(stream, false)));
    let (connection_token, shutdown_stream) = {
        let guard = connection.lock().expect("connection lock");
        (
            guard.current_session().expect("current token").0,
            guard
                .clone_stream()
                .expect("clone stream for shutdown")
                .into_stream(),
        )
    };
    shutdown_stream
        .shutdown(Shutdown::Both)
        .expect("shut down current socket");
    let (_input, _input_guard, waiter, runtime_wake) = runtime_wake_pair();
    let outbound = QueuedOutbound {
        connection: connection_token,
        bytes: vec![1],
        description: "injected writer failure",
        trace: None,
    };

    write_outbound(&connection, &outbound, &runtime_wake)
        .expect_err("write on shut-down socket must fail");
    wait_for_runtime_notification(&waiter);
    assert!(!connection.lock().expect("connection lock").is_connected());
}

#[test]
fn legacy_inbound_line_reconnects_without_peer_eof() {
    use std::io::Write;
    use std::net::TcpListener;

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let addr = listener.local_addr().expect("addr");
    let mut paperspoon = Paperspoon::connect_to(addr, TEST_VIEWPORT).expect("connect");
    let mut first_peer = accept_before(&listener, Duration::from_secs(2));

    first_peer
        .write_all(b"legacy line protocol\n")
        .expect("write legacy line");

    // Keep the original peer open: a second accept proves the reader
    // rejected the frame and woke the reconnector instead of seeing EOF.
    let mut replacement_peer = accept_before(&listener, Duration::from_secs(5));
    read_expected_hello(&mut replacement_peer, TEST_VIEWPORT);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        match paperspoon.send_pointer(V2PointerPhase::Down, 7, 8) {
            Ok(()) => break,
            Err(error) if error.to_string().contains("PaperSpoon not connected") => {}
            Err(error) => panic!("unexpected pointer error after reconnect: {error:#}"),
        }
        assert!(
            std::time::Instant::now() < deadline,
            "legacy-line reconnect was not promoted"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    read_expected_pointer(
        &mut replacement_peer,
        V2Pointer::new(V2PointerPhase::Down, 7, 8),
    );
}

#[test]
fn auto_reconnects_when_paperspoon_returns() {
    use std::io::Read;
    use std::net::TcpListener;
    use std::time::Duration;

    // Start a listener (PaperSpoon), connect, then stop it to force EOF.
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let addr = listener.local_addr().expect("addr");
    let pixel_formats = V2PixelFormats::MONO1.with(V2PixelFormat::Gray8);
    let mut paperspoon =
        Paperspoon::connect_to_with_pixel_formats(addr, TEST_VIEWPORT, pixel_formats)
            .expect("connect");
    let mut first = accept_before(&listener, Duration::from_secs(2));
    read_expected_hello_with_formats(&mut first, TEST_VIEWPORT, pixel_formats);
    drop(first);
    drop(listener); // Force EOF: the reconnector must notice.

    let disconnect_deadline = std::time::Instant::now() + Duration::from_secs(2);
    while paperspoon.is_connected() {
        assert!(
            std::time::Instant::now() < disconnect_deadline,
            "transport did not publish disconnected state"
        );
        std::thread::sleep(Duration::from_millis(10));
    }

    // A new PaperSpoon appears; the reconnector should restore the stream
    // without any outbound pointer call from us. The reconnector loops forever
    // retrying `addr` (now free), so rebinding the SAME port and
    // accepting proves the auto-restore.
    let listener3 = TcpListener::bind(addr).expect("rebind same port");
    let mut reconnected_peer = accept_before(&listener3, Duration::from_secs(5));
    read_expected_hello_with_formats(&mut reconnected_peer, TEST_VIEWPORT, pixel_formats);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    loop {
        match paperspoon.send_pointer(V2PointerPhase::Up, 9, 10) {
            Ok(()) => break,
            Err(error) if error.to_string().contains("PaperSpoon not connected") => {}
            Err(error) => panic!("unexpected pointer error after reconnect: {error:#}"),
        }
        assert!(
            std::time::Instant::now() < deadline,
            "reconnected transport was not promoted"
        );
        std::thread::sleep(Duration::from_millis(10));
    }
    read_expected_pointer(
        &mut reconnected_peer,
        V2Pointer::new(V2PointerPhase::Up, 9, 10),
    );

    // Drop must stop and join the reader even while its peer remains idle.
    assert_transport_write_timeout_is_bounded(&paperspoon);
    reconnected_peer
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set peer deadline");
    drop(paperspoon);
    let mut byte = [0];
    assert_eq!(reconnected_peer.read(&mut byte).expect("read EOF"), 0);
}

#[test]
fn default_transport_retries_legacy_and_upgrades_after_reconnect() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let formats = V2PixelFormats::MONO1;
    let mut paperspoon = Paperspoon::start_with_transport(
        move || connect_stream(addr).map(|stream| (addr, stream)),
        None,
        TEST_VIEWPORT,
        formats,
        RuntimeWake::default(),
        v3::ClientMode::default(),
    );
    let accept = || {
        let peer = accept_before(&listener, Duration::from_secs(3));
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        peer
    };
    let read_v3_hello = |peer: &mut TcpStream| {
        let mut message = [0; v3::HEADER_LEN + 8];
        peer.read_exact(&mut message).unwrap();
        let header = v3::Header::decode(message[..v3::HEADER_LEN].try_into().unwrap()).unwrap();
        assert_eq!(header.kind, v3::Kind::Hello);
        assert_eq!(
            v3::Hello::decode(&message[v3::HEADER_LEN..])
                .unwrap()
                .encodings,
            v3::Encodings::RAW_ZSTD
        );
    };
    let send_pointer = |paperspoon: &mut Paperspoon| {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if paperspoon.send_pointer(V2PointerPhase::Down, 7, 8).is_ok() {
                break;
            }
            assert!(Instant::now() < deadline, "session did not accept input");
            std::thread::sleep(Duration::from_millis(5));
        }
    };

    let mut probe = accept();
    read_v3_hello(&mut probe);
    drop(probe);
    let mut legacy = accept();
    read_expected_hello(&mut legacy, TEST_VIEWPORT);
    send_pointer(&mut paperspoon);
    let pointer = V2Pointer::new(V2PointerPhase::Down, 7, 8);
    read_expected_pointer(&mut legacy, pointer);
    drop(legacy);

    let mut upgraded = accept();
    read_v3_hello(&mut upgraded);
    upgraded
        .write_all(&v3::encode_ack(v3::Encodings::RAW_ZSTD))
        .unwrap();
    send_pointer(&mut paperspoon);
    let mut control = [0; v3::HEADER_LEN + paper_protocol::V2_POINTER_PAYLOAD_LEN];
    upgraded.read_exact(&mut control).unwrap();
    assert_eq!(
        v3::decode_control(&mut control).unwrap(),
        V2Payload::Pointer(pointer)
    );
}

#[test]
fn v3_reconnects_after_a_partial_frame_and_renegotiates_raw() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let formats = V2PixelFormats::GRAY8;
    let dimensions = (64, 64);
    let mut paperspoon = Paperspoon::start_with_transport(
        move || connect_stream(addr).map(|stream| (addr, stream)),
        None,
        dimensions,
        formats,
        RuntimeWake::default(),
        v3::ClientMode::Auto,
    );
    let accept = |encodings| {
        let mut peer = accept_before(&listener, Duration::from_secs(3));
        peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        let mut hello = [0; v3::HEADER_LEN + 8];
        peer.read_exact(&mut hello).unwrap();
        let header = v3::Header::decode(hello[..v3::HEADER_LEN].try_into().unwrap()).unwrap();
        assert_eq!(header.kind, v3::Kind::Hello);
        let hello = v3::Hello::decode(&hello[v3::HEADER_LEN..]).unwrap();
        assert_eq!(
            (hello.width, hello.height, hello.formats),
            (64, 64, formats)
        );
        assert_eq!(hello.encodings, v3::Encodings::RAW_ZSTD);
        peer.write_all(&v3::encode_ack(encodings)).unwrap();
        peer
    };
    let take_frame = |paperspoon: &mut Paperspoon| {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            if let Some(frame) = paperspoon.poll_frame() {
                return frame;
            }
            assert!(Instant::now() < deadline, "frame did not arrive");
            std::thread::sleep(Duration::from_millis(5));
        }
    };
    let frame = paper_protocol::Gray8Frame::new(64, 64, vec![98; 4096]).unwrap();
    let mut encoder = paper_protocol::compression::ZstdEncoder::new(1).unwrap();
    let mut message = Vec::new();
    let mut first = accept(v3::Encodings::RAW_ZSTD);
    assert!(v3::compressed_frame(1, &frame, &mut encoder, &mut Vec::new(), &mut message).unwrap());
    first.write_all(&message).unwrap();
    let valid = take_frame(&mut paperspoon);
    assert_eq!((valid.frame_id(), valid.pixels()), (1, frame.pixels()));

    assert!(v3::compressed_frame(2, &frame, &mut encoder, &mut Vec::new(), &mut message).unwrap());
    first.write_all(&message[..message.len() - 1]).unwrap();
    first.shutdown(Shutdown::Write).unwrap();

    let mut second = accept(v3::Encodings::RAW);
    let replacement = paper_protocol::Gray8Frame::new(64, 64, vec![128; 4096]).unwrap();
    v3::raw_frame(3, &replacement, &mut message).unwrap();
    second.write_all(&message).unwrap();
    let received = take_frame(&mut paperspoon);
    assert_eq!(
        (received.frame_id(), received.pixels()),
        (3, replacement.pixels())
    );
    assert_eq!(valid.pixels(), frame.pixels());
    paperspoon.send_pointer(V2PointerPhase::Down, 7, 8).unwrap();
    let mut control = [0; v3::HEADER_LEN + paper_protocol::V2_POINTER_PAYLOAD_LEN];
    second.read_exact(&mut control).unwrap();
    assert_eq!(
        v3::decode_control(&mut control).unwrap(),
        V2Payload::Pointer(V2Pointer::new(V2PointerPhase::Down, 7, 8))
    );
}
