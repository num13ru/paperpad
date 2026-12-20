//! Session-scoped grants. No executable data enters through PPFB or the deck.
use super::server::FrameTarget;
use paperspoon::{deck::Deck, operator_log};
use serde::Deserialize;
use std::{
    collections::{BTreeMap, BTreeSet},
    env, fs,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::{Duration, Instant},
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Catalog {
    version: u8,
    tasks: Vec<Definition>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Definition {
    id: String,
    argv: Vec<String>,
    cwd: PathBuf,
    timeout_secs: u32,
}

impl Definition {
    fn resolve(&mut self, base: &Path) -> Result<(), String> {
        if self.id.is_empty()
            || !self
                .id
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || b"._-".contains(&c))
            || self.timeout_secs == 0
            || self.argv.iter().any(|a| a.contains('\0'))
        {
            return Err(format!("invalid task {}", self.id));
        }
        self.cwd = base
            .join(&self.cwd)
            .canonicalize()
            .map_err(|e| format!("{} cwd: {e}", self.id))?;
        if !self.cwd.is_dir() {
            return Err(format!("{} cwd is not a directory", self.id));
        }
        let program = self
            .argv
            .first_mut()
            .filter(|s| !s.trim().is_empty())
            .ok_or("missing program")?;
        let path = Path::new(program);
        let mut candidates = if path.components().count() > 1 {
            vec![self.cwd.join(path)]
        } else {
            env::split_paths(&env::var_os("PATH").unwrap_or_default())
                .filter(|p| p.is_absolute())
                .map(|p| p.join(path))
                .collect()
        };
        let executable = candidates
            .drain(..)
            .find(|p| {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    p.metadata()
                        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
                }
                #[cfg(not(unix))]
                {
                    p.is_file()
                }
            })
            .ok_or_else(|| format!("{} executable unavailable", self.id))?;
        *program = executable
            .into_os_string()
            .into_string()
            .map_err(|_| "non UTF-8 executable")?;
        Ok(())
    }

    #[cfg(unix)]
    fn spawn(&self) -> std::io::Result<std::process::Child> {
        use std::os::unix::process::CommandExt;
        // Discard both streams at the source. Never retain or log project output.
        Command::new(&self.argv[0])
            .args(&self.argv[1..])
            .current_dir(&self.cwd)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .process_group(0)
            .spawn()
    }

    #[cfg(unix)]
    fn finish(&self, child: std::io::Result<std::process::Child>, stop: &AtomicBool) -> String {
        let mut child = match child {
            Ok(child) => child,
            Err(e) => return format!("Spawn failed ({:?})", e.kind()),
        };
        let started = Instant::now();
        loop {
            let cancelled = stop.load(Ordering::Acquire);
            if !cancelled && started.elapsed() < Duration::from_secs(self.timeout_secs.into()) {
                match child.try_wait() {
                    Ok(Some(status)) => {
                        return if status.success() {
                            "OK (0)".into()
                        } else {
                            format!(
                                "Failed ({})",
                                status.code().map_or("signal".into(), |n| n.to_string())
                            )
                        };
                    }
                    Ok(None) => {
                        thread::sleep(Duration::from_millis(30));
                        continue;
                    }
                    Err(_) => {}
                }
            }
            // SAFETY: this unreaped child leads a private process group with its PID.
            unsafe {
                libc::kill(-(child.id() as i32), libc::SIGKILL);
            }
            let _ = child.wait();
            return if cancelled { "Cancelled" } else { "Timeout" }.into();
        }
    }
}

#[derive(Default)]
struct Gate {
    peer: Option<paper_pair::Peer>,
    displayed: Option<String>,
    epoch: u64,
    display: Option<FrameTarget>,
    grants: BTreeSet<String>,
    selected: usize,
    run: u64,
    active: Option<(String, thread::JoinHandle<()>)>,
    results: BTreeMap<String, String>,
    outcome: usize,
}

#[derive(Clone)]
pub(crate) struct Tasks {
    deck: Arc<Deck>,
    catalog: Arc<BTreeMap<String, Definition>>,
    fake: bool,
    enabled: bool,
    gate: Arc<Mutex<Gate>>,
    stop: Arc<AtomicBool>,
}

impl std::fmt::Debug for Tasks {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Tasks")
            .field("enabled", &self.enabled)
            .finish_non_exhaustive()
    }
}

impl Tasks {
    pub fn new(
        deck: Arc<Deck>,
        path: Option<&Path>,
        fake: bool,
        enabled: bool,
    ) -> Result<Self, String> {
        let mut definitions = BTreeMap::new();
        if !fake && let Some(path) = path {
            let mut load = || -> Result<(), String> {
                let text = fs::read_to_string(path).map_err(|e| e.to_string())?;
                let catalog: Catalog = toml::from_str(&text).map_err(|e| e.to_string())?;
                if catalog.version != 1 {
                    return Err("unsupported task catalog version".into());
                }
                for mut task in catalog.tasks {
                    task.resolve(path.parent().unwrap_or(Path::new(".")))?;
                    if definitions.insert(task.id.clone(), task).is_some() {
                        return Err("duplicate task ID".into());
                    }
                }
                Ok(())
            };
            load().map_err(|e| format!("{}: {e}", path.display()))?;
        }
        Ok(Self {
            deck,
            catalog: Arc::new(definitions),
            fake,
            enabled: fake || (enabled && cfg!(unix)),
            gate: Default::default(),
            stop: Default::default(),
        })
    }

    pub fn connect(&self, target: Option<FrameTarget>) {
        self.replace(target, None)
    }
    pub fn authenticate(&self, target: FrameTarget, peer: Option<paper_pair::Peer>) {
        self.replace(Some(target), peer)
    }
    fn replace(&self, target: Option<FrameTarget>, peer: Option<paper_pair::Peer>) {
        let mut g = self.gate.lock().unwrap();
        g.display = target;
        g.epoch += 1;
        g.grants.clear();
        if self.enabled
            && !self.fake
            && let Some(auth) = &peer
            && auth.active()
        {
            let ids = self.deck.task_ids();
            g.grants.extend(
                auth.tasks()
                    .iter()
                    .filter(|id| self.known(id) && ids.contains(*id))
                    .cloned(),
            );
        }
        g.peer = peer;
        self.update(&g)
    }
    fn authorized(&self, g: &Gate, id: &str) -> bool {
        self.enabled
            && g.display.is_some()
            && g.grants.contains(id)
            && (self.fake || g.peer.as_ref().is_some_and(|p| p.allows(id)))
    }

    fn update(&self, g: &Gate) {
        for id in self.deck.task_ids() {
            let status = if g.active.as_ref().is_some_and(|(key, h)| {
                key == &id && !h.is_finished() && !g.results.contains_key(&id)
            }) {
                "Running".to_string()
            } else {
                let result = g.results.get(&id).map(String::as_str).unwrap_or("");
                if !g.grants.contains(&id) {
                    format!("Locked {result}")
                } else if result.is_empty() {
                    "Ready".into()
                } else {
                    result.into()
                }
            };
            self.deck.task_status(&id, status);
        }
    }

    pub fn describe(&self) -> String {
        let mut g = self.gate.lock().unwrap();
        let client = match &g.peer {
            Some(p) => format!("TLS 1.3 · {} · {} tasks | ", p.name(), g.grants.len()),
            None if g.display.is_some() && !self.fake => "Legacy · tasks locked | ".into(),
            None => String::new(),
        };
        let Some(id) = self.deck.task_ids().into_iter().nth(g.selected) else {
            return client;
        };
        let state = if !self.enabled {
            "locked (observation only)"
        } else if !self.known(&id) {
            "locked (no catalog entry)"
        } else if g.grants.contains(&id) {
            "armed"
        } else {
            "locked"
        };
        g.displayed = Some(id.clone());
        let definition = self
            .catalog
            .get(&id)
            .map(|d| format!("{:?} in {:?} ({}s) | ", d.argv, d.cwd, d.timeout_secs))
            .unwrap_or_default();
        let controls = if self.fake { " ^G arm/disarm" } else { "" };
        format!("{client}Task {id} {state} | ^T next{controls} | {definition}")
    }

    fn known(&self, id: &str) -> bool {
        if self.fake {
            id == "paper.build"
        } else {
            self.catalog.contains_key(id)
        }
    }

    pub fn control(&self, key: char, visible: Option<&FrameTarget>) {
        let mut g = self.gate.lock().unwrap();
        let ids = self.deck.task_ids();
        if ids.is_empty() {
            return;
        }
        let count = ids.len();
        g.selected %= count;
        let id = ids.into_iter().nth(g.selected).unwrap();
        match key {
            't' => g.selected = (g.selected + 1) % count,
            'g' if !self.fake => operator_log::info!("Real task access is managed by paperpair"),
            'g' if g.grants.remove(&id) => {
                g.epoch += 1;
            }
            'g' if self.enabled
                && g.displayed.as_ref() == Some(&id)
                && self.known(&id)
                && visible
                    .zip(g.display.as_ref())
                    .is_some_and(|(a, b)| a.same_connection(b)) =>
            {
                g.grants.insert(id);
            }
            'o' if self.fake => {
                g.outcome = (g.outcome + 1) % 3;
                operator_log::info!(
                    "Simulated task: {}",
                    ["success", "failure", "timeout"][g.outcome]
                );
            }
            _ => operator_log::error!("Cannot arm {id}: check display, forwarding and catalog"),
        }
        self.update(&g)
    }

    pub fn install(&self, candidate: Deck) {
        let mut g = self.gate.lock().unwrap();
        self.deck.install(candidate, &mut g.grants);
        g.selected = g
            .displayed
            .as_ref()
            .and_then(|id| self.deck.task_ids().iter().position(|key| key == id))
            .unwrap_or(0);
        self.update(&g)
    }
    #[cfg(test)]
    pub fn launch(&self, id: &str) -> &'static str {
        self.reserve(id, self.deck.revision())
    }
    pub fn reserve(&self, id: &str, revision: u64) -> &'static str {
        let mut g = self.gate.lock().unwrap();
        if revision != self.deck.revision()
            || !self.authorized(&g, id)
            || self.stop.load(Ordering::Acquire)
        {
            return "locked";
        }
        if g.active.as_ref().is_some_and(|(_, h)| !h.is_finished()) {
            return "busy";
        }
        g.run += 1;
        let run = g.run;
        let epoch = g.epoch;
        let id = id.to_owned();
        g.results.remove(&id);
        let service = self.clone();
        let key = id.clone();
        let Ok(worker) = thread::Builder::new()
            .name("deck-task".into())
            .spawn(move || service.execute(key, run, epoch, revision))
        else {
            return "worker failed";
        };
        g.active = Some((id, worker));
        self.update(&g);
        "reserved"
    }

    fn execute(&self, id: String, run: u64, epoch: u64, revision: u64) {
        let g = self.gate.lock().unwrap();
        let result = if revision != self.deck.revision()
            || !self.authorized(&g, &id)
            || g.epoch != epoch
            || self.stop.load(Ordering::Acquire)
        {
            drop(g);
            "Cancelled".into()
        } else if self.fake {
            let outcome = g.outcome;
            drop(g);
            for _ in 0..30 {
                if self.stop.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_millis(50))
            }
            ["OK (0)", "Failed (1)", "Timeout"][outcome].into()
        } else {
            #[cfg(unix)]
            {
                let task = &self.catalog[&id];
                let child = task.spawn();
                drop(g);
                task.finish(child, &self.stop)
            }
            #[cfg(not(unix))]
            {
                return;
            }
        };
        let mut g = self.gate.lock().unwrap();
        if g.run == run {
            operator_log::info!("Task {id} #{run}: {result}");
            g.results.insert(id, result);
            self.update(&g)
        }
    }

    pub fn shutdown(&self) {
        self.stop.store(true, Ordering::Release);
        let handle = self.gate.lock().unwrap().active.take();
        if let Some((_, h)) = handle {
            let _ = h.join();
        }
        self.connect(None);
    }
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    #[test]
    fn bounded_child_output_timeout_and_failure() {
        let temp = tempfile::tempdir().unwrap();
        let run = |args: &[&str]| {
            let task = Definition {
                id: "test".into(),
                argv: args.iter().map(|s| s.to_string()).collect(),
                cwd: temp.path().into(),
                timeout_secs: 1,
            };
            task.finish(task.spawn(), &AtomicBool::new(false))
        };
        assert!(run(&["/nonexistent-paper-task"]).starts_with("Spawn failed"));
        assert_eq!(run(&["/usr/bin/false"]), "Failed (1)");
        assert_eq!(
            run(&[
                "/bin/sh",
                "-c",
                "head -c 1000000 /dev/zero; head -c 1000000 /dev/zero >&2"
            ]),
            "OK (0)"
        );
        assert_eq!(
            run(&["/bin/sh", "-c", "(sleep 2; touch escaped) & wait"]),
            "Timeout"
        );
        thread::sleep(Duration::from_millis(1200));
        assert!(!temp.path().join("escaped").exists());
    }
}
