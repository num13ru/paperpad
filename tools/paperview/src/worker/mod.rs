//! Preview worker configuration, lifecycle, and update delivery.

mod session;

use std::fmt;
use std::io;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use paper_protocol::{V2EncodeError, V2Pointer, V2PointerPhase, v3};

use crate::connection::{DEFAULT_CONNECT_TIMEOUT, DEFAULT_WRITE_TIMEOUT, validate_inputs};
use crate::receiver::ReceivedFrame;
use session::run_worker;

pub const DEFAULT_READ_TIMEOUT: Duration = Duration::from_millis(250);
pub const DEFAULT_RECONNECT_DELAY: Duration = Duration::from_millis(500);
const POINTER_QUEUE_CAPACITY: usize = 8;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkerConfig {
    pub pairing: Option<std::path::PathBuf>,
    pub host: String,
    pub port: u16,
    pub viewport_width: u16,
    pub viewport_height: u16,
    pub connect_timeout: Duration,
    pub write_timeout: Duration,
    pub read_timeout: Duration,
    pub reconnect_delay: Duration,
    pub transport: v3::ClientMode,
    pub transport_diagnostics: bool,
}

impl WorkerConfig {
    pub fn new(host: String, port: u16, viewport_width: u16, viewport_height: u16) -> Self {
        Self {
            host,
            port,
            viewport_width,
            viewport_height,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            write_timeout: DEFAULT_WRITE_TIMEOUT,
            read_timeout: DEFAULT_READ_TIMEOUT,
            reconnect_delay: DEFAULT_RECONNECT_DELAY,
            transport: v3::ClientMode::default(),
            transport_diagnostics: false,
            pairing: None,
        }
    }

    fn validate(&self) -> Result<(), WorkerStartError> {
        validate_inputs(
            &self.host,
            self.port,
            self.viewport_width,
            self.viewport_height,
            self.connect_timeout,
            self.write_timeout,
        )
        .map_err(|error| WorkerStartError::InvalidConfig(error.to_string()))?;
        if self.read_timeout.is_zero() {
            return Err(WorkerStartError::InvalidConfig(
                "read timeout must be nonzero".to_string(),
            ));
        }
        if self.reconnect_delay.is_zero() {
            return Err(WorkerStartError::InvalidConfig(
                "reconnect delay must be nonzero".to_string(),
            ));
        }
        Ok(())
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ConnectionStatus {
    Connecting,
    Connected,
    Disconnected,
    Error(String),
    Stopped,
}

#[derive(Debug)]
pub enum WorkerStartError {
    InvalidConfig(String),
    Spawn(io::Error),
}

impl fmt::Display for WorkerStartError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidConfig(message) => write!(formatter, "invalid worker config: {message}"),
            Self::Spawn(error) => write!(formatter, "could not spawn network worker: {error}"),
        }
    }
}

impl std::error::Error for WorkerStartError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::InvalidConfig(_) => None,
            Self::Spawn(error) => Some(error),
        }
    }
}

#[derive(Debug)]
pub enum PointerSendError {
    NotConnected,
    QueueFull,
    WorkerStopped,
    Encode(V2EncodeError),
}

impl fmt::Display for PointerSendError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::NotConnected => formatter.write_str("PaperSpoon is not connected"),
            Self::QueueFull => formatter.write_str("pointer queue is full"),
            Self::WorkerStopped => formatter.write_str("network worker has stopped"),
            Self::Encode(error) => write!(formatter, "could not encode PPFB pointer: {error}"),
        }
    }
}

impl std::error::Error for PointerSendError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Encode(error) => Some(error),
            Self::NotConnected | Self::QueueFull | Self::WorkerStopped => None,
        }
    }
}

#[derive(Debug)]
struct PointerCommand {
    epoch: u64,
    encoded: Vec<u8>,
}

#[derive(Debug)]
pub struct WorkerUpdates {
    pub status: Option<ConnectionStatus>,
    pub frame: Option<ReceivedFrame>,
}

#[derive(Clone)]
struct SharedUpdates {
    inner: Arc<Mutex<SharedInner>>,
}

struct SharedInner {
    wake_pending: bool,
    status: ConnectionStatus,
    status_changed: bool,
    frame: Option<ReceivedFrame>,
}

impl SharedUpdates {
    fn new() -> Self {
        Self {
            inner: Arc::new(Mutex::new(SharedInner {
                wake_pending: false,
                status: ConnectionStatus::Stopped,
                status_changed: false,
                frame: None,
            })),
        }
    }

    fn take(&self) -> WorkerUpdates {
        let mut inner = self.inner.lock().expect("worker updates lock");
        let status = inner.status_changed.then(|| inner.status.clone());
        inner.status_changed = false;
        let frame = inner.frame.take();
        inner.wake_pending = false;
        WorkerUpdates { status, frame }
    }
}

#[derive(Clone)]
struct StopSignal {
    inner: Arc<StopInner>,
}

struct StopInner {
    requested: Mutex<bool>,
    changed: Condvar,
}

impl StopSignal {
    fn new() -> Self {
        Self {
            inner: Arc::new(StopInner {
                requested: Mutex::new(false),
                changed: Condvar::new(),
            }),
        }
    }

    fn request(&self) {
        *self.inner.requested.lock().expect("worker stop lock") = true;
        self.inner.changed.notify_all();
    }

    fn is_requested(&self) -> bool {
        *self.inner.requested.lock().expect("worker stop lock")
    }

    fn wait(&self, duration: Duration) -> bool {
        let requested = self.inner.requested.lock().expect("worker stop lock");
        if *requested {
            return true;
        }
        let (requested, _) = self
            .inner
            .changed
            .wait_timeout(requested, duration)
            .expect("worker stop wait");
        *requested
    }
}

struct Publisher {
    shared: SharedUpdates,
    stop: StopSignal,
    notify: Box<dyn Fn() -> bool + Send>,
}

impl Publisher {
    fn publish_status(&self, status: ConnectionStatus) -> bool {
        self.publish(|inner| {
            if inner.status == status {
                return false;
            }
            inner.status = status;
            inner.status_changed = true;
            true
        })
    }

    fn publish_frame(&self, frame: ReceivedFrame) -> bool {
        self.publish(|inner| {
            inner.frame = Some(frame);
            true
        })
    }

    fn publish(&self, update: impl FnOnce(&mut SharedInner) -> bool) -> bool {
        let should_notify = {
            let mut inner = self.shared.inner.lock().expect("worker updates lock");
            if !update(&mut inner) || inner.wake_pending {
                false
            } else {
                inner.wake_pending = true;
                true
            }
        };
        if should_notify && !(self.notify)() {
            self.stop.request();
            return false;
        }
        !self.stop.is_requested()
    }
}

pub struct WorkerHandle {
    shared: SharedUpdates,
    stop: StopSignal,
    pointer_sender: SyncSender<PointerCommand>,
    active_epoch: Arc<AtomicU64>,
    join: Option<JoinHandle<()>>,
}

impl WorkerHandle {
    pub fn take_updates(&self) -> WorkerUpdates {
        self.shared.take()
    }

    pub fn send_pointer(
        &self,
        phase: V2PointerPhase,
        x: u16,
        y: u16,
    ) -> Result<(), PointerSendError> {
        let epoch = self.active_epoch.load(Ordering::Acquire);
        if epoch == 0 {
            return Err(PointerSendError::NotConnected);
        }
        let encoded = V2Pointer::new(phase, x, y)
            .encode_message()
            .map_err(PointerSendError::Encode)?;
        self.pointer_sender
            .try_send(PointerCommand { epoch, encoded })
            .map_err(|error| match error {
                TrySendError::Full(_) => PointerSendError::QueueFull,
                TrySendError::Disconnected(_) => PointerSendError::WorkerStopped,
            })
    }

    pub fn shutdown(mut self) {
        self.stop_and_join();
    }

    fn stop_and_join(&mut self) {
        self.stop.request();
        if let Some(join) = self.join.take() {
            let _ = join.join();
        }
    }
}

impl Drop for WorkerHandle {
    fn drop(&mut self) {
        self.stop_and_join();
    }
}

pub fn start_worker(
    config: WorkerConfig,
    notify: impl Fn() -> bool + Send + 'static,
) -> Result<WorkerHandle, WorkerStartError> {
    config.validate()?;
    let shared = SharedUpdates::new();
    let stop = StopSignal::new();
    let active_epoch = Arc::new(AtomicU64::new(0));
    let (pointer_sender, pointer_receiver) = mpsc::sync_channel(POINTER_QUEUE_CAPACITY);
    let publisher = Publisher {
        shared: shared.clone(),
        stop: stop.clone(),
        notify: Box::new(notify),
    };
    let worker_stop = stop.clone();
    let worker_epoch = Arc::clone(&active_epoch);
    let join = thread::Builder::new()
        .name("paperview-network".to_string())
        .spawn(move || {
            run_worker(
                config,
                worker_stop,
                publisher,
                pointer_receiver,
                worker_epoch,
            )
        })
        .map_err(WorkerStartError::Spawn)?;
    Ok(WorkerHandle {
        shared,
        stop,
        pointer_sender,
        active_epoch,
        join: Some(join),
    })
}

#[cfg(test)]
mod tests;
