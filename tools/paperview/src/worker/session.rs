//! Connected receive loop, ordered pointer writes, and retry diagnostics.

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::{
    Arc,
    atomic::{AtomicU64, Ordering},
    mpsc::{Receiver, TryRecvError},
};
use std::time::Instant;

use crate::connection::connect_session;
use crate::receiver::{
    FrameReadError, ReadPhase, ReceivedFrame, read_next_frame, read_next_v3_frame,
};
use paper_protocol::{V2PixelFormat, V2PixelFormats, v3};

use super::{ConnectionStatus, PointerCommand, Publisher, StopSignal, WorkerConfig};

pub(super) fn run_worker(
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

pub(super) fn send_pending_pointers(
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
