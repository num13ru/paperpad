//! Typed payloads carried by protocol-v2 message framing.

use std::fmt;

use super::framebuffer::{
    Frame, FrameError, Gray8Frame, Gray8FrameError, Mono1Frame, Mono1FrameError, PixelFormat,
    validate_gray8_pixels, validate_mono1_pixels,
};
use super::v2::{
    V2_HEADER_LEN, V2_VERSION, V2EncodeError, V2Header, V2Message, V2MessageType, encode_v2_message,
};

pub const V2_HELLO_PAYLOAD_LEN: usize = 8;
/// Legacy untraced pointer payload retained for decoder compatibility.
pub const V2_POINTER_PAYLOAD_LEN: usize = 4;
/// Session, trace, origin monotonic timestamp, and viewport coordinates.
pub const V2_TRACED_POINTER_PAYLOAD_LEN: usize = 28;
pub const V2_VIEWPORT_PAYLOAD_LEN: usize = 4;
pub const V2_FRAME_PREFIX_LEN: usize = 16;

const MONO1_FORMAT_VALUE: u8 = 1;
const MONO1_FORMAT_MASK: u8 = 1;
const GRAY8_FORMAT_VALUE: u8 = 2;
const GRAY8_FORMAT_MASK: u8 = 1 << 1;
const SUPPORTED_FORMAT_MASK: u8 = MONO1_FORMAT_MASK | GRAY8_FORMAT_MASK;

/// Protocol-v2 name for the transport-independent pixel format.
pub type V2PixelFormat = PixelFormat;

/// Non-empty set of pixel formats advertised by a protocol-v2 peer.
///
/// The private mask keeps unsupported and empty capability sets from being
/// constructed outside protocol decoding.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct V2PixelFormats {
    mask: u8,
}

impl V2PixelFormats {
    pub const MONO1: Self = Self::new(V2PixelFormat::Mono1);
    pub const GRAY8: Self = Self::new(V2PixelFormat::Gray8);

    pub const fn new(pixel_format: V2PixelFormat) -> Self {
        Self {
            mask: pixel_format_mask(pixel_format),
        }
    }

    pub const fn with(self, pixel_format: V2PixelFormat) -> Self {
        Self {
            mask: self.mask | pixel_format_mask(pixel_format),
        }
    }

    pub const fn supports(self, pixel_format: V2PixelFormat) -> bool {
        self.mask & pixel_format_mask(pixel_format) != 0
    }

    #[cfg(feature = "compression")]
    pub(crate) const fn mask(self) -> u8 {
        self.mask
    }

    pub(crate) const fn from_mask(mask: u8) -> Option<Self> {
        if mask != 0 && mask & !SUPPORTED_FORMAT_MASK == 0 {
            Some(Self { mask })
        } else {
            None
        }
    }
}

const fn pixel_format_mask(pixel_format: V2PixelFormat) -> u8 {
    match pixel_format {
        V2PixelFormat::Mono1 => MONO1_FORMAT_MASK,
        V2PixelFormat::Gray8 => GRAY8_FORMAT_MASK,
    }
}

const fn pixel_format_value(pixel_format: V2PixelFormat) -> u8 {
    match pixel_format {
        V2PixelFormat::Mono1 => MONO1_FORMAT_VALUE,
        V2PixelFormat::Gray8 => GRAY8_FORMAT_VALUE,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct V2Hello {
    viewport_width: u16,
    viewport_height: u16,
    pixel_formats: V2PixelFormats,
}

impl V2Hello {
    /// Construct the existing Mono1-only capability advertisement.
    pub fn new(viewport_width: u16, viewport_height: u16) -> Self {
        Self::with_pixel_formats(viewport_width, viewport_height, V2PixelFormats::MONO1)
    }

    /// Construct a Hello with an explicit non-empty pixel-format set.
    pub fn with_pixel_formats(
        viewport_width: u16,
        viewport_height: u16,
        pixel_formats: V2PixelFormats,
    ) -> Self {
        Self {
            viewport_width,
            viewport_height,
            pixel_formats,
        }
    }

    pub fn protocol_version(self) -> u8 {
        V2_VERSION
    }

    pub fn viewport_width(self) -> u16 {
        self.viewport_width
    }

    pub fn viewport_height(self) -> u16 {
        self.viewport_height
    }

    pub fn pixel_formats(self) -> V2PixelFormats {
        self.pixel_formats
    }

    pub fn supports(self, pixel_format: V2PixelFormat) -> bool {
        self.pixel_formats.supports(pixel_format)
    }

    pub fn encode_message(self) -> Result<Vec<u8>, V2EncodeError> {
        let mut payload = [0; V2_HELLO_PAYLOAD_LEN];
        payload[0] = V2_VERSION;
        payload[1] = self.pixel_formats.mask;
        payload[4..6].copy_from_slice(&self.viewport_width.to_be_bytes());
        payload[6..8].copy_from_slice(&self.viewport_height.to_be_bytes());
        encode_v2_message(V2MessageType::Hello, &payload)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct V2Viewport {
    width: u16,
    height: u16,
}

impl V2Viewport {
    pub fn new(width: u16, height: u16) -> Self {
        Self { width, height }
    }

    pub fn width(self) -> u16 {
        self.width
    }

    pub fn height(self) -> u16 {
        self.height
    }

    pub fn encode_message(self) -> Result<Vec<u8>, V2EncodeError> {
        let mut payload = [0; V2_VIEWPORT_PAYLOAD_LEN];
        payload[0..2].copy_from_slice(&self.width.to_be_bytes());
        payload[2..4].copy_from_slice(&self.height.to_be_bytes());
        encode_v2_message(V2MessageType::ViewportChanged, &payload)
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum V2PointerPhase {
    Down,
    Up,
}

impl V2PointerPhase {
    fn message_type(self) -> V2MessageType {
        match self {
            Self::Down => V2MessageType::PointerDown,
            Self::Up => V2MessageType::PointerUp,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct V2PointerTrace {
    session_id: u64,
    trace_id: u64,
    origin_mono_us: u64,
}

impl V2PointerTrace {
    pub fn new(session_id: u64, trace_id: u64, origin_mono_us: u64) -> Self {
        Self {
            session_id,
            trace_id,
            origin_mono_us,
        }
    }

    pub fn session_id(self) -> u64 {
        self.session_id
    }

    pub fn trace_id(self) -> u64 {
        self.trace_id
    }

    pub fn origin_mono_us(self) -> u64 {
        self.origin_mono_us
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct V2Pointer {
    phase: V2PointerPhase,
    x: u16,
    y: u16,
    trace: Option<V2PointerTrace>,
}

impl V2Pointer {
    pub fn new(phase: V2PointerPhase, x: u16, y: u16) -> Self {
        Self {
            phase,
            x,
            y,
            trace: None,
        }
    }

    pub fn new_traced(phase: V2PointerPhase, x: u16, y: u16, trace: V2PointerTrace) -> Self {
        Self {
            phase,
            x,
            y,
            trace: Some(trace),
        }
    }

    pub fn phase(self) -> V2PointerPhase {
        self.phase
    }

    pub fn x(self) -> u16 {
        self.x
    }

    pub fn y(self) -> u16 {
        self.y
    }

    pub fn trace(self) -> Option<V2PointerTrace> {
        self.trace
    }

    pub fn encode_message(self) -> Result<Vec<u8>, V2EncodeError> {
        let Some(trace) = self.trace else {
            let mut payload = [0; V2_POINTER_PAYLOAD_LEN];
            payload[0..2].copy_from_slice(&self.x.to_be_bytes());
            payload[2..4].copy_from_slice(&self.y.to_be_bytes());
            return encode_v2_message(self.phase.message_type(), &payload);
        };

        let mut payload = [0; V2_TRACED_POINTER_PAYLOAD_LEN];
        payload[0..8].copy_from_slice(&trace.session_id.to_be_bytes());
        payload[8..16].copy_from_slice(&trace.trace_id.to_be_bytes());
        payload[16..24].copy_from_slice(&trace.origin_mono_us.to_be_bytes());
        payload[24..26].copy_from_slice(&self.x.to_be_bytes());
        payload[26..28].copy_from_slice(&self.y.to_be_bytes());
        encode_v2_message(self.phase.message_type(), &payload)
    }
}

/// Borrowed validated framebuffer accepted by the protocol-v2 encoder.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum V2FrameRef<'a> {
    Mono1(&'a Mono1Frame),
    Gray8(&'a Gray8Frame),
}

impl<'a> V2FrameRef<'a> {
    pub(crate) fn width(self) -> u16 {
        match self {
            Self::Mono1(frame) => frame.width(),
            Self::Gray8(frame) => frame.width(),
        }
    }

    pub(crate) fn height(self) -> u16 {
        match self {
            Self::Mono1(frame) => frame.height(),
            Self::Gray8(frame) => frame.height(),
        }
    }

    pub(crate) fn pixel_format(self) -> V2PixelFormat {
        match self {
            Self::Mono1(_) => V2PixelFormat::Mono1,
            Self::Gray8(_) => V2PixelFormat::Gray8,
        }
    }

    pub(crate) fn pixels(self) -> &'a [u8] {
        match self {
            Self::Mono1(frame) => frame.pixels(),
            Self::Gray8(frame) => frame.pixels(),
        }
    }
}

impl<'a> From<&'a Mono1Frame> for V2FrameRef<'a> {
    fn from(frame: &'a Mono1Frame) -> Self {
        Self::Mono1(frame)
    }
}

impl<'a> From<&'a Gray8Frame> for V2FrameRef<'a> {
    fn from(frame: &'a Gray8Frame) -> Self {
        Self::Gray8(frame)
    }
}

impl<'a> From<&'a Frame> for V2FrameRef<'a> {
    fn from(frame: &'a Frame) -> Self {
        match frame {
            Frame::Mono1(frame) => Self::Mono1(frame),
            Frame::Gray8(frame) => Self::Gray8(frame),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct V2FramePayload<'a> {
    frame_id: u64,
    width: u16,
    height: u16,
    pixel_format: V2PixelFormat,
    stride: usize,
    pixels: &'a [u8],
}

impl<'a> V2FramePayload<'a> {
    pub fn frame_id(self) -> u64 {
        self.frame_id
    }

    pub fn width(self) -> u16 {
        self.width
    }

    pub fn height(self) -> u16 {
        self.height
    }

    pub fn stride(self) -> usize {
        self.stride
    }

    pub fn pixel_format(self) -> V2PixelFormat {
        self.pixel_format
    }

    pub fn pixels(self) -> &'a [u8] {
        self.pixels
    }

    pub fn to_owned_frame(self) -> Result<Frame, FrameError> {
        Frame::new(
            self.width,
            self.height,
            self.pixel_format,
            self.pixels.to_vec(),
        )
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum V2Payload<'a> {
    Hello(V2Hello),
    Pointer(V2Pointer),
    ViewportChanged(V2Viewport),
    Frame(V2FramePayload<'a>),
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum V2PayloadError {
    InvalidLength {
        message_type: V2MessageType,
        expected: usize,
        actual: usize,
    },
    TruncatedFrameMetadata {
        minimum: usize,
        actual: usize,
    },
    HelloVersion(u8),
    UnsupportedPixelFormatMask(u8),
    UnsupportedPixelFormat(u8),
    NonZeroReserved {
        message_type: V2MessageType,
        value: u32,
    },
    Mono1(Mono1FrameError),
    Gray8(Gray8FrameError),
}

impl fmt::Display for V2PayloadError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidLength {
                message_type,
                expected,
                actual,
            } => write!(
                formatter,
                "{message_type:?} payload must be {expected} bytes, got {actual}"
            ),
            Self::TruncatedFrameMetadata { minimum, actual } => write!(
                formatter,
                "Frame payload needs at least {minimum} metadata bytes, got {actual}"
            ),
            Self::HelloVersion(version) => {
                write!(formatter, "Hello advertises unsupported version {version}")
            }
            Self::UnsupportedPixelFormatMask(mask) => {
                write!(
                    formatter,
                    "Hello has unsupported pixel-format mask 0x{mask:02x}"
                )
            }
            Self::UnsupportedPixelFormat(pixel_format) => {
                write!(
                    formatter,
                    "Frame has unsupported pixel format {pixel_format}"
                )
            }
            Self::NonZeroReserved {
                message_type,
                value,
            } => write!(
                formatter,
                "{message_type:?} reserved payload bytes must be zero, got 0x{value:x}"
            ),
            Self::Mono1(error) => write!(formatter, "invalid Mono1 frame payload: {error}"),
            Self::Gray8(error) => write!(formatter, "invalid Gray8 frame payload: {error}"),
        }
    }
}

impl std::error::Error for V2PayloadError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Mono1(error) => Some(error),
            Self::Gray8(error) => Some(error),
            Self::InvalidLength { .. }
            | Self::TruncatedFrameMetadata { .. }
            | Self::HelloVersion(_)
            | Self::UnsupportedPixelFormatMask(_)
            | Self::UnsupportedPixelFormat(_)
            | Self::NonZeroReserved { .. } => None,
        }
    }
}

impl From<Mono1FrameError> for V2PayloadError {
    fn from(error: Mono1FrameError) -> Self {
        Self::Mono1(error)
    }
}

impl From<Gray8FrameError> for V2PayloadError {
    fn from(error: Gray8FrameError) -> Self {
        Self::Gray8(error)
    }
}

/// Encode a validated Mono1 or Gray8 framebuffer as one complete v2 Frame message.
pub fn encode_v2_frame<'a>(
    frame_id: u64,
    frame: impl Into<V2FrameRef<'a>>,
) -> Result<Vec<u8>, V2EncodeError> {
    let frame = frame.into();
    let payload_len = V2_FRAME_PREFIX_LEN + frame.pixels().len();
    let header = V2Header::new(V2MessageType::Frame, payload_len)?;
    let mut encoded = Vec::with_capacity(V2_HEADER_LEN + payload_len);
    encoded.extend_from_slice(&header.encode());
    encoded.extend_from_slice(&frame_id.to_be_bytes());
    encoded.extend_from_slice(&frame.width().to_be_bytes());
    encoded.extend_from_slice(&frame.height().to_be_bytes());
    encoded.push(pixel_format_value(frame.pixel_format()));
    encoded.extend_from_slice(&[0; 3]);
    encoded.extend_from_slice(frame.pixels());
    Ok(encoded)
}

/// Decode and validate the typed payload of one complete v2 message.
pub fn decode_v2_payload(message: V2Message<'_>) -> Result<V2Payload<'_>, V2PayloadError> {
    let message_type = message.message_type();
    let payload = message.payload();
    match message_type {
        V2MessageType::Hello => decode_hello(payload).map(V2Payload::Hello),
        V2MessageType::PointerDown => {
            decode_pointer(V2PointerPhase::Down, payload).map(V2Payload::Pointer)
        }
        V2MessageType::PointerUp => {
            decode_pointer(V2PointerPhase::Up, payload).map(V2Payload::Pointer)
        }
        V2MessageType::ViewportChanged => decode_viewport(payload).map(V2Payload::ViewportChanged),
        V2MessageType::Frame => decode_frame(payload).map(V2Payload::Frame),
    }
}

fn decode_hello(payload: &[u8]) -> Result<V2Hello, V2PayloadError> {
    require_exact_length(V2MessageType::Hello, payload, V2_HELLO_PAYLOAD_LEN)?;
    if payload[0] != V2_VERSION {
        return Err(V2PayloadError::HelloVersion(payload[0]));
    }
    let pixel_formats = V2PixelFormats::from_mask(payload[1])
        .ok_or(V2PayloadError::UnsupportedPixelFormatMask(payload[1]))?;
    let reserved = u16::from_be_bytes(payload[2..4].try_into().expect("two-byte payload slice"));
    if reserved != 0 {
        return Err(V2PayloadError::NonZeroReserved {
            message_type: V2MessageType::Hello,
            value: u32::from(reserved),
        });
    }

    Ok(V2Hello::with_pixel_formats(
        u16::from_be_bytes(payload[4..6].try_into().expect("two-byte payload slice")),
        u16::from_be_bytes(payload[6..8].try_into().expect("two-byte payload slice")),
        pixel_formats,
    ))
}

fn decode_pointer(phase: V2PointerPhase, payload: &[u8]) -> Result<V2Pointer, V2PayloadError> {
    match payload.len() {
        V2_POINTER_PAYLOAD_LEN => Ok(V2Pointer::new(
            phase,
            u16::from_be_bytes(payload[0..2].try_into().expect("two-byte payload slice")),
            u16::from_be_bytes(payload[2..4].try_into().expect("two-byte payload slice")),
        )),
        V2_TRACED_POINTER_PAYLOAD_LEN => Ok(V2Pointer::new_traced(
            phase,
            u16::from_be_bytes(payload[24..26].try_into().expect("two-byte payload slice")),
            u16::from_be_bytes(payload[26..28].try_into().expect("two-byte payload slice")),
            V2PointerTrace::new(
                u64::from_be_bytes(payload[0..8].try_into().expect("eight-byte payload slice")),
                u64::from_be_bytes(payload[8..16].try_into().expect("eight-byte payload slice")),
                u64::from_be_bytes(
                    payload[16..24]
                        .try_into()
                        .expect("eight-byte payload slice"),
                ),
            ),
        )),
        _ => Err(V2PayloadError::InvalidLength {
            message_type: phase.message_type(),
            expected: V2_POINTER_PAYLOAD_LEN,
            actual: payload.len(),
        }),
    }
}

fn decode_viewport(payload: &[u8]) -> Result<V2Viewport, V2PayloadError> {
    require_exact_length(
        V2MessageType::ViewportChanged,
        payload,
        V2_VIEWPORT_PAYLOAD_LEN,
    )?;
    Ok(V2Viewport::new(
        u16::from_be_bytes(payload[0..2].try_into().expect("two-byte payload slice")),
        u16::from_be_bytes(payload[2..4].try_into().expect("two-byte payload slice")),
    ))
}

fn decode_frame(payload: &[u8]) -> Result<V2FramePayload<'_>, V2PayloadError> {
    if payload.len() < V2_FRAME_PREFIX_LEN {
        return Err(V2PayloadError::TruncatedFrameMetadata {
            minimum: V2_FRAME_PREFIX_LEN,
            actual: payload.len(),
        });
    }

    let frame_id = u64::from_be_bytes(payload[0..8].try_into().expect("eight-byte payload slice"));
    let width = u16::from_be_bytes(payload[8..10].try_into().expect("two-byte payload slice"));
    let height = u16::from_be_bytes(payload[10..12].try_into().expect("two-byte payload slice"));
    let pixel_format = match payload[12] {
        MONO1_FORMAT_VALUE => V2PixelFormat::Mono1,
        GRAY8_FORMAT_VALUE => V2PixelFormat::Gray8,
        unsupported => return Err(V2PayloadError::UnsupportedPixelFormat(unsupported)),
    };
    let reserved =
        u32::from(payload[13]) << 16 | u32::from(payload[14]) << 8 | u32::from(payload[15]);
    if reserved != 0 {
        return Err(V2PayloadError::NonZeroReserved {
            message_type: V2MessageType::Frame,
            value: reserved,
        });
    }
    let pixels = &payload[V2_FRAME_PREFIX_LEN..];
    let stride = match pixel_format {
        V2PixelFormat::Mono1 => {
            validate_mono1_pixels(width, height, pixels).map_err(V2PayloadError::Mono1)?
        }
        V2PixelFormat::Gray8 => {
            validate_gray8_pixels(width, height, pixels).map_err(V2PayloadError::Gray8)?
        }
    };

    Ok(V2FramePayload {
        frame_id,
        width,
        height,
        pixel_format,
        stride,
        pixels,
    })
}

fn require_exact_length(
    message_type: V2MessageType,
    payload: &[u8],
    expected: usize,
) -> Result<(), V2PayloadError> {
    if payload.len() == expected {
        Ok(())
    } else {
        Err(V2PayloadError::InvalidLength {
            message_type,
            expected,
            actual: payload.len(),
        })
    }
}

#[cfg(test)]
mod tests;
