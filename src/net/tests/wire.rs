use super::*;

#[test]
fn v3_reader_reconstructs_and_transfers_owned_pixels_to_the_mailbox() {
    let viewport = (129, 17);
    let formats = V2PixelFormats::MONO1.with(V2PixelFormat::Gray8);
    let mailbox = FrameMailbox::default();
    mailbox.set_viewport(viewport);
    let first = paper_protocol::Gray8Frame::new(129, 17, vec![93; 129 * 17]).unwrap();
    let second = paper_protocol::Mono1Frame::new(129, 17, vec![0; 17 * 17]).unwrap();
    let mut encoder = paper_protocol::compression::ZstdEncoder::new(1).unwrap();
    let mut compressed = Vec::new();
    assert!(
        v3::compressed_frame(1, &first, &mut encoder, &mut Vec::new(), &mut compressed).unwrap()
    );
    let mut raw = Vec::new();
    v3::raw_frame(2, &second, &mut raw).unwrap();
    compressed.extend_from_slice(&raw);
    let mut reader = Cursor::new(compressed);
    let mut decoder = v3::FrameDecoder::default();
    for (index, pixels) in [(1, first.pixels()), (2, second.pixels())] {
        let frame = read_v3_frame(
            &mut reader,
            &mailbox,
            formats,
            v3::Encodings::RAW_ZSTD,
            &mut decoder,
        )
        .unwrap()
        .unwrap();
        assert_eq!(frame.frame_id(), index);
        assert_eq!(frame.pixels(), pixels);
        mailbox.publish(frame).unwrap();
    }
    assert_eq!(mailbox.take().unwrap().pixels(), second.pixels());
    assert!(
        read_v3_frame(
            &mut reader,
            &mailbox,
            formats,
            v3::Encodings::RAW_ZSTD,
            &mut decoder
        )
        .unwrap()
        .is_none()
    );
}

#[test]
fn hello_advertises_configured_pixel_formats() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let mut client = TcpStream::connect(listener.local_addr().expect("listener address"))
        .expect("connect client");
    let mut peer = accept_before(&listener, Duration::from_secs(2));
    let pixel_formats = V2PixelFormats::MONO1.with(V2PixelFormat::Gray8);

    write_hello(&mut client, TEST_VIEWPORT, pixel_formats).expect("write Hello");
    read_expected_hello_with_formats(&mut peer, TEST_VIEWPORT, pixel_formats);
}

#[test]
fn writer_delivers_ordered_binary_pointer_phases() {
    use std::io::Read as _;

    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let mut paperspoon =
        Paperspoon::connect_to(listener.local_addr().expect("addr"), TEST_VIEWPORT)
            .expect("connect");
    let mut peer = accept_before(&listener, Duration::from_secs(2));
    peer.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set peer timeout");
    read_expected_hello(&mut peer, TEST_VIEWPORT);

    let expected = [
        V2Pointer::new(V2PointerPhase::Down, 0x1234, 0xabcd),
        V2Pointer::new(V2PointerPhase::Up, u16::MAX, 0),
    ];
    for pointer in expected {
        paperspoon
            .send_pointer(pointer.phase(), pointer.x(), pointer.y())
            .expect("queue pointer");
    }

    let message_len = V2_HEADER_LEN + paper_protocol::V2_POINTER_PAYLOAD_LEN;
    let mut encoded = vec![0; message_len * expected.len()];
    peer.read_exact(&mut encoded)
        .expect("read pointer messages");
    for (bytes, pointer) in encoded.chunks_exact(message_len).zip(expected) {
        let V2DecodeResult::Complete { message, consumed } =
            decode_v2_message(bytes).expect("decode pointer message")
        else {
            panic!("complete pointer message expected");
        };
        assert_eq!(consumed, message_len);
        assert_eq!(decode_v2_payload(message), Ok(V2Payload::Pointer(pointer)));
    }
}

#[test]
fn writer_delivers_traced_pointer_correlation() {
    use std::io::Read as _;

    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let mut paperspoon =
        Paperspoon::connect_to(listener.local_addr().expect("addr"), TEST_VIEWPORT)
            .expect("connect");
    let mut peer = accept_before(&listener, Duration::from_secs(2));
    peer.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set peer timeout");
    read_expected_hello(&mut peer, TEST_VIEWPORT);

    let trace = V2PointerTrace::new(17, 23, 42);
    let expected = V2Pointer::new_traced(V2PointerPhase::Down, 123, 456, trace);
    paperspoon
        .send_traced_pointer(expected.phase(), expected.x(), expected.y(), trace)
        .expect("queue traced pointer");

    let message_len = V2_HEADER_LEN + paper_protocol::V2_TRACED_POINTER_PAYLOAD_LEN;
    let mut encoded = vec![0; message_len];
    peer.read_exact(&mut encoded).expect("read traced pointer");
    let V2DecodeResult::Complete { message, consumed } =
        decode_v2_message(&encoded).expect("decode traced pointer")
    else {
        panic!("complete traced pointer expected");
    };
    assert_eq!(consumed, message_len);
    assert_eq!(decode_v2_payload(message), Ok(V2Payload::Pointer(expected)));
}

#[test]
fn reader_publishes_valid_frame_from_tcp_stream() {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let mut paperspoon =
        Paperspoon::connect_to(listener.local_addr().expect("addr"), TEST_VIEWPORT)
            .expect("connect");
    paperspoon.set_remote_viewport((9, 2));
    let mut peer = accept_before(&listener, Duration::from_secs(2));
    let frame =
        paper_protocol::Mono1Frame::new(9, 2, vec![0xaa, 0x80, 0x55, 0x00]).expect("valid Mono1");
    let encoded = paper_protocol::encode_v2_frame(17, &frame).expect("encode Frame");
    peer.write_all(&encoded).expect("write Frame");

    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    let received = loop {
        if let Some(frame) = paperspoon.poll_frame() {
            break frame;
        }
        assert!(
            std::time::Instant::now() < deadline,
            "reader did not publish Frame"
        );
        std::thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(received.frame_id(), 17);
    assert_eq!((received.width(), received.height()), (9, 2));
    assert_eq!(received.pixel_format(), V2PixelFormat::Mono1);
    assert_eq!(received.stride(), 2);
    assert_eq!(received.pixels(), &[0xaa, 0x80, 0x55, 0x00]);
}

#[test]
fn outbound_enqueue_rejects_full_and_stopped_queue() {
    let (tx, rx) = mpsc::sync_channel(1);
    enqueue_outbound(&tx, "first".to_string()).expect("fill queue");
    assert!(
        enqueue_outbound(&tx, "second".to_string())
            .expect_err("full queue must reject")
            .to_string()
            .contains("outbound queue full")
    );

    drop(rx);
    assert!(
        enqueue_outbound(&tx, "third".to_string())
            .expect_err("stopped queue must reject")
            .to_string()
            .contains("outbound worker stopped")
    );
}

#[test]
fn send_pointer_rejects_disconnected_transport() {
    let mut paperspoon = Paperspoon::disconnected();
    assert!(
        paperspoon
            .send_pointer(V2PointerPhase::Down, 1, 2)
            .expect_err("disconnected pointer send must fail")
            .to_string()
            .contains("PaperSpoon not connected")
    );
}

#[test]
fn inbound_reader_accepts_consecutive_binary_frames() {
    let first = paper_protocol::Mono1Frame::new(9, 2, vec![0xaa, 0x80, 0x55, 0x00])
        .expect("valid first Mono1");
    let second = paper_protocol::Gray8Frame::new(8, 1, vec![0, 32, 64, 96, 128, 160, 192, 255])
        .expect("valid second Gray8");
    let mut stream = paper_protocol::encode_v2_frame(7, &first).expect("encode first Frame");
    stream.extend_from_slice(
        &paper_protocol::encode_v2_frame(8, &second).expect("encode second Frame"),
    );
    let mut reader = BufReader::new(Cursor::new(stream));

    let frame = read_inbound_frame(&mut reader)
        .expect("read first frame")
        .expect("first frame");
    assert_eq!(frame.frame_id(), 7);
    assert_eq!((frame.width(), frame.height(), frame.stride()), (9, 2, 2));
    assert_eq!(frame.pixels(), &[0xaa, 0x80, 0x55, 0x00]);

    let frame = read_inbound_frame(&mut reader)
        .expect("read second frame")
        .expect("second frame");
    assert_eq!(frame.frame_id(), 8);
    assert_eq!(frame.pixel_format(), V2PixelFormat::Gray8);
    assert_eq!((frame.width(), frame.height(), frame.stride()), (8, 1, 8));
    assert_eq!(frame.pixels(), &[0, 32, 64, 96, 128, 160, 192, 255]);
    assert!(read_inbound_frame(&mut reader).expect("read EOF").is_none());
}

#[test]
fn inbound_reader_rejects_malformed_or_unexpected_v2_messages() {
    let frame = paper_protocol::Mono1Frame::new(8, 1, vec![0x00]).expect("valid Mono1");
    let mut malformed = paper_protocol::encode_v2_frame(8, &frame).expect("encode Frame");
    malformed[V2_HEADER_LEN + 13] = 1;
    assert_eq!(
        read_inbound_frame(&mut BufReader::new(Cursor::new(malformed)))
            .expect_err("nonzero Frame reserved byte")
            .kind(),
        io::ErrorKind::InvalidData
    );

    let hello = paper_protocol::V2Hello::new(8, 1)
        .encode_message()
        .expect("encode Hello");
    assert_eq!(
        read_inbound_frame(&mut BufReader::new(Cursor::new(hello)))
            .expect_err("unexpected inbound Hello")
            .kind(),
        io::ErrorKind::InvalidData
    );
}

#[test]
fn inbound_reader_rejects_oversized_v2_header_before_payload() {
    let mut header = [0_u8; V2_HEADER_LEN];
    header[0..4].copy_from_slice(&paper_protocol::V2_MAGIC);
    header[4] = paper_protocol::V2_VERSION;
    header[5] = V2MessageType::Frame as u8;
    header[8..12].copy_from_slice(&((paper_protocol::V2_MAX_PAYLOAD_LEN + 1) as u32).to_be_bytes());

    assert_eq!(
        read_inbound_frame(&mut BufReader::new(Cursor::new(header)))
            .expect_err("oversized payload header")
            .kind(),
        io::ErrorKind::InvalidData
    );
}
