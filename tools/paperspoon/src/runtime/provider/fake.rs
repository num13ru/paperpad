use paperspoon::{
    deck::{Audio, Snapshot, Status},
    operator_log,
};
use std::collections::BTreeSet;
use std::time::{Duration, Instant};

pub(super) struct Fake {
    pub lose_ack: bool,
    delayed: Vec<(Instant, String, Status)>,
    ids: Vec<String>,
    selected: usize,
    pub online: bool,
    pub refuse: bool,
    pub snapshot: Snapshot,
}

impl Fake {
    pub fn apply(&mut self, command: &super::commands::Command) {
        if self.refuse {
            return;
        }
        if let Some(write) = &command.audio {
            use super::commands::Write;
            if let Audio::Known { muted, volume, .. } = &mut self.snapshot.audio {
                match write {
                    Write::Mute { desired, .. } => *muted = Some(*desired),
                    Write::Volume { desired, .. } => *volume = Some(*desired),
                }
            }
            return;
        }
        let status = match command.op {
            "activate" => Status::Focused,
            "hide" => Status::Hidden,
            _ => return,
        };
        self.delayed.push((
            Instant::now() + Duration::from_millis(350),
            command.target.clone(),
            status,
        ))
    }

    pub fn advance(&mut self) -> bool {
        let count = self.delayed.len();
        let now = Instant::now();
        self.delayed.retain(|(at, target, status)| {
            if *at > now {
                return true;
            }
            self.snapshot.observe(target, *status);
            false
        });
        count != self.delayed.len()
    }
    pub fn resubscribe(&mut self, ids: BTreeSet<String>) {
        self.ids = ids.into_iter().collect();
        self.selected = 0;
        self.snapshot.apps.retain(|id, _| self.ids.contains(id));
        for id in &self.ids {
            self.snapshot
                .apps
                .entry(id.clone())
                .or_insert(Status::Stopped);
        }
        self.delayed.clear();
    }
    pub fn new(ids: BTreeSet<String>) -> Self {
        let mut snapshot = Snapshot {
            audio: Audio::Known {
                uid: "speakers".into(),
                muted: Some(false),
                volume: Some(50),
            },
            ..Default::default()
        };
        for id in &ids {
            snapshot.observe(id, Status::Stopped)
        }
        Self {
            lose_ack: false,
            delayed: Vec::new(),
            ids: ids.into_iter().collect(),
            selected: 0,
            online: true,
            refuse: false,
            snapshot,
        }
    }

    pub fn control(&mut self, key: u8) {
        match key {
            9 => {
                if let Audio::Known {
                    muted: Some(muted), ..
                } = &mut self.snapshot.audio
                {
                    *muted = !*muted
                }
                return;
            }
            10 => {
                self.snapshot.audio = Audio::Unsupported;
                return;
            }
            11 => {
                let speakers =
                    matches!(&self.snapshot.audio,Audio::Known{uid,..} if uid=="speakers");
                self.snapshot.audio = Audio::Known {
                    uid: if speakers { "headphones" } else { "speakers" }.into(),
                    muted: Some(false),
                    volume: Some(50),
                };
                return;
            }
            12 => {
                self.lose_ack = !self.lose_ack;
                operator_log::info!("Deck lost replies: {}", self.lose_ack);
                return;
            }
            _ => {}
        }
        if key == 7 {
            self.online = !self.online;
            return;
        }
        if key == 6 {
            self.refuse = !self.refuse;
            operator_log::info!("Deck fake refusal: {}", self.refuse);
            return;
        }
        if self.ids.is_empty() {
            return;
        }
        if key == 1 {
            self.selected = (self.selected + 1) % self.ids.len()
        }
        let id = &self.ids[self.selected];
        let status = match key {
            2 => Status::Focused,
            3 => Status::Background,
            4 => Status::Stopped,
            5 => Status::Hidden,
            8 => Status::Missing,
            _ => {
                operator_log::info!("Deck fake selected {id}");
                return;
            }
        };
        self.delayed.retain(|(_, target, _)| target != id);
        self.snapshot.observe(id, status);
    }
}

#[test]
fn external_transitions_preserve_offline_truth() {
    let mut fake = Fake::new(["a".into(), "b".into()].into());
    for key in [3, 2, 1, 2] {
        fake.control(key)
    }
    assert_eq!(fake.snapshot.apps["a"], Status::Background);
    assert_eq!(fake.snapshot.apps["b"], Status::Focused);
    fake.control(5);
    assert_eq!(fake.snapshot.apps["b"], Status::Hidden);
    fake.control(7);
    fake.control(4);
    fake.control(7);
    assert!(fake.online);
    assert_eq!(fake.snapshot.apps["b"], Status::Stopped);
}
