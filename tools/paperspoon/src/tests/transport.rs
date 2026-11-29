use super::*;

#[test]
fn queued_diagnostic_does_not_send_to_a_replacement_connection() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let current = CurrentConnection::default();
    let viewport = (128, 128);
    let (first, _peer) =
        install_hello_connection(&listener, &current, V2PixelFormats::MONO1, viewport);
    let (second, mut peer) =
        install_hello_connection(&listener, &current, V2PixelFormats::MONO1, viewport);
    peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
    let sender = FrameSender::new(current);
    let frame = diagnostic(DiagnosticPattern::White, 128, 128);

    assert!(
        sender
            .send_diagnostic_to(frame, Some(&first.at_viewport(viewport)))
            .is_err()
    );
    let sent = sender
        .send_diagnostic_to(frame, Some(&second.at_viewport(viewport)))
        .unwrap()
        .unwrap();
    assert_eq!(read_sent_frame(&mut peer, sent).0, 1);
}

#[test]
fn v3_sender_falls_back_to_raw_without_losing_compression_for_next_frame() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let current = CurrentConnection::default();
    let viewport = v3::Viewport {
        width: 64,
        height: 64,
        formats: V2PixelFormats::GRAY8,
    };
    let encodings = v3::Encodings::RAW_ZSTD;
    current
        .install_negotiated(&client, viewport.formats, (64, 64), Some(encodings))
        .unwrap();
    let sender = FrameSender::new(current.clone());
    let target = current.frame_target(PixelFormat::Gray8).unwrap();
    let wrong_size = diagnostic(DiagnosticPattern::Gray(42), 4, 2);
    assert_eq!(
        sender.send_diagnostic(wrong_size).unwrap_err(),
        "PaperPad viewport changed while preparing frame"
    );

    let mut state = 0x5eed_u32;
    let noise = (0..4096)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            state as u8
        })
        .collect();
    let mut decoder = v3::FrameDecoder::default();
    for (pixels, encoding) in [
        (vec![42; 4096], v3::Encoding::Zstd),
        (noise, v3::Encoding::Raw),
        (vec![176; 4096], v3::Encoding::Zstd),
    ] {
        let frame = Arc::new(Gray8Frame::new(64, 64, pixels).unwrap());
        let sent = sender
            .send_now_playing_frame(Arc::clone(&frame), target.clone())
            .unwrap()
            .unwrap()
            .sent;
        let mut header = [0; v3::HEADER_LEN];
        peer.read_exact(&mut header).unwrap();
        let received = decoder
            .read_frame(
                &mut peer,
                v3::Header::decode(header).unwrap(),
                viewport,
                encodings,
            )
            .unwrap();
        assert_eq!(received.id, sent.frame_id);
        assert_eq!(received.encoded_len, sent.encoded_len);
        assert_eq!(received.encoding, encoding);
        assert_eq!(received.frame.pixels(), frame.pixels());
    }
}

#[test]
fn v3_connection_change_during_encoding_discards_the_pending_frame() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let addr = listener.local_addr().unwrap();
    let current = CurrentConnection::default();
    let original = TcpStream::connect(addr).unwrap();
    let (_original_peer, _) = listener.accept().unwrap();
    let replacement = TcpStream::connect(addr).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let dimensions = (64, 64);
    let formats = V2PixelFormats::GRAY8;
    let encodings = v3::Encodings::RAW_ZSTD;
    current
        .install_negotiated(&original, formats, dimensions, Some(encodings))
        .unwrap();
    let sender = FrameSender::new(current.clone());
    let original_target = current.frame_target(PixelFormat::Gray8).unwrap();
    let stale = Arc::new(Gray8Frame::new(64, 64, vec![42; 4096]).unwrap());
    let mut state = sender.state.lock().unwrap();
    let result = sender.send_locked(
        &mut state,
        PixelFormat::Gray8,
        Some(&original_target),
        |id| {
            original.shutdown(Shutdown::Both).unwrap();
            current
                .install_negotiated(&replacement, formats, dimensions, Some(encodings))
                .unwrap();
            encode_v2_frame(id, stale.as_ref()).map_err(|error| error.to_string())
        },
        Some(AuthoritativeFrame::NowPlaying(Arc::clone(&stale))),
    );
    assert_eq!(
        result.unwrap_err(),
        "PaperPad connection changed while preparing frame"
    );
    assert!(state.authoritative.is_none());
    assert_eq!(state.next_frame_id, 1);
    assert!(!state.compression_scratch.is_empty());
    drop(state);

    let fresh = Arc::new(Gray8Frame::new(64, 64, vec![176; 4096]).unwrap());
    let target = current.frame_target(PixelFormat::Gray8).unwrap();
    let sent = sender
        .send_now_playing_frame(Arc::clone(&fresh), target)
        .unwrap()
        .unwrap();
    let mut header = [0; v3::HEADER_LEN];
    peer.read_exact(&mut header).unwrap();
    let received = v3::FrameDecoder::default()
        .read_frame(
            &mut peer,
            v3::Header::decode(header).unwrap(),
            v3::Viewport {
                width: 64,
                height: 64,
                formats,
            },
            encodings,
        )
        .unwrap();
    assert_eq!(received.id, sent.sent.frame_id);
    assert_eq!(received.id, 1);
    assert_eq!(received.encoding, v3::Encoding::Zstd);
    assert_eq!(received.frame.pixels(), fresh.pixels());
}

#[cfg(unix)]
#[test]
fn v3_disconnect_during_a_partial_write_retires_the_connection() {
    use std::os::fd::AsRawFd;

    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (mut peer, _) = listener.accept().unwrap();
    peer.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
    let buffer_size: libc::c_int = 4096;
    for (socket, option) in [(&client, libc::SO_SNDBUF), (&peer, libc::SO_RCVBUF)] {
        // The pointer refers to a socket-option integer for the duration of the call.
        let status = unsafe {
            libc::setsockopt(
                socket.as_raw_fd(),
                libc::SOL_SOCKET,
                option,
                (&raw const buffer_size).cast(),
                size_of_val(&buffer_size) as libc::socklen_t,
            )
        };
        assert_eq!(status, 0, "{}", io::Error::last_os_error());
    }

    const WIDTH: u16 = 2048;
    const HEIGHT: u16 = 1024;
    let pixel_count = usize::from(WIDTH) * usize::from(HEIGHT);
    let current = CurrentConnection::default();
    current
        .install_negotiated(
            &client,
            V2PixelFormats::GRAY8,
            (WIDTH, HEIGHT),
            Some(v3::Encodings::RAW),
        )
        .unwrap();
    let sender = FrameSender::new(current.clone());
    let target = current.frame_target(PixelFormat::Gray8).unwrap();
    let frame = Arc::new(Gray8Frame::new(WIDTH, HEIGHT, vec![42; pixel_count]).unwrap());

    let result = std::thread::scope(|scope| {
        let sending = scope.spawn(|| sender.send_now_playing_frame(frame, target));
        let mut header = [0; v3::HEADER_LEN];
        peer.read_exact(&mut header).unwrap();
        let header = v3::Header::decode(header).unwrap();
        assert_eq!(header.kind, v3::Kind::Frame);
        assert_eq!(header.payload_len, v3::RAW_PREFIX_LEN + pixel_count);
        let mut prefix_and_pixel = [0; v3::RAW_PREFIX_LEN + 1];
        peer.read_exact(&mut prefix_and_pixel).unwrap();
        assert_eq!(prefix_and_pixel[v3::RAW_PREFIX_LEN], 42);
        assert!(
            !sending.is_finished(),
            "payload fit in the test socket buffers"
        );
        peer.shutdown(Shutdown::Both).unwrap();
        sending.join().unwrap()
    });

    assert!(result.unwrap_err().contains("failed to write frame"));
    assert!(!current.is_active());
    let state = sender.state.lock().unwrap();
    assert_eq!(state.next_frame_id, 1);
    assert!(state.authoritative.is_none());
}

#[test]
fn exhausted_frame_id_is_rejected_before_encoding() {
    let frame_sender = FrameSender::new(CurrentConnection::default());
    frame_sender
        .state
        .lock()
        .expect("frame sender lock")
        .next_frame_id = u64::MAX;
    assert_eq!(
        frame_sender.send_with(|_| panic!("must not encode")),
        Err("frame ID exhausted".to_string())
    );
}

#[test]
fn gray8_diagnostic_requires_capability_without_consuming_frame_state() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let client = TcpStream::connect(listener.local_addr().expect("listener address"))
        .expect("connect client");
    let (mut peer, _) = listener.accept().expect("accept client");
    let current = CurrentConnection::default();
    current.install(&client).expect("install Mono1 connection");
    let frame_sender = FrameSender::new(current.clone());
    let gray8 = diagnostic(DiagnosticPattern::Gray(128), 4, 2);

    let error = frame_sender
        .send_diagnostic(gray8)
        .expect_err("Mono1-only peer rejects Gray8");
    assert!(error.contains("does not support Gray8"));
    let state = frame_sender.state.lock().expect("frame sender lock");
    assert_eq!(state.next_frame_id, 1);
    assert_eq!(state.authoritative, None);
    drop(state);

    current
        .install_with_pixel_formats(&client, V2PixelFormats::MONO1.with(PixelFormat::Gray8))
        .expect("install Gray8-capable connection");
    let sent = frame_sender
        .send_diagnostic(gray8)
        .expect("send Gray8")
        .expect("active connection");
    let mut encoded = vec![0; sent.encoded_len];
    peer.read_exact(&mut encoded).expect("read Gray8 frame");
    let V2DecodeResult::Complete { message, consumed } =
        decode_v2_message(&encoded).expect("decode Gray8 frame")
    else {
        panic!("complete Gray8 frame expected");
    };
    assert_eq!(consumed, encoded.len());
    let V2Payload::Frame(frame) = decode_v2_payload(message).expect("typed Gray8 frame") else {
        panic!("Gray8 frame payload expected");
    };
    assert_eq!(frame.frame_id(), 1);
    assert_eq!(frame.pixel_format(), PixelFormat::Gray8);
    assert_eq!(frame.pixels(), &[128; 8]);
}

#[test]
fn concurrent_frame_producers_keep_ids_in_wire_order() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let client = TcpStream::connect(listener.local_addr().expect("listener address"))
        .expect("connect client");
    let (mut peer, _) = listener.accept().expect("accept client");
    let current = CurrentConnection::default();
    current.install(&client).expect("install connection");
    let frame_sender = FrameSender::new(current);
    let (encoding_tx, encoding_rx) = mpsc::channel();
    let (release_tx, release_rx) = mpsc::channel();

    let first = {
        let frame_sender = frame_sender.clone();
        std::thread::spawn(move || {
            frame_sender.send_with(|frame_id| {
                encoding_tx.send(()).expect("announce first encoder");
                release_rx.recv().expect("release first encoder");
                Ok(vec![frame_id as u8; 4])
            })
        })
    };
    encoding_rx.recv().expect("first encoder started");
    let second = {
        let frame_sender = frame_sender.clone();
        std::thread::spawn(move || frame_sender.send_with(|frame_id| Ok(vec![frame_id as u8; 4])))
    };
    release_tx.send(()).expect("release first encoder");

    let mut received = [0; 8];
    peer.read_exact(&mut received).expect("read both frames");
    assert_eq!(received, [1, 1, 1, 1, 2, 2, 2, 2]);
    let first_sent = first
        .join()
        .expect("join first")
        .expect("send first")
        .expect("connected first sender");
    let second_sent = second
        .join()
        .expect("join second")
        .expect("send second")
        .expect("connected second sender");
    assert_eq!(
        (
            first_sent.frame_id,
            first_sent.encoded_len,
            first_sent.application_viewport
        ),
        (1, 4, None)
    );
    assert_eq!(
        (
            second_sent.frame_id,
            second_sent.encoded_len,
            second_sent.application_viewport
        ),
        (2, 4, None)
    );
}
