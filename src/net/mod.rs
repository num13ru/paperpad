//! Persistent TCP transport for outbound PaperPad input and inbound PaperSpoon
//! control/framebuffer messages.
//!
//! The Kindle connects out to PaperSpoon once at launch and keeps the
//! connection for the run. Protocol-v2 pointer phases use one bounded writer
//! queue so their byte ordering is deterministic. A reader thread
//! consumes inbound protocol-v2 Frame messages,
//! publishing the latest of each into mailboxes the PaperPad runtime drains
//! between events and on a bounded idle poll interval. Frames are validated
//! against the current remote viewport but are not rendered yet.
//!
//! If startup fails, the background worker retries resolution and connection.
//! If an established connection drops, the reconnector retries the same
//! endpoint. Neither path blocks or breaks the PaperPad runtime loop.

use paper_protocol::v3;
use paper_protocol::{V2PixelFormats, V2Pointer, V2PointerPhase, V2PointerTrace};

mod connection;
pub mod discover;
mod frames;
mod startup;

use crate::latency;
#[cfg(target_os = "linux")]
use crate::runtime_wait::RuntimeNotifier;
use anyhow::{Context, Result};
use connection::{ConnectionState, ConnectionStream, ConnectionToken};
pub(crate) use frames::ReceivedFrame;
use frames::{FrameMailbox, spawn_reader};
use startup::StartupUpdate;
use std::io::Write;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::JoinHandle;
use std::time::Duration;

const OUTBOUND_QUEUE_CAPACITY: usize = 16;

/// Main-runtime wakeup, separate from the reader-to-reconnector channel.
#[derive(Clone, Debug, Default)]
struct RuntimeWake {
    #[cfg(target_os = "linux")]
    notifier: Option<RuntimeNotifier>,
}

impl RuntimeWake {
    #[cfg(target_os = "linux")]
    fn new(notifier: RuntimeNotifier) -> Self {
        Self {
            notifier: Some(notifier),
        }
    }

    fn notify(&self) {
        #[cfg(target_os = "linux")]
        match self.notifier.as_ref().map(RuntimeNotifier::notify) {
            Some(Err(error)) => {
                eprintln!("transport failed to notify native runtime: {error}");
            }
            Some(Ok(())) | None => {}
        }

        #[cfg(not(target_os = "linux"))]
        let _ = self;
    }
}

#[derive(Debug, Default)]
struct StopSignal {
    requested: AtomicBool,
    wait_lock: Mutex<()>,
    wait_condvar: Condvar,
}

impl StopSignal {
    fn is_requested(&self) -> bool {
        self.requested.load(Ordering::Acquire)
    }

    fn request(&self) {
        let _guard = self
            .wait_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        self.requested.store(true, Ordering::Release);
        self.wait_condvar.notify_all();
    }

    /// Wait for the retry deadline. Returns `false` when shutdown interrupts it.
    fn wait_retry(&self, delay: Duration) -> bool {
        if self.is_requested() {
            return false;
        }
        let guard = self
            .wait_lock
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let (_guard, _timeout) = self
            .wait_condvar
            .wait_timeout_while(guard, delay, |_| !self.is_requested())
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        !self.is_requested()
    }
}

/// A persistent outbound connection to PaperSpoon with an inbound message
/// queue drained by the PaperPad runtime.
pub struct Paperspoon {
    /// Shared with the reconnector thread; owns the active socket.
    connection: Arc<Mutex<ConnectionState>>,
    remote_viewport: Arc<Mutex<(u16, u16)>>,
    frames: FrameMailbox,
    outbound_tx: Option<SyncSender<QueuedOutbound>>,
    wake_tx: Option<Sender<()>>,
    stopping: Arc<StopSignal>,
    writer: Option<JoinHandle<()>>,
    reconnector: Option<JoinHandle<()>>,
    startup_rx: Option<Receiver<StartupUpdate>>,
    pixel_formats: V2PixelFormats,
    transport: v3::ClientMode,
}

struct QueuedOutbound {
    connection: ConnectionToken,
    bytes: Vec<u8>,
    description: &'static str,
    trace: Option<V2PointerTrace>,
}

fn disconnect_if_current_and_notify(
    connection: &Arc<Mutex<ConnectionState>>,
    candidate: &ConnectionStream,
    runtime_wake: &RuntimeWake,
) -> bool {
    let disconnected = connection
        .lock()
        .expect("shared stream lock")
        .disconnect_if_current(candidate);
    if disconnected {
        runtime_wake.notify();
    }
    disconnected
}

fn write_outbound(
    connection: &Arc<Mutex<ConnectionState>>,
    outbound: &QueuedOutbound,
    runtime_wake: &RuntimeWake,
) -> Result<()> {
    let mut write_stream = {
        let guard = connection.lock().expect("shared stream lock");
        guard.clone_stream_for(&outbound.connection)?
    };
    let write_started = latency::stamp();
    if let Some(trace) = outbound.trace {
        latency::record_at(write_started, "socket_write_start", Some(trace), "");
    }
    if let Err(error) = write_stream.stream_mut().write_all(&outbound.bytes) {
        if let Some(trace) = outbound.trace {
            latency::record("socket_write_error", Some(trace), "");
        }
        disconnect_if_current_and_notify(connection, &write_stream, runtime_wake);
        return Err(error)
            .with_context(|| format!("failed to write {} to PaperSpoon", outbound.description));
    }
    if let Some(trace) = outbound.trace {
        latency::record("socket_write_done", Some(trace), "");
    }
    Ok(())
}

fn spawn_writer(
    connection: Arc<Mutex<ConnectionState>>,
    outbound_rx: Receiver<QueuedOutbound>,
    stopping: Arc<StopSignal>,
    runtime_wake: RuntimeWake,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        while let Ok(outbound) = outbound_rx.recv() {
            if stopping.is_requested() {
                break;
            }
            match write_outbound(&connection, &outbound, &runtime_wake) {
                Err(error) if !stopping.is_requested() => {
                    eprintln!("transport error: {error:#}");
                }
                _ => {}
            }
        }
    })
}

fn enqueue_outbound<T>(outbound_tx: &SyncSender<T>, outbound: T) -> Result<()> {
    match outbound_tx.try_send(outbound) {
        Ok(()) => Ok(()),
        Err(TrySendError::Full(_)) => Err(anyhow::anyhow!("PaperSpoon outbound queue full")),
        Err(TrySendError::Disconnected(_)) => {
            Err(anyhow::anyhow!("PaperSpoon outbound worker stopped"))
        }
    }
}

impl Paperspoon {
    /// Queue one viewport-relative pointer phase for ordered background delivery.
    ///
    /// Disconnected, full-queue, and stopped-worker states fail immediately.
    /// Accepted pointer events are not retried after reconnect.
    #[cfg(test)]
    pub fn send_pointer(&mut self, phase: V2PointerPhase, x: u16, y: u16) -> Result<()> {
        let encoded = V2Pointer::new(phase, x, y).encode_message()?;
        self.enqueue_bytes(encoded, "pointer event", None)
    }

    /// Queue one traced viewport-relative pointer for latency correlation.
    pub fn send_traced_pointer(
        &mut self,
        phase: V2PointerPhase,
        x: u16,
        y: u16,
        trace: V2PointerTrace,
    ) -> Result<()> {
        let encoded = V2Pointer::new_traced(phase, x, y, trace).encode_message()?;
        self.enqueue_bytes(encoded, "traced pointer event", Some(trace))
    }

    fn enqueue_bytes(
        &mut self,
        mut bytes: Vec<u8>,
        description: &'static str,
        trace: Option<V2PointerTrace>,
    ) -> Result<()> {
        self.promote_startup();
        let (connection, uses_v3) = self
            .connection
            .lock()
            .expect("shared stream lock")
            .current_session()?;
        if uses_v3 {
            v3::encode_control(&mut bytes)?;
        }
        let outbound_tx = self
            .outbound_tx
            .as_ref()
            .context("PaperSpoon outbound worker not running")?;
        enqueue_outbound(
            outbound_tx,
            QueuedOutbound {
                connection,
                bytes,
                description,
                trace,
            },
        )
    }

    /// Update dimensions that inbound remote frames must match.
    pub(crate) fn set_remote_viewport(&self, viewport: (u16, u16)) {
        *self.remote_viewport.lock().expect("remote viewport lock") = viewport;
        self.frames.set_viewport(viewport);
    }

    /// Drain the latest validated frame without blocking on network I/O.
    pub(crate) fn poll_frame(&mut self) -> Option<ReceivedFrame> {
        self.promote_startup();
        self.frames.take()
    }

    pub(crate) fn is_connected(&mut self) -> bool {
        self.promote_startup();
        self.connection
            .lock()
            .expect("shared stream lock")
            .is_connected()
    }
}

impl Drop for Paperspoon {
    fn drop(&mut self) {
        self.stopping.request();
        self.startup_rx.take();

        self.connection
            .lock()
            .expect("shared stream lock")
            .disconnect();
        if let Some(wake_tx) = self.wake_tx.take() {
            let _ = wake_tx.send(());
        }
        self.outbound_tx.take();
        if let Some(writer) = self.writer.take() {
            let _ = writer.join();
        }
        if let Some(reconnector) = self.reconnector.take() {
            let _ = reconnector.join();
        }
    }
}

#[cfg(test)]
mod tests;
