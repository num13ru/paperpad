//! A deck presentation of the existing media session. Only the frame sender
//! can establish that a specific client is displaying this widget.
use super::{
    FrameSender, FrameTarget, LiveNowPlaying, MediaWork, Playback, PlaybackCommand, State,
};
use paperspoon::deck::{Control, Deck, MediaTap, Panel};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(crate) struct Projection {
    layout: Option<(u64, u64)>,
    last: Option<u64>,
    timeline: bool,
    next: Option<Instant>,
    sizes: Vec<u16>,
    art_revision: Option<u64>,
    art: Vec<Arc<image::GrayImage>>,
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
    #[cfg(test)]
    pub(super) fn sample(
        &mut self,
        state: &State,
        now: Instant,
        timeline: bool,
        step: Duration,
    ) -> Option<Panel> {
        if self.timeline != timeline {
            self.configure(vec![336, 550], timeline);
        }
        let source = self.due(state, now)?;
        Some(self.panel(source, now, step))
    }
    fn hide(&mut self) {
        self.layout = None;
        self.last = None;
        self.next = None
    }
    // A presentation epoch changes when the app regains the display. The deck
    // revision changes on navigation or remapping, including same-sized pages.
    fn bind(
        &mut self,
        layout: (u64, u64),
        resolve: impl FnOnce() -> Option<(Vec<u16>, bool)>,
    ) -> Option<()> {
        if self.layout != Some(layout) {
            let (sizes, timeline) = resolve()?;
            self.configure(sizes, timeline);
            self.layout = Some(layout);
        }
        Some(())
    }
    fn configure(&mut self, sizes: Vec<u16>, timeline: bool) {
        if self.sizes != sizes {
            self.sizes = sizes;
            self.art_revision = None;
        }
        self.timeline = timeline;
        self.last = None;
    }
    fn due(&self, state: &State, now: Instant) -> Option<Source> {
        (self.last != Some(state.revision) || self.next.is_some_and(|t| now >= t))
            .then(|| state.source())
    }
    fn panel(&mut self, state: Source, now: Instant, interval: Duration) -> Panel {
        self.last = Some(state.revision);
        let playback = &state.playback;
        let track = playback.controllable_track();
        let position = playback.position(now);
        let timing = track.and_then(|t| Some((position?, t.duration()?)));
        self.next = (self.timeline && timing.is_some() && playback.progress_active(now))
            .then(|| now + interval);
        if self.art_revision != Some(state.artwork_revision) {
            self.art_revision = Some(state.artwork_revision);
            self.art.clear();
            if let Some(image) = &state.artwork {
                for &side in &self.sizes {
                    self.art.push(Arc::new(Panel::prepare_cover(image, side)));
                }
            }
        }
        let progress =
            timing.map(|(position, duration)| (position / duration * 65535.0).round() as u16);
        let title = track
            .map(|t| t.title.as_str())
            .filter(|s| !s.is_empty())
            .unwrap_or(playback.label())
            .to_owned();
        let artist = track.and_then(|t| t.artist.clone()).unwrap_or_default();
        Panel {
            title,
            artist,
            track: track.and_then(|t| Some((t.id.clone()?, state.track_revision))),
            playing: matches!(playback, Playback::Playing(_)),
            progress,
            album: track.and_then(|t| t.album.clone()).unwrap_or_default(),
            elapsed: timing.map(|(p, _)| p as u64),
            remaining: timing.map(|(p, d)| (d - p).ceil() as u64),
            shuffle: track.and_then(|t| t.shuffle),
            repeat: track.and_then(|t| t.repeat),
            artwork_revision: state.artwork_revision,
            art: self.art.clone(),
        }
    }
    fn refresh(&mut self, shared: &super::Shared, interval: Duration) -> Option<(u64, Panel)> {
        let now = Instant::now();
        let source = self.due(&shared.state.lock().unwrap(), now)?;
        let version = source.revision;
        let preparing = self.art_revision != Some(source.artwork_revision);
        let panel = self.panel(source, now, interval);
        if preparing && !panel.art.is_empty() {
            shared.log(&format!("nowplaying prepared sizes={:?}", self.sizes));
        }
        Some((version, panel))
    }
}
impl LiveNowPlaying {
    pub(crate) fn update_widget(&self, projection: &mut Projection, deck: &Deck) {
        let Some((target, revision, epoch)) = self.frames.player_target() else {
            if let Some(session) = self.session.lock().unwrap().as_ref() {
                session.shared.state.lock().unwrap().visible = false;
            }
            projection.hide();
            return;
        };
        let bound = projection.bind((epoch, revision), || {
            let ui = self.frames.presented(target.viewport())?;
            self.ensure().ok()?;
            Some(ui.player_sizes(target.viewport()))
        });
        if bound.is_none() {
            return;
        }
        let Some(shared) = self
            .session
            .lock()
            .unwrap()
            .as_ref()
            .map(|s| s.shared.clone())
        else {
            return;
        };
        let Some((version, panel)) = projection.refresh(&shared, self.progress_interval) else {
            return;
        };
        if shared.state.lock().unwrap().revision != version
            || !self
                .frames
                .player_target()
                .is_some_and(|(t, r, e)| e == epoch && r == revision && t.is_same(&target))
        {
            projection.hide();
            return;
        }
        deck.player(panel);
    }
}

pub(super) struct Request {
    epoch: u64,
    frames: FrameSender,
    target: FrameTarget,
    revision: u64,
    tap: MediaTap,
}
impl Request {
    pub(super) fn validate(self) -> Option<MediaTap> {
        let (target, revision, epoch) = self.frames.player_target()?;
        if epoch != self.epoch || !self.target.is_same(&target) || revision != self.revision {
            return None;
        }
        Some(self.tap)
    }
}
impl State {
    pub(super) fn resolve(&self, tap: MediaTap) -> Option<(Playback, String, PlaybackCommand)> {
        let current = self
            .playback
            .controllable_track()
            .and_then(|t| t.id.as_ref());
        let id = tap
            .track
            .filter(|(id, r)| Some(id) == current && *r == self.track_revision)
            .map(|t| t.0);
        if tap.control == Control::OpenMusic {
            return Some((
                self.playback.clone(),
                id.unwrap_or_default(),
                PlaybackCommand::OpenMusic,
            ));
        }
        let track = self.playback.controllable_track()?;
        let command = match tap.control {
            Control::Previous => PlaybackCommand::Previous,
            Control::Next => PlaybackCommand::Next,
            Control::PlayPause(was) if was == matches!(self.playback, Playback::Playing(_)) => {
                PlaybackCommand::PlayPause(was)
            }
            Control::Shuffle(was) if track.shuffle == Some(was) => {
                PlaybackCommand::ToggleShuffle(was)
            }
            Control::Repeat(was) if track.repeat == Some(was) => PlaybackCommand::CycleRepeat(was),
            Control::Seek(value) => {
                self.playback.position(Instant::now())?;
                PlaybackCommand::Seek(track.duration()? * (f64::from(value) / 65535.0))
            }
            _ => return None,
        };
        Some((self.playback.clone(), id?, command))
    }
}
impl LiveNowPlaying {
    pub(crate) fn widget(&self, revision: u64, tap: MediaTap) -> &'static str {
        if !self.allow_commands {
            return "disabled";
        }
        let Some((target, current, epoch)) = self.frames.player_target() else {
            return "hidden";
        };
        if current != revision {
            return "stale";
        }
        // A cover may be tapped before the deck worker's first observation.
        if self.ensure().is_err() {
            return "unavailable";
        }
        let request = Request {
            epoch,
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
