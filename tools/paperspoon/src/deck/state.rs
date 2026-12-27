use super::{
    Deck, MUTE, Page, Target,
    pages::{Book, Navigation, Subscription},
};
use serde::Deserialize;
use std::time::Instant;
use std::{
    collections::{BTreeMap, BTreeSet},
    sync::{Arc, Mutex, mpsc::SyncSender},
};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Unknown,
    Missing,
    Stopped,
    Background,
    Hidden,
    Focused,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    pub audio: Audio,
    pub metadata: BTreeMap<String, Metadata>,
    pub busy: BTreeSet<String>,
    pub failed: BTreeSet<String>,
    pub apps: BTreeMap<String, Status>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Metadata {
    pub name: Option<String>,
    pub icon: Option<Arc<super::Icon>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppDisplay {
    pub status: Status,
    pub busy: bool,
    pub failed: bool,
    pub metadata: Metadata,
}

impl Snapshot {
    pub fn observe(&mut self, id: &str, status: Status) {
        if status == Status::Focused {
            for other in self.apps.values_mut() {
                if *other == Status::Focused {
                    *other = Status::Background
                }
            }
        }
        self.apps.insert(id.to_owned(), status);
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum Audio {
    #[default]
    Unknown,
    Unsupported,
    Known {
        uid: String,
        muted: Option<bool>,
        volume: Option<u8>,
    },
}

impl Audio {
    pub fn volume(&self) -> Option<u8> {
        match self {
            Self::Known { volume, .. } => volume.filter(|v| *v <= 100),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Panel {
    pub track: Option<(String, u64)>,
    pub title: String,
    pub artist: String,
    pub playing: bool,
    pub album: String,
    pub elapsed: Option<u64>,
    pub remaining: Option<u64>,
    pub shuffle: Option<bool>,
    pub repeat: Option<crate::now_playing_provider::RepeatMode>,
    pub progress: Option<u16>,
    pub art: Vec<Arc<image::GrayImage>>,
    pub artwork_revision: u64,
}
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Control {
    OpenMusic,
    Previous,
    PlayPause(bool),
    Next,
    Seek(u16),
    Shuffle(bool),
    Repeat(crate::now_playing_provider::RepeatMode),
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaTap {
    pub track: Option<(String, u64)>,
    pub control: Control,
}
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
    pub volume: Option<u8>,
    pub media: Option<MediaTap>,
    pub target: Target,
    pub generation: u64,
    pub audio: Audio,
    pub revision: u64,
}

#[derive(Debug)]
pub enum Event {
    Tap(Intent),
    Fake(u8),
}

#[derive(Debug)]
pub(super) struct Shared(Mutex<Display>);

#[derive(Debug)]
struct Display {
    panel: Arc<Panel>,
    nav: Navigation,
    tasks: BTreeMap<String, String>,
    wake: Option<SyncSender<()>>,
    generation: u64,
    snapshot: Arc<Snapshot>,
    events: Option<SyncSender<Event>>,
}

impl Page {
    pub(crate) fn display(&self, slot: u8, snapshot: &Snapshot) -> Option<AppDisplay> {
        let button = self.buttons.get(&slot)?;
        let Target::App(id, _) = &button.target else {
            return None;
        };
        let mut metadata = snapshot.metadata.get(id).cloned().unwrap_or_default();
        if !button.automatic_label {
            metadata.name = None
        }
        if let Some(icon) = &button.icon {
            metadata.icon = Some(icon.clone())
        }
        Some(AppDisplay {
            status: snapshot.apps.get(id).copied().unwrap_or_default(),
            busy: snapshot.busy.contains(id),
            failed: snapshot.failed.contains(id),
            metadata,
        })
    }

    pub fn target(&self, slot: u8) -> Option<&Target> {
        self.buttons.get(&slot).map(|b| &b.target)
    }
}
#[derive(Clone, Debug)]
pub(crate) struct View {
    pub panel: Arc<Panel>,
    pub page: Arc<Page>,
    pub snapshot: Arc<Snapshot>,
    pub revision: u64,
    generation: u64,
    tasks: BTreeMap<String, String>,
}
impl Display {
    fn wake(&self) {
        if let Some(tx) = &self.wake {
            let _ = tx.try_send(());
        }
    }
}
impl Deck {
    pub(super) fn from_book(book: Book) -> Self {
        Self {
            source: None,
            state: Shared(Mutex::new(Display {
                panel: Default::default(),
                nav: Navigation::new(book),
                generation: 0,
                tasks: Default::default(),
                snapshot: Default::default(),
                events: None,
                wake: None,
            })),
        }
    }
    pub(crate) fn view(&self) -> View {
        let s = self.state.0.lock().unwrap();
        View {
            panel: s.panel.clone(),
            page: s.nav.page(),
            snapshot: s.snapshot.clone(),
            revision: s.nav.revision,
            generation: s.generation,
            tasks: s.tasks.clone(),
        }
    }
    pub fn player(&self, panel: Panel) {
        let mut s = self.state.0.lock().unwrap();
        if *s.panel != panel {
            s.panel = Arc::new(panel);
            s.wake()
        }
    }
    pub fn revision(&self) -> u64 {
        self.state.0.lock().unwrap().nav.revision
    }
    pub fn summary(&self) -> String {
        self.state.0.lock().unwrap().nav.summary()
    }
    pub fn navigate(&self, revision: u64, to: Option<&str>) -> bool {
        let mut s = self.state.0.lock().unwrap();
        if revision != s.nav.revision || !s.nav.navigate(to) {
            return false;
        }
        s.wake();
        true
    }
    pub fn tick(&self, now: Instant) {
        let mut s = self.state.0.lock().unwrap();
        if s.nav.tick(now) {
            s.wake()
        }
    }
    pub fn epoch(&self) -> u64 {
        self.state.0.lock().unwrap().nav.subscription_epoch
    }
    pub fn subscription(&self) -> (u64, Subscription) {
        let s = self.state.0.lock().unwrap();
        (s.nav.subscription_epoch, s.nav.book.subscription())
    }
    pub fn install(&self, candidate: Deck, grants: &mut BTreeSet<String>) {
        let book = candidate.state.0.into_inner().unwrap().nav.book;
        let mut s = self.state.0.lock().unwrap();
        grants.retain(|id| s.nav.book.task_bindings(id) == book.task_bindings(id));
        let epoch = s.nav.subscription_epoch;
        s.nav.replace(book);
        if epoch != s.nav.subscription_epoch {
            s.generation = 0;
        }
        s.wake()
    }
    pub fn target(&self, slot: u8) -> Option<Target> {
        self.view().page.target(slot).cloned()
    }
    pub fn bundles(&self) -> BTreeSet<String> {
        self.subscription().1.bundles
    }

    pub fn audio_enabled(&self) -> bool {
        self.subscription().1.audio
    }
    pub fn task_ids(&self) -> BTreeSet<String> {
        self.state.0.lock().unwrap().nav.book.tasks()
    }
    pub fn set_wake(&self, wake: SyncSender<()>) {
        self.state.0.lock().unwrap().wake = Some(wake)
    }
    pub fn task_status(&self, id: &str, status: String) {
        let mut state = self.state.0.lock().unwrap();
        state.tasks.insert(id.into(), status);
        if let Some(tx) = &state.wake {
            let _ = tx.try_send(());
        }
    }
}
impl View {
    pub(crate) fn detail(&self, slot: u8, snapshot: &Snapshot) -> Option<String> {
        match self.page.target(slot)? {
            Target::Task(id) => Some(
                self.tasks
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| "Locked".into()),
            ),
            Target::Mute => {
                let mark = match snapshot.audio {
                    Audio::Known {
                        muted: Some(true), ..
                    } => "[x] Muted",
                    Audio::Known {
                        muted: Some(false), ..
                    } => "[ ] Sound",
                    Audio::Unsupported | Audio::Known { muted: None, .. } => "N/A",
                    Audio::Unknown => "?",
                };
                let suffix = if snapshot.busy.contains(MUTE) {
                    " ..."
                } else if snapshot.failed.contains(MUTE) {
                    " !"
                } else {
                    ""
                };
                Some(format!("{mark}{suffix}"))
            }
            _ => None,
        }
    }
    pub fn capture(&self, slot: u8) -> Option<Intent> {
        let target = self.page.target(slot)?.clone();
        let state = self;
        let audio = if matches!(target, Target::Mute | Target::Volume(_)) {
            let available = match target {
                Target::Mute => matches!(state.snapshot.audio, Audio::Known { muted: Some(_), .. }),
                _ => state.snapshot.audio.volume().is_some(),
            };
            if state.snapshot.busy.contains(target.id()) || !available {
                return None;
            }
            state.snapshot.audio.clone()
        } else {
            Audio::Unknown
        };
        let local = matches!(
            target,
            Target::Page(_) | Target::Follow | Target::Task(_) | Target::Player
        );
        Some(Intent {
            volume: None,
            media: None,
            target,
            generation: if local { 0 } else { state.generation },
            audio,
            revision: self.revision,
        })
    }
}
impl Deck {
    pub fn capture(&self, slot: u8) -> Option<Intent> {
        self.view().capture(slot)
    }
    pub fn attach(&self, tx: SyncSender<Event>) {
        self.state.0.lock().unwrap().events = Some(tx)
    }

    pub fn publish(&self, generation: u64, snapshot: &Snapshot) -> bool {
        self.publish_for(self.epoch(), generation, snapshot)
    }
    pub fn publish_for(&self, epoch: u64, generation: u64, snapshot: &Snapshot) -> bool {
        let mut state = self.state.0.lock().unwrap();
        if epoch != state.nav.subscription_epoch {
            return false;
        }
        let initial = generation != state.generation;
        state.generation = generation;
        if !initial && *state.snapshot == *snapshot {
            return false;
        }
        let focus = snapshot
            .apps
            .iter()
            .find(|(_, status)| **status == Status::Focused)
            .map(|(id, _)| id.clone());
        state
            .nav
            .observe(focus, Instant::now(), initial, generation != 0);
        state.snapshot = Arc::new(snapshot.clone());
        true
    }

    pub fn snapshot(&self) -> Arc<Snapshot> {
        self.state.0.lock().unwrap().snapshot.clone()
    }

    pub fn tap(&self, slot: u8) -> &'static str {
        let Some(intent) = self.capture(slot) else {
            return "unavailable";
        };
        self.enqueue(intent)
    }

    pub fn enqueue(&self, intent: Intent) -> &'static str {
        let state = self.state.0.lock().unwrap();
        if state.nav.revision != intent.revision
            || state.generation == 0
            || state.generation != intent.generation
        {
            return "offline";
        }
        if state
            .events
            .as_ref()
            .is_some_and(|tx| tx.try_send(Event::Tap(intent)).is_ok())
        {
            "queued"
        } else {
            "unavailable"
        }
    }
}
