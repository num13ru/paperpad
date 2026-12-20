//! Owns the live mode and coordinates media, artwork, and framebuffer workers.

mod embedded;
mod media;
pub(crate) use embedded::Projection;
mod render;

use media::{artwork_loop, media_loop};
use render::render_loop;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use image::DynamicImage;
use paper_protocol::{PixelFormat, V2Pointer, V2PointerPhase};
use paperspoon::now_playing_provider::{
    FakeChange, FakeMusic, MediaProvider, Playback, PlaybackCommand,
};
use paperspoon::now_playing_renderer::{LiveControl, LiveLayout};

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
    fullscreen: AtomicBool,
    embedded: AtomicBool,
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
    workers: [JoinHandle<()>; 3],
}

enum MediaWork {
    Embedded(embedded::Request),
    Command {
        target_revision: u64,
        track_revision: u64,
        track_id: String,
        command: PlaybackCommand,
    },
    Fake(FakeChange),
    Refresh,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ArtworkRequest {
    track_id: String,
    track_revision: u64,
    refresh: u64,
}

struct Armed {
    track_id: String,
    control: LiveControl,
}

enum Contact {
    Idle,
    Armed(Armed),
    Cancelled,
}

impl Contact {
    fn armed(&self) -> Option<&Armed> {
        match self {
            Self::Armed(armed) => Some(armed),
            _ => None,
        }
    }

    fn pressed_control(&self) -> Option<LiveControl> {
        self.armed()
            .map(|armed| armed.control)
            .filter(|control| *control != LiveControl::Cover)
    }
}

struct State {
    playback: Playback,
    target: Option<FrameTarget>,
    target_revision: u64,
    visible_track: Option<String>,
    contact: Contact,
    revision: u64,
    track_revision: u64,
    artwork_revision: u64,
    artwork_refresh: u64,
    artwork: Option<Arc<DynamicImage>>,
    error: Option<String>,
}

impl State {
    fn describe(&self, fullscreen: bool) -> String {
        let client = if !fullscreen {
            "deck"
        } else if self.target.is_some() {
            "Gray8 connected"
        } else {
            "waiting for Gray8"
        };
        let last_error = self
            .error
            .as_ref()
            .map_or(String::new(), |error| format!(" error={error}"));
        format!(
            "Now Playing active state={} client={client}{last_error}",
            self.playback.label()
        )
    }

    fn new(target: Option<FrameTarget>) -> Self {
        Self {
            playback: Playback::Unavailable,
            target,
            target_revision: 0,
            visible_track: None,
            contact: Contact::Idle,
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

    fn set_target(&mut self, target: Option<FrameTarget>) -> bool {
        let same = match (&self.target, &target) {
            (Some(old), Some(new)) => old.is_same(new),
            (None, None) => true,
            _ => false,
        };
        if same {
            return false;
        }
        self.target = target;
        self.target_revision += 1;
        self.visible_track = None;
        self.contact = Contact::Idle;
        self.revision += 1;
        true
    }

    fn set_playback(&mut self, playback: Playback, now: Instant) -> bool {
        let old = self.playback.track();
        let new = playback.track();
        let track_changed =
            old.and_then(|track| track.id.as_deref()) != new.and_then(|track| track.id.as_deref());
        if track_changed {
            self.track_revision += 1;
            self.artwork = None;
            self.artwork_revision += 1;
            self.contact = Contact::Idle;
        }
        let invalid_arm = self
            .contact
            .armed()
            .is_some_and(|armed| !armed.control.enabled(&playback));
        if invalid_arm {
            self.contact = Contact::Cancelled;
        }
        let metadata_changed = metadata_changed(old, new);
        let position_changed = self.position_changed(&playback, now);
        // A fresh anchor can restart progress after an overdue sample.
        let resumes_progress = !self.playback.progress_active(now) && playback.progress_active(now);
        let changed = track_changed
            || invalid_arm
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

    fn pointer(&mut self, pointer: V2Pointer) -> Option<MediaWork> {
        let layout = LiveLayout::new(self.target.as_ref()?.viewport());
        let control = layout.control_at(pointer.x(), pointer.y());
        match pointer.phase() {
            V2PointerPhase::Down => {
                let pressed = self.contact.pressed_control();
                let track_id = self
                    .track_id()
                    .filter(|id| Some(*id) == self.visible_track.as_deref());
                let enabled = control.filter(|control| control.enabled(&self.playback));
                self.contact = match (track_id, enabled, &self.contact) {
                    (Some(track_id), Some(control), Contact::Idle) => Contact::Armed(Armed {
                        track_id: track_id.into(),
                        control,
                    }),
                    _ => Contact::Cancelled,
                };
                if pressed != self.contact.pressed_control() {
                    self.revision += 1;
                }
                None
            }
            V2PointerPhase::Up => {
                let Contact::Armed(armed) = std::mem::replace(&mut self.contact, Contact::Idle)
                else {
                    return None;
                };
                if armed.control != LiveControl::Cover {
                    self.revision += 1;
                }
                if control != Some(armed.control) || self.track_id() != Some(&armed.track_id) {
                    return None;
                }
                Some(MediaWork::Command {
                    target_revision: self.target_revision,
                    track_revision: self.track_revision,
                    track_id: armed.track_id,
                    command: layout.command(armed.control, pointer.x(), &self.playback)?,
                })
            }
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
            fullscreen: AtomicBool::new(false),
            embedded: AtomicBool::new(false),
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
    pub(crate) fn start(&self) -> Result<(), String> {
        self.ensure(true)
    }
    fn ensure(&self, fullscreen: bool) -> Result<(), String> {
        let _lifecycle = self.lifecycle.lock().expect("Now Playing lifecycle");
        if self.shutting_down.load(Ordering::Relaxed) {
            return Err("PaperSpoon is shutting down".into());
        }
        let mut slot = self.session.lock().expect("Now Playing session");
        if let Some(session) = slot.as_ref() {
            if fullscreen {
                self.frames.set_live_active(true);
                self.fullscreen.store(true, Ordering::Release);
                let mut state = session.shared.state.lock().unwrap();
                if state.set_target(self.target()) {
                    session.shared.changed.notify_all()
                }
            } else {
                self.embedded.store(true, Ordering::Release)
            }
            return Ok(());
        }
        let media = self.provider.create()?;
        let artwork = self.provider.create()?;
        let shared = Arc::new(Shared {
            cancel: AtomicBool::new(false),
            state: Mutex::new(State::new(if fullscreen { self.target() } else { None })),
            changed: Condvar::new(),
            log_path: self.log_path.clone(),
        });
        let (work, receiver) = mpsc::sync_channel(MEDIA_QUEUE_CAPACITY);
        self.fullscreen.store(fullscreen, Ordering::Release);
        self.embedded.store(!fullscreen, Ordering::Release);
        self.frames.set_live_active(fullscreen);
        let workers = [
            spawn_worker("paperspoon-media", &shared, move |shared| {
                media_loop(&shared, media, receiver)
            }),
            spawn_worker("paperspoon-artwork", &shared, move |shared| {
                artwork_loop(&shared, artwork)
            }),
            spawn_worker("paperspoon-now-playing", &shared, {
                let frames = self.frames.clone();
                let interval = self.progress_interval;
                move |shared| render_loop(&shared, &frames, interval)
            }),
        ];
        *slot = Some(Session {
            shared,
            work,
            workers,
        });
        Ok(())
    }

    pub(crate) fn stop(&self) -> bool {
        let _lifecycle = self.lifecycle.lock().expect("Now Playing lifecycle");
        let active = self.fullscreen.swap(false, Ordering::AcqRel);
        if self.embedded.load(Ordering::Acquire) && !self.shutting_down.load(Ordering::Acquire) {
            if active {
                if let Some(session) = self.session.lock().unwrap().as_ref() {
                    session.shared.state.lock().unwrap().set_target(None);
                    session.shared.changed.notify_all();
                }
                self.frames.set_live_active(false);
            }
            return active;
        }
        let session = self.session.lock().expect("Now Playing session").take();
        let Some(Session {
            shared,
            work,
            workers,
        }) = session
        else {
            return false;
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
        self.frames.set_live_active(false);
        true
    }

    pub(crate) fn shutdown(&self) {
        self.shutting_down.store(true, Ordering::Relaxed);
        self.stop();
    }

    fn target(&self) -> Option<FrameTarget> {
        self.frames.frame_target(PixelFormat::Gray8).ok()
    }

    // Called only after the server installs, resizes, or clears its current connection.
    pub(crate) fn connection_changed(&self) -> bool {
        let slot = self.session.lock().expect("Now Playing session");
        if !self.fullscreen.load(Ordering::Acquire) {
            return false;
        }
        let Some(session) = slot.as_ref() else {
            return false;
        };
        let target = self.target();
        let active = target.is_some();
        if session
            .shared
            .state
            .lock()
            .expect("Now Playing state")
            .set_target(target)
        {
            session.shared.changed.notify_all();
        }
        active
    }

    pub(crate) fn pointer(&self, pointer: V2Pointer) -> bool {
        let slot = self.session.lock().expect("Now Playing session");
        let Some(session) = slot.as_ref() else {
            return false;
        };
        let mut state = session.shared.state.lock().expect("Now Playing state");
        if state.target.is_none() {
            return false;
        }
        let before = state.revision;
        let command = state.pointer(pointer);
        if state.revision != before {
            session.shared.changed.notify_all();
        }
        drop(state);
        if self.allow_commands
            && let Some(command) = command
            && let Err(error) = session.work.try_send(command)
        {
            operator_log::error!("Now Playing input: {error}");
        }
        true
    }

    pub(crate) fn status(&self) -> String {
        let slot = self.session.lock().expect("Now Playing session");
        let Some(session) = slot.as_ref() else {
            return "Now Playing stopped".into();
        };
        let state = session.shared.state.lock().expect("Now Playing state");
        state.describe(self.fullscreen.load(Ordering::Acquire))
    }

    pub(crate) fn try_status(&self) -> Option<String> {
        let slot = self.session.try_lock().ok()?;
        let Some(session) = slot.as_ref() else {
            return Some("Now Playing stopped".into());
        };
        let state = session.shared.state.try_lock().ok()?;
        Some(state.describe(self.fullscreen.load(Ordering::Acquire)))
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
            .ok_or("Now Playing is stopped")?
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
