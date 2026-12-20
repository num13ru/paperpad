//! A deck presentation of the existing media session. Only the frame sender
//! can establish that a specific client is displaying this widget.
use super::{
    FrameSender, FrameTarget, LiveNowPlaying, MediaWork, Playback, PlaybackCommand, State,
};
use paperspoon::deck::{Deck, Icon, MediaTap, Panel};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Projection {
    last: Option<u64>,
    next: Option<Instant>,
    art: Option<(u64, Arc<Icon>)>,
}
struct Source {
    playback: Playback,
    artwork: Option<Arc<image::DynamicImage>>,
    artwork_revision: u64,
    track_revision: u64,
    revision: u64,
}
impl State {
    fn source(&self) -> Source {
        Source {
            playback: self.playback.clone(),
            artwork: self.artwork.clone(),
            artwork_revision: self.artwork_revision,
            track_revision: self.track_revision,
            revision: self.revision,
        }
    }
}
impl Projection {
    fn hide(&mut self) {
        self.last = None;
        self.next = None
    }
    #[cfg(test)]
    pub(super) fn sample(&mut self, state: &State, now: Instant) -> Option<Panel> {
        self.panel(state.source(), now)
    }
    fn panel(&mut self, state: Source, now: Instant) -> Option<Panel> {
        if self.last == Some(state.revision) && self.next.is_none_or(|t| now < t) {
            return None;
        }
        self.last = Some(state.revision);
        let playback = &state.playback;
        self.next = playback
            .progress_active(now)
            .then(|| now + Duration::from_secs(1));
        if self.art.as_ref().map(|(revision, _)| *revision) != Some(state.artwork_revision) {
            self.art = state
                .artwork
                .as_ref()
                .map(|image| (state.artwork_revision, Icon::artwork(image)));
        }
        let track = playback.controllable_track();
        let progress = track
            .and_then(|t| Some((playback.position(now)? / t.duration()? * 65535.0).round() as u16));
        let title = track
            .map(|t| t.title.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(playback.label())
            .to_owned();
        let artist = track.and_then(|t| t.artist.clone()).unwrap_or_default();
        Some(Panel {
            title,
            artist,
            track: track.and_then(|t| Some((t.id.clone()?, state.track_revision))),
            playing: matches!(playback, Playback::Playing(_)),
            progress,
            art: self.art.as_ref().map(|(_, art)| art.clone()),
        })
    }
}
impl LiveNowPlaying {
    pub(crate) fn update_widget(&self, projection: &mut Projection, deck: &Deck) {
        if self.frames.player_target().is_none() {
            projection.hide();
            return;
        }
        if self.ensure(false).is_err() {
            return;
        }
        let source = self.session.lock().unwrap().as_ref().and_then(|session| {
            let state = session.shared.state.lock().unwrap();
            state.target.is_none().then(|| state.source())
        });
        if let Some(source) = source
            && let Some(panel) = projection.panel(source, Instant::now())
        {
            deck.player(panel);
        }
    }
}

pub(super) struct Request {
    frames: FrameSender,
    target: FrameTarget,
    revision: u64,
    tap: MediaTap,
}
impl Request {
    pub(super) fn validate(self) -> Option<MediaTap> {
        let (target, revision) = self.frames.player_target()?;
        if !self.target.is_same(&target) || revision != self.revision {
            return None;
        }
        Some(self.tap)
    }
}
impl State {
    pub(super) fn resolve(&self, tap: MediaTap) -> Option<(Playback, String, PlaybackCommand)> {
        let command = self.embedded_command(&tap)?;
        Some((self.playback.clone(), tap.track.0, command))
    }
    pub(super) fn embedded_command(&self, tap: &MediaTap) -> Option<PlaybackCommand> {
        let track = self.playback.controllable_track()?;
        if self.target.is_some()
            || self.track_revision != tap.track.1
            || track.id.as_ref() != Some(&tap.track.0)
        {
            return None;
        }
        Some(match tap.seek {
            Some(value) => {
                self.playback.position(Instant::now())?;
                PlaybackCommand::Seek(track.duration()? * (f64::from(value) / 65535.0))
            }
            None => PlaybackCommand::PlayPause,
        })
    }
}
impl LiveNowPlaying {
    pub(crate) fn widget(&self, revision: u64, tap: MediaTap) -> &'static str {
        if !self.allow_commands {
            return "disabled";
        }
        let Some((target, current)) = self.frames.player_target() else {
            return "hidden";
        };
        if current != revision {
            return "stale";
        }
        let request = Request {
            target,
            frames: self.frames.clone(),
            revision,
            tap,
        };
        if self.enqueue(MediaWork::Embedded(request)).is_ok() {
            "queued"
        } else {
            "unavailable"
        }
    }
}
