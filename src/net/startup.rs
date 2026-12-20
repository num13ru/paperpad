//! PaperSpoon address selection, connection negotiation, and retry lifecycle.

use std::io::Write;
use std::net::{Shutdown, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::{
    Arc, Mutex,
    mpsc::{self, TryRecvError},
};
use std::time::Duration;

use anyhow::{Context, Result};
use paper_protocol::{V2Hello, V2PixelFormats, v3};

#[cfg(target_os = "linux")]
use crate::{config::PaperpadConfig, runtime_wait::RuntimeNotifier};

use super::connection::ConnectionState;
use super::{
    FrameMailbox, OUTBOUND_QUEUE_CAPACITY, Paperspoon, RuntimeWake, StopSignal, spawn_reader,
    spawn_writer,
};

const TCP_CONNECT_TIMEOUT: Duration = Duration::from_millis(150);
pub(super) const TCP_WRITE_TIMEOUT: Duration = Duration::from_millis(150);
const STARTUP_RETRY_INTERVAL: Duration = Duration::from_secs(2);
type StartupResult = Result<(SocketAddr, TcpStream)>;

pub(super) enum StartupUpdate {
    Connected {
        addr: SocketAddr,
        stream: TcpStream,
        encodings: Option<v3::Encodings>,
    },
    Failed {
        error: anyhow::Error,
        retry_after: Option<Duration>,
    },
}

fn configure_stream(stream: &TcpStream) -> Result<()> {
    let _ = stream.set_nodelay(true);
    stream
        .set_write_timeout(Some(TCP_WRITE_TIMEOUT))
        .context("failed to set PaperSpoon write timeout")
}

pub(super) fn connect_stream(addr: SocketAddr) -> Result<TcpStream> {
    // Select the transport once, before the first connection. Reconnects
    // and v3-to-v2 negotiation must never drop an established pairing.
    static PAIRED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    let dir = std::path::Path::new("/mnt/us/extensions/paperpad/pairing");
    let paired=*PAIRED.get_or_init(||!matches!(std::fs::symlink_metadata(dir),Err(e) if e.kind()==std::io::ErrorKind::NotFound));
    dial(addr, paired.then_some(dir))
}

fn dial(mut addr: SocketAddr, identity: Option<&std::path::Path>) -> Result<TcpStream> {
    if identity.is_some() {
        addr.set_port(paper_pair::PORT)
    }
    let stream = TcpStream::connect_timeout(&addr, TCP_CONNECT_TIMEOUT)
        .context("failed to connect to PaperSpoon")?;
    let stream = if let Some(dir) = identity {
        let secure = paper_pair::connect(stream, dir).context("PaperSpoon pairing failed")?;
        eprintln!("PaperSpoon: authenticated TLS 1.3 endpoint {addr}");
        secure
    } else {
        stream
    };
    configure_stream(&stream)?;
    Ok(stream)
}

pub(super) fn write_hello(
    stream: &mut TcpStream,
    viewport: (u16, u16),
    pixel_formats: V2PixelFormats,
) -> Result<()> {
    let encoded =
        V2Hello::with_pixel_formats(viewport.0, viewport.1, pixel_formats).encode_message()?;
    stream
        .write_all(&encoded)
        .context("failed to write Hello to PaperSpoon")
}

fn negotiate(
    stream: TcpStream,
    addr: SocketAddr,
    viewport: (u16, u16),
    formats: V2PixelFormats,
    mode: v3::ClientMode,
) -> Result<(TcpStream, Option<v3::Encodings>)> {
    if mode != v3::ClientMode::Legacy {
        stream.set_read_timeout(Some(Duration::from_secs(2)))?;
    }
    let (stream, encodings) = mode
        .negotiate(
            stream,
            v3::Viewport {
                width: viewport.0,
                height: viewport.1,
                formats,
            },
            || connect_stream(addr),
        )
        .context("PaperSpoon transport negotiation failed")?;
    stream.set_read_timeout(None)?;
    match encodings {
        Some(encodings) => eprintln!("PaperSpoon: negotiated PPFB v3 encodings={encodings:?}"),
        None => eprintln!("PaperSpoon: using PPFB v2 Raw"),
    }
    Ok((stream, encodings))
}

/// Resolve the PaperSpoon address.
///
/// - If `PAPERPAD_COMPANION` is set, resolve it directly (explicit
///   host control path).
/// - Otherwise run zero-config UDP discovery; do not fall back to a
///   hard-coded IP when discovery fails (that would hide the experiment's
///   result).
pub(super) fn paperspoon_addr(host: Option<&str>, port: u16) -> Result<SocketAddr> {
    match host {
        // An explicit, non-empty override resolves directly; empty or
        // missing falls through to discovery.
        Some(host) if !host.trim().is_empty() => (host, port)
            .to_socket_addrs()
            .context("failed to resolve PaperSpoon address")?
            .next()
            .context("PaperSpoon address resolved to nothing"),
        _ => crate::net::discover::discover_paperspoon(),
    }
}

impl Paperspoon {
    /// Create a disconnected PaperSpoon without a reconnect worker.
    /// Startup failures and later sends remain non-fatal to the runtime loop.
    #[cfg(test)]
    pub fn disconnected() -> Self {
        Self::disconnected_with_runtime_wake(RuntimeWake::default())
    }

    pub(super) fn disconnected_with_runtime_wake(runtime_wake: RuntimeWake) -> Self {
        Self {
            connection: Arc::new(Mutex::new(ConnectionState::disconnected())),
            remote_viewport: Arc::new(Mutex::new((0, 0))),
            frames: FrameMailbox::with_runtime_wake(runtime_wake),
            outbound_tx: None,
            wake_tx: None,
            stopping: Arc::new(StopSignal::default()),
            writer: None,
            reconnector: None,
            startup_rx: None,
            pixel_formats: V2PixelFormats::MONO1,
            transport: v3::ClientMode::Legacy,
        }
    }

    /// Start retrying PaperSpoon connection attempts without blocking PaperPad.
    #[cfg(target_os = "linux")]
    pub fn start(
        config: PaperpadConfig,
        remote_viewport: (u16, u16),
        pixel_formats: V2PixelFormats,
        runtime_notifier: RuntimeNotifier,
    ) -> Self {
        let mode = config.transport();
        Self::start_with_transport(
            move || {
                let addr = paperspoon_addr(config.host(), config.port())?;
                connect_stream(addr).map(|stream| (addr, stream))
            },
            Some(STARTUP_RETRY_INTERVAL),
            remote_viewport,
            pixel_formats,
            RuntimeWake::new(runtime_notifier),
            mode,
        )
    }

    #[cfg(test)]
    pub(super) fn start_with<F>(
        connect: F,
        retry_interval: Option<Duration>,
        remote_viewport: (u16, u16),
    ) -> Self
    where
        F: FnMut() -> StartupResult + Send + 'static,
    {
        Self::start_with_pixel_formats(
            connect,
            retry_interval,
            remote_viewport,
            V2PixelFormats::MONO1,
            RuntimeWake::default(),
        )
    }

    #[cfg(test)]
    pub(super) fn start_with_pixel_formats<F>(
        connect: F,
        retry_interval: Option<Duration>,
        remote_viewport: (u16, u16),
        pixel_formats: V2PixelFormats,
        runtime_wake: RuntimeWake,
    ) -> Self
    where
        F: FnMut() -> StartupResult + Send + 'static,
    {
        Self::start_with_transport(
            connect,
            retry_interval,
            remote_viewport,
            pixel_formats,
            runtime_wake,
            v3::ClientMode::Legacy,
        )
    }

    pub(super) fn start_with_transport<F>(
        mut connect: F,
        retry_interval: Option<Duration>,
        remote_viewport: (u16, u16),
        pixel_formats: V2PixelFormats,
        runtime_wake: RuntimeWake,
        transport: v3::ClientMode,
    ) -> Self
    where
        F: FnMut() -> StartupResult + Send + 'static,
    {
        let mut paperspoon = Self::disconnected_with_runtime_wake(runtime_wake.clone());
        paperspoon.pixel_formats = pixel_formats;
        paperspoon.transport = transport;
        let worker_viewport = Arc::clone(&paperspoon.remote_viewport);
        paperspoon.set_remote_viewport(remote_viewport);
        let worker_stopping = Arc::clone(&paperspoon.stopping);
        let (startup_tx, startup_rx) = mpsc::sync_channel(1);
        // OS hostname resolution cannot be cancelled through std. Detaching
        // keeps local Exit independent of a resolver that has not returned;
        // a late result is dropped when this receiver no longer exists.
        drop(std::thread::spawn(move || {
            loop {
                if worker_stopping.is_requested() {
                    break;
                }
                let connected = connect().and_then(|(addr, stream)| {
                    if transport == v3::ClientMode::Legacy {
                        return Ok((addr, stream, None));
                    }
                    let viewport = *worker_viewport.lock().expect("remote viewport lock");
                    let (stream, encodings) =
                        negotiate(stream, addr, viewport, pixel_formats, transport)?;
                    Ok((addr, stream, encodings))
                });
                match connected {
                    Ok((addr, stream, encodings)) => {
                        if startup_tx
                            .send(StartupUpdate::Connected {
                                addr,
                                stream,
                                encodings,
                            })
                            .is_ok()
                        {
                            runtime_wake.notify();
                        }
                        break;
                    }
                    Err(error) => {
                        if startup_tx
                            .send(StartupUpdate::Failed {
                                error,
                                retry_after: retry_interval,
                            })
                            .is_err()
                        {
                            break;
                        }
                        runtime_wake.notify();
                        let Some(delay) = retry_interval else {
                            break;
                        };
                        if !worker_stopping.wait_retry(delay) {
                            break;
                        }
                    }
                }
            }
        }));

        paperspoon.startup_rx = Some(startup_rx);
        paperspoon
    }

    /// Connect to a specific PaperSpoon address and start the reader thread.
    ///
    /// Internal and `pub(crate)`: tests inject an ephemeral listener this
    /// way so they never depend on process-global env vars.
    #[cfg(test)]
    pub(crate) fn connect_to(addr: SocketAddr, remote_viewport: (u16, u16)) -> Result<Self> {
        Self::connect_to_with_pixel_formats(addr, remote_viewport, V2PixelFormats::MONO1)
    }

    #[cfg(test)]
    pub(super) fn connect_to_with_pixel_formats(
        addr: SocketAddr,
        remote_viewport: (u16, u16),
        pixel_formats: V2PixelFormats,
    ) -> Result<Self> {
        let stream = connect_stream(addr)?;
        Self::from_stream(
            addr,
            stream,
            FrameMailbox::default(),
            remote_viewport,
            pixel_formats,
        )
    }

    #[cfg(test)]
    pub(super) fn from_stream(
        addr: SocketAddr,
        mut stream: TcpStream,
        frames: FrameMailbox,
        remote_viewport: (u16, u16),
        pixel_formats: V2PixelFormats,
    ) -> Result<Self> {
        write_hello(&mut stream, remote_viewport, pixel_formats)?;
        Self::from_negotiated_stream(
            addr,
            stream,
            frames,
            remote_viewport,
            pixel_formats,
            v3::ClientMode::Legacy,
            None,
        )
    }

    fn from_negotiated_stream(
        addr: SocketAddr,
        stream: TcpStream,
        frames: FrameMailbox,
        remote_viewport: (u16, u16),
        pixel_formats: V2PixelFormats,
        transport: v3::ClientMode,
        encodings: Option<v3::Encodings>,
    ) -> Result<Self> {
        // The socket is shared with a reconnector thread. When the reader
        // hits EOF, it clears the shared slot and wakes the reconnector,
        // which retries until PaperSpoon is reachable again and swaps in a
        // fresh socket — proactive auto-reconnect without user input.
        frames.set_viewport(remote_viewport);
        let runtime_wake = frames.runtime_wake();
        let connection = Arc::new(Mutex::new(ConnectionState::connected(
            stream,
            encodings.is_some(),
        )));
        let remote_viewport = Arc::new(Mutex::new(remote_viewport));
        let (outbound_tx, outbound_rx) = mpsc::sync_channel(OUTBOUND_QUEUE_CAPACITY);
        let (wake_tx, wake_rx) = mpsc::channel::<()>();

        let reader_stream = connection
            .lock()
            .expect("shared stream lock")
            .clone_stream()?
            .into_stream();
        let reader_handle = spawn_reader(
            reader_stream,
            frames.clone(),
            wake_tx.clone(),
            pixel_formats,
            encodings,
        );

        // Reconnector: wake on EOF, clear slot, retry connect until success,
        // install fresh socket + reader, then wait for the next EOF.
        let stopping = Arc::new(StopSignal::default());
        let writer = spawn_writer(
            Arc::clone(&connection),
            outbound_rx,
            Arc::clone(&stopping),
            runtime_wake.clone(),
        );
        let worker = Reconnector {
            addr,
            pixel_formats,
            transport,
            runtime_wake,
            stopping: Arc::clone(&stopping),
            connection: Arc::clone(&connection),
            frames: frames.clone(),
            wake: wake_tx.clone(),
            viewport: Arc::clone(&remote_viewport),
        };
        let reconnector = std::thread::spawn(move || worker.run(wake_rx, reader_handle));

        Ok(Self {
            connection,
            remote_viewport,
            frames,
            outbound_tx: Some(outbound_tx),
            wake_tx: Some(wake_tx),
            stopping,
            writer: Some(writer),
            reconnector: Some(reconnector),
            startup_rx: None,
            pixel_formats,
            transport,
        })
    }

    pub(super) fn promote_startup(&mut self) {
        let update = match self.startup_rx.as_ref() {
            None => return,
            Some(startup_rx) => match startup_rx.try_recv() {
                Ok(update) => update,
                Err(TryRecvError::Empty) => return,
                Err(TryRecvError::Disconnected) => {
                    self.startup_rx.take();
                    eprintln!("transport error at startup: PaperSpoon startup worker stopped");
                    return;
                }
            },
        };

        match update {
            StartupUpdate::Connected {
                addr,
                stream,
                encodings,
            } => {
                self.accept_startup(addr, stream, encodings);
            }
            StartupUpdate::Failed { error, retry_after } => {
                if let Some(delay) = retry_after {
                    eprintln!(
                        "transport error at startup: {error:#}; retrying in {} ms",
                        delay.as_millis()
                    );
                } else {
                    self.startup_rx.take();
                    eprintln!("transport error at startup: {error:#}");
                }
            }
        }
    }

    fn accept_startup(
        &mut self,
        addr: SocketAddr,
        mut stream: TcpStream,
        encodings: Option<v3::Encodings>,
    ) {
        let remote_viewport = *self.remote_viewport.lock().expect("remote viewport lock");
        if self.transport == v3::ClientMode::Legacy
            && let Err(error) = write_hello(&mut stream, remote_viewport, self.pixel_formats)
        {
            self.startup_rx.take();
            eprintln!("transport error at startup: {error:#}");
            return;
        }
        match Self::from_negotiated_stream(
            addr,
            stream,
            self.frames.clone(),
            remote_viewport,
            self.pixel_formats,
            self.transport,
            encodings,
        ) {
            Ok(paperspoon) => {
                self.startup_rx.take();
                *self = paperspoon;
                eprintln!("transport: connected to PaperSpoon");
            }
            Err(error) => {
                self.startup_rx.take();
                eprintln!("transport error at startup: {error:#}");
            }
        }
    }
}

struct Reconnector {
    addr: SocketAddr,
    pixel_formats: V2PixelFormats,
    transport: v3::ClientMode,
    runtime_wake: RuntimeWake,
    stopping: Arc<StopSignal>,
    connection: Arc<Mutex<ConnectionState>>,
    frames: FrameMailbox,
    wake: mpsc::Sender<()>,
    viewport: Arc<Mutex<(u16, u16)>>,
}

impl Reconnector {
    fn run(self, events: mpsc::Receiver<()>, mut reader: std::thread::JoinHandle<()>) {
        while events.recv().is_ok() {
            let _ = reader.join();
            let disconnected = self
                .connection
                .lock()
                .expect("shared stream lock")
                .disconnect();
            if disconnected {
                self.runtime_wake.notify();
            }
            let Some(next) = self.retry() else { break };
            reader = next;
        }
    }

    fn retry(&self) -> Option<std::thread::JoinHandle<()>> {
        while !self.stopping.is_requested() {
            let viewport = *self.viewport.lock().expect("remote viewport lock");
            let session = connect_stream(self.addr)
                .and_then(|stream| {
                    negotiate(
                        stream,
                        self.addr,
                        viewport,
                        self.pixel_formats,
                        self.transport,
                    )
                })
                .and_then(|(stream, encodings)| {
                    let reader = stream.try_clone()?;
                    Ok((stream, reader, encodings))
                });
            match session {
                Ok((stream, reader, encodings)) => {
                    let mut guard = self.connection.lock().expect("shared stream lock");
                    if self.stopping.is_requested() {
                        let _ = stream.shutdown(Shutdown::Both);
                        return None;
                    }
                    guard.reconnect(stream, encodings.is_some());
                    drop(guard);
                    self.runtime_wake.notify();
                    return Some(spawn_reader(
                        reader,
                        self.frames.clone(),
                        self.wake.clone(),
                        self.pixel_formats,
                        encodings,
                    ));
                }
                Err(error) => {
                    eprintln!("PaperSpoon reconnect: {error:#}");
                    if !self.stopping.wait_retry(STARTUP_RETRY_INTERVAL) {
                        break;
                    }
                }
            }
        }
        None
    }
}
