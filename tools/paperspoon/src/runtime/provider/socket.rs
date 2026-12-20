use super::Engine;
use paperspoon::{
    deck::{Event, Status},
    operator_log,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{
    collections::BTreeMap,
    fs::{self, DirBuilder, File},
    io::{self, Read, Write},
    os::unix::{
        fs::{DirBuilderExt, FileTypeExt, MetadataExt},
        net::{UnixListener, UnixStream},
    },
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::Receiver,
    },
    thread,
    time::{Duration, Instant},
};

const MAX_LINE: usize = 256 * 1024;
const IDLE: Duration = Duration::from_secs(8);

pub(super) struct Server {
    listener: UnixListener,
    path: PathBuf,
    inode: u64,
    _lock: File,
}

impl Server {
    pub fn open() -> io::Result<Self> {
        let home = std::env::var_os("HOME").ok_or_else(|| io::Error::other("missing HOME"))?;
        Self::bind(&PathBuf::from(home).join(".paperspoon"))
    }

    fn bind(dir: &Path) -> io::Result<Self> {
        let path = dir.join("deck.sock");
        if !path.is_absolute() || path.as_os_str().len() >= 104 {
            return Err(io::Error::other("invalid or long deck socket path"));
        }
        if let Err(e) = DirBuilder::new().mode(0o700).create(dir)
            && e.kind() != io::ErrorKind::AlreadyExists
        {
            return Err(e);
        }
        let meta = fs::symlink_metadata(dir)?;
        // SAFETY: geteuid has no arguments or preconditions.
        if !meta.is_dir() || meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o077 != 0 {
            return Err(io::Error::other(format!(
                "{} must be private and owned by this user",
                dir.display()
            )));
        }
        let lock = File::options()
            .create(true)
            .append(true)
            .open(dir.join("deck.lock"))?;
        lock.try_lock()
            .map_err(|_| io::Error::other("deck socket already in use"))?;
        if let Ok(existing) = fs::symlink_metadata(&path) {
            if existing.file_type().is_socket()
                && UnixStream::connect(&path)
                    .is_err_and(|e| e.kind() == io::ErrorKind::ConnectionRefused)
            {
                fs::remove_file(&path)?;
            } else {
                return Err(io::Error::other("occupied deck socket path"));
            }
        }
        let listener = UnixListener::bind(&path)?;
        let inode = fs::symlink_metadata(&path)?.ino();
        let server = Self {
            listener,
            path,
            inode,
            _lock: lock,
        };
        server.listener.set_nonblocking(true)?;
        Ok(server)
    }

    pub fn run(self, engine: &mut Engine, rx: Receiver<Event>, stop: &AtomicBool, enabled: bool) {
        while !stop.load(Ordering::Acquire) {
            match self.listener.accept() {
                Ok((stream, _)) => {
                    if let Err(e) = session(stream, engine, &rx, stop, enabled) {
                        operator_log::error!("Deck IPC: {e}")
                    }
                    engine.disconnect();
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(Duration::from_millis(50))
                }
                Err(e) => {
                    operator_log::error!("Deck accept: {e}");
                    thread::sleep(Duration::from_millis(500))
                }
            }
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        if fs::symlink_metadata(&self.path)
            .is_ok_and(|m| m.ino() == self.inode && m.file_type().is_socket())
        {
            let _ = fs::remove_file(&self.path);
        }
    }
}

#[derive(Deserialize)]
struct Message {
    version: u8,
    generation: u64,
    #[serde(flatten)]
    body: Body,
}

#[derive(Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
enum Body {
    Snapshot {
        seq: u64,
        #[serde(default)]
        apps: BTreeMap<String, Status>,
    },
    #[serde(rename = "app.state")]
    State {
        seq: u64,
        bundle_id: String,
        status: Status,
    },
    Result {
        request_id: u64,
        accepted: bool,
        #[serde(default)]
        reason: String,
    },
    Heartbeat,
}

#[cfg(test)]
mod tests;

fn send(stream: &mut UnixStream, generation: u64, mut value: Value) -> io::Result<()> {
    value["version"] = json!(1);
    value["generation"] = json!(generation);
    let mut bytes = serde_json::to_vec(&value)?;
    bytes.push(b'\n');
    stream.write_all(&bytes)
}

fn session(
    mut stream: UnixStream,
    engine: &mut Engine,
    rx: &Receiver<Event>,
    stop: &AtomicBool,
    enabled: bool,
) -> io::Result<()> {
    stream.set_nonblocking(false)?;
    stream.set_read_timeout(Some(Duration::from_millis(30)))?;
    stream.set_write_timeout(Some(Duration::from_millis(500)))?;
    let (generation, ids) = engine.subscribe();
    send(
        &mut stream,
        generation,
        json!({"type":"subscribe","bundle_ids":ids}),
    )?;
    let mut seq = None;
    let mut line = Vec::new();
    let mut buffer = [0; 8192];
    let mut last = Instant::now();
    while !stop.load(Ordering::Acquire) {
        if last.elapsed() > IDLE {
            return Err(io::Error::other("provider timeout"));
        }
        let n = match stream.read(&mut buffer) {
            Ok(0) => return Ok(()),
            Ok(n) => n,
            Err(e)
                if matches!(
                    e.kind(),
                    io::ErrorKind::TimedOut
                        | io::ErrorKind::WouldBlock
                        | io::ErrorKind::Interrupted
                ) =>
            {
                0
            }
            Err(e) => return Err(e),
        };
        for &byte in &buffer[..n] {
            if line.len() >= MAX_LINE {
                return Err(io::Error::other("oversize deck message"));
            }
            if byte != b'\n' {
                line.push(byte);
                continue;
            }
            let msg: Message = serde_json::from_slice(&line)?;
            line.clear();
            if msg.version != 1 {
                return Err(io::Error::other("unsupported deck protocol"));
            }
            if msg.generation != generation {
                continue;
            }
            match msg.body {
                Body::Snapshot { seq: s, apps } if apps.keys().eq(ids.iter()) => {
                    if seq.is_some_and(|prev| prev >= s) {
                        continue;
                    }
                    engine.snapshot.apps = apps;
                    seq = Some(s);
                }
                _ if seq.is_none() => return Err(io::Error::other("expected full snapshot")),
                Body::State {
                    seq: s,
                    bundle_id,
                    status,
                } if ids.contains(&bundle_id) => {
                    if Some(s) <= seq {
                        continue;
                    }
                    seq = Some(s);
                    engine.snapshot.observe(&bundle_id, status);
                }
                Body::Result {
                    request_id,
                    accepted,
                    reason,
                } => engine.result(request_id, accepted, &reason),
                Body::Heartbeat => send(&mut stream, generation, json!({"type":"heartbeat"}))?,
                _ => return Err(io::Error::other("unexpected deck message")),
            }
            last = Instant::now();
        }
        if seq.is_some() {
            engine.publish(true);
            engine.expire();
            for event in rx.try_iter().take(32) {
                if enabled && let Some((id, target)) = engine.command(event) {
                    send(
                        &mut stream,
                        generation,
                        json!({"type":"command","request_id":id,"op":"action","target":target}),
                    )?;
                }
            }
        }
    }
    Ok(())
}
