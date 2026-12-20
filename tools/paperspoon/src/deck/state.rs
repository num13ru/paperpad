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
    pub apps: BTreeMap<String, Status>,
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
