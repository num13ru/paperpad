use std::fmt;
use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TryRecvError, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use paper_protocol::{V2EncodeError, V2PixelFormat, V2PixelFormats, V2Pointer, V2PointerPhase, v3};

use crate::connection::{
    DEFAULT_CONNECT_TIMEOUT, DEFAULT_WRITE_TIMEOUT, connect_session, validate_inputs,
};
use crate::receiver::{
    FrameReadError, ReadPhase, ReceivedFrame, read_next_frame, read_next_v3_frame,
};

pub const DEFAULT_READ_TIMEOUT: Duration = Duration::from_millis(250);
pub const DEFAULT_RECONNECT_DELAY: Duration = Duration::from_millis(500);
const POINTER_QUEUE_CAPACITY: usize = 8;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct WorkerConfig {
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

fn run_worker(
    config: WorkerConfig,
    stop: StopSignal,
    publisher: Publisher,
    pointer_receiver: Receiver<PointerCommand>,
    active_epoch: Arc<AtomicU64>,
) {
    let mut next_epoch = 1_u64;
    'worker: loop {
        active_epoch.store(0, Ordering::Release);
        if stop.is_requested() || !publisher.publish_status(ConnectionStatus::Connecting) {
            break;
        }
        let (mut stream, encodings) = match connect_session(
            &config.host,
            config.port,
            config.viewport_width,
            config.viewport_height,
            config.connect_timeout,
            config.write_timeout,
            config.transport,
        ) {
            Ok(stream) => stream,
            Err(error) => {
                if !publisher.publish_status(ConnectionStatus::Error(error.to_string()))
                    || stop.wait(config.reconnect_delay)
                {
                    break;
                }
                continue;
            }
        };
        if let Err(error) = stream.set_read_timeout(Some(config.read_timeout)) {
            if !publisher.publish_status(ConnectionStatus::Error(format!(
                "could not set PaperSpoon read timeout: {error}"
            ))) || stop.wait(config.reconnect_delay)
            {
                break;
            }
            continue;
        }
        if config.transport_diagnostics {
            eprintln!(
                "PaperView PPFB{} encodings={encodings:?}",
                if encodings.is_some() {
                    " v3"
                } else {
                    " v2 Raw"
                }
            );
        }
        let mut diagnostics = ReceiveDiagnostics::new();
        let epoch = next_epoch;
        next_epoch = next_epoch.checked_add(1).unwrap_or(1);
        active_epoch.store(epoch, Ordering::Release);
        if !publisher.publish_status(ConnectionStatus::Connected) {
            break;
        }

        let mut decoder = v3::FrameDecoder::default();
        let viewport = v3::Viewport {
            width: config.viewport_width,
            height: config.viewport_height,
            formats: V2PixelFormats::MONO1.with(V2PixelFormat::Gray8),
        };
        let mut reader = StopAwareReader {
            stream: &mut stream,
            stop: &stop,
        };
        loop {
            if let Err(error) =
                send_pending_pointers(reader.stream, &pointer_receiver, epoch, encodings.is_some())
            {
                if !publisher.publish_status(ConnectionStatus::Error(format!(
                    "could not send PPFB pointer: {error}"
                ))) {
                    break 'worker;
                }
                break;
            }
            let frame = match encodings {
                Some(encodings) => {
                    read_next_v3_frame(&mut reader, &mut decoder, viewport, encodings)
                }
                None => read_next_frame(&mut reader, config.viewport_width, config.viewport_height),
            };
            match frame {
                Ok(Some(frame)) => {
                    if config.transport_diagnostics {
                        diagnostics.record(&frame);
                    }
                    if !publisher.publish_frame(frame) {
                        break 'worker;
                    }
                }
                Ok(None) => {
                    if !publisher.publish_status(ConnectionStatus::Disconnected) {
                        break 'worker;
                    }
                    break;
                }
                Err(FrameReadError::Io {
                    phase: ReadPhase::Header,
                    received: 0,
                    source,
                }) if matches!(
                    source.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut
                ) =>
                {
                    if stop.is_requested() {
                        break 'worker;
                    }
                }
                Err(FrameReadError::Io { source, .. })
                    if stop.is_requested() && source.kind() == io::ErrorKind::ConnectionAborted =>
                {
                    break 'worker;
                }
                Err(error) => {
                    if !publisher.publish_status(ConnectionStatus::Error(error.to_string())) {
                        break 'worker;
                    }
                    break;
                }
            }
        }
        active_epoch.store(0, Ordering::Release);
        if stop.is_requested() || stop.wait(config.reconnect_delay) {
            break;
        }
    }
    active_epoch.store(0, Ordering::Release);
    let _ = publisher.publish_status(ConnectionStatus::Stopped);
}

struct ReceiveDiagnostics {
    started: Instant,
    frames: u64,
    wire_bytes: u64,
}

impl ReceiveDiagnostics {
    fn new() -> Self {
        Self {
            started: Instant::now(),
            frames: 0,
            wire_bytes: 0,
        }
    }

    fn record(&mut self, frame: &ReceivedFrame) {
        self.frames += 1;
        self.wire_bytes += frame.wire_bytes as u64;
        let elapsed = self.started.elapsed().as_secs_f64();
        if elapsed < 5.0 {
            return;
        }
        let raw = frame.frame().pixels().len();
        eprintln!(
            "PaperView frame={} encoding={:?} raw_bytes={raw} wire_bytes={} wire_pct={:.2} \
             decode_us={} receive_Bps={:.0} receive_fps={:.2}",
            frame.frame_id(),
            frame.encoding,
            frame.wire_bytes,
            100.0 * frame.wire_bytes as f64 / raw as f64,
            frame.decode_elapsed.as_micros(),
            self.wire_bytes as f64 / elapsed,
            self.frames as f64 / elapsed,
        );
        *self = Self::new();
    }
}

fn send_pending_pointers(
    stream: &mut TcpStream,
    pointer_receiver: &Receiver<PointerCommand>,
    epoch: u64,
    version3: bool,
) -> io::Result<()> {
    loop {
        match pointer_receiver.try_recv() {
            Ok(mut command) if command.epoch == epoch => {
                if version3 {
                    v3::encode_control(&mut command.encoded)?;
                }
                stream.write_all(&command.encoded)?;
            }
            Ok(_) => {}
            Err(TryRecvError::Empty | TryRecvError::Disconnected) => return Ok(()),
        }
    }
}

struct StopAwareReader<'a> {
    stream: &'a mut TcpStream,
    stop: &'a StopSignal,
}

impl Read for StopAwareReader<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.stop.is_requested() {
            return Err(io::Error::new(
                io::ErrorKind::ConnectionAborted,
                "PaperView worker is stopping",
            ));
        }
        self.stream.read(buffer)
    }
}

#[cfg(test)]
mod tests;
