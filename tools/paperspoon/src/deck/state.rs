use super::{Deck, WhenActive};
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

#[derive(Debug)]
pub enum Event {
    Tap { generation: u64, slot: u8 },
    Fake(u8),
}

#[derive(Debug, Default)]
pub(super) struct Shared(Mutex<Display>);

#[derive(Debug, Default)]
struct Display {
    generation: u64,
    snapshot: Arc<Snapshot>,
    events: Option<SyncSender<Event>>,
}

impl Deck {
    pub(crate) fn display(&self, slot: u8, snapshot: &Snapshot) -> Option<AppDisplay> {
        let button = self.buttons.get(&slot)?;
        button.app?;
        let id = &button.id;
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
            .filter(|b| b.app.is_some())
            .map(|b| b.id.clone())
            .collect()
    }

    pub fn target(&self, slot: u8) -> Option<(&str, Option<WhenActive>)> {
        self.buttons.get(&slot).map(|b| (b.id.as_str(), b.app))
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
        let state = self.state.0.lock().unwrap();
        if state.generation == 0 {
            return "offline";
        }
        match state.events.as_ref().map(|tx| {
            tx.try_send(Event::Tap {
                generation: state.generation,
                slot,
            })
        }) {
            Some(Ok(())) => "queued",
            _ => "unavailable",
        }
    }
}
