//! Wire encoding and validation of protocol-v2 framebuffer payloads.

use crate::framebuffer::PixelFormat as V2PixelFormat;
use crate::framebuffer::{
    Frame, FrameError, Gray8Frame, Mono1Frame, validate_gray8_pixels, validate_mono1_pixels,
};

use super::v2::{V2_HEADER_LEN, V2EncodeError, V2Header, V2MessageType, V2PayloadError};

pub const V2_FRAME_PREFIX_LEN: usize = 16;

pub(super) const MONO1_FORMAT_VALUE: u8 = 1;
pub(super) const GRAY8_FORMAT_VALUE: u8 = 2;

const fn pixel_format_value(pixel_format: V2PixelFormat) -> u8 {
    match pixel_format {
        V2PixelFormat::Mono1 => MONO1_FORMAT_VALUE,
        V2PixelFormat::Gray8 => GRAY8_FORMAT_VALUE,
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

pub(super) fn decode_frame(payload: &[u8]) -> Result<V2FramePayload<'_>, V2PayloadError> {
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
