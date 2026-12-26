use super::*;

#[test]
#[cfg(target_os = "macos")]
fn paired_grant_is_revoked_without_interrupting_a_started_task() {
    use std::fs;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("tasks.toml");
    fs::write(
        &path,
        r#"version=1
[[tasks]]
id="paper.build"
argv=["/bin/sh","-c","echo started >> runs; sleep 0.3; echo finished >> runs"]
cwd="."
timeout_secs=3"#,
    )
    .unwrap();
    let deck = Arc::new(
        paperspoon::deck::Deck::parse(include_str!("../../examples/deck-controls.toml")).unwrap(),
    );
    let service =
        crate::session::tasks::Tasks::new(deck.clone(), Some(&path), false, true).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let current = CurrentConnection::default();
    let (token, _peer) = install_connection(&listener, &current);
    let target = token.at_viewport((640, 800));
    service.connect(Some(target.clone()));
    assert_eq!(service.launch("paper.build"), "locked");
    assert!(service.describe().contains("/bin/") || service.describe().contains("/sh"));
    service.control('g', Some(&target));
    assert_eq!(
        service.launch("paper.build"),
        "locked",
        "legacy cannot arm real tasks"
    );
    let host = temp.path().join("host");
    let client = temp.path().join("device");
    paper_pair::init(&host).unwrap();
    paper_pair::issue(&host, &client).unwrap();
    let peer = paper_pair::register(&host, "test", &client, &["paper.build".into()]).unwrap();
    service.authenticate(target.clone(), Some(peer.clone()));
    assert_eq!(service.launch("humanping.ping"), "locked");
    let passive =
        crate::session::tasks::Tasks::new(deck.clone(), Some(&path), false, false).unwrap();
    passive.authenticate(target.clone(), Some(peer.clone()));
    assert_eq!(passive.launch("paper.build"), "locked");
    assert_eq!(service.launch("paper.build"), "reserved");
    assert_eq!(service.launch("paper.build"), "busy");
    let runs = temp.path().join("runs");
    for _ in 0..100 {
        if runs.exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10))
    }
    assert!(runs.exists());
    paper_pair::revoke(&host, "test").unwrap();
    assert_eq!(service.launch("paper.build"), "locked");
    deck.publish(0, &Default::default());
    let (other, _peer2) = install_connection(&listener, &current);
    service.connect(Some(other.at_viewport((640, 800))));
    service.control('g', Some(&target));
    assert_eq!(service.launch("paper.build"), "locked");
    service.authenticate(target.clone(), Some(peer));
    assert_eq!(service.launch("paper.build"), "locked");
    std::thread::sleep(Duration::from_millis(600));
    service.shutdown();
    assert_eq!(fs::read_to_string(runs).unwrap(), "started\nfinished\n");
    let ui = ApplicationUi::new(deck);
    assert!(
        ui.layout(640, 800).unwrap().buttons[2]
            .detail
            .as_ref()
            .unwrap()
            .contains("OK")
    );
}

#[test]
fn embedded_session_survives_display_ownership_changes() {
    let temp = tempfile::tempdir().unwrap();
    let deck = Arc::new(
        paperspoon::deck::Deck::parse(include_str!("../../examples/deck-workspace.toml")).unwrap(),
    );
    deck.navigate(0, Some("music"));
    let ui = ApplicationUi::new(deck.clone());
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let current = CurrentConnection::default();
    let size = (320, 480);
    let formats = V2PixelFormats::MONO1.with(PixelFormat::Gray8);
    let (_, mut peer) = install_hello_connection(&listener, &current, formats, size);
    let frames = FrameSender::new(current.clone());
    let ApplicationSend::Sent(sent) = frames.send_application(&ui, size).unwrap() else {
        panic!()
    };
    read_sent_frame(&mut peer, sent);
    let live = LiveNowPlaying::new(
        frames.clone(),
        ProviderKind::Fake,
        Duration::from_secs(1),
        temp.path().join("live").display().to_string(),
    )
    .forwarding(false);
    let mut projection = crate::live_now_playing::Projection::default();
    live.update_widget(&mut projection, &deck);
    assert!(live.status().contains("deck"));
    let (target, revision, epoch) = frames.player_target().unwrap();
    let video = paper_protocol::Mono1Frame::new(320, 480, vec![0; 320 * 480 / 8]).unwrap();
    frames.send_video_frame(&video, &target).unwrap().unwrap();
    assert!(frames.player_target().is_none());
    assert!(matches!(
        frames.feedback(&ui, size),
        Ok(ApplicationSend::Unchanged)
    ));
    let ApplicationSend::Sent(_) = frames.send_application(&ui, size).unwrap() else {
        panic!()
    };
    assert_ne!(frames.player_target().unwrap().2, epoch);
    deck.navigate(revision, Some("home"));
    let (_, mut replacement) = install_hello_connection(&listener, &current, formats, size);
    assert!(frames.presented(size).is_none());
    let ApplicationSend::Sent(sent) = frames.send_application(&ui, size).unwrap() else {
        panic!()
    };
    read_sent_frame(&mut replacement, sent);
    assert!(frames.player_target().is_none());
    assert_eq!(
        frames
            .presented(size)
            .unwrap()
            .layout(320, 480)
            .unwrap()
            .buttons
            .len(),
        8
    );
    live.shutdown();
}

#[test]
fn queued_cover_is_discarded_after_navigation_during_slow_playback() {
    use paperspoon::deck::{Control, Deck, MediaTap};
    use paperspoon::now_playing_provider::FakeChange;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("media.log");
    let deck = Arc::new(Deck::parse(include_str!("../../examples/deck-now-playing.toml")).unwrap());
    let ui = ApplicationUi::new(deck.clone());
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let current = CurrentConnection::default();
    let size = (320, 480);
    let (_, mut peer) = install_hello_connection(&listener, &current, V2PixelFormats::MONO1, size);
    let frames = FrameSender::new(current);
    let ApplicationSend::Sent(sent) = frames.send_application(&ui, size).unwrap() else {
        panic!()
    };
    read_sent_frame(&mut peer, sent);
    let blocked = LiveNowPlaying::new(
        frames.clone(),
        ProviderKind::AppleMusic,
        Duration::from_secs(1),
        path.display().to_string(),
    )
    .forwarding(false);
    let open = MediaTap {
        control: Control::OpenMusic,
        track: None,
    };
    assert_eq!(blocked.widget(0, open.clone()), "disabled");
    assert!(!path.exists());
    let live = LiveNowPlaying::new(
        frames,
        ProviderKind::Fake,
        Duration::from_secs(1),
        path.display().to_string(),
    )
    .forwarding(false);
    let revision = deck.revision();
    assert_eq!(live.widget(revision, open.clone()), "queued");
    live.fake(FakeChange::Slow).unwrap();
    assert_eq!(
        live.widget(
            revision,
            MediaTap {
                control: Control::Next,
                track: Some(("first".into(), 1))
            }
        ),
        "queued"
    );
    let wait = |needle: &str| {
        for _ in 0..250 {
            if std::fs::read_to_string(&path)
                .unwrap_or_default()
                .contains(needle)
            {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("missing {needle}");
    };
    wait("command=OpenMusic");
    assert_eq!(live.widget(revision, open), "queued");
    assert!(deck.navigate(revision, Some("small")));
    live.fake(FakeChange::Normal).unwrap();
    live.fake(FakeChange::Pause).unwrap();
    for _ in 0..250 {
        if live.status().contains("PAUSED") {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(live.status().contains("PAUSED"));
    live.shutdown();
    let records = std::fs::read_to_string(path).unwrap();
    assert_eq!(records.matches("command=OpenMusic").count(), 1);
    assert_eq!(records.matches("provider started").count(), 1);
}

#[test]
fn build_survives_navigation_and_provider_loss_but_remap_revokes_grant() {
    use paperspoon::deck::Deck;
    let source = include_str!("../../examples/deck-workspace.toml");
    let deck = Arc::new(Deck::parse(source).unwrap());
    let service = crate::session::tasks::Tasks::new(deck.clone(), None, true, false).unwrap();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let current = CurrentConnection::default();
    let (token, _peer) = install_connection(&listener, &current);
    let target = token.at_viewport((640, 800));
    service.connect(Some(target.clone()));
    assert!(service.describe().contains("locked"));
    service.control('g', Some(&target));
    deck.publish(1, &Default::default());
    assert_eq!(service.launch("paper.build"), "reserved");
    std::thread::sleep(Duration::from_millis(100));
    deck.publish(0, &Default::default());
    deck.navigate(0, Some("dev"));
    assert_eq!(service.launch("paper.build"), "busy");
    for _ in 0..50 {
        if ApplicationUi::new(deck.clone())
            .layout(640, 800)
            .unwrap()
            .buttons[0]
            .detail
            .as_deref()
            == Some("OK (0)")
        {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    deck.publish(2, &Default::default());
    assert_eq!(
        ApplicationUi::new(deck.clone())
            .layout(640, 800)
            .unwrap()
            .buttons[0]
            .detail
            .as_deref(),
        Some("OK (0)")
    );
    service.install(Deck::parse(&source.replace("col_span = 2", "col_span = 1")).unwrap());
    assert_eq!(service.launch("paper.build"), "locked");
    service.shutdown();
}

#[test]
fn cosmetic_refresh_preserves_contact_and_respects_mode_and_connection() {
    use paperspoon::deck::{Deck, Snapshot, Status};
    let deck = Arc::new(Deck::parse(include_str!("../../examples/deck.toml")).unwrap());
    deck.publish(1, &Snapshot::default());
    let mut ui = ApplicationUi::new(deck.clone());
    let mut input = ApplicationInput::default();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let current = CurrentConnection::default();
    let viewport = (640, 800);
    let formats = V2PixelFormats::MONO1;
    let (_, mut peer) = install_hello_connection(&listener, &current, formats, viewport);
    let sender = FrameSender::new(current.clone());
    input.set_viewport(&mut ui, Some(viewport));
    let pointer = |phase| paper_protocol::V2Pointer::new(phase, 60, 90);
    input.handle_pointer(&mut ui, pointer(V2PointerPhase::Down));
    let ApplicationSend::Sent(first) = sender.send_application(&ui, viewport).unwrap() else {
        panic!()
    };
    read_sent_frame(&mut peer, first);
    let mut state = Snapshot::default();
    for status in [
        Status::Background,
        Status::Focused,
        Status::Hidden,
        Status::Stopped,
    ] {
        state.observe("com.apple.Safari", status);
        assert!(deck.publish(1, &state));
        let ApplicationSend::Sent(next) = sender.refresh_deck().unwrap() else {
            panic!()
        };
        read_sent_frame(&mut peer, next);
        assert!(!deck.publish(1, &state));
        assert!(matches!(
            sender.refresh_deck(),
            Ok(ApplicationSend::Unchanged)
        ));
    }
    let up = pointer(V2PointerPhase::Up);
    assert_eq!(
        input
            .handle_pointer(&mut ui, up)
            .activation
            .unwrap()
            .action_id,
        "net.kovidgoyal.kitty"
    );
    assert!(input.handle_pointer(&mut ui, up).activation.is_none());
    let target = sender.frame_target(PixelFormat::Mono1).unwrap();
    let video = paper_protocol::Mono1Frame::new(640, 800, vec![0; 640 * 800 / 8]).unwrap();
    let sent = sender.send_video_frame(&video, &target).unwrap().unwrap();
    read_sent_frame(&mut peer, sent);
    state.observe("net.kovidgoyal.kitty", Status::Focused);
    deck.publish(1, &state);
    assert!(matches!(
        sender.refresh_deck(),
        Ok(ApplicationSend::Unchanged)
    ));
    let restored = ApplicationUi::new(deck.clone());
    let ApplicationSend::Sent(sent) = sender
        .send_application_to(&restored, viewport, Some(&target))
        .unwrap()
    else {
        panic!()
    };
    let expected =
        paperspoon::application_renderer::render_application(&restored, 640, 800).unwrap();
    assert_eq!(read_sent_frame(&mut peer, sent).2, expected.pixels());
    let (_, _next) = install_hello_connection(&listener, &current, formats, viewport);
    assert!(matches!(
        sender.refresh_deck(),
        Ok(ApplicationSend::NoConnection)
    ));
}

#[test]
fn matching_hello_resends_retained_diagnostic_with_fresh_id() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let current = CurrentConnection::default();
    let frame_sender = FrameSender::new(current.clone());
    let mut ui = ApplicationUi::default();
    let (token, mut first_peer) = install_connection(&listener, &current);
    let border = diagnostic(DiagnosticPattern::Border, 9, 9);

    let first_sent = frame_sender
        .send_diagnostic(border)
        .expect("send border")
        .expect("active connection");
    let first = read_sent_frame(&mut first_peer, first_sent);
    assert_eq!(first.0, 1);
    assert_eq!(first.1, (9, 9));
    assert_eq!(first_sent.application_viewport, None);

    assert!(current.clear_if_current(&token));
    assert_eq!(
        frame_sender
            .send_diagnostic(diagnostic(DiagnosticPattern::Checkerboard, 9, 9))
            .expect("no-connection send"),
        None
    );
    frame_sender
        .send_application(&ui, (0, 9))
        .expect_err("failed encoding must not replace retained frame");

    let broken_client = TcpStream::connect(listener.local_addr().expect("listener address"))
        .expect("connect broken client");
    let (broken_peer, _) = listener.accept().expect("accept broken client");
    current
        .install(&broken_client)
        .expect("install broken connection");
    broken_client
        .shutdown(Shutdown::Both)
        .expect("shut down broken connection");
    drop(broken_peer);
    frame_sender
        .send_diagnostic(diagnostic(DiagnosticPattern::Checkerboard, 9, 9))
        .expect_err("failed write must not replace retained frame");

    let (_token, mut second_peer) = install_connection(&listener, &current);
    let mut input = ApplicationInput::default();
    let mut rendered_viewport = Some((9, 9));
    let resent = replace_hello_frame(
        &frame_sender,
        &mut ui,
        &mut input,
        &mut rendered_viewport,
        (9, 9),
        V2PixelFormats::MONO1,
    )
    .expect("resend retained frame")
    .expect("active replacement connection");
    let second = read_sent_frame(&mut second_peer, resent.sent);

    assert!(resent.retained);
    assert_eq!(resent.sent.application_viewport, None);
    assert!(!input.is_active());
    assert_eq!(rendered_viewport, None);
    assert_eq!(second.0, 2);
    assert_eq!(second.1, first.1);
    assert_eq!(second.2, first.2);
}

#[test]
fn matching_hello_resends_application_and_enables_input() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let current = CurrentConnection::default();
    let frame_sender = FrameSender::new(current.clone());
    let mut ui = ApplicationUi::default();
    let (token, mut first_peer) = install_connection(&listener, &current);

    let first_sent = frame_sender
        .send_application(&ui, (128, 128))
        .expect("send application");
    let ApplicationSend::Sent(first_sent) = first_sent else {
        panic!("expected application frame on active connection");
    };
    let first = read_sent_frame(&mut first_peer, first_sent);
    assert!(current.clear_if_current(&token));

    let (_token, mut second_peer) = install_connection(&listener, &current);
    let mut input = ApplicationInput::default();
    let mut rendered_viewport = None;
    let resent = replace_hello_frame(
        &frame_sender,
        &mut ui,
        &mut input,
        &mut rendered_viewport,
        (128, 128),
        V2PixelFormats::MONO1,
    )
    .expect("resend retained application")
    .expect("active replacement connection");
    let second = read_sent_frame(&mut second_peer, resent.sent);

    assert!(resent.retained);
    assert_eq!(resent.sent.application_viewport, Some((128, 128)));
    assert!(input.is_active());
    assert_eq!(rendered_viewport, Some((128, 128)));
    assert_eq!(second.0, 2);
    assert_eq!(second.1, first.1);
    assert_eq!(second.2, first.2);
}

#[test]
fn mismatched_hello_replaces_retained_frame_with_default_application() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let current = CurrentConnection::default();
    let frame_sender = FrameSender::new(current.clone());
    let mut ui = ApplicationUi::default();
    let (token, mut first_peer) = install_connection(&listener, &current);

    let first_sent = frame_sender
        .send_diagnostic(diagnostic(DiagnosticPattern::Border, 9, 9))
        .expect("send diagnostic")
        .expect("active connection");
    let _ = read_sent_frame(&mut first_peer, first_sent);
    assert!(current.clear_if_current(&token));

    let (_token, mut second_peer) = install_connection(&listener, &current);
    let mut input = ApplicationInput::default();
    let mut rendered_viewport = None;
    let replacement = replace_hello_frame(
        &frame_sender,
        &mut ui,
        &mut input,
        &mut rendered_viewport,
        (128, 128),
        V2PixelFormats::MONO1,
    )
    .expect("render fallback application")
    .expect("active replacement connection");
    let decoded = read_sent_frame(&mut second_peer, replacement.sent);

    assert!(!replacement.retained);
    assert_eq!(replacement.sent.application_viewport, Some((128, 128)));
    assert!(input.is_active());
    assert_eq!(rendered_viewport, Some((128, 128)));
    assert_eq!(decoded.0, 2);
    assert_eq!(decoded.1, (128, 128));
}

#[test]
fn application_frame_replacement_tracks_only_successful_send() {
    let (frame_sender, mut peer) = connected_frame_sender();
    let mut ui = ApplicationUi::default();
    let mut input = ApplicationInput::default();
    let mut rendered_viewport = None;

    let sent = replace_application_frame(
        &frame_sender,
        &mut ui,
        &mut input,
        &mut rendered_viewport,
        (128, 128),
    )
    .expect("send application frame")
    .expect("active connection");
    assert!(input.is_active());
    assert_eq!(rendered_viewport, Some((128, 128)));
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
    assert_eq!(frame.frame_id(), 1);
    assert_eq!((frame.width(), frame.height()), (128, 128));

    replace_application_frame(
        &frame_sender,
        &mut ui,
        &mut input,
        &mut rendered_viewport,
        (0, 128),
    )
    .expect_err("zero-width replacement must fail");
    assert!(!input.is_active());
    assert_eq!(rendered_viewport, None);
}

#[test]
fn pointer_visual_transitions_send_pressed_then_restored_frames() {
    const VIEWPORT: (u16, u16) = (300, 500);
    const POINTER: (u16, u16) = (30, 70);

    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let current = CurrentConnection::default();
    let frame_sender = FrameSender::new(current.clone());
    let (_token, mut peer) = install_connection(&listener, &current);
    let mut ui = ApplicationUi::default();
    let mut input = ApplicationInput::default();
    assert!(!input.set_viewport(&mut ui, Some(VIEWPORT)));

    let ApplicationSend::Sent(initial) = frame_sender
        .send_application(&ui, VIEWPORT)
        .expect("initial application frame")
    else {
        panic!("initial application frame must be sent");
    };
    let (initial_id, initial_frame) = read_sent_owned_frame(&mut peer, initial);
    let Frame::Mono1(initial_frame) = initial_frame else {
        panic!("Mono1 application frame expected");
    };
    assert_eq!(initial_id, 1);
    assert_eq!(
        initial_frame.pixel(POINTER.0, POINTER.1),
        Some(paper_protocol::Mono1Pixel::White)
    );

    let pressed = input.handle_pointer(
        &mut ui,
        paper_protocol::V2Pointer::new(V2PointerPhase::Down, POINTER.0, POINTER.1),
    );
    assert_eq!(pressed.activation, None);
    assert_eq!(pressed.pressed_button, Some(1));
    assert!(pressed.visual_changed);
    let ApplicationSend::Sent(pressed_send) = frame_sender
        .send_application(&ui, VIEWPORT)
        .expect("pressed application frame")
    else {
        panic!("pressed application frame must be sent");
    };
    let (pressed_id, pressed_frame) = read_sent_owned_frame(&mut peer, pressed_send);
    let Frame::Mono1(pressed_frame) = pressed_frame else {
        panic!("Mono1 pressed frame expected");
    };
    assert_eq!(pressed_id, 2);
    assert_eq!(
        pressed_frame.pixel(POINTER.0, POINTER.1),
        Some(paper_protocol::Mono1Pixel::Black)
    );

    let released = input.handle_pointer(
        &mut ui,
        paper_protocol::V2Pointer::new(V2PointerPhase::Up, POINTER.0, POINTER.1),
    );
    assert_eq!(
        released.activation,
        Some(paperspoon::application_input::ApplicationActivation {
            button_id: 1,
            action_id: "media.play_pause".into(),
            intent: paperspoon::deck::Deck::default().capture(1).unwrap(),
        })
    );
    assert_eq!(released.pressed_button, None);
    assert!(released.visual_changed);
    let ApplicationSend::Sent(restored_send) = frame_sender
        .send_application(&ui, VIEWPORT)
        .expect("restored application frame")
    else {
        panic!("restored application frame must be sent");
    };
    let (restored_id, restored_frame) = read_sent_owned_frame(&mut peer, restored_send);
    let Frame::Mono1(restored_frame) = restored_frame else {
        panic!("Mono1 restored frame expected");
    };
    assert_eq!(restored_id, 3);
    assert_eq!(restored_frame.pixels(), initial_frame.pixels());
}

fn connected_application() -> (FrameSender, TcpStream, ApplicationUi, SentFrame) {
    let (frame_sender, peer) = connected_frame_sender();
    let ui = ApplicationUi::default();
    let ApplicationSend::Sent(sent) = frame_sender
        .send_application(&ui, (128, 128))
        .expect("first application render")
    else {
        panic!("first application frame must be sent");
    };
    (frame_sender, peer, ui, sent)
}

#[test]
fn unchanged_application_pixels_skip_without_consuming_an_id() {
    let (frame_sender, mut peer, mut ui, first) = connected_application();
    let first_pixels = read_sent_frame(&mut peer, first).2;
    peer.set_nonblocking(true).expect("nonblocking peer");
    assert!(matches!(
        frame_sender.send_application(&ui, (128, 128)),
        Ok(ApplicationSend::Unchanged)
    ));
    assert_eq!(
        peer.read(&mut [0; 1])
            .expect_err("no duplicate frame")
            .kind(),
        io::ErrorKind::WouldBlock
    );
    assert_eq!(
        frame_sender
            .state
            .lock()
            .expect("frame sender lock")
            .next_frame_id,
        2
    );
    peer.set_nonblocking(false).expect("blocking peer");

    ui.set_status("ready");
    let ApplicationSend::Sent(changed) = frame_sender
        .send_application(&ui, (128, 128))
        .expect("changed application render")
    else {
        panic!("changed application frame must be sent");
    };
    assert_eq!(changed.frame_id, 2);
    assert_ne!(read_sent_frame(&mut peer, changed).2, first_pixels);
}

#[test]
fn application_render_failure_preserves_authoritative_frame_and_id() {
    let (frame_sender, mut peer, mut ui, first) = connected_application();
    read_sent_frame(&mut peer, first);
    let baseline = {
        let state = frame_sender.state.lock().expect("frame sender lock");
        (
            state.next_frame_id,
            state.authoritative.clone(),
            state.last_application_frame.clone(),
        )
    };

    peer.set_nonblocking(true).expect("nonblocking peer");
    ui.set_status("unsupported 😀");
    let error = frame_sender
        .send_application(&ui, (128, 128))
        .expect_err("unsupported glyph must reject replacement frame");
    assert!(error.contains("Status"));
    assert!(error.contains("no bundled glyph"));
    assert_eq!(
        peer.read(&mut [0; 1])
            .expect_err("render failure must not write a frame")
            .kind(),
        io::ErrorKind::WouldBlock
    );

    let state = frame_sender.state.lock().expect("frame sender lock");
    assert_eq!(state.next_frame_id, baseline.0);
    assert_eq!(state.authoritative, baseline.1);
    assert_eq!(state.last_application_frame, baseline.2);
}

#[test]
fn viewport_change_and_diagnostic_switch_force_application_frames() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let current = CurrentConnection::default();
    let frame_sender = FrameSender::new(current.clone());
    let (_token, mut peer) = install_connection(&listener, &current);
    let ui = ApplicationUi::default();

    let ApplicationSend::Sent(first) = frame_sender
        .send_application(&ui, (128, 128))
        .expect("first application frame")
    else {
        panic!("first application frame must be sent");
    };
    read_sent_frame(&mut peer, first);

    let resized = frame_sender
        .send_application_for_viewport_change(&ui, (129, 128))
        .expect("viewport replacement")
        .expect("active connection");
    assert_eq!(read_sent_frame(&mut peer, resized).1, (129, 128));

    let restored = frame_sender
        .send_application_for_viewport_change(&ui, (128, 128))
        .expect("restored viewport")
        .expect("active connection");
    assert_eq!(read_sent_frame(&mut peer, restored).1, (128, 128));

    let diagnostic = frame_sender
        .send_diagnostic(diagnostic(DiagnosticPattern::White, 128, 128))
        .expect("diagnostic frame")
        .expect("active connection");
    read_sent_frame(&mut peer, diagnostic);
    let ApplicationSend::Sent(application) = frame_sender
        .send_application(&ui, (128, 128))
        .expect("return to application")
    else {
        panic!("application after diagnostic must be sent");
    };
    assert_eq!(application.frame_id, 5);
    read_sent_frame(&mut peer, application);
}

#[test]
fn failed_application_send_does_not_advance_baseline_and_hello_resends() {
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("bind listener");
    let current = CurrentConnection::default();
    let frame_sender = FrameSender::new(current.clone());
    let (token, mut first_peer) = install_connection(&listener, &current);
    let mut ui = ApplicationUi::default();
    let ApplicationSend::Sent(first) = frame_sender
        .send_application(&ui, (128, 128))
        .expect("first application frame")
    else {
        panic!("first application frame must be sent");
    };
    let first_pixels = read_sent_frame(&mut first_peer, first).2;

    ui.set_status("changed");
    assert!(current.clear_if_current(&token));
    drop(first_peer);
    let broken_client = TcpStream::connect(listener.local_addr().expect("listener address"))
        .expect("connect broken client");
    let (broken_peer, _) = listener.accept().expect("accept broken client");
    let broken_token = current
        .install(&broken_client)
        .expect("install broken client");
    broken_client
        .shutdown(Shutdown::Both)
        .expect("shut down broken client");
    drop(broken_peer);
    frame_sender
        .send_application(&ui, (128, 128))
        .expect_err("failed socket write");
    let state = frame_sender.state.lock().expect("frame sender lock");
    assert_eq!(state.next_frame_id, 2);
    assert_eq!(
        state
            .last_application_frame
            .as_ref()
            .expect("last successfully sent application frame")
            .pixels(),
        first_pixels
    );
    drop(state);
    assert!(!current.clear_if_current(&broken_token));
    assert!(matches!(
        frame_sender.send_application(&ui, (128, 128)),
        Ok(ApplicationSend::NoConnection)
    ));

    let (_token, mut second_peer) = install_connection(&listener, &current);
    let mut input = ApplicationInput::default();
    let mut rendered_viewport = None;
    let resent = replace_hello_frame(
        &frame_sender,
        &mut ui,
        &mut input,
        &mut rendered_viewport,
        (128, 128),
        V2PixelFormats::MONO1,
    )
    .expect("Hello replacement")
    .expect("active connection");
    assert_eq!(resent.sent.frame_id, 2);
    assert!(input.is_active());
    read_sent_frame(&mut second_peer, resent.sent);
    assert!(matches!(
        frame_sender.send_application(&ui, (128, 128)),
        Ok(ApplicationSend::Unchanged)
    ));
}

#[test]
fn application_input_activates_only_for_frame_matching_reported_viewport() {
    assert_eq!(
        matching_application_viewport((1272, 1624), Some((1272, 1624))),
        Some((1272, 1624))
    );
    assert_eq!(
        matching_application_viewport((800, 600), Some((1272, 1624))),
        None
    );
    assert_eq!(matching_application_viewport((800, 600), None), None);
}
