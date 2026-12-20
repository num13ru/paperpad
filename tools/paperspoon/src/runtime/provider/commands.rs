use paperspoon::{
    deck::{Audio, MUTE, Snapshot, Status, WhenActive},
    operator_log,
};
use std::{
    collections::BTreeMap,
    time::{Duration, Instant},
};

#[derive(Debug)]
pub(super) struct Command {
    pub audio: Option<(String, bool)>,
    pub id: u64,
    pub target: String,
    pub op: &'static str,
}

struct Pending {
    audio: Option<Audio>,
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
        if self.pending.len() >= 32 || s.audio != observed || s.busy.contains(MUTE) {
            return None;
        }
        let Audio::Known { uid, muted } = observed else {
            return None;
        };
        self.next += 1;
        s.busy.insert(MUTE.into());
        s.failed.remove(MUTE);
        self.pending.insert(
            self.next,
            Pending {
                audio: Some(Audio::Known {
                    uid: uid.clone(),
                    muted: !muted,
                }),
                target: MUTE.into(),
                goal: None,
                until: now + self.timeout,
                inspecting: false,
            },
        );
        Some(Command {
            id: self.next,
            target: MUTE.into(),
            op: "set_mute",
            audio: Some((uid, !muted)),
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
            if let Some(expected)=&req.audio{
                if expected==&snapshot.audio || !matches!((expected,&snapshot.audio),(Audio::Known{uid:a,..},Audio::Known{uid:b,..}) if a==b){
                    snapshot.busy.remove(MUTE);
                    return false
                }
                return true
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
    fn mute_is_observed_and_scoped_to_output() {
        let mut r = Requests::new(Duration::from_secs(5));
        let audio = |uid: &str, muted| Audio::Known {
            uid: uid.into(),
            muted,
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
