use super::media::CommandObservation;
use super::*;
use crate::session::server::CurrentConnection;
use paper_protocol::V2PixelFormats;
use paperspoon::now_playing_provider::RepeatMode;
use std::net::{TcpListener, TcpStream};

#[test]
fn embedded_clock_and_controls() {
    let (mut state, mut fake, now) = connected();
    state.set_target(None);
    let mut display = embedded::Projection::default();
    let initial = display.sample(&state, now).unwrap();
    assert!(
        display
            .sample(&state, now + Duration::from_millis(999))
            .is_none()
    );
    assert!(
        display
            .sample(&state, now + Duration::from_secs(1))
            .is_some()
    );
    let mut tap = paperspoon::deck::MediaTap {
        track: initial.track.unwrap(),
        seek: Some(0),
    };
    assert_eq!(
        state.embedded_command(&tap),
        Some(PlaybackCommand::Seek(0.0))
    );
    tap.seek = Some(u16::MAX);
    assert_eq!(
        state.embedded_command(&tap),
        state
            .playback
            .track()
            .unwrap()
            .duration()
            .map(PlaybackCommand::Seek)
    );
    fake.change(FakeChange::Next, now);
    state.set_playback(fake.sample_at(now).unwrap(), now);
    assert!(state.embedded_command(&tap).is_none());
    fake.change(FakeChange::Pause, now);
    state.set_playback(fake.sample_at(now).unwrap(), now);
    assert!(display.sample(&state, now).is_some());
    assert!(
        display
            .sample(&state, now + Duration::from_secs(60))
            .is_none()
    );
}

fn connected() -> (State, FakeMusic, Instant) {
    let listener = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let _client = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
    let (server, _) = listener.accept().unwrap();
    let current = CurrentConnection::default();
    current
        .install_for_hello(&server, V2PixelFormats::GRAY8, (320, 480))
        .unwrap();
    let mut state = State::new(Some(current.frame_target(PixelFormat::Gray8).unwrap()));
    let provider = FakeMusic::default();
    let now = Instant::now();
    state.set_playback(provider.sample_at(now).unwrap(), now);
    state.visible_track = state.track_id().map(str::to_string);
    (state, provider, now)
}

#[test]
fn paired_release_dispatches_once_and_outside_or_duplicate_contact_cancels() {
    let (mut state, _, _) = connected();
    let down = V2Pointer::new(V2PointerPhase::Down, 159, 398);
    let up = V2Pointer::new(V2PointerPhase::Up, 159, 398);
    assert!(state.pointer(up).is_none());
    assert!(state.pointer(down).is_none());
    assert!(matches!(
        state.pointer(up),
        Some(MediaWork::Command {
            command: PlaybackCommand::PlayPause,
            ..
        })
    ));
    assert!(state.pointer(up).is_none());
    state.pointer(down);
    assert!(
        state
            .pointer(V2Pointer::new(V2PointerPhase::Up, 159, 10))
            .is_none()
    );
    state.pointer(down);
    state.pointer(down);
    assert!(state.pointer(up).is_none());
}

#[test]
fn cover_tap_reveals_the_current_track_without_repainting() {
    let (mut state, mut provider, now) = connected();
    let down = V2Pointer::new(V2PointerPhase::Down, 160, 35);
    let up = V2Pointer::new(V2PointerPhase::Up, 160, 35);
    let revision = state.revision;
    assert!(state.pointer(up).is_none());
    assert!(state.pointer(down).is_none());
    assert!(
        state
            .pointer(V2Pointer::new(V2PointerPhase::Up, 5, 35))
            .is_none()
    );
    assert!(state.pointer(down).is_none());
    assert!(matches!(
        state.pointer(up),
        Some(MediaWork::Command {
            command: PlaybackCommand::RevealTrack,
            ..
        })
    ));
    assert!(state.pointer(up).is_none());
    assert_eq!(state.revision, revision);

    state.pointer(down);
    provider.change(FakeChange::Next, now);
    state.set_playback(provider.sample_at(now).unwrap(), now);
    assert!(state.pointer(up).is_none());
}

#[test]
fn track_or_connection_change_invalidates_armed_seek_and_outdated_artwork() {
    let (mut state, mut provider, now) = connected();
    let down = V2Pointer::new(V2PointerPhase::Down, 45, 341);
    let up = V2Pointer::new(V2PointerPhase::Up, 309, 341);
    let old_art = state.artwork_request().unwrap();
    state.pointer(down);
    assert!(matches!(
        state.pointer(up),
        Some(MediaWork::Command {
            command: PlaybackCommand::Seek(180.0),
            ..
        })
    ));
    state.pointer(down);
    provider.change(FakeChange::Next, now);
    state.set_playback(provider.sample_at(now).unwrap(), now);
    assert!(state.pointer(up).is_none());
    assert!(!state.apply_artwork(&old_art, None));

    state.visible_track = state.track_id().map(str::to_string);
    let target = state.target.clone();
    state.pointer(down);
    state.set_target(None);
    state.set_target(target);
    assert!(state.pointer(up).is_none());
    assert!(state.visible_track.is_none());
}

#[test]
fn mode_buttons_dispatch_and_reconcile_while_paused() {
    let (mut state, mut provider, now) = connected();
    provider.change(FakeChange::Pause, now);
    state.set_playback(provider.sample_at(now).unwrap(), now);
    for (x, command, shuffle, repeat) in [
        (80, PlaybackCommand::ToggleShuffle, true, RepeatMode::Off),
        (240, PlaybackCommand::CycleRepeat, true, RepeatMode::All),
        (240, PlaybackCommand::CycleRepeat, true, RepeatMode::One),
        (240, PlaybackCommand::CycleRepeat, true, RepeatMode::Off),
        (80, PlaybackCommand::ToggleShuffle, false, RepeatMode::Off),
    ] {
        let down = V2Pointer::new(V2PointerPhase::Down, x, 450);
        let up = V2Pointer::new(V2PointerPhase::Up, x, 450);
        assert!(state.pointer(down).is_none());
        let Some(MediaWork::Command {
            track_id,
            command: resolved,
            ..
        }) = state.pointer(up)
        else {
            panic!("no mode change resolved");
        };
        assert_eq!(resolved, command);
        assert!(state.pointer(up).is_none());
        let observation = CommandObservation::new(now, command, state.playback.clone());
        assert!(!observation.matches(&state.playback, now));
        provider
            .command(&track_id, resolved, &AtomicBool::new(false))
            .unwrap();
        let sample = provider.sample_at(now).unwrap();
        assert!(observation.matches(&sample, now));
        assert!(state.set_playback(sample, now));
        let track = state.playback.controllable_track().unwrap();
        assert_eq!(track.shuffle, Some(shuffle));
        assert_eq!(track.repeat, Some(repeat));
        assert_eq!(state.playback.label(), "PAUSED");
    }
    let Playback::Paused(mut track) = state.playback.clone() else {
        panic!()
    };
    track.shuffle = None;
    track.repeat = None;
    assert!(state.set_playback(Playback::Paused(track), now));
    for x in [80, 240] {
        assert!(
            state
                .pointer(V2Pointer::new(V2PointerPhase::Down, x, 450))
                .is_none()
        );
        assert!(
            state
                .pointer(V2Pointer::new(V2PointerPhase::Up, x, 450))
                .is_none()
        );
    }
}

#[test]
fn polling_steady_pause_does_not_invalidate_frames_but_external_seek_does() {
    let now = Instant::now();
    let mut state = State::new(None);
    let mut provider = FakeMusic::default();
    provider.change(FakeChange::Pause, now);
    assert!(state.set_playback(provider.sample_at(now).unwrap(), now));
    let later = now + Duration::from_secs(2);
    assert!(!state.set_playback(provider.sample_at(later).unwrap(), later));
    provider.change(FakeChange::Seek(115.0), later);
    assert!(state.set_playback(provider.sample_at(later).unwrap(), later));
    let stale = state.playback.stale(later);
    assert!(state.set_playback(stale, later));
    assert!(!LiveControl::Seek.enabled(&state.playback));
    assert!(state.set_playback(provider.sample_at(later).unwrap(), later));
}
