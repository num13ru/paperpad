use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::time::Instant;

use paper_protocol::{
    Gray8Frame, V2_HEADER_LEN, V2DecodeResult, V2Payload, V2PixelFormat, V2PixelFormats,
    decode_v2_message, decode_v2_payload, encode_v2_frame,
};

use super::session::send_pending_pointers;
use super::*;
use crate::receiver::read_next_frame;

fn test_frame(frame_id: u64, value: u8) -> ReceivedFrame {
    let frame = Gray8Frame::new(2, 2, vec![value; 4]).expect("valid test frame");
    let encoded = encode_v2_frame(frame_id, &frame).expect("encode test frame");
    read_next_frame(&mut io::Cursor::new(encoded), 2, 2)
        .expect("read test frame")
        .expect("test frame present")
}

#[test]
fn worker_negotiates_v3_again_after_a_malformed_frame() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    let (release, wait) = mpsc::channel();
    let peer = std::thread::spawn(move || {
        let mut encoder = paper_protocol::compression::ZstdEncoder::new(1).unwrap();
        for id in 1..=2 {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(3)))
                .unwrap();
            let mut bytes = [0; v3::HEADER_LEN];
            stream.read_exact(&mut bytes).unwrap();
            assert_eq!(v3::Header::decode(bytes).unwrap().kind, v3::Kind::Hello);
            let mut hello = [0; 8];
            stream.read_exact(&mut hello).unwrap();
            let hello = v3::Hello::decode(&hello).unwrap();
            assert_eq!(hello.encodings, v3::Encodings::RAW_ZSTD);
            stream.write_all(&v3::encode_ack(hello.encodings)).unwrap();
            let frame = Gray8Frame::new(32, 32, vec![id as u8; 1024]).unwrap();
            let mut message = Vec::new();
            assert!(
                v3::compressed_frame(id, &frame, &mut encoder, &mut Vec::new(), &mut message)
                    .unwrap()
            );
            stream.write_all(&message).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            if id == 1 {
                message[v3::HEADER_LEN + v3::RAW_PREFIX_LEN] = 1;
                stream.write_all(&message).unwrap();
            }
        }
    });
    let mut config = test_config(port, 32, 32);
    config.transport = v3::ClientMode::Zstd;
    let (notify, wake) = mpsc::sync_channel(1);
    let worker = start_worker(config, channel_notifier(notify)).unwrap();
    for id in 1..=2 {
        let frame = wait_for_frame(&worker, &wake, id);
        assert_eq!(frame.encoding, v3::Encoding::Zstd);
        assert_eq!(frame.frame().pixels(), &[id as u8; 1024]);
        release.send(()).unwrap();
    }
    worker.shutdown();
    peer.join().unwrap();
}

fn channel_notifier(sender: SyncSender<()>) -> impl Fn() -> bool + Send {
    move || match sender.try_send(()) {
        Ok(()) | Err(TrySendError::Full(())) => true,
        Err(TrySendError::Disconnected(())) => false,
    }
}

fn wait_for_frame(handle: &WorkerHandle, wake: &Receiver<()>, wanted_id: u64) -> ReceivedFrame {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .expect("timed out waiting for frame");
        wake.recv_timeout(remaining).expect("worker wake");
        let updates = handle.take_updates();
        if let Some(frame) = updates.frame
            && frame.frame_id() == wanted_id
        {
            return frame;
        }
    }
}

fn wait_for_status(handle: &WorkerHandle, wake: &Receiver<()>, wanted: &ConnectionStatus) {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let remaining = deadline
            .checked_duration_since(Instant::now())
            .expect("timed out waiting for status");
        wake.recv_timeout(remaining).expect("worker wake");
        let updates = handle.take_updates();
        if updates.status.as_ref() == Some(wanted) {
            return;
        }
    }
}

fn read_hello(peer: &mut TcpStream) -> paper_protocol::V2Hello {
    let mut encoded = vec![0; V2_HEADER_LEN];
    peer.read_exact(&mut encoded).expect("read Hello header");
    let additional = match decode_v2_message(&encoded).expect("decode Hello header") {
        V2DecodeResult::Incomplete { additional } => additional,
        V2DecodeResult::Complete { .. } => panic!("header-only Hello must be incomplete"),
    };
    encoded.resize(V2_HEADER_LEN + additional, 0);
    peer.read_exact(&mut encoded[V2_HEADER_LEN..])
        .expect("read Hello payload");
    let message = match decode_v2_message(&encoded).expect("decode Hello") {
        V2DecodeResult::Complete { message, .. } => message,
        V2DecodeResult::Incomplete { .. } => panic!("complete Hello expected"),
    };
    let V2Payload::Hello(hello) = decode_v2_payload(message).expect("typed Hello") else {
        panic!("Hello expected");
    };
    hello
}

fn read_pointer(peer: &mut TcpStream) -> V2Pointer {
    let mut encoded = vec![0; V2_HEADER_LEN];
    peer.read_exact(&mut encoded).expect("read message header");
    let additional = match decode_v2_message(&encoded).expect("decode message header") {
        V2DecodeResult::Incomplete { additional } => additional,
        V2DecodeResult::Complete { .. } => panic!("header-only message must be incomplete"),
    };
    encoded.resize(V2_HEADER_LEN + additional, 0);
    peer.read_exact(&mut encoded[V2_HEADER_LEN..])
        .expect("read message payload");
    let message = match decode_v2_message(&encoded).expect("decode message") {
        V2DecodeResult::Complete { message, .. } => message,
        V2DecodeResult::Incomplete { .. } => panic!("complete message expected"),
    };
    let payload = decode_v2_payload(message).expect("decode typed payload");
    let V2Payload::Pointer(pointer) = payload else {
        panic!("pointer payload expected");
    };
    pointer
}

fn test_config(port: u16, width: u16, height: u16) -> WorkerConfig {
    WorkerConfig {
        host: "127.0.0.1".to_string(),
        port,
        viewport_width: width,
        viewport_height: height,
        connect_timeout: Duration::from_secs(1),
        write_timeout: Duration::from_secs(1),
        read_timeout: Duration::from_millis(25),
        reconnect_delay: Duration::from_millis(10),
        transport: v3::ClientMode::Legacy,
        transport_diagnostics: false,
        pairing: None,
    }
}

#[test]
fn pointer_sender_rejects_disconnected_full_and_stopped_states() {
    let shared = SharedUpdates::new();
    let stop = StopSignal::new();
    let active_epoch = Arc::new(AtomicU64::new(0));
    let (pointer_sender, pointer_receiver) = mpsc::sync_channel(1);
    let handle = WorkerHandle {
        shared,
        stop,
        pointer_sender,
        active_epoch: Arc::clone(&active_epoch),
        join: None,
    };

    assert!(matches!(
        handle.send_pointer(V2PointerPhase::Down, 1, 2),
        Err(PointerSendError::NotConnected)
    ));

    active_epoch.store(7, Ordering::Release);
    handle
        .send_pointer(V2PointerPhase::Down, 1, 2)
        .expect("first pointer fits queue");
    assert!(matches!(
        handle.send_pointer(V2PointerPhase::Up, 1, 2),
        Err(PointerSendError::QueueFull)
    ));

    drop(pointer_receiver);
    assert!(matches!(
        handle.send_pointer(V2PointerPhase::Up, 1, 2),
        Err(PointerSendError::WorkerStopped)
    ));
}

#[test]
fn active_session_forwards_pointer_messages_in_order() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let port = listener.local_addr().expect("listener address").port();
    let server = thread::spawn(move || {
        let (mut peer, _) = listener.accept().expect("accept PaperView");
        let hello = read_hello(&mut peer);
        let down = read_pointer(&mut peer);
        let up = read_pointer(&mut peer);
        (hello, down, up)
    });

    let (wake_sender, wake_receiver) = mpsc::sync_channel(1);
    let handle =
        start_worker(test_config(port, 2, 2), channel_notifier(wake_sender)).expect("start worker");
    wait_for_status(&handle, &wake_receiver, &ConnectionStatus::Connected);
    handle
        .send_pointer(V2PointerPhase::Down, 1, 0)
        .expect("queue down");
    handle
        .send_pointer(V2PointerPhase::Up, 1, 0)
        .expect("queue up");

    let (hello, down, up) = server.join().expect("join server");
    handle.shutdown();
    assert_eq!((hello.viewport_width(), hello.viewport_height()), (2, 2));
    assert_eq!(down, V2Pointer::new(V2PointerPhase::Down, 1, 0));
    assert_eq!(up, V2Pointer::new(V2PointerPhase::Up, 1, 0));
}

#[test]
fn pointer_drain_discards_commands_from_stale_sessions() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let address = listener.local_addr().expect("listener address");
    let mut writer = TcpStream::connect(address).expect("connect writer");
    let (mut reader, _) = listener.accept().expect("accept reader");
    let (pointer_sender, pointer_receiver) = mpsc::sync_channel(2);
    pointer_sender
        .send(PointerCommand {
            epoch: 1,
            encoded: V2Pointer::new(V2PointerPhase::Down, 0, 0)
                .encode_message()
                .expect("encode stale pointer"),
        })
        .expect("queue stale pointer");
    pointer_sender
        .send(PointerCommand {
            epoch: 2,
            encoded: V2Pointer::new(V2PointerPhase::Up, 1, 1)
                .encode_message()
                .expect("encode current pointer"),
        })
        .expect("queue current pointer");

    send_pending_pointers(&mut writer, &pointer_receiver, 2, false).expect("drain pointers");
    assert_eq!(
        read_pointer(&mut reader),
        V2Pointer::new(V2PointerPhase::Up, 1, 1)
    );
    reader
        .set_read_timeout(Some(Duration::from_millis(25)))
        .expect("set read timeout");
    let mut byte = [0_u8; 1];
    let error = reader
        .read_exact(&mut byte)
        .expect_err("stale pointer must not be written");
    assert!(
        matches!(
            error.kind(),
            io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
        ),
        "unexpected read error: {error}"
    );
}

#[test]
fn pending_wake_coalesces_status_and_keeps_only_latest_frame() {
    let shared = SharedUpdates::new();
    let stop = StopSignal::new();
    let notification_count = Arc::new(AtomicUsize::new(0));
    let count_for_notifier = Arc::clone(&notification_count);
    let publisher = Publisher {
        shared: shared.clone(),
        stop,
        notify: Box::new(move || {
            count_for_notifier.fetch_add(1, Ordering::SeqCst);
            true
        }),
    };

    assert!(publisher.publish_status(ConnectionStatus::Connecting));
    assert!(publisher.publish_frame(test_frame(1, 10)));
    assert!(publisher.publish_frame(test_frame(2, 20)));
    assert!(publisher.publish_status(ConnectionStatus::Connected));
    assert_eq!(notification_count.load(Ordering::SeqCst), 1);

    let updates = shared.take();
    assert_eq!(updates.status, Some(ConnectionStatus::Connected));
    assert_eq!(updates.frame.expect("latest frame").frame_id(), 2);
    assert!(publisher.publish_status(ConnectionStatus::Disconnected));
    assert_eq!(notification_count.load(Ordering::SeqCst), 2);
}

#[test]
fn worker_reconnects_after_invalid_session_and_sends_fresh_hello() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback server");
    let port = listener.local_addr().expect("listener address").port();
    let (release_first, wait_first) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut first, _) = listener.accept().expect("accept first session");
        let first_hello = read_hello(&mut first);
        let first_frame = Gray8Frame::new(2, 2, vec![1; 4]).expect("first frame");
        first
            .write_all(&encode_v2_frame(1, &first_frame).expect("encode first frame"))
            .expect("send first frame");
        wait_first
            .recv_timeout(Duration::from_secs(3))
            .expect("release first session");
        first
            .write_all(
                &paper_protocol::V2Hello::new(2, 2)
                    .encode_message()
                    .expect("encode unexpected Hello"),
            )
            .expect("send unexpected Hello");
        drop(first);

        let (mut second, _) = listener.accept().expect("accept second session");
        let second_hello = read_hello(&mut second);
        let second_frame = Gray8Frame::new(2, 2, vec![2; 4]).expect("second frame");
        second
            .write_all(&encode_v2_frame(2, &second_frame).expect("encode second frame"))
            .expect("send second frame");
        (first_hello, second_hello)
    });

    let (wake_sender, wake_receiver) = mpsc::sync_channel(1);
    let handle =
        start_worker(test_config(port, 2, 2), channel_notifier(wake_sender)).expect("start worker");
    assert_eq!(wait_for_frame(&handle, &wake_receiver, 1).frame_id(), 1);
    release_first.send(()).expect("continue first session");
    assert_eq!(wait_for_frame(&handle, &wake_receiver, 2).frame_id(), 2);
    handle.shutdown();

    let (first_hello, second_hello) = server.join().expect("join server");
    for hello in [first_hello, second_hello] {
        assert_eq!(hello.viewport_width(), 2);
        assert_eq!(hello.viewport_height(), 2);
        assert_eq!(
            hello.pixel_formats(),
            V2PixelFormats::MONO1.with(V2PixelFormat::Gray8)
        );
    }
}

#[test]
fn shutdown_interrupts_idle_socket_read_within_read_timeout() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback server");
    let port = listener.local_addr().expect("listener address").port();
    let (accepted_sender, accepted_receiver) = mpsc::channel();
    let server = thread::spawn(move || {
        let (mut peer, _) = listener.accept().expect("accept worker");
        let _hello = read_hello(&mut peer);
        accepted_sender.send(()).expect("report accepted session");
        peer.set_read_timeout(Some(Duration::from_secs(2)))
            .expect("set EOF timeout");
        let mut byte = [0; 1];
        assert_eq!(peer.read(&mut byte).expect("worker closes socket"), 0);
    });

    let (wake_sender, _wake_receiver) = mpsc::sync_channel(1);
    let handle =
        start_worker(test_config(port, 2, 2), channel_notifier(wake_sender)).expect("start worker");
    accepted_receiver
        .recv_timeout(Duration::from_secs(3))
        .expect("worker connected");
    let started = Instant::now();
    handle.shutdown();
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "shutdown took {:?}",
        started.elapsed()
    );
    server.join().expect("join server");
}

#[test]
fn invalid_config_is_rejected_before_thread_spawn() {
    let mut config = test_config(5581, 2, 2);
    config.read_timeout = Duration::ZERO;
    let error = match start_worker(config, || true) {
        Err(error) => error,
        Ok(handle) => {
            handle.shutdown();
            panic!("zero read timeout must fail");
        }
    };
    assert!(matches!(error, WorkerStartError::InvalidConfig(_)));

    let mut config = test_config(5581, 2, 2);
    config.reconnect_delay = Duration::ZERO;
    let error = match start_worker(config, || true) {
        Err(error) => error,
        Ok(handle) => {
            handle.shutdown();
            panic!("zero retry delay must fail");
        }
    };
    assert!(matches!(error, WorkerStartError::InvalidConfig(_)));
}

#[test]
fn disconnected_notifier_stops_worker() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind loopback server");
    let port = listener.local_addr().expect("listener address").port();
    let handle = start_worker(test_config(port, 2, 2), || false).expect("start worker");
    let started = Instant::now();
    handle.shutdown();
    assert!(started.elapsed() < Duration::from_secs(1));
}
