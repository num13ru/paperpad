use super::{Deck, MUTE, Target};
use serde::Deserialize;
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
        muted: bool,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Intent {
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

#[derive(Debug, Default)]
pub(super) struct Shared(Mutex<Display>);

#[derive(Debug, Default)]
struct Display {
    tasks: BTreeMap<String, String>,
    wake: Option<SyncSender<()>>,
    generation: u64,
    snapshot: Arc<Snapshot>,
    events: Option<SyncSender<Event>>,
}

impl Deck {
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

    pub fn bundles(&self) -> BTreeSet<String> {
        self.buttons
            .values()
            .filter_map(|b| {
                if let Target::App(id, _) = &b.target {
                    Some(id.clone())
                } else {
                    None
                }
            })
            .collect()
    }

    pub fn target(&self, slot: u8) -> Option<&Target> {
        self.buttons.get(&slot).map(|b| &b.target)
    }

    pub fn audio_enabled(&self) -> bool {
        self.buttons.values().any(|b| b.target == Target::Mute)
    }
    pub fn task_ids(&self) -> BTreeSet<String> {
        self.buttons
            .values()
            .filter_map(|b| {
                if let Target::Task(id) = &b.target {
                    Some(id.clone())
                } else {
                    None
                }
            })
            .collect()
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
    pub(crate) fn detail(&self, slot: u8, snapshot: &Snapshot) -> Option<String> {
        match self.target(slot)? {
            Target::Task(id) => Some(
                self.state
                    .0
                    .lock()
                    .unwrap()
                    .tasks
                    .get(id)
                    .cloned()
                    .unwrap_or_else(|| "Locked".into()),
            ),
            Target::Mute => {
                let mark = match snapshot.audio {
                    Audio::Known { muted: true, .. } => "[x] Muted",
                    Audio::Known { muted: false, .. } => "[ ] Sound",
                    Audio::Unsupported => "N/A",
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
        let target = self.target(slot)?.clone();
        let state = self.state.0.lock().unwrap();
        let audio = if target == Target::Mute {
            if state.snapshot.busy.contains(MUTE)
                || !matches!(state.snapshot.audio, Audio::Known { .. })
            {
                return None;
            }
            state.snapshot.audio.clone()
        } else {
            Audio::Unknown
        };
        Some(Intent {
            target,
            generation: state.generation,
            audio,
            revision: 0,
        })
    }

    pub fn attach(&self, tx: SyncSender<Event>) {
        self.state.0.lock().unwrap().events = Some(tx)
    }

    pub fn publish(&self, generation: u64, snapshot: &Snapshot) -> bool {
        let mut state = self.state.0.lock().unwrap();
        state.generation = generation;
        if *state.snapshot == *snapshot {
            return false;
        }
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
        if state.generation == 0 || state.generation != intent.generation {
            return "offline";
        }
        match state
            .events
            .as_ref()
            .map(|tx| tx.try_send(Event::Tap(intent)))
        {
            Some(Ok(())) => "queued",
            _ => "unavailable",
        }
    }
}
