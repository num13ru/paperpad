//! Inbound frame decoding and latest-frame delivery to the runtime.

use std::io::{self, BufRead, BufReader, Read};
use std::net::TcpStream;
use std::sync::{Arc, Mutex, mpsc::Sender};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use paper_protocol::v3;
use paper_protocol::{
    V2_HEADER_LEN, V2DecodeResult, V2MessageType, V2Payload, V2PixelFormat, V2PixelFormats,
    decode_v2_message, decode_v2_payload,
};

use super::RuntimeWake;
use crate::latency;

#[derive(Debug, Eq, PartialEq)]
pub(crate) struct ReceivedFrame {
    frame_id: u64,
    width: u16,
    height: u16,
    pixel_format: V2PixelFormat,
    stride: usize,
    data: Vec<u8>,
    pixel_offset: usize,
    receive_decode_elapsed: Duration,
}

impl ReceivedFrame {
    pub(crate) fn frame_id(&self) -> u64 {
        self.frame_id
    }

    pub(crate) fn width(&self) -> u16 {
        self.width
    }

    pub(crate) fn height(&self) -> u16 {
        self.height
    }

    pub(crate) fn pixel_format(&self) -> V2PixelFormat {
        self.pixel_format
    }

    pub(crate) fn stride(&self) -> usize {
        self.stride
    }

    pub(crate) fn pixels(&self) -> &[u8] {
        &self.data[self.pixel_offset..]
    }

    pub(crate) fn receive_decode_us(&self) -> u128 {
        self.receive_decode_elapsed.as_micros()
    }
}

#[derive(Default)]
struct FrameMailboxState {
    viewport: (u16, u16),
    pending: Option<ReceivedFrame>,
}

#[derive(Clone, Default)]
pub(super) struct FrameMailbox {
    state: Arc<Mutex<FrameMailboxState>>,
    runtime_wake: RuntimeWake,
}

#[derive(Debug, Eq, PartialEq)]
pub(super) struct FrameDimensionMismatch {
    expected: (u16, u16),
    actual: (u16, u16),
}

impl std::fmt::Display for FrameDimensionMismatch {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            formatter,
            "frame dimensions {}x{} do not match remote viewport {}x{}",
            self.actual.0, self.actual.1, self.expected.0, self.expected.1
        )
    }
}

impl FrameMailbox {
    pub(super) fn with_runtime_wake(runtime_wake: RuntimeWake) -> Self {
        Self {
            state: Arc::default(),
            runtime_wake,
        }
    }

    pub(super) fn runtime_wake(&self) -> RuntimeWake {
        self.runtime_wake.clone()
    }

    fn viewport(&self) -> (u16, u16) {
        self.state.lock().expect("frame mailbox lock").viewport
    }

    pub(super) fn set_viewport(&self, viewport: (u16, u16)) {
        let mut state = self.state.lock().expect("frame mailbox lock");
        state.viewport = viewport;
        if state
            .pending
            .as_ref()
            .is_some_and(|frame| (frame.width(), frame.height()) != viewport)
        {
            state.pending = None;
        }
    }

    pub(super) fn publish(&self, frame: ReceivedFrame) -> Result<(), FrameDimensionMismatch> {
        {
            let mut state = self.state.lock().expect("frame mailbox lock");
            let actual = (frame.width(), frame.height());
            if actual != state.viewport {
                return Err(FrameDimensionMismatch {
                    expected: state.viewport,
                    actual,
                });
            }
            state.pending = Some(frame);
        }
        self.runtime_wake.notify();
        Ok(())
    }

    pub(super) fn take(&self) -> Option<ReceivedFrame> {
        self.state
            .lock()
            .expect("frame mailbox lock")
            .pending
            .take()
    }

    #[cfg(test)]
    pub(super) fn pending_frame_id(&self) -> Option<u64> {
        self.state
            .lock()
            .expect("frame mailbox lock")
            .pending
            .as_ref()
            .map(ReceivedFrame::frame_id)
    }
}

pub(super) fn spawn_reader(
    stream: TcpStream,
    frames: FrameMailbox,
    wake_tx: Sender<()>,
    formats: V2PixelFormats,
    encodings: Option<v3::Encodings>,
) -> JoinHandle<()> {
    std::thread::spawn(move || {
        let mut reader = BufReader::new(stream);
        let mut decoder = v3::FrameDecoder::default();
        loop {
            let result = match encodings {
                Some(encodings) => {
                    read_v3_frame(&mut reader, &frames, formats, encodings, &mut decoder)
                }
                None => read_inbound_frame(&mut reader),
            };
            match result {
                Ok(Some(frame)) => match frames.publish(frame) {
                    Ok(()) => {}
                    Err(error) => eprintln!("frame rejected: {error}"),
                },
                Ok(None) => break,
                Err(error) => {
                    eprintln!("transport error reading PaperSpoon: {error}");
                    break;
                }
            }
        }
        let _ = wake_tx.send(());
    })
}

pub(super) fn read_inbound_frame<R: BufRead>(reader: &mut R) -> io::Result<Option<ReceivedFrame>> {
    if reader.fill_buf()?.is_empty() {
        return Ok(None);
    }
    read_v2_frame(reader).map(Some)
}

pub(super) fn read_v2_frame<R: Read>(reader: &mut R) -> io::Result<ReceivedFrame> {
    // The production reader calls this after fill_buf sees the first frame bytes.
    // Idle time before a frame begins is excluded from this measurement.
    let receive_decode_started = Instant::now();
    let mut encoded = vec![0; V2_HEADER_LEN];
    reader.read_exact(&mut encoded)?;

    let additional = match decode_v2_message(&encoded).map_err(invalid_v2_data)? {
        V2DecodeResult::Incomplete { additional } => additional,
        V2DecodeResult::Complete { .. } => 0,
    };
    if additional > 0 {
        let header_len = encoded.len();
        encoded.resize(header_len + additional, 0);
        reader.read_exact(&mut encoded[header_len..])?;
    }

    let V2DecodeResult::Complete { message, consumed } =
        decode_v2_message(&encoded).map_err(invalid_v2_data)?
    else {
        return Err(io::Error::new(
            io::ErrorKind::UnexpectedEof,
            "incomplete protocol-v2 message",
        ));
    };
    if consumed != encoded.len() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "protocol-v2 reader consumed an unexpected byte count",
        ));
    }
    if message.message_type() != V2MessageType::Frame {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "PaperSpoon sent unexpected {:?} message",
                message.message_type()
            ),
        ));
    }

    let V2Payload::Frame(frame) = decode_v2_payload(message).map_err(invalid_v2_data)? else {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "PaperSpoon message type and typed payload disagreed",
        ));
    };
    let receive_decode_elapsed = receive_decode_started.elapsed();
    latency::record(
        "frame_received",
        None,
        &format!(
            ",\"frame_id\":{},\"receive_decode_us\":{}",
            frame.frame_id(),
            receive_decode_elapsed.as_micros()
        ),
    );
    Ok(ReceivedFrame {
        frame_id: frame.frame_id(),
        width: frame.width(),
        height: frame.height(),
        pixel_format: frame.pixel_format(),
        stride: frame.stride(),
        data: encoded,
        pixel_offset: V2_HEADER_LEN + paper_protocol::V2_FRAME_PREFIX_LEN,
        receive_decode_elapsed,
    })
}

pub(super) fn read_v3_frame(
    reader: &mut impl BufRead,
    frames: &FrameMailbox,
    formats: V2PixelFormats,
    encodings: v3::Encodings,
    decoder: &mut v3::FrameDecoder,
) -> io::Result<Option<ReceivedFrame>> {
    if reader.fill_buf()?.is_empty() {
        return Ok(None);
    }
    let started = Instant::now();
    let mut bytes = [0; V2_HEADER_LEN];
    reader.read_exact(&mut bytes)?;
    let header = v3::Header::decode(bytes)?;
    let (width, height) = frames.viewport();
    let received = decoder.read_frame(
        reader,
        header,
        v3::Viewport {
            width,
            height,
            formats,
        },
        encodings,
    )?;
    let receive_decode_elapsed = started.elapsed();
    let frame = received.frame;
    latency::record(
        "frame_received",
        None,
        &format!(
            ",\"frame_id\":{},\"receive_decode_us\":{},\"encoding\":\"{:?}\",\"wire_bytes\":{},\
             \"raw_bytes\":{},\"decode_us\":{},\"validation_us\":{}",
            received.id,
            receive_decode_elapsed.as_micros(),
            received.encoding,
            received.encoded_len,
            frame.pixels().len(),
            received.decode_elapsed.as_micros(),
            received.validation_elapsed.as_micros()
        ),
    );
    Ok(Some(ReceivedFrame {
        frame_id: received.id,
        width,
        height,
        pixel_format: frame.pixel_format(),
        stride: frame.stride(),
        data: frame.into_pixels(),
        pixel_offset: 0,
        receive_decode_elapsed,
    }))
}

fn invalid_v2_data(error: impl std::fmt::Display) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, error.to_string())
}
