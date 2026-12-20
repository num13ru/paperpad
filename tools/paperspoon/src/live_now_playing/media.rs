//! Live provider polling, command observation, and artwork acquisition.

use std::collections::VecDeque;
use std::sync::{Arc, atomic::Ordering, mpsc};
use std::time::{Duration, Instant};

use image::DynamicImage;
use paperspoon::now_playing_provider::{MediaProvider, Playback, PlaybackCommand};
use paperspoon::operator_log;

use super::{ArtworkRequest, MediaWork, Shared};

const ARTWORK_CACHE_CAPACITY: usize = 8;
const PLAYING_POLL: Duration = Duration::from_secs(1);
const PAUSED_POLL: Duration = Duration::from_secs(2);
const MAX_INACTIVE_POLL: Duration = Duration::from_secs(5);
const COMMAND_OBSERVATION_WINDOW: Duration = Duration::from_secs(5);

pub(super) struct CommandObservation {
    started: Instant,
    command: PlaybackCommand,
    before: Playback,
}

impl CommandObservation {
    pub(super) fn new(started: Instant, command: PlaybackCommand, before: Playback) -> Self {
        Self {
            started,
            command,
            before,
        }
    }

    fn is_expired_at(&self, now: Instant) -> bool {
        now.saturating_duration_since(self.started) >= COMMAND_OBSERVATION_WINDOW
    }

    fn elapsed(&self) -> Duration {
        self.started.elapsed()
    }

    pub(super) fn matches(&self, after: &Playback, now: Instant) -> bool {
        let Some(track) = after.controllable_track() else {
            return false;
        };
        match self.command {
            PlaybackCommand::RevealTrack => false,
            PlaybackCommand::PlayPause => after.label() != self.before.label(),
            PlaybackCommand::Next | PlaybackCommand::Previous => {
                self.before
                    .track()
                    .is_some_and(|before| track.id != before.id)
                    || self
                        .before
                        .position(now)
                        .zip(after.position(now))
                        .is_some_and(|(before, after)| before - after >= 2.0)
            }
            PlaybackCommand::Seek(seconds) => {
                self.before
                    .track()
                    .is_some_and(|before| track.id == before.id)
                    && after
                        .position(now)
                        .is_some_and(|position| (seconds - position).abs() <= 2.0)
            }
            PlaybackCommand::ToggleShuffle => self
                .before
                .track()
                .and_then(|before| before.shuffle)
                .is_some_and(|before| track.shuffle == Some(!before)),
            PlaybackCommand::CycleRepeat => self
                .before
                .track()
                .and_then(|before| before.repeat)
                .is_some_and(|before| track.repeat == Some(before.next())),
        }
    }
}

pub(super) fn media_loop(
    shared: &Shared,
    mut provider: Box<dyn MediaProvider>,
    receiver: mpsc::Receiver<MediaWork>,
) {
    let mut inactive_delay = PAUSED_POLL;
    let mut observe_command: Option<CommandObservation> = None;
    loop {
        if shared.cancel.load(Ordering::Relaxed) {
            return;
        }
        let started = Instant::now();
        let result = provider.sample(&shared.cancel);
        if shared.cancel.load(Ordering::Relaxed) {
            return;
        }
        let delay = apply_sample(
            shared,
            provider.as_ref(),
            &mut inactive_delay,
            &mut observe_command,
            started,
            result,
        );

        match receiver.recv_timeout(delay.saturating_sub(started.elapsed())) {
            Ok(_) if shared.cancel.load(Ordering::Relaxed) => return,
            Ok(MediaWork::Command {
                target_revision,
                track_revision,
                track_id,
                command,
            }) => {
                let Some(before) =
                    current_playback(shared, target_revision, track_revision, &track_id)
                else {
                    continue;
                };
                run_command(
                    shared,
                    provider.as_mut(),
                    &track_id,
                    command,
                    before,
                    &mut observe_command,
                );
            }
            Ok(MediaWork::Embedded(request)) => {
                let resolved = request
                    .validate()
                    .and_then(|tap| shared.state.lock().unwrap().resolve(tap));
                if let Some((before, id, command)) = resolved {
                    run_command(
                        shared,
                        provider.as_mut(),
                        &id,
                        command,
                        before,
                        &mut observe_command,
                    );
                }
            }
            Ok(MediaWork::Fake(change)) => {
                if let Err(error) = provider.simulate(change, Instant::now()) {
                    operator_log::error!("Now Playing simulation: {error}");
                }
            }
            Ok(MediaWork::Refresh) => {
                let mut state = shared.state.lock().expect("Now Playing state");
                state.artwork_refresh += 1;
                shared.changed.notify_all();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        }
    }
}

fn current_playback(
    shared: &Shared,
    target_revision: u64,
    track_revision: u64,
    track_id: &str,
) -> Option<Playback> {
    let state = shared.state.lock().expect("Now Playing state");
    if state.target_revision != target_revision || state.track_revision != track_revision {
        return None;
    }
    let track = state.playback.controllable_track()?;
    (track.id.as_deref() == Some(track_id)).then(|| state.playback.clone())
}

fn run_command(
    shared: &Shared,
    provider: &mut dyn MediaProvider,
    track_id: &str,
    command: PlaybackCommand,
    before: Playback,
    pending: &mut Option<CommandObservation>,
) {
    let started = Instant::now();
    let result = provider.command(track_id, command, &shared.cancel);
    shared.log(&format!(
        "nowplaying command={command:?} elapsed_us={} result={}",
        started.elapsed().as_micros(),
        if result.is_ok() { "ok" } else { "error" },
    ));
    match result {
        Ok(()) if command != PlaybackCommand::RevealTrack => {
            *pending = Some(CommandObservation::new(started, command, before));
        }
        Ok(()) => {}
        Err(error) => {
            operator_log::error!("Now Playing command failed: {error}");
            *pending = None;
        }
    }
}

fn apply_sample(
    shared: &Shared,
    provider: &dyn MediaProvider,
    inactive_delay: &mut Duration,
    observe_command: &mut Option<CommandObservation>,
    started: Instant,
    result: Result<Playback, String>,
) -> Duration {
    let now = Instant::now();
    let mut state = shared.state.lock().expect("Now Playing state");
    let (sample, error) = match result {
        Ok(sample) => (sample, None),
        Err(error) => (state.playback.stale(now), Some(error)),
    };
    let delay = match sample {
        Playback::Playing(_) | Playback::Seeking(_) => PLAYING_POLL,
        Playback::Paused(_) => PAUSED_POLL,
        _ => *inactive_delay,
    };
    if matches!(
        sample,
        Playback::Unavailable | Playback::Stopped | Playback::Stale(_)
    ) {
        *inactive_delay = (*inactive_delay + PLAYING_POLL).min(MAX_INACTIVE_POLL);
    } else {
        *inactive_delay = PAUSED_POLL;
    }
    let changed = state.set_playback(sample, now);
    let observed = observe_command
        .as_ref()
        .filter(|pending| !pending.is_expired_at(now) && pending.matches(&state.playback, now));
    let error_changed = state.error != error;
    state.error = error.clone();
    if changed {
        shared.changed.notify_all();
    }
    drop(state);
    shared.log(&format!(
        "nowplaying sample provider={} elapsed_us={} changed={} result={}",
        provider.name(),
        started.elapsed().as_micros(),
        changed,
        if error.is_some() { "error" } else { "ok" },
    ));
    if error_changed && let Some(error) = error {
        operator_log::error!("Now Playing acquisition: {error}");
    }
    if let Some(pending) = observed {
        let elapsed_us = pending.elapsed().as_micros();
        *observe_command = None;
        shared.log(&format!(
            "nowplaying state change after command elapsed_us={elapsed_us}"
        ));
    } else if observe_command
        .as_ref()
        .is_some_and(|pending| pending.is_expired_at(Instant::now()))
    {
        *observe_command = None;
    }
    delay
}

pub(super) fn artwork_loop(shared: &Shared, mut provider: Box<dyn MediaProvider>) {
    let mut cache: VecDeque<(String, Option<Arc<DynamicImage>>)> = VecDeque::new();
    let mut last_request: Option<ArtworkRequest> = None;
    loop {
        let mut state = shared.state.lock().expect("Now Playing state");
        let request = loop {
            if shared.cancel.load(Ordering::Relaxed) {
                return;
            }
            if let Some(request) = state.artwork_request()
                && last_request.as_ref() != Some(&request)
            {
                break request;
            }
            state = shared.changed.wait(state).expect("Now Playing state");
        };
        drop(state);
        let forced = last_request
            .as_ref()
            .is_some_and(|previous| previous.refresh != request.refresh);
        last_request = Some(request.clone());
        let cached = cache
            .iter()
            .position(|(track_id, _)| *track_id == request.track_id)
            .and_then(|index| cache.remove(index));
        let started = Instant::now();
        let result = match cached {
            Some((_, artwork)) if !forced => Ok(artwork),
            _ => provider
                .artwork(&request.track_id, &shared.cancel)
                .map(|artwork| artwork.map(|artwork| Arc::new(DynamicImage::ImageLuma8(artwork)))),
        };
        if shared.cancel.load(Ordering::Relaxed) {
            return;
        }
        shared.log(&format!(
            "nowplaying artwork elapsed_us={} result={}",
            started.elapsed().as_micros(),
            match &result {
                Ok(Some(_)) => "loaded",
                Ok(None) => "missing",
                Err(_) => "error",
            }
        ));
        let artwork = match result {
            Ok(artwork) => artwork,
            Err(error) => {
                operator_log::error!("Now Playing artwork: {error}");
                continue;
            }
        };
        cache.push_front((request.track_id.clone(), artwork.clone()));
        cache.truncate(ARTWORK_CACHE_CAPACITY);
        let mut state = shared.state.lock().expect("Now Playing state");
        if state.apply_artwork(&request, artwork) {
            shared.changed.notify_all();
        }
    }
}
