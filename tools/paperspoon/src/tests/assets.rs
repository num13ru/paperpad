use super::*;

#[test]
fn jpeg_uses_active_viewport_and_resends_retained_pixels() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let current = CurrentConnection::default();
    let frame_sender = FrameSender::new(current.clone());
    let formats = V2PixelFormats::MONO1.with(PixelFormat::Gray8);
    let (first_token, mut first_peer) =
        install_hello_connection(&listener, &current, formats, (12, 16));

    let first_sent = frame_sender
        .send_jpeg(&jpeg_fixture_path())
        .expect("send fixture JPEG")
        .expect("active connection");
    assert_eq!(first_sent.viewport, (12, 16));
    let (first_id, first_frame) = read_sent_owned_frame(&mut first_peer, first_sent.sent);
    let Frame::Gray8(first_frame) = first_frame else {
        panic!("Gray8 JPEG frame expected");
    };
    assert_eq!(first_id, 1);
    assert_eq!((first_frame.width(), first_frame.height()), (12, 16));
    assert!(
        first_frame.pixels()[..4 * 12]
            .iter()
            .all(|&pixel| pixel == u8::MAX)
    );
    assert!(
        first_frame.pixels()[4 * 12..12 * 12]
            .iter()
            .any(|&pixel| pixel < 64)
    );
    assert!(
        first_frame.pixels()[12 * 12..]
            .iter()
            .all(|&pixel| pixel == u8::MAX)
    );

    assert!(current.clear_if_current(&first_token));
    let (_second_token, mut second_peer) =
        install_hello_connection(&listener, &current, formats, (12, 16));
    let mut ui = ApplicationUi::default();
    let mut input = ApplicationInput::default();
    let mut rendered_viewport = Some((12, 16));
    let resent = replace_hello_frame(
        &frame_sender,
        &mut ui,
        &mut input,
        &mut rendered_viewport,
        (12, 16),
        formats,
    )
    .expect("resend retained JPEG")
    .expect("replacement connection");
    let (second_id, second_frame) = read_sent_owned_frame(&mut second_peer, resent.sent);
    let Frame::Gray8(second_frame) = second_frame else {
        panic!("retained Gray8 JPEG frame expected");
    };

    assert!(resent.retained);
    assert!(matches!(resent.frame, AuthoritativeFrame::Jpeg(_)));
    assert_eq!(second_id, 2);
    assert_eq!(second_frame, first_frame);
    assert!(!input.is_active());
    assert_eq!(rendered_viewport, None);
}

#[test]
fn jpeg_input_failures_leave_frame_state_unchanged() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let current = CurrentConnection::default();
    let frame_sender = FrameSender::new(current.clone());
    let formats = V2PixelFormats::MONO1.with(PixelFormat::Gray8);
    let (_token, mut peer) = install_hello_connection(&listener, &current, formats, (12, 16));
    let sent = frame_sender
        .send_diagnostic(diagnostic(DiagnosticPattern::Gray(96), 12, 16))
        .expect("send baseline")
        .expect("active connection");
    read_sent_frame(&mut peer, sent);
    let baseline = {
        let state = frame_sender.state.lock().expect("frame sender lock");
        (
            state.next_frame_id,
            state.authoritative.clone(),
            state.last_application_frame.clone(),
        )
    };

    let missing = jpeg_fixture_path().with_file_name("missing-image.jpg");
    assert!(frame_sender.send_jpeg(&missing).is_err());
    let malformed = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml");
    assert!(frame_sender.send_jpeg(&malformed).is_err());

    let state = frame_sender.state.lock().expect("frame sender lock");
    assert_eq!(state.next_frame_id, baseline.0);
    assert_eq!(state.authoritative, baseline.1);
    assert_eq!(state.last_application_frame, baseline.2);
}

#[test]
fn now_playing_requires_gray8_before_acquisition_and_preserves_on_failure() {
    let disconnected = FrameSender::new(CurrentConnection::default());
    assert_eq!(
        disconnected.send_now_playing_with(|_, _| panic!("must not acquire")),
        Ok(None)
    );

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let current = CurrentConnection::default();
    let frame_sender = FrameSender::new(current.clone());
    let (_token, _peer) =
        install_hello_connection(&listener, &current, V2PixelFormats::MONO1, (12, 16));
    let error = frame_sender
        .send_now_playing_with(|_, _| panic!("must not acquire"))
        .expect_err("Mono1-only peer rejects Now Playing");
    assert!(error.contains("does not support Gray8"));

    let formats = V2PixelFormats::MONO1.with(PixelFormat::Gray8);
    let (_token, mut peer) = install_hello_connection(&listener, &current, formats, (12, 16));
    let baseline = frame_sender
        .send_diagnostic(diagnostic(DiagnosticPattern::Gray(96), 12, 16))
        .expect("send baseline")
        .expect("active connection");
    read_sent_frame(&mut peer, baseline);
    let baseline_state = {
        let state = frame_sender.state.lock().expect("frame sender lock");
        (state.next_frame_id, state.authoritative.clone())
    };

    let error = frame_sender
        .send_now_playing_with(|_, _| Err("no usable Now Playing state".to_string()))
        .expect_err("acquisition failure");
    assert!(error.contains("no usable"));
    let state = frame_sender.state.lock().expect("frame sender lock");
    assert_eq!(state.next_frame_id, baseline_state.0);
    assert_eq!(state.authoritative, baseline_state.1);
}

#[test]
fn now_playing_uses_viewport_and_resends_rendered_pixels() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let current = CurrentConnection::default();
    let frame_sender = FrameSender::new(current.clone());
    let formats = V2PixelFormats::MONO1.with(PixelFormat::Gray8);
    let (first_token, mut first_peer) =
        install_hello_connection(&listener, &current, formats, (12, 16));

    let first = frame_sender
        .send_now_playing_with(|width, height| {
            assert_eq!((width, height), (12, 16));
            Gray8Frame::new(
                width,
                height,
                vec![77; usize::from(width) * usize::from(height)],
            )
            .map_err(|error| error.to_string())
        })
        .expect("send Now Playing")
        .expect("active connection");
    let (first_id, first_frame) = read_sent_owned_frame(&mut first_peer, first.sent);
    assert_eq!(first_id, 1);
    assert_eq!(first_frame.pixels(), &[77; 12 * 16]);

    assert!(current.clear_if_current(&first_token));
    let (_second_token, mut second_peer) =
        install_hello_connection(&listener, &current, formats, (12, 16));
    let resent = frame_sender
        .send_for_hello(&ApplicationUi::default(), (12, 16), formats)
        .expect("resend retained Now Playing")
        .expect("active connection");
    let (resent_id, resent_frame) = read_sent_owned_frame(&mut second_peer, resent.sent);
    assert_eq!(resent_id, 2);
    assert_eq!(resent_frame.pixels(), first_frame.pixels());
    assert!(resent.retained);
    assert!(matches!(resent.frame, AuthoritativeFrame::NowPlaying(_)));
}

#[test]
fn jpeg_checks_connection_and_capability_before_reading_path() {
    let missing = jpeg_fixture_path().with_file_name("missing-image.jpg");
    let disconnected = FrameSender::new(CurrentConnection::default());
    assert_eq!(disconnected.send_jpeg(&missing), Ok(None));
    let disconnected_state = disconnected.state.lock().expect("frame sender lock");
    assert_eq!(disconnected_state.next_frame_id, 1);
    assert_eq!(disconnected_state.authoritative, None);
    drop(disconnected_state);

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let current = CurrentConnection::default();
    let frame_sender = FrameSender::new(current.clone());
    let (_token, _peer) =
        install_hello_connection(&listener, &current, V2PixelFormats::MONO1, (12, 16));
    let error = frame_sender
        .send_jpeg(&missing)
        .expect_err("Mono1-only peer must reject before opening path");
    assert!(error.contains("does not support Gray8"));
    let state = frame_sender.state.lock().expect("frame sender lock");
    assert_eq!(state.next_frame_id, 1);
    assert_eq!(state.authoritative, None);
}

#[test]
fn jpeg_target_races_leave_frame_state_unchanged() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let current = CurrentConnection::default();
    let frame_sender = FrameSender::new(current.clone());
    let formats = V2PixelFormats::MONO1.with(PixelFormat::Gray8);
    let (token, _first_peer) = install_hello_connection(&listener, &current, formats, (5, 7));
    let stale_viewport = current
        .frame_target(PixelFormat::Gray8)
        .expect("initial frame target");
    assert!(current.update_viewport_if_current(&token, (6, 8)));
    let viewport_error = frame_sender
        .send_jpeg_frame(
            Arc::new(Gray8Frame::new(5, 7, vec![0; 35]).expect("Gray8 frame")),
            stale_viewport,
        )
        .expect_err("stale viewport must reject frame");
    assert!(viewport_error.contains("viewport changed"));

    let stale_connection = current
        .frame_target(PixelFormat::Gray8)
        .expect("updated frame target");
    let (_replacement_token, _replacement_peer) =
        install_hello_connection(&listener, &current, formats, (6, 8));
    let connection_error = frame_sender
        .send_jpeg_frame(
            Arc::new(Gray8Frame::new(6, 8, vec![0; 48]).expect("Gray8 frame")),
            stale_connection,
        )
        .expect_err("replaced connection must reject frame");
    assert!(connection_error.contains("connection changed"));

    let state = frame_sender.state.lock().expect("frame sender lock");
    assert_eq!(state.next_frame_id, 1);
    assert_eq!(state.authoritative, None);
    assert_eq!(state.last_application_frame, None);
}
