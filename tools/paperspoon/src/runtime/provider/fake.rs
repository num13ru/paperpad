use paperspoon::{
    deck::{Snapshot, Status},
    operator_log,
};
use std::collections::BTreeSet;

pub(super) struct Fake {
    ids: Vec<String>,
    selected: usize,
    pub online: bool,
    pub refuse: bool,
    pub snapshot: Snapshot,
}

impl Fake {
    pub fn new(ids: BTreeSet<String>) -> Self {
        let mut snapshot = Snapshot::default();
        for id in &ids {
            snapshot.observe(id, Status::Stopped)
        }
        Self {
            ids: ids.into_iter().collect(),
            selected: 0,
            online: true,
            refuse: false,
            snapshot,
        }
    }

    pub fn control(&mut self, key: u8) {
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
