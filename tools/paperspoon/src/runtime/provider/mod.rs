mod commands;
mod fake;
#[cfg(unix)]
mod socket;

use crate::{
    options::{DeckProvider, Options},
    session::frame_sender::FrameSender,
};
use paperspoon::{
    deck::{Deck, Event, Snapshot},
    operator_log,
};
use std::{
    io,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
        mpsc::{self, Receiver, SyncSender},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Default)]
pub(super) struct Worker {
    controls: Option<SyncSender<Event>>,
    stop: Arc<AtomicBool>,
    threads: Vec<thread::JoinHandle<()>>,
}

impl Worker {
    pub fn start(opts: &Options, sender: FrameSender) -> io::Result<Self> {
        let mut worker = Self::default();
        if opts.provider == DeckProvider::Url {
            return Ok(worker);
        }
        let (tx, rx) = mpsc::sync_channel(32);
        let (wake, updates) = mpsc::sync_channel(1);
        let mut engine = Engine::new(opts.deck.clone(), wake);
        opts.deck.attach(tx.clone());
        let stop = worker.stop.clone();
        let provider = match opts.provider {
            DeckProvider::Fake => {
                worker.controls = Some(tx);
                thread::spawn(move || engine.simulate(rx, &stop))
            }
            #[cfg(unix)]
            DeckProvider::Hammerspoon => {
                let enabled = opts.forward_url;
                let server = socket::Server::open()?;
                thread::spawn(move || server.run(&mut engine, rx, &stop, enabled))
            }
            _ => return Err(io::Error::other("Deck provider needs Unix sockets")),
        };
        worker.threads.push(provider);
        worker.threads.push(thread::spawn(move || {
            while updates.recv().is_ok() {
                thread::sleep(Duration::from_millis(25));
                let _ = updates.try_recv();
                if let Err(e) = sender.refresh_deck() {
                    operator_log::error!("Deck refresh: {e}")
                }
            }
        }));
        Ok(worker)
    }

    pub fn control(&self, key: u8) -> bool {
        let Some(tx) = &self.controls else {
            return false;
        };
        if tx.try_send(Event::Fake(key)).is_err() {
            operator_log::error!("Deck queue full")
        }
        true
    }
}

impl Drop for Worker {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        for worker in self.threads.drain(..) {
            let _ = worker.join();
        }
    }
}

struct Engine {
    deck: Arc<Deck>,
    wake: SyncSender<()>,
    generation: u64,
    snapshot: Snapshot,
    requests: commands::Requests,
}

impl Engine {
    fn subscribe(&mut self) -> (u64, std::collections::BTreeSet<String>) {
        self.generation += 1;
        (self.generation, self.deck.bundles())
    }

    fn expire(&mut self) -> Vec<String> {
        self.requests.expire(&mut self.snapshot, Instant::now())
    }

    fn observed(&mut self) {
        self.requests.reconcile(&mut self.snapshot)
    }
    fn new(deck: Arc<Deck>, wake: SyncSender<()>) -> Self {
        Self {
            deck,
            wake,
            generation: 0,
            snapshot: Snapshot::default(),
            requests: commands::Requests::new(Duration::from_secs(5)),
        }
    }

    fn publish(&self, online: bool) {
        let generation = if online { self.generation } else { 0 };
        if self.deck.publish(generation, &self.snapshot) {
            operator_log::info!("Deck: {:?}", self.snapshot.apps);
            let _ = self.wake.try_send(());
        }
    }

    fn disconnect(&mut self) {
        self.requests.clear();
        self.snapshot = Snapshot::default();
        self.publish(false);
        operator_log::info!("Deck disconnected");
    }

    fn command(&mut self, event: Event) -> Option<commands::Command> {
        let Event::Tap { generation, slot } = event else {
            return None;
        };
        if generation != self.generation {
            return None;
        }
        let (target, app) = self.deck.target(slot)?;
        self.requests
            .begin(&mut self.snapshot, target, app, Instant::now())
    }

    fn result(&mut self, id: u64, accepted: bool, reason: &str) {
        self.requests
            .result(&mut self.snapshot, id, accepted, reason)
    }

    fn simulate(&mut self, rx: Receiver<Event>, stop: &AtomicBool) {
        let (_, ids) = self.subscribe();
        let mut fake = fake::Fake::new(ids);
        self.snapshot = fake.snapshot.clone();
        self.publish(true);
        operator_log::info!(
            "Deck F1 next, F2 focus, F3 start, F4 quit, F5 hide, F6 refusal, F7 link, F8 missing"
        );
        while !stop.load(Ordering::Acquire) {
            if fake.advance() && fake.online {
                self.snapshot.apps = fake.snapshot.apps.clone();
                self.observed();
                self.publish(true)
            }
            if fake.online && !self.snapshot.busy.is_empty() {
                for id in self.expire() {
                    self.snapshot.observe(&id, fake.snapshot.apps[&id]);
                    self.observed();
                }
                self.publish(true);
            }
            let Ok(event) = rx.recv_timeout(Duration::from_millis(50)) else {
                continue;
            };
            match event {
                Event::Fake(key) => {
                    fake.control(key);
                    if key == 7 {
                        self.generation += 1;
                        self.disconnect()
                    }
                    if fake.online {
                        self.snapshot.apps = fake.snapshot.apps.clone();
                        self.observed();
                        self.publish(true)
                    }
                }
                tap if fake.online => {
                    if let Some(command) = self.command(tap) {
                        fake.apply(&command);
                        self.result(command.id, !fake.refuse, &command.target);
                        self.publish(true)
                    }
                }
                _ => {}
            }
        }
    }
}
