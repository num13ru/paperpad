//! Shared playback and artwork workers for visible deck players.

mod embedded;
mod media;
pub(crate) use embedded::Projection;

use media::{artwork_loop, media_loop};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use image::DynamicImage;
use paperspoon::now_playing_provider::{
    FakeChange, FakeMusic, MediaProvider, Playback, PlaybackCommand,
};

use crate::session::frame_sender::FrameSender;
use crate::session::server::FrameTarget;
use paperspoon::operator_log::{self, append_host_log_record};

const MEDIA_QUEUE_CAPACITY: usize = 8;
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub(crate) enum ProviderKind {
    Fake,
    #[default]
    AppleMusic,
}

impl ProviderKind {
    fn create(self) -> Result<Box<dyn MediaProvider>, String> {
        match self {
            Self::Fake => Ok(Box::new(FakeMusic::default())),
            #[cfg(target_os = "macos")]
            Self::AppleMusic => Ok(Box::new(paperspoon::now_playing_provider::AppleMusic)),
            #[cfg(not(target_os = "macos"))]
            Self::AppleMusic => {
                Err("Apple Music requires macOS. Use --now-playing-fake for testing.".into())
            }
        }
    }
}

pub(crate) struct LiveNowPlaying {
    allow_commands: bool,
    provider: ProviderKind,
    progress_interval: Duration,
    frames: FrameSender,
    log_path: String,
    lifecycle: Mutex<()>,
    shutting_down: AtomicBool,
    session: Mutex<Option<Session>>,
}

struct Session {
    shared: Arc<Shared>,
    work: mpsc::SyncSender<MediaWork>,
    workers: [JoinHandle<()>; 2],
}

enum MediaWork {
    Embedded(embedded::Request),
    Resume,
    Fake(FakeChange),
    Refresh,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ArtworkRequest {
    track_id: String,
    track_revision: u64,
    refresh: u64,
}

struct State {
    playback: Playback,
    visible: bool,
    revision: u64,
    track_revision: u64,
    artwork_revision: u64,
    artwork_refresh: u64,
    artwork: Option<Arc<DynamicImage>>,
    error: Option<String>,
}

impl State {
    fn describe(&self) -> String {
        if !self.visible {
            return "Music provider inactive (hidden)".into();
        }
        let last_error = self
            .error
            .as_ref()
            .map_or(String::new(), |error| format!(" error={error}"));
        format!(
            "Music provider active state={} client=deck{last_error}",
            self.playback.label()
        )
    }

    fn new() -> Self {
        Self {
            playback: Playback::Unavailable,
            visible: true,
            revision: 0,
            track_revision: 0,
            artwork_revision: 0,
            artwork_refresh: 0,
            artwork: None,
            error: None,
        }
    }

    fn track_id(&self) -> Option<&str> {
        self.playback.track()?.id.as_deref()
    }

    fn artwork_request(&self) -> Option<ArtworkRequest> {
        Some(ArtworkRequest {
            track_id: self.track_id()?.into(),
            track_revision: self.track_revision,
            refresh: self.artwork_refresh,
        })
    }

    fn apply_artwork(
        &mut self,
        request: &ArtworkRequest,
        artwork: Option<Arc<DynamicImage>>,
    ) -> bool {
        if self.artwork_request().as_ref() != Some(request) {
            return false;
        }
        self.artwork = artwork;
        self.artwork_revision += 1;
        self.revision += 1;
        true
    }

    fn set_playback(&mut self, playback: Playback, now: Instant) -> bool {
        let old = self.playback.track();
        let new = playback.track();
        let track_changed =
            old.and_then(|track| track.id.as_deref()) != new.and_then(|track| track.id.as_deref());
        if track_changed
            || (self.playback.controllable_track().is_some()
                && playback.controllable_track().is_none())
        {
            self.track_revision += 1;
        }
        if track_changed {
            self.artwork = None;
            self.artwork_revision += 1;
        }
        let metadata_changed = metadata_changed(old, new);
        let position_changed = self.position_changed(&playback, now);
        // A fresh anchor can restart progress after an overdue sample.
        let resumes_progress = !self.playback.progress_active(now) && playback.progress_active(now);
        let changed = track_changed
            || metadata_changed
            || position_changed
            || resumes_progress
            || self.playback.label() != playback.label();
        self.playback = playback;
        if changed {
            self.revision += 1;
        }
        changed
    }

    fn position_changed(&self, playback: &Playback, now: Instant) -> bool {
        match (self.playback.position(now), playback.position(now)) {
            (Some(old), Some(new)) if matches!(playback, Playback::Playing(_)) => {
                (old - new).abs() >= 0.4
                    || (!playback.progress_active(now) && old.floor() != new.floor())
            }
            (Some(old), Some(new)) => old != new,
            (None, None) => false,
            _ => true,
        }
    }
}

fn metadata_changed(
    old: Option<&paperspoon::now_playing_provider::Track>,
    new: Option<&paperspoon::now_playing_provider::Track>,
) -> bool {
    match (old, new) {
        (Some(old), Some(new)) => {
            old.title != new.title
                || old.artist != new.artist
                || old.album != new.album
                || old.duration() != new.duration()
                || old.rate != new.rate
                || old.shuffle != new.shuffle
                || old.repeat != new.repeat
        }
        (None, None) => false,
        _ => true,
    }
}

struct Shared {
    cancel: AtomicBool,
    state: Mutex<State>,
    changed: Condvar,
    log_path: String,
}

impl Shared {
    fn log(&self, message: &str) {
        operator_log::info!("{message}");
        append_host_log_record(&self.log_path, message);
    }
}

impl LiveNowPlaying {
    pub(crate) fn new(
        frames: FrameSender,
        provider: ProviderKind,
        progress_interval: Duration,
        log_path: String,
    ) -> Self {
        Self {
            allow_commands: true,
            provider,
            progress_interval,
            frames,
            log_path,
            lifecycle: Mutex::new(()),
            shutting_down: AtomicBool::new(false),
            session: Mutex::new(None),
        }
    }

    pub(crate) fn forwarding(mut self, enabled: bool) -> Self {
        self.allow_commands = enabled || self.provider == ProviderKind::Fake;
        self
    }
    fn ensure(&self) -> Result<(), String> {
        let _lifecycle = self.lifecycle.lock().expect("Now Playing lifecycle");
        if self.shutting_down.load(Ordering::Relaxed) {
            return Err("PaperSpoon is shutting down".into());
        }
        let mut slot = self.session.lock().expect("Now Playing session");
        if let Some(session) = slot.as_ref() {
            let mut state = session.shared.state.lock().unwrap();
            if !state.visible {
                state.visible = true;
                let _ = session.work.try_send(MediaWork::Resume);
            }
            return Ok(());
        }
        let media = self.provider.create()?;
        let artwork = media.artwork_loader();
        let shared = Arc::new(Shared {
            cancel: AtomicBool::new(false),
            state: Mutex::new(State::new()),
            changed: Condvar::new(),
            log_path: self.log_path.clone(),
        });
        let (work, receiver) = mpsc::sync_channel(MEDIA_QUEUE_CAPACITY);
        shared.log("nowplaying provider started");
        let workers = [
            spawn_worker("paperspoon-media", &shared, move |shared| {
                media_loop(&shared, media, receiver)
            }),
            spawn_worker("paperspoon-artwork", &shared, move |shared| {
                artwork_loop(&shared, artwork)
            }),
        ];
        *slot = Some(Session {
            shared,
            work,
            workers,
        });
        Ok(())
    }

    pub(crate) fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::Release);
        let _lifecycle = self.lifecycle.lock().expect("Now Playing lifecycle");
        let session = self.session.lock().expect("Now Playing session").take();
        let Some(Session {
            shared,
            work,
            workers,
        }) = session
        else {
            return;
        };
        {
            let _state = shared.state.lock().expect("Now Playing state");
            shared.cancel.store(true, Ordering::Relaxed);
            shared.changed.notify_all();
        }
        drop(work);
        for worker in workers {
            if worker.join().is_err() {
                operator_log::error!("Now Playing worker stopped unexpectedly");
            }
        }
    }

    pub(crate) fn status(&self) -> String {
        let slot = self.session.lock().expect("Now Playing session");
        let Some(session) = slot.as_ref() else {
            return "Music provider inactive".into();
        };
        let state = session.shared.state.lock().expect("Now Playing state");
        state.describe()
    }

    pub(crate) fn try_status(&self) -> Option<String> {
        let slot = self.session.try_lock().ok()?;
        let Some(session) = slot.as_ref() else {
            return Some("Music provider inactive".into());
        };
        let state = session.shared.state.try_lock().ok()?;
        Some(state.describe())
    }

    pub(crate) fn refresh(&self) -> Result<(), String> {
        self.enqueue(MediaWork::Refresh)
    }

    pub(crate) fn fake(&self, change: FakeChange) -> Result<(), String> {
        if self.provider != ProviderKind::Fake {
            return Err("fake playback changes require --now-playing-fake".into());
        }
        self.enqueue(MediaWork::Fake(change))
    }

    fn enqueue(&self, work: MediaWork) -> Result<(), String> {
        let slot = self.session.lock().expect("Now Playing session");
        slot.as_ref()
            .ok_or("Music provider inactive — open a player page")?
            .work
            .try_send(work)
            .map_err(|error| error.to_string())
    }
}

fn spawn_worker(
    name: &str,
    shared: &Arc<Shared>,
    run: impl FnOnce(Arc<Shared>) + Send + 'static,
) -> JoinHandle<()> {
    let shared = Arc::clone(shared);
    thread::Builder::new()
        .name(name.into())
        .spawn(move || run(shared))
        .expect("spawn Now Playing worker")
}

#[cfg(test)]
mod tests;
