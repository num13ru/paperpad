mod commands;
mod fake;
mod reload;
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

pub(super) struct Worker {
    deck: Arc<Deck>,
    reload: Arc<AtomicBool>,
    tasks: crate::session::tasks::Tasks,
    controls: Option<SyncSender<Event>>,
    stop: Arc<AtomicBool>,
    threads: Vec<thread::JoinHandle<()>>,
}

impl Worker {
    pub fn start(
        opts: &Options,
        sender: FrameSender,
        live: Arc<crate::live_now_playing::LiveNowPlaying>,
    ) -> io::Result<Self> {
        let mut worker = Self {
            deck: opts.deck.clone(),
            reload: Default::default(),
            tasks: opts.tasks.clone(),
            controls: None,
            stop: Default::default(),
            threads: Vec::new(),
        };
        let (tx, rx) = mpsc::sync_channel(32);
        let (wake, updates) = mpsc::sync_channel(1);
        opts.deck.set_wake(wake.clone());
        let mut engine = Engine::new(opts.deck.clone(), wake);
        opts.deck.attach(tx.clone());
        let stop = worker.stop.clone();
        let provider = match opts.provider {
            DeckProvider::Url => None,
            DeckProvider::Fake => {
                worker.controls = Some(tx);
                Some(thread::spawn(move || engine.simulate(rx, &stop)))
            }
            #[cfg(unix)]
            DeckProvider::Hammerspoon => {
                let enabled = opts.forward_url;
                let server = socket::Server::open()?;
                Some(thread::spawn(move || {
                    server.run(&mut engine, rx, &stop, enabled)
                }))
            }
            #[cfg(not(unix))]
            _ => return Err(io::Error::other("Deck provider needs Unix sockets")),
        };
        worker.threads.extend(provider);
        let watch = reload::Watch::new(opts, worker.reload.clone());
        let quit = worker.stop.clone();
        worker.threads.push(thread::spawn(move || watch.run(quit)));
        let stopping = worker.stop.clone();
        let deck = worker.deck.clone();
        let embed = opts.media_enabled();
        let mut projection = crate::live_now_playing::Projection::default();
        worker.threads.push(thread::spawn(move || {
            while !stopping.load(Ordering::Acquire) {
                if embed {
                    live.update_widget(&mut projection, &deck)
                }
                if updates.recv_timeout(Duration::from_millis(100)).is_err() {
                    continue;
                }
                thread::sleep(Duration::from_millis(25));
                let _ = updates.try_recv();
                if let Err(e) = sender.refresh_deck() {
                    operator_log::error!("Deck refresh: {e}")
                }
            }
        }));
        Ok(worker)
    }

    pub fn summary(&self) -> String {
        format!("{}{}", self.deck.summary(), self.tasks.describe())
    }

    pub fn local(&self, key: char, target: Option<&crate::session::server::FrameTarget>) {
        match key {
            'r' => self.reload.store(true, Ordering::Release),
            'b' | 'y' => {
                self.deck
                    .navigate(self.deck.revision(), (key == 'b').then_some(""));
            }
            _ => self.tasks.control(key, target),
        }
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
        self.tasks.shutdown();
        for worker in self.threads.drain(..) {
            let _ = worker.join();
        }
    }
}

struct Engine {
    epoch: u64,
    audio: bool,
    volume: bool,
    deck: Arc<Deck>,
    wake: SyncSender<()>,
    generation: u64,
    snapshot: Snapshot,
    requests: commands::Requests,
}

impl Engine {
    fn subscription_changed(&self) -> bool {
        self.epoch != self.deck.epoch()
    }
    fn capabilities(&self) -> Vec<&'static str> {
        if self.volume {
            vec![paperspoon::deck::MUTE, paperspoon::deck::VOLUME]
        } else if self.audio {
            vec![paperspoon::deck::MUTE]
        } else {
            vec![]
        }
    }
    fn subscribe(&mut self) -> (u64, std::collections::BTreeSet<String>) {
        self.generation += 1;
        let (epoch, subscription) = self.deck.subscription();
        self.epoch = epoch;
        self.audio = subscription.audio;
        self.volume = subscription.volume;
        (self.generation, subscription.bundles)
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
            epoch: 0,
            audio: false,
            volume: false,
            snapshot: Snapshot::default(),
            requests: commands::Requests::new(Duration::from_secs(5)),
        }
    }

    fn publish(&self, online: bool) {
        let generation = if online { self.generation } else { 0 };
        if self
            .deck
            .publish_for(self.epoch, generation, &self.snapshot)
        {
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
        use paperspoon::deck::Target;
        let Event::Tap(intent) = event else {
            return None;
        };
        if intent.generation != self.generation
            || self.deck.revision() != intent.revision
            || self.subscription_changed()
        {
            return None;
        }
        let (target, app) = match intent.target {
            Target::App(id, policy) => (id, Some(policy)),
            Target::Action(id) => (id, None),
            Target::Volume(_) => {
                return self.requests.volume(
                    &mut self.snapshot,
                    intent.audio,
                    intent.volume?,
                    Instant::now(),
                );
            }
            Target::Mute => {
                return self
                    .requests
                    .mute(&mut self.snapshot, intent.audio, Instant::now());
            }
            _ => return None,
        };
        self.requests
            .begin(&mut self.snapshot, &target, app, Instant::now())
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
            if self.subscription_changed() {
                self.requests.clear();
                let (_, ids) = self.subscribe();
                fake.resubscribe(ids);
                if fake.online {
                    self.snapshot = fake.snapshot.clone();
                    self.publish(true)
                } else {
                    self.disconnect()
                }
            }
            if fake.advance() && fake.online {
                self.snapshot.apps = fake.snapshot.apps.clone();
                self.observed();
                self.publish(true)
            }
            if fake.online {
                // Action-only requests also expire when simulated replies are lost.
                let had_busy = !self.snapshot.busy.is_empty();
                for id in self.expire() {
                    if matches!(
                        id.as_str(),
                        paperspoon::deck::MUTE | paperspoon::deck::VOLUME
                    ) {
                        self.snapshot.audio = fake.snapshot.audio.clone()
                    } else {
                        self.snapshot.observe(&id, fake.snapshot.apps[&id]);
                    }
                    self.observed();
                }
                if had_busy {
                    self.publish(true);
                }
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
                        self.snapshot.audio = fake.snapshot.audio.clone();
                        self.snapshot.apps = fake.snapshot.apps.clone();
                        self.observed();
                        self.publish(true)
                    }
                }
                tap if fake.online => {
                    if let Some(command) = self.command(tap) {
                        fake.apply(&command);
                        if !fake.lose_ack {
                            self.result(command.id, !fake.refuse, &command.target);
                        }
                        self.snapshot.audio = fake.snapshot.audio.clone();
                        self.observed();
                        self.publish(true)
                    }
                }
                _ => {}
            }
        }
    }
}
