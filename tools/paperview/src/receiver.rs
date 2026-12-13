use std::collections::TryReserveError;
use std::fmt;
use std::io::{self, Read};

use paper_protocol::v3;
use paper_protocol::{
    Frame, FrameError, V2_HEADER_LEN, V2DecodeError, V2DecodeResult, V2MessageType, V2Payload,
    V2PayloadError, decode_v2_message, decode_v2_payload,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ReceivedFrame {
    frame_id: u64,
    frame: Frame,
    pub(crate) encoding: v3::Encoding,
    pub(crate) wire_bytes: usize,
    pub(crate) decode_elapsed: std::time::Duration,
}

impl ReceivedFrame {
    pub fn frame_id(&self) -> u64 {
        self.frame_id
    }

    pub fn frame(&self) -> &Frame {
        &self.frame
    }

    pub fn into_frame(self) -> Frame {
        self.frame
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ReadPhase {
    Header,
    Payload,
}

#[derive(Debug)]
pub enum FrameReadError {
    InvalidViewport {
        width: u16,
        height: u16,
    },
    Io {
        phase: ReadPhase,
        received: usize,
        source: io::Error,
    },
    TruncatedHeader {
        received: usize,
    },
    Decode(V2DecodeError),
    Allocation {
        requested: usize,
        source: TryReserveError,
    },
    TruncatedPayload {
        expected: usize,
        received: usize,
    },
    FramingInvariant(String),
    Payload(V2PayloadError),
    UnexpectedMessage(V2MessageType),
    ViewportMismatch {
        expected_width: u16,
        expected_height: u16,
        actual_width: u16,
        actual_height: u16,
    },
    Frame(FrameError),
}

impl fmt::Display for FrameReadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidViewport { width, height } => {
                write!(
                    formatter,
                    "expected viewport must be nonzero, got {width}x{height}"
                )
            }
            Self::Io {
                phase,
                received,
                source,
            } => {
                write!(
                    formatter,
                    "I/O error after {received} bytes while reading {phase:?}: {source}"
                )
            }
            Self::TruncatedHeader { received } => write!(
                formatter,
                "PPFB stream ended after {received} of {V2_HEADER_LEN} header bytes"
            ),
            Self::Decode(error) => write!(formatter, "invalid PPFB v2 header: {error}"),
            Self::Allocation { requested, source } => write!(
                formatter,
                "could not allocate {requested} bytes for bounded PPFB message: {source}"
            ),
            Self::TruncatedPayload { expected, received } => write!(
                formatter,
                "PPFB stream ended after {received} of {expected} payload bytes"
            ),
            Self::FramingInvariant(message) => {
                write!(formatter, "PPFB framing invariant failed: {message}")
            }
            Self::Payload(error) => write!(formatter, "invalid PPFB v2 payload: {error}"),
            Self::UnexpectedMessage(message_type) => write!(
                formatter,
                "unexpected server-to-client PPFB message {message_type:?}; expected Frame"
            ),
            Self::ViewportMismatch {
                expected_width,
                expected_height,
                actual_width,
                actual_height,
            } => write!(
                formatter,
                "frame viewport {actual_width}x{actual_height} does not match negotiated \
                 {expected_width}x{expected_height}"
            ),
            Self::Frame(error) => write!(formatter, "could not own validated PPFB frame: {error}"),
        }
    }
}

impl std::error::Error for FrameReadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            Self::Decode(error) => Some(error),
            Self::Allocation { source, .. } => Some(source),
            Self::Payload(error) => Some(error),
            Self::Frame(error) => Some(error),
            Self::InvalidViewport { .. }
            | Self::TruncatedHeader { .. }
            | Self::TruncatedPayload { .. }
            | Self::FramingInvariant(_)
            | Self::UnexpectedMessage(_)
            | Self::ViewportMismatch { .. } => None,
        }
    }
}

pub fn read_next_frame(
    reader: &mut impl Read,
    expected_width: u16,
    expected_height: u16,
) -> Result<Option<ReceivedFrame>, FrameReadError> {
    if expected_width == 0 || expected_height == 0 {
        return Err(FrameReadError::InvalidViewport {
            width: expected_width,
            height: expected_height,
        });
    }

    let Some(header) = read_header(reader)? else {
        return Ok(None);
    };
    let additional = match decode_v2_message(&header).map_err(FrameReadError::Decode)? {
        V2DecodeResult::Incomplete { additional } => additional,
        V2DecodeResult::Complete { .. } => 0,
    };
    let mut encoded = allocate_message(header, additional)?;
    if additional != 0 {
        let received =
            read_until_eof_or_full(reader, &mut encoded[V2_HEADER_LEN..], ReadPhase::Payload)?;
        if received != additional {
            return Err(FrameReadError::TruncatedPayload {
                expected: additional,
                received,
            });
        }
    }

    decode_frame(&encoded, expected_width, expected_height).map(Some)
}

fn decode_frame(
    encoded: &[u8],
    expected_width: u16,
    expected_height: u16,
) -> Result<ReceivedFrame, FrameReadError> {
    let message = match decode_v2_message(encoded).map_err(FrameReadError::Decode)? {
        V2DecodeResult::Complete { message, consumed } if consumed == encoded.len() => message,
        V2DecodeResult::Complete { consumed, .. } => {
            return Err(FrameReadError::FramingInvariant(format!(
                "decoder consumed {consumed} of {} bytes",
                encoded.len()
            )));
        }
        V2DecodeResult::Incomplete { additional } => {
            return Err(FrameReadError::FramingInvariant(format!(
                "decoder still needs {additional} bytes after exact payload read"
            )));
        }
    };
    let message_type = message.message_type();
    let payload = decode_v2_payload(message).map_err(FrameReadError::Payload)?;
    let V2Payload::Frame(frame) = payload else {
        return Err(FrameReadError::UnexpectedMessage(message_type));
    };
    if frame.width() != expected_width || frame.height() != expected_height {
        return Err(FrameReadError::ViewportMismatch {
            expected_width,
            expected_height,
            actual_width: frame.width(),
            actual_height: frame.height(),
        });
    }
    let frame_id = frame.frame_id();
    let frame = frame.to_owned_frame().map_err(FrameReadError::Frame)?;
    Ok(ReceivedFrame {
        frame_id,
        frame,
        encoding: v3::Encoding::Raw,
        wire_bytes: encoded.len(),
        decode_elapsed: std::time::Duration::ZERO,
    })
}

fn allocate_message(
    header: [u8; V2_HEADER_LEN],
    additional: usize,
) -> Result<Vec<u8>, FrameReadError> {
    let total = V2_HEADER_LEN.checked_add(additional).ok_or_else(|| {
        FrameReadError::FramingInvariant("message length overflowed usize".into())
    })?;
    let mut encoded = Vec::new();
    encoded
        .try_reserve_exact(total)
        .map_err(|source| FrameReadError::Allocation {
            requested: total,
            source,
        })?;
    encoded.extend_from_slice(&header);
    encoded.resize(total, 0);
    Ok(encoded)
}

pub(crate) fn read_next_v3_frame(
    reader: &mut impl Read,
    decoder: &mut v3::FrameDecoder,
    viewport: v3::Viewport,
    encodings: v3::Encodings,
) -> Result<Option<ReceivedFrame>, FrameReadError> {
    let Some(bytes) = read_header(reader)? else {
        return Ok(None);
    };
    let header = v3::Header::decode(bytes).map_err(|source| FrameReadError::Io {
        phase: ReadPhase::Header,
        received: V2_HEADER_LEN,
        source,
    })?;
    let received = decoder
        .read_frame(reader, header, viewport, encodings)
        .map_err(|source| FrameReadError::Io {
            phase: ReadPhase::Payload,
            received: 0,
            source,
        })?;
    Ok(Some(ReceivedFrame {
        frame_id: received.id,
        frame: received.frame,
        encoding: received.encoding,
        wire_bytes: received.encoded_len,
        decode_elapsed: received.decode_elapsed,
    }))
}

fn read_header(reader: &mut impl Read) -> Result<Option<[u8; V2_HEADER_LEN]>, FrameReadError> {
    let mut header = [0; V2_HEADER_LEN];
    let received = read_until_eof_or_full(reader, &mut header, ReadPhase::Header)?;
    match received {
        0 => Ok(None),
        V2_HEADER_LEN => Ok(Some(header)),
        received => Err(FrameReadError::TruncatedHeader { received }),
    }
}

fn read_until_eof_or_full(
    reader: &mut impl Read,
    buffer: &mut [u8],
    phase: ReadPhase,
) -> Result<usize, FrameReadError> {
    let mut received = 0;
    while received < buffer.len() {
        match reader.read(&mut buffer[received..]) {
            Ok(0) => break,
            Ok(count) => received += count,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(source) => {
                return Err(FrameReadError::Io {
                    phase,
                    received,
                    source,
                });
            }
        }
    }
    Ok(received)
}

#[cfg(test)]
mod tests;
