mod application;
mod assets;
mod commands;
mod transport;

#[test]
fn task_catalog_must_exist_before_startup() {
    assert!(
        parse_options(&[
            "paperspoon".into(),
            "--task-catalog=/missing/catalog".into()
        ])
        .unwrap_err()
        .contains("/missing/catalog")
    );
    let path = concat!(env!("CARGO_MANIFEST_DIR"), "/examples/deck-controls.toml");
    let args = [
        "paperspoon".into(),
        format!("--deck={path}"),
        "--deck-provider=fake".into(),
        "--task-catalog=/missing/catalog".into(),
    ];
    assert!(parse_options(&args).is_ok());
}

use super::*;
#[cfg(target_os = "macos")]
use crate::dispatch::Operator;
#[cfg(target_os = "macos")]
use crate::live_now_playing::LiveNowPlaying;
use crate::live_now_playing::ProviderKind;
use crate::options::DEFAULT_LATENCY_LOG_FILE;
use crate::session::frame_sender::{
    ApplicationSend, AuthoritativeFrame, FrameSender, SentFrame, matching_application_viewport,
    replace_application_frame, replace_hello_frame,
};
use crate::session::server::{self, CurrentConnection};
use paper_protocol::{Frame, V2DecodeResult, V2Payload, decode_v2_message, decode_v2_payload};
use paper_protocol::{
    Gray8Frame, PixelFormat, V2PixelFormats, V2PointerPhase, encode_v2_frame, v3,
};
use paperspoon::application_input::ApplicationInput;
use paperspoon::application_ui::ApplicationUi;
use paperspoon::operator::{DiagnosticFrame, DiagnosticPattern};
#[cfg(target_os = "macos")]
use paperspoon::operator::{OperatorCommand, ProviderCommand};
use std::io::Read;
use std::net::{Shutdown, TcpListener, TcpStream};
use std::sync::{Arc, mpsc};
use std::time::Duration;

fn install_connection(
    listener: &TcpListener,
    current: &CurrentConnection,
) -> (server::ConnectionToken, TcpStream) {
    let client = TcpStream::connect(listener.local_addr().expect("listener address"))
        .expect("connect client");
    let (peer, _) = listener.accept().expect("accept client");
    let token = current.install(&client).expect("install connection");
    (token, peer)
}

fn connected_frame_sender() -> (FrameSender, TcpStream) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let current = CurrentConnection::default();
    let (_, peer) = install_connection(&listener, &current);
    (FrameSender::new(current), peer)
}

fn install_hello_connection(
    listener: &TcpListener,
    current: &CurrentConnection,
    pixel_formats: V2PixelFormats,
    viewport: (u16, u16),
) -> (server::ConnectionToken, TcpStream) {
    let client = TcpStream::connect(listener.local_addr().expect("listener address"))
        .expect("connect client");
    let (peer, _) = listener.accept().expect("accept client");
    let token = current
        .install_for_hello(&client, pixel_formats, viewport)
        .expect("install Hello connection");
    (token, peer)
}

fn read_sent_frame(peer: &mut TcpStream, sent: SentFrame) -> (u64, (u16, u16), Vec<u8>) {
    let (frame_id, frame) = read_sent_owned_frame(peer, sent);
    (
        frame_id,
        (frame.width(), frame.height()),
        frame.pixels().to_vec(),
    )
}

fn read_sent_owned_frame(peer: &mut TcpStream, sent: SentFrame) -> (u64, Frame) {
    let mut encoded = vec![0; sent.encoded_len];
    peer.read_exact(&mut encoded).expect("read encoded frame");
    let V2DecodeResult::Complete { message, consumed } =
        decode_v2_message(&encoded).expect("decode frame")
    else {
        panic!("complete frame expected");
    };
    assert_eq!(consumed, sent.encoded_len);
    let V2Payload::Frame(frame) = decode_v2_payload(message).expect("typed frame") else {
        panic!("frame payload expected");
    };
    (
        frame.frame_id(),
        frame.to_owned_frame().expect("own sent frame"),
    )
}

fn diagnostic(pattern: DiagnosticPattern, width: u16, height: u16) -> DiagnosticFrame {
    DiagnosticFrame::new(pattern, width, height).expect("diagnostic frame")
}

fn jpeg_fixture_path() -> std::path::PathBuf {
    std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("assets/grayscale-example.jpg")
}
