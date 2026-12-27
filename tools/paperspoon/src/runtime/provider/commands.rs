use paperspoon::{
    deck::{Audio, MUTE, Snapshot, Status, VOLUME, WhenActive},
    operator_log,
};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[derive(Clone, Debug, serde::Serialize)]
#[serde(untagged)]
pub(super) enum Write {
    Mute {
        uid: String,
        desired: bool,
    },
    Volume {
        uid: String,
        observed: u8,
        desired: u8,
    },
}

impl Write {
    fn waiting(&self, audio: &Audio) -> bool {
        let Audio::Known { uid, muted, .. } = audio else {
            return false;
        };
        match self {
            Self::Mute {
                uid: output,
                desired,
            } => output == uid && muted.is_some_and(|v| v != *desired),
            Self::Volume {
                uid: output,
                desired,
                ..
            } => output == uid && audio.volume().is_some_and(|v| v != *desired),
        }
    }
}

#[derive(Debug, serde::Serialize)]
pub(super) struct Command {
    #[serde(flatten)]
    pub audio: Option<Write>,
    #[serde(rename = "request_id")]
    pub id: u64,
    pub target: String,
    pub op: &'static str,
}

struct Pending {
    audio: Option<Write>,
    target: String,
    goal: Option<Status>,
    until: Instant,
    inspecting: bool,
}

pub(super) struct Requests {
    next: u64,
    pending: BTreeMap<u64, Pending>,
    timeout: Duration,
}

impl Requests {
    pub fn mute(&mut self, s: &mut Snapshot, observed: Audio, now: Instant) -> Option<Command> {
        let Audio::Known {
            uid,
            muted: Some(muted),
            ..
        } = &observed
        else {
            return None;
        };
        self.write(
            s,
            &observed,
            Write::Mute {
                uid: uid.clone(),
                desired: !muted,
            },
            now,
        )
    }

    pub fn volume(
        &mut self,
        s: &mut Snapshot,
        audio: Audio,
        desired: u8,
        now: Instant,
    ) -> Option<Command> {
        let Audio::Known { uid, .. } = &audio else {
            return None;
        };
        let observed = audio.volume()?;
        if desired > 100 || desired == observed {
            return None;
        }
        self.write(
            s,
            &audio,
            Write::Volume {
                uid: uid.clone(),
                observed,
                desired,
            },
            now,
        )
    }

    fn write(
        &mut self,
        s: &mut Snapshot,
        observed: &Audio,
        write: Write,
        now: Instant,
    ) -> Option<Command> {
        let (target, op) = match write {
            Write::Mute { .. } => (MUTE, "set_mute"),
            Write::Volume { .. } => (VOLUME, "set_volume"),
        };
        if self.pending.len() >= 32 || &s.audio != observed || s.busy.contains(target) {
            return None;
        }
        self.next += 1;
        s.busy.insert(target.into());
        s.failed.remove(target);
        self.pending.insert(
            self.next,
            Pending {
                audio: Some(write.clone()),
                target: target.into(),
                goal: None,
                until: now + self.timeout,
                inspecting: false,
            },
        );
        Some(Command {
            id: self.next,
            target: target.into(),
            op,
            audio: Some(write),
        })
    }
    pub fn new(timeout: Duration) -> Self {
        Self {
            next: 0,
            pending: BTreeMap::new(),
            timeout,
        }
    }

    pub fn clear(&mut self) {
        self.pending.clear()
    }

    pub fn begin(
        &mut self,
        snapshot: &mut Snapshot,
        target: &str,
        policy: Option<WhenActive>,
        now: Instant,
    ) -> Option<Command> {
        if self.pending.len() >= 32 {
            operator_log::error!("Deck request limit reached");
            return None;
        }
        let (op, goal) = if let Some(policy) = policy {
            if snapshot.busy.contains(target) {
                return None;
            }
            let status = snapshot.apps.get(target).copied().unwrap_or_default();
            let operation = match (status, policy) {
                (Status::Missing | Status::Unknown, _) => {
                    operator_log::error!("Deck unavailable: {target} {status:?}");
                    return None;
                }
                (Status::Focused, WhenActive::Keep) => return None,
                (Status::Focused, WhenActive::Hide) => ("hide", Some(Status::Hidden)),
                _ => ("activate", Some(Status::Focused)),
            };
            snapshot.failed.remove(target);
            snapshot.busy.insert(target.into());
            operation
        } else {
            ("action", None)
        };
        self.next += 1;
        self.pending.insert(
            self.next,
            Pending {
                audio: None,
                target: target.into(),
                goal,
                until: now + self.timeout,
                inspecting: false,
            },
        );
        Some(Command {
            audio: None,
            id: self.next,
            target: target.into(),
            op,
        })
    }

    pub fn result(&mut self, snapshot: &mut Snapshot, id: u64, accepted: bool, reason: &str) {
        let Some(request) = self.pending.get(&id) else {
            return;
        };
        operator_log::info!("Deck result {id} accepted={accepted} {reason}");
        if accepted && (request.goal.is_some() || request.audio.is_some()) {
            return;
        }
        if request.goal.is_some() || request.audio.is_some() {
            snapshot.busy.remove(&request.target);
            snapshot.failed.insert(request.target.clone());
        }
        self.pending.remove(&id);
    }

    pub fn reconcile(&mut self, snapshot: &mut Snapshot) {
        self.pending.retain(|_, req| {
            if let Some(write) = &req.audio {
                if write.waiting(&snapshot.audio) {
                    return true;
                }
                snapshot.busy.remove(&req.target);
                return false;
            }
            let reached = req.goal.is_some() && snapshot.apps.get(&req.target) == req.goal.as_ref();
            if reached {
                snapshot.busy.remove(&req.target);
            }
            !reached
        });
    }

    pub fn expire(&mut self, snapshot: &mut Snapshot, now: Instant) -> Vec<String> {
        let mut probes = Vec::new();
        self.pending.retain(|id, req| {
            if now < req.until {
                return true;
            }
            if req.goal.is_some() || req.audio.is_some() {
                if !req.inspecting {
                    req.inspecting = true;
                    req.until = now + Duration::from_secs(1);
                    probes.push(req.target.clone());
                    return true;
                }
                snapshot.busy.remove(&req.target);
                snapshot.failed.insert(req.target.clone());
            }
            operator_log::error!("Deck request {id} timed out for {}", req.target);
            false
        });
        probes
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_requires_observation_and_keeps_mute() {
        let mut requests = Requests::new(Duration::from_secs(5));
        let now = Instant::now();
        let audio = |volume| Audio::Known {
            uid: "out".into(),
            muted: Some(true),
            volume,
        };
        let mut s = Snapshot {
            audio: audio(Some(25)),
            ..Default::default()
        };
        for (old, desired) in [(Some(24), 30), (Some(25), 101), (Some(25), 25), (None, 42)] {
            assert!(requests.volume(&mut s, audio(old), desired, now).is_none());
        }
        let cmd = requests.volume(&mut s, audio(Some(25)), 80, now).unwrap();
        assert_eq!(
            serde_json::to_value(&cmd).unwrap(),
            serde_json::json!({
                "request_id":cmd.id, "op":"set_volume", "target":VOLUME, "uid":"out", "observed":25, "desired":80
            })
        );
        requests.result(&mut s, cmd.id, true, "");
        assert_eq!(s.audio, audio(Some(25)));
        assert!(requests.volume(&mut s, audio(Some(25)), 10, now).is_none());
        let mut fake = super::super::fake::Fake::new(Default::default());
        fake.snapshot = s.clone();
        fake.apply(&cmd);
        s.audio = fake.snapshot.audio;
        assert_eq!(s.audio, audio(Some(80)));
        requests.reconcile(&mut s);
        assert!(s.busy.is_empty());
    }
    #[test]
    fn mute_is_observed_and_scoped_to_output() {
        let mut r = Requests::new(Duration::from_secs(5));
        let audio = |uid: &str, muted| Audio::Known {
            uid: uid.into(),
            muted: Some(muted),
            volume: None,
        };
        let mut s = Snapshot {
            audio: audio("one", false),
            ..Default::default()
        };
        let now = Instant::now();
        let cmd = r.mute(&mut s, audio("one", false), now).unwrap();
        r.result(&mut s, cmd.id, true, "");
        assert_eq!(s.audio, audio("one", false));
        assert!(r.mute(&mut s, audio("one", false), now).is_none());
        s.audio = audio("two", false);
        r.reconcile(&mut s);
        assert!(s.busy.is_empty());
        assert!(r.mute(&mut s, audio("one", false), now).is_none());
        let cmd = r.mute(&mut s, audio("two", false), now).unwrap();
        s.audio = audio("two", true);
        r.reconcile(&mut s);
        r.result(&mut s, cmd.id, false, "late");
        assert!(s.busy.is_empty() && s.failed.is_empty());
    }
    #[test]
    fn unavailable_apps_never_generate_commands() {
        let mut requests = Requests::new(Duration::from_secs(5));
        let mut state = Snapshot::default();
        for status in [Status::Unknown, Status::Missing] {
            state.observe("app", status);
            assert!(
                requests
                    .begin(&mut state, "app", Some(WhenActive::Hide), Instant::now())
                    .is_none()
            );
            assert!(state.busy.is_empty());
        }
    }

    #[test]
    fn slow_launch_rechecks_once_and_ignores_old_replies() {
        let mut requests = Requests::new(Duration::from_millis(10));
        let now = Instant::now();
        let mut s = Snapshot::default();
        s.observe("app", Status::Stopped);
        let start =
            |r: &mut Requests, s: &mut Snapshot| r.begin(s, "app", Some(WhenActive::Keep), now);
        let first = start(&mut requests, &mut s).unwrap();
        assert!(start(&mut requests, &mut s).is_none());
        requests.result(&mut s, first.id, true, "");
        assert_eq!(s.apps["app"], Status::Stopped);
        assert_eq!(
            requests.expire(&mut s, now + Duration::from_millis(11)),
            ["app"]
        );
        assert!(
            requests
                .expire(&mut s, now + Duration::from_secs(2))
                .is_empty()
        );
        assert!(s.failed.contains("app"));
        let next = start(&mut requests, &mut s).unwrap();
        requests.result(&mut s, first.id, false, "late");
        assert!(s.busy.contains("app"));
        s.observe("app", Status::Focused);
        requests.reconcile(&mut s);
        requests.result(&mut s, next.id, false, "late refusal");
        assert!(s.busy.is_empty() && s.failed.is_empty());
        assert!(start(&mut requests, &mut s).is_none());
        let hide = requests
            .begin(&mut s, "app", Some(WhenActive::Hide), now)
            .unwrap();
        assert_eq!(hide.op, "hide");
        requests.result(&mut s, hide.id, false, "denied");
        assert!(s.failed.contains("app"));
        assert_eq!(s.apps["app"], Status::Focused);
    }
}
