use super::*;
use std::io::Read;
use std::net::TcpListener;
use std::time::Duration;

fn tcp_pair() -> (TcpStream, TcpStream) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind");
    let client =
        TcpStream::connect(listener.local_addr().expect("listener address")).expect("connect");
    let (server, _) = listener.accept().expect("accept");
    (client, server)
}

#[test]
fn forwarding_follows_connection_replacement() {
    let current = CurrentConnection::default();
    assert!(!current.forward_bytes(b"nobody").expect("no target"));

    let (first, mut first_peer) = tcp_pair();
    first_peer
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set first timeout");
    let first_token = current.install(&first).expect("install first");
    assert!(current.forward_bytes(&[1, 2]).expect("forward first"));
    let mut first_bytes = [0; 2];
    first_peer
        .read_exact(&mut first_bytes)
        .expect("read first bytes");
    assert_eq!(first_bytes, [1, 2]);

    let (second, mut second_peer) = tcp_pair();
    second_peer
        .set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set second timeout");
    let second_token = current.install(&second).expect("install second");
    assert!(!current.clear_if_current(&first_token));
    assert!(current.forward_bytes(&[3, 4]).expect("forward second"));
    let mut second_bytes = [0; 2];
    second_peer
        .read_exact(&mut second_bytes)
        .expect("read second bytes");
    assert_eq!(second_bytes, [3, 4]);

    assert!(current.clear_if_current(&second_token));
    assert!(!current.forward_bytes(b"nobody").expect("cleared target"));
}

#[test]
fn frame_forwarding_enforces_active_hello_capabilities() {
    let current = CurrentConnection::default();
    let (stream, mut peer) = tcp_pair();
    current
        .install_with_pixel_formats(&stream, V2PixelFormats::GRAY8)
        .expect("install Gray8 connection");

    assert_eq!(
        current
            .forward_frame(b"mono", V2PixelFormat::Mono1)
            .expect("reject unsupported format"),
        FrameForward::UnsupportedPixelFormat
    );
    assert_eq!(
        current
            .forward_frame(b"gray", V2PixelFormat::Gray8)
            .expect("forward Gray8"),
        FrameForward::Sent
    );
    let mut received = [0; 4];
    peer.read_exact(&mut received).expect("read Gray8 bytes");
    assert_eq!(&received, b"gray");
}

#[test]
fn frame_target_rejects_viewport_and_connection_races() {
    let current = CurrentConnection::default();
    let (stream, mut peer) = tcp_pair();
    let token = current
        .install_for_hello(&stream, V2PixelFormats::GRAY8, (5, 7))
        .expect("install Gray8 connection");
    assert_eq!(
        current.frame_target(V2PixelFormat::Mono1).err(),
        Some(FrameTargetError::UnsupportedPixelFormat)
    );

    let target = current
        .frame_target(V2PixelFormat::Gray8)
        .expect("Gray8 frame target");
    assert_eq!(target.viewport(), (5, 7));
    assert_eq!(
        current
            .forward_frame_to(b"first", V2PixelFormat::Gray8, &target)
            .expect("forward matching target"),
        FrameForward::Sent
    );
    let mut received = [0; 5];
    peer.read_exact(&mut received).expect("read targeted bytes");
    assert_eq!(&received, b"first");

    assert!(current.update_viewport_if_current(&token, (6, 8)));
    assert_eq!(
        current
            .forward_frame_to(b"stale", V2PixelFormat::Gray8, &target)
            .expect("reject stale viewport"),
        FrameForward::ViewportChanged
    );
    let updated = current
        .frame_target(V2PixelFormat::Gray8)
        .expect("updated frame target");
    assert_eq!(updated.viewport(), (6, 8));

    let (replacement, _replacement_peer) = tcp_pair();
    current
        .install_for_hello(&replacement, V2PixelFormats::GRAY8, (6, 8))
        .expect("install replacement");
    assert_eq!(
        current
            .forward_frame_to(b"stale", V2PixelFormat::Gray8, &updated)
            .expect("reject replaced connection"),
        FrameForward::ConnectionChanged
    );
}

#[test]
fn failed_write_clears_current_generation() {
    let current = CurrentConnection::default();
    let (stream, peer) = tcp_pair();
    current.install(&stream).expect("install");
    stream.shutdown(Shutdown::Both).expect("shutdown stream");
    drop(peer);

    current
        .forward_bytes(b"failure")
        .expect_err("closed stream write must fail");
    assert!(!current.forward_bytes(b"nobody").expect("cleared target"));
}

#[test]
fn binary_forwarding_preserves_exact_bytes_without_newline() {
    let current = CurrentConnection::default();
    let (stream, mut peer) = tcp_pair();
    peer.set_read_timeout(Some(Duration::from_secs(2)))
        .expect("set timeout");
    current.install(&stream).expect("install");

    let expected = [b'P', b'P', b'F', b'B', 0, 2, 0xff];
    assert!(current.forward_bytes(&expected).expect("forward bytes"));
    let mut actual = [0; 7];
    peer.read_exact(&mut actual).expect("read exact bytes");
    assert_eq!(actual, expected);
}

#[test]
fn concurrent_forwarders_preserve_whole_message_boundaries() {
    let current = CurrentConnection::default();
    let (stream, mut peer) = tcp_pair();
    current.install(&stream).expect("install connection");
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let message_len = 128 * 1024;

    let first = {
        let current = current.clone();
        let barrier = Arc::clone(&barrier);
        std::thread::spawn(move || {
            barrier.wait();
            current
                .forward_bytes(&vec![0x11; message_len])
                .expect("forward first")
        })
    };
    let second = {
        let current = current.clone();
        let barrier = Arc::clone(&barrier);
        std::thread::spawn(move || {
            barrier.wait();
            current
                .forward_bytes(&vec![0x22; message_len])
                .expect("forward second")
        })
    };

    barrier.wait();
    let mut received = vec![0; message_len * 2];
    peer.read_exact(&mut received).expect("read both messages");
    assert!(first.join().expect("join first"));
    assert!(second.join().expect("join second"));
    assert!(
        received == [vec![0x11; message_len], vec![0x22; message_len]].concat()
            || received == [vec![0x22; message_len], vec![0x11; message_len]].concat()
    );
}
