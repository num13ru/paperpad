use super::media::CommandObservation;
use super::*;
use paperspoon::deck::{Control, MediaTap};
use paperspoon::now_playing_provider::RepeatMode;

#[test]
fn shared_deadline_reuses_art_and_stops_without_a_visible_clock() {
    let (mut state, mut fake, now) = sample();
    let request = state.artwork_request().unwrap();
    let art = DynamicImage::ImageLuma8(image::GrayImage::new(480, 240));
    assert!(state.apply_artwork(&request, Some(Arc::new(art))));
    let mut projection = Projection::default();
    let step = Duration::from_millis(250);
    let first = projection.sample(&state, now, true, step).unwrap();
    assert_eq!(first.art[0].dimensions(), (336, 168));
    assert_eq!(first.art[1].dimensions(), (550, 275));
    assert!(
        projection
            .sample(&state, now + step - Duration::from_millis(1), true, step)
            .is_none()
    );
    let second = projection.sample(&state, now + step, true, step).unwrap();
    assert_ne!(first.progress, second.progress);
    for (a, b) in first.art.iter().zip(&second.art) {
        assert!(Arc::ptr_eq(a, b));
    }
    projection.sample(&state, now + step, false, step).unwrap();
    assert!(
        projection
            .sample(&state, now + step * 2, false, step)
            .is_none()
    );
    for change in [FakeChange::Pause, FakeChange::Fail, FakeChange::Recover] {
        fake.change(change, now);
        state.set_playback(
            fake.sample_at(now)
                .unwrap_or_else(|_| state.playback.stale(now)),
            now,
        );
        let panel = projection.sample(&state, now, true, step).unwrap();
        assert_eq!(panel.track.is_none(), change == FakeChange::Fail);
        assert!(projection.sample(&state, now + step, true, step).is_none());
    }
}

#[test]
fn open_music_is_independent_of_playback() {
    let (mut state, mut fake, now) = sample();
    let mut track = state.playback.track().unwrap().clone();
    let paused = Playback::Paused(track.clone());
    track.id = None;
    for (playback, expected) in [
        (state.playback.clone(), "first"),
        (paused, "first"),
        (Playback::Playing(track), ""),
        (Playback::Stopped, ""),
    ] {
        state.set_playback(playback, now);
        let tap = MediaTap {
            control: Control::OpenMusic,
            track: Some(("first".into(), state.track_revision)),
        };
        let (_, id, command) = state.resolve(tap).unwrap();
        assert_eq!(id, expected);
        assert_eq!(command, PlaybackCommand::OpenMusic);
        let before = fake.sample_at(now).unwrap();
        fake.command(&id, command, &AtomicBool::new(false)).unwrap();
        let after = fake.sample_at(now).unwrap();
        assert_eq!(before.label(), after.label());
        assert_eq!(before.position(now), after.position(now));
    }
}
fn sample() -> (State, FakeMusic, Instant) {
    let now = Instant::now();
    let provider = FakeMusic::default();
    let mut state = State::new();
    state.set_playback(provider.sample_at(now).unwrap(), now);
    (state, provider, now)
}
#[test]
fn revision_guards_seek_and_art_but_only_suppresses_reveal() {
    let (mut state, mut fake, now) = sample();
    let request = state.artwork_request().unwrap();
    let mut tap = MediaTap {
        track: Some(("first".into(), state.track_revision)),
        control: Control::Seek(0),
    };
    for (value, position) in [(0, 0.), (65535, 180.)] {
        tap.control = Control::Seek(value);
        assert_eq!(
            state.resolve(tap.clone()).unwrap().2,
            PlaybackCommand::Seek(position)
        );
    }
    for _ in 0..3 {
        fake.change(FakeChange::Next, now);
        state.set_playback(fake.sample_at(now).unwrap(), now);
    }
    assert_eq!(state.track_id(), Some("first"));
    assert!(state.resolve(tap.clone()).is_none());
    assert!(!state.apply_artwork(&request, None));
    tap.control = Control::OpenMusic;
    for playback in [
        state.playback.clone(),
        Playback::Stopped,
        Playback::Unavailable,
    ] {
        state.set_playback(playback, now);
        let (_, id, command) = state.resolve(tap.clone()).unwrap();
        assert!(id.is_empty());
        assert_eq!(command, PlaybackCommand::OpenMusic);
    }
}
#[test]
fn observed_modes_cancel_old_toggles() {
    let (mut state, mut fake, now) = sample();
    fake.change(FakeChange::Pause, now);
    state.set_playback(fake.sample_at(now).unwrap(), now);
    for control in [
        Control::Shuffle(false),
        Control::Repeat(RepeatMode::Off),
        Control::Repeat(RepeatMode::All),
        Control::Repeat(RepeatMode::One),
        Control::PlayPause(false),
    ] {
        let tap = MediaTap {
            track: Some(("first".into(), state.track_revision)),
            control,
        };
        let (before, id, command) = state.resolve(tap.clone()).unwrap();
        let observation = CommandObservation::new(now, command, before);
        fake.command(&id, command, &AtomicBool::new(false)).unwrap();
        state.set_playback(fake.sample_at(now).unwrap(), now);
        assert!(observation.matches(&state.playback, now));
        assert!(state.resolve(tap).is_none());
    }
}

#[test]
fn polling_steady_pause_does_not_invalidate_frames_but_external_seek_does() {
    let now = Instant::now();
    let mut state = State::new();
    let mut provider = FakeMusic::default();
    provider.change(FakeChange::Pause, now);
    assert!(state.set_playback(provider.sample_at(now).unwrap(), now));
    let later = now + Duration::from_secs(2);
    assert!(!state.set_playback(provider.sample_at(later).unwrap(), later));
    provider.change(FakeChange::Seek(115.0), later);
    assert!(state.set_playback(provider.sample_at(later).unwrap(), later));
    let stale = state.playback.stale(later);
    assert!(state.set_playback(stale, later));
    assert!(state.playback.controllable_track().is_none());
    assert!(state.set_playback(provider.sample_at(later).unwrap(), later));
}
