mod mailbox;
mod reconnect;
mod startup;
mod wire;

use super::frames::{read_inbound_frame, read_v2_frame, read_v3_frame};
use super::startup::{TCP_WRITE_TIMEOUT, connect_stream, paperspoon_addr, write_hello};
use super::*;
#[cfg(target_os = "linux")]
use crate::runtime_wait::RuntimeWait;
use paper_protocol::{
    V2_HEADER_LEN, V2DecodeResult, V2Hello, V2MessageType, V2Payload, V2PixelFormat,
    decode_v2_message, decode_v2_payload,
};
use std::io::{self, BufReader, Cursor, Read};
use std::net::{Shutdown, SocketAddr, TcpStream};
#[cfg(target_os = "linux")]
use std::os::fd::AsRawFd;
#[cfg(target_os = "linux")]
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::Instant;

const TEST_VIEWPORT: (u16, u16) = (1272, 1624);

fn received_frame(frame_id: u64, width: u16, height: u16, pixels: Vec<u8>) -> ReceivedFrame {
    let frame = paper_protocol::Mono1Frame::new(width, height, pixels).expect("valid Mono1");
    let encoded = paper_protocol::encode_v2_frame(frame_id, &frame).expect("encode Frame");
    read_v2_frame(&mut Cursor::new(encoded)).expect("decode Frame")
}

#[cfg(target_os = "linux")]
fn runtime_wake_pair() -> (UnixStream, UnixStream, RuntimeWait, RuntimeWake) {
    let (input, input_guard) = UnixStream::pair().expect("create inert input pair");
    let (waiter, notifier) = RuntimeWait::new(input.as_raw_fd()).expect("create runtime waiter");
    (input, input_guard, waiter, RuntimeWake::new(notifier))
}

#[cfg(target_os = "linux")]
fn wait_for_runtime_notification(waiter: &RuntimeWait) {
    let ready = waiter
        .wait(Some(Instant::now() + Duration::from_secs(2)))
        .expect("wait for runtime notification");
    assert!(ready.notified, "runtime notification did not arrive");
    assert!(!ready.input.readable, "inert input unexpectedly readable");
}

fn accept_before(listener: &std::net::TcpListener, timeout: Duration) -> TcpStream {
    listener.set_nonblocking(true).expect("set nonblocking");
    let deadline = std::time::Instant::now() + timeout;
    loop {
        match listener.accept() {
            Ok((stream, _)) => {
                stream.set_nonblocking(false).expect("set peer blocking");
                return stream;
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                assert!(std::time::Instant::now() < deadline, "accept timed out");
                std::thread::sleep(Duration::from_millis(10));
            }
            Err(error) => panic!("accept failed: {error}"),
        }
    }
}

fn read_expected_pointer(peer: &mut TcpStream, expected: V2Pointer) {
    let payload_len = if expected.trace().is_some() {
        paper_protocol::V2_TRACED_POINTER_PAYLOAD_LEN
    } else {
        paper_protocol::V2_POINTER_PAYLOAD_LEN
    };
    let message_len = V2_HEADER_LEN + payload_len;
    let mut encoded = vec![0; message_len];
    peer.read_exact(&mut encoded).expect("read pointer message");
    let V2DecodeResult::Complete { message, consumed } =
        decode_v2_message(&encoded).expect("decode pointer message")
    else {
        panic!("complete pointer message expected");
    };
    assert_eq!(consumed, message_len);
    assert_eq!(decode_v2_payload(message), Ok(V2Payload::Pointer(expected)));
}

fn read_v3_hello(peer: &mut TcpStream) -> v3::Hello {
    let mut encoded = [0; v3::HEADER_LEN + 8];
    peer.read_exact(&mut encoded).expect("read v3 Hello");
    let (header, payload) = encoded.split_at(v3::HEADER_LEN);
    let header = v3::Header::decode(header.try_into().unwrap()).expect("decode v3 header");
    assert_eq!(header.kind, v3::Kind::Hello);
    v3::Hello::decode(payload).expect("decode v3 Hello")
}

fn read_expected_hello(peer: &mut TcpStream, expected: (u16, u16)) {
    read_expected_hello_with_formats(peer, expected, V2PixelFormats::MONO1);
}

fn read_expected_hello_with_formats(
    peer: &mut TcpStream,
    expected: (u16, u16),
    pixel_formats: V2PixelFormats,
) {
    let message_len = V2_HEADER_LEN + paper_protocol::V2_HELLO_PAYLOAD_LEN;
    let mut encoded = vec![0; message_len];
    peer.read_exact(&mut encoded).expect("read Hello message");
    let V2DecodeResult::Complete { message, consumed } =
        decode_v2_message(&encoded).expect("decode Hello message")
    else {
        panic!("complete Hello message expected");
    };
    assert_eq!(consumed, message_len);
    assert_eq!(
        decode_v2_payload(message),
        Ok(V2Payload::Hello(V2Hello::with_pixel_formats(
            expected.0,
            expected.1,
            pixel_formats,
        )))
    );
}

fn transport_write_timeout(paperspoon: &Paperspoon) -> Option<Duration> {
    paperspoon
        .connection
        .lock()
        .expect("shared stream lock")
        .clone_stream()
        .expect("clone configured stream")
        .into_stream()
        .write_timeout()
        .expect("read write timeout")
}

fn assert_transport_write_timeout_is_bounded(paperspoon: &Paperspoon) {
    let actual = transport_write_timeout(paperspoon).expect("configured write timeout");
    let rounded_upper_bound = TCP_WRITE_TIMEOUT + Duration::from_millis(20);
    assert!(
        (TCP_WRITE_TIMEOUT..=rounded_upper_bound).contains(&actual),
        "configured write timeout {actual:?} is outside {TCP_WRITE_TIMEOUT:?}..={rounded_upper_bound:?}"
    );
}
