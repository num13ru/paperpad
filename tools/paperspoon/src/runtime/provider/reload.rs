use super::{
    Arc, AtomicBool, Deck, DeckProvider, Duration, Instant, Options, Ordering, operator_log, thread,
};
use crate::session::tasks::Tasks;
use std::time::SystemTime;
type Stamp = Option<(SystemTime, u64, u64)>;

// Resolve the directory entry each time, including after an editor replaces it.
fn stamp(deck: &Deck) -> Stamp {
    let m = deck.source()?.metadata().ok()?;
    #[cfg(unix)]
    let identity = std::os::unix::fs::MetadataExt::ino(&m);
    #[cfg(not(unix))]
    let identity = 0;
    Some((m.modified().ok()?, m.len(), identity))
}
pub(super) struct Watch {
    deck: Arc<Deck>,
    tasks: Tasks,
    url: bool,
    manual: Arc<AtomicBool>,
    last: Stamp,
    due: Option<Instant>,
}
impl Watch {
    pub fn new(opts: &Options, manual: Arc<AtomicBool>) -> Self {
        Self::for_deck(
            opts.deck.clone(),
            opts.tasks.clone(),
            opts.provider == DeckProvider::Url,
            manual,
        )
    }
    fn for_deck(deck: Arc<Deck>, tasks: Tasks, url: bool, manual: Arc<AtomicBool>) -> Self {
        Self {
            last: stamp(&deck),
            deck,
            tasks,
            url,
            manual,
            due: None,
        }
    }
    pub fn run(mut self, stop: Arc<AtomicBool>) {
        while !stop.load(Ordering::Acquire) {
            self.poll(Instant::now());
            thread::sleep(Duration::from_millis(40))
        }
    }
    fn poll(&mut self, now: Instant) {
        self.deck.tick(now);
        let current = stamp(&self.deck);
        if current != self.last {
            self.last = current;
            self.due = Some(now + Duration::from_millis(200))
        }
        if !self.manual.swap(false, Ordering::AcqRel) && !self.due.is_some_and(|due| now >= due) {
            return;
        }
        self.due = None;
        let Some(path) = self.deck.source() else {
            operator_log::info!("No deck file to reload");
            return;
        };
        let candidate = Deck::load(Some(path));
        if stamp(&self.deck) != current {
            return;
        }
        match candidate {
            Err(error) => operator_log::error!("Retaining deck: {error}"),
            Ok(deck) if self.url && (!deck.bundles().is_empty() || deck.audio_enabled()) => {
                operator_log::error!("{} requires restart with socket provider", path.display())
            }
            Ok(deck) => {
                self.tasks.install(deck);
                operator_log::info!("Reloaded {}", path.display());
            }
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use paperspoon::deck::Event;
    #[test]
    fn rename_recovery_and_stale_intents() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deck.toml");
        let save = |content: &str| {
            let tmp = dir.path().join("tmp");
            std::fs::write(&tmp, content).unwrap();
            std::fs::rename(tmp, &path).unwrap()
        };
        let pages = include_str!("../../../examples/deck-pages.toml");
        save(pages);
        let deck = Arc::new(Deck::load(Some(&path)).unwrap());
        let tasks = Tasks::new(deck.clone(), None, true, true).unwrap();
        let mut watch = Watch::for_deck(deck.clone(), tasks, false, Default::default());
        let now = Instant::now();
        let reload = |watch: &mut Watch| {
            watch.poll(now);
            watch.poll(now + Duration::from_secs(1))
        };
        let mut engine =
            super::super::Engine::new(deck.clone(), std::sync::mpsc::sync_channel(1).0);
        engine.subscribe();
        engine.publish(true);
        let intent = deck.capture(1).unwrap();
        save("bad");
        reload(&mut watch);
        assert_eq!(deck.capture(1).unwrap(), intent);
        save(&pages.replace("Home", "Main"));
        reload(&mut watch);
        assert_eq!(deck.epoch(), 0);
        assert_eq!(deck.capture(1).unwrap(), intent);
        deck.navigate(0, Some("dev"));
        assert!(engine.command(Event::Tap(intent)).is_none());
        assert_eq!(deck.capture(1).unwrap().target.id(), "paper.build");
        save(&pages.replace("kitty", "other"));
        reload(&mut watch);
        assert_eq!(deck.epoch(), 1);
        assert!(!deck.publish_for(0, 1, &Default::default()));
        reload(&mut watch);
        assert_eq!(deck.epoch(), 1);
    }
}
