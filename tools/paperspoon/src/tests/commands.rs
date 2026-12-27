use super::*;

#[cfg(target_os = "macos")]
#[test]
fn operator_restores_application_and_reports_only_successful_frame_changes() {
    let directory = tempfile::tempdir().unwrap();
    let log_path = directory.path().join("paperspoon.log");
    let log_path_string = log_path.to_str().unwrap().to_owned();
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let current = CurrentConnection::default();
    let (token, _peer) =
        install_hello_connection(&listener, &current, V2PixelFormats::MONO1, (128, 128));
    let target = token.at_viewport((128, 128));
    let frame_sender = FrameSender::new(current);
    let live = Arc::new(LiveNowPlaying::new(
        frame_sender.clone(),
        ProviderKind::Fake,
        Duration::from_secs(1),
        log_path_string.clone(),
    ));
    let (application_viewport_tx, viewport_rx) = mpsc::channel();
    let mut operator = Operator {
        frame_sender,
        live: Arc::clone(&live),
        video: crate::video::Video::new(Default::default()),
        application_ui: ApplicationUi::default(),
        application_viewport_tx,
        log_path: log_path_string,
    };
    let mut dispatch = |command| operator.dispatch(command, Some(&target));

    dispatch(OperatorCommand::Provider(ProviderCommand::Status)).unwrap();
    assert!(live.status().contains("inactive"));
    assert_eq!(viewport_rx.try_recv(), Err(mpsc::TryRecvError::Empty));

    dispatch(OperatorCommand::application_frame(128, 128).unwrap()).unwrap();
    assert_eq!(viewport_rx.try_recv(), Ok(Some((128, 128))));

    dispatch(OperatorCommand::application_frame(128, 128).unwrap()).unwrap();
    let gray = diagnostic(DiagnosticPattern::Gray(17), 128, 128);
    assert!(dispatch(OperatorCommand::Frame(gray)).is_err());
    assert_eq!(viewport_rx.try_recv(), Err(mpsc::TryRecvError::Empty));

    assert!(dispatch(OperatorCommand::Provider(ProviderCommand::Refresh)).is_err());
    let white = diagnostic(DiagnosticPattern::White, 129, 128);
    dispatch(OperatorCommand::Frame(white)).unwrap();
    assert!(live.status().contains("inactive"));
    assert_eq!(viewport_rx.try_recv(), Ok(None));
    assert_eq!(viewport_rx.try_recv(), Err(mpsc::TryRecvError::Empty));

    let log = std::fs::read_to_string(log_path).unwrap();
    assert!(log.contains("application frame skipped unchanged width=128 height=128 source=tui"));
    let mut sent = log
        .lines()
        .filter(|line| line.contains("sent diagnostic frame"));
    let record = sent.next().expect("diagnostic log record");
    assert!(record.contains("id=2 pattern=white width=129 height=128"));
    assert!(record.ends_with("source=tui"));
    assert!(sent.next().is_none());
}

#[test]
fn parse_options_keeps_backward_compatible_positional_args() {
    let opts = parse_options(&[
        "paperspoon".to_string(),
        "5581".to_string(),
        "/tmp/paperspoon.log".to_string(),
    ])
    .unwrap();
    assert_eq!(opts.port, 5581);
    assert_eq!(opts.log_path, "/tmp/paperspoon.log");
    assert_eq!(opts.latency_log_path, DEFAULT_LATENCY_LOG_FILE);
    assert_eq!(
        opts.compression.negotiate(Some(v3::Encodings::RAW_ZSTD)),
        Ok(Some(v3::Encodings::RAW_ZSTD))
    );
    assert_eq!(opts.compression.negotiate(None), Ok(None));
    assert!(opts.forward_url);
}

#[test]
fn parse_options_forward_url_default_on() {
    let opts = parse_options(&["paperspoon".to_string()]).unwrap();
    assert!(opts.forward_url);
}

#[test]
fn parse_options_without_forward_url_disables() {
    let opts = parse_options(&["paperspoon".to_string(), "--no-forward-url".to_string()]).unwrap();
    assert!(!opts.forward_url);
}

#[test]
fn parse_options_positional_and_forward_url_coexist() {
    let opts = parse_options(&[
        "paperspoon".to_string(),
        "5582".to_string(),
        "/tmp/x.log".to_string(),
        "--no-forward-url".to_string(),
    ])
    .unwrap();
    assert_eq!(opts.port, 5582);
    assert_eq!(opts.log_path, "/tmp/x.log");
    assert!(!opts.forward_url);
}

#[test]
fn removed_mode_flags_are_rejected_instead_of_becoming_log_paths() {
    for flag in ["--tui", "--no-tui", "--now-playing-helper"] {
        assert_eq!(
            parse_options(&["paperspoon".to_string(), flag.to_string()]).unwrap_err(),
            format!("unknown option {flag}")
        );
    }
}
#[test]
fn simulation_never_defaults_to_music() {
    let options = parse_options(&["paperspoon".into(), "--deck-provider=fake".into()]).unwrap();
    assert!(!options.media_enabled());
}

#[test]
fn parse_options_selects_apple_music_unless_fake_is_requested() {
    let default = parse_options(&["paperspoon".to_string()]).unwrap();
    assert_eq!(default.live_provider, ProviderKind::AppleMusic);

    let fake = parse_options(&[
        "paperspoon".to_string(),
        "5582".to_string(),
        "--now-playing-fake".to_string(),
        "/tmp/host.log".to_string(),
        "--now-playing-progress-ms=250".to_string(),
    ])
    .unwrap();
    assert_eq!(fake.live_provider, ProviderKind::Fake);
    assert_eq!(fake.port, 5582);
    assert_eq!(fake.log_path, "/tmp/host.log");
    assert_eq!(fake.progress_interval, Duration::from_millis(250));
    assert_eq!(
        parse_options(&[
            "paperspoon".to_string(),
            "--now-playing-apple-music".to_string(),
        ])
        .unwrap_err(),
        "unknown option --now-playing-apple-music"
    );
}

#[test]
fn parse_options_accepts_explicit_latency_log() {
    let opts = parse_options(&[
        "paperspoon".to_string(),
        "--latency-log=/tmp/paperspoon-trace.jsonl".to_string(),
    ])
    .unwrap();
    assert_eq!(opts.latency_log_path, "/tmp/paperspoon-trace.jsonl");
}
