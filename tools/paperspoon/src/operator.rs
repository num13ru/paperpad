//! Typed operator commands and diagnostic frame generation.

use crate::now_playing_provider::FakeChange;
use std::path::PathBuf;

use paper_protocol::{
    Gray8Frame, Mono1Frame, PixelFormat, V2_FRAME_PREFIX_LEN, V2_MAX_PAYLOAD_LEN, encode_v2_frame,
    gray8_payload_len, mono1_payload_len, mono1_stride,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DiagnosticPattern {
    White,
    Black,
    Horizontal,
    Checkerboard,
    Border,
    Corners,
    GrayGradient,
    GrayBars,
    Gray(u8),
}

impl DiagnosticPattern {
    pub fn name(self) -> &'static str {
        match self {
            Self::White => "white",
            Self::Black => "black",
            Self::Horizontal => "horizontal",
            Self::Checkerboard => "checkerboard",
            Self::Border => "border",
            Self::Corners => "corners",
            Self::GrayGradient => "gray-gradient",
            Self::GrayBars => "gray-bars",
            Self::Gray(_) => "gray",
        }
    }

    pub fn pixel_format(self) -> PixelFormat {
        match self {
            Self::White
            | Self::Black
            | Self::Horizontal
            | Self::Checkerboard
            | Self::Border
            | Self::Corners => PixelFormat::Mono1,
            Self::GrayGradient | Self::GrayBars | Self::Gray(_) => PixelFormat::Gray8,
        }
    }

    fn is_black(self, x: u16, y: u16, width: u16, height: u16) -> bool {
        match self {
            Self::White => false,
            Self::Black => true,
            Self::Horizontal => y & 1 == 0,
            Self::Checkerboard => (x ^ y) & 1 == 0,
            Self::Border => x == 0 || y == 0 || x == width - 1 || y == height - 1,
            Self::Corners => corner_marker(x, y, width, height),
            Self::GrayGradient | Self::GrayBars | Self::Gray(_) => {
                unreachable!("Gray8 pattern used as Mono1")
            }
        }
    }

    fn gray8_value(self, x: u16, width: u16) -> u8 {
        match self {
            Self::GrayGradient if width == 1 => 0,
            Self::GrayGradient => {
                let numerator = u32::from(x) * u32::from(u8::MAX);
                (numerator / u32::from(width - 1)) as u8
            }
            Self::GrayBars => {
                let level = (u32::from(x) * 16 / u32::from(width)).min(15) as u8;
                level * 17
            }
            Self::Gray(value) => value,
            Self::White
            | Self::Black
            | Self::Horizontal
            | Self::Checkerboard
            | Self::Border
            | Self::Corners => unreachable!("Mono1 pattern used as Gray8"),
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DiagnosticFrame {
    pattern: DiagnosticPattern,
    width: u16,
    height: u16,
}

impl DiagnosticFrame {
    /// Validates non-zero dimensions, then wraps the pattern and size.
    pub fn new(pattern: DiagnosticPattern, width: u16, height: u16) -> Result<Self, String> {
        validate_dimensions(width, height)?;
        Ok(Self {
            pattern,
            width,
            height,
        })
    }
}

impl DiagnosticFrame {
    pub fn pattern_name(self) -> &'static str {
        self.pattern.name()
    }

    pub fn dimensions(self) -> (u16, u16) {
        (self.width, self.height)
    }

    pub fn pixel_format(self) -> PixelFormat {
        self.pattern.pixel_format()
    }

    pub fn encode(self, frame_id: u64) -> Result<Vec<u8>, String> {
        let pixel_bytes = match self.pixel_format() {
            PixelFormat::Mono1 => mono1_payload_len(self.width, self.height),
            PixelFormat::Gray8 => gray8_payload_len(self.width, self.height),
        }
        .ok_or_else(|| "diagnostic frame dimensions overflow payload size".to_string())?;
        let payload_bytes = V2_FRAME_PREFIX_LEN
            .checked_add(pixel_bytes)
            .ok_or_else(|| "diagnostic frame payload size overflow".to_string())?;
        if payload_bytes > V2_MAX_PAYLOAD_LEN {
            return Err(format!(
                "diagnostic frame payload is {payload_bytes} bytes; maximum is {V2_MAX_PAYLOAD_LEN}"
            ));
        }

        match self.pixel_format() {
            PixelFormat::Mono1 => {
                let pixels = self.mono_pixels(pixel_bytes);
                let frame = Mono1Frame::new(self.width, self.height, pixels)
                    .map_err(|error| format!("failed to build diagnostic frame: {error}"))?;
                encode_v2_frame(frame_id, &frame)
                    .map_err(|error| format!("failed to encode diagnostic frame: {error}"))
            }
            PixelFormat::Gray8 => {
                let mut pixels = vec![0_u8; pixel_bytes];
                for row in pixels.chunks_exact_mut(usize::from(self.width)) {
                    for (x, pixel) in row.iter_mut().enumerate() {
                        *pixel = self.pattern.gray8_value(x as u16, self.width);
                    }
                }
                let frame = Gray8Frame::new(self.width, self.height, pixels)
                    .map_err(|error| format!("failed to build diagnostic frame: {error}"))?;
                encode_v2_frame(frame_id, &frame)
                    .map_err(|error| format!("failed to encode diagnostic frame: {error}"))
            }
        }
    }

    fn mono_pixels(self, pixel_bytes: usize) -> Vec<u8> {
        let stride = mono1_stride(self.width);
        let mut pixels = vec![0_u8; pixel_bytes];
        for y in 0..self.height {
            for x in 0..self.width {
                if self.pattern.is_black(x, y, self.width, self.height) {
                    let byte = usize::from(y) * stride + usize::from(x / 8);
                    pixels[byte] |= 0x80 >> (x % 8);
                }
            }
        }
        pixels
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum OperatorCommand {
    Frame(DiagnosticFrame),
    Jpeg(PathBuf),
    NowPlaying,
    LiveNowPlaying(LiveCommand),
    Video(VideoCommand),
    ApplicationFrame { width: u16, height: u16 },
}

impl OperatorCommand {
    pub fn requires_target(&self) -> bool {
        !matches!(
            self,
            Self::LiveNowPlaying(_)
                | Self::Video(
                    VideoCommand::PauseResume | VideoCommand::Stop | VideoCommand::Status
                )
        )
    }

    /// Create an application frame request with nonzero dimensions.
    pub fn application_frame(width: u16, height: u16) -> Result<Self, String> {
        validate_dimensions(width, height)?;
        Ok(Self::ApplicationFrame { width, height })
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum LiveCommand {
    Start,
    Stop,
    Status,
    Refresh,
    Fake(FakeChange),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VideoCommand {
    Play(VideoMode),
    PauseResume,
    Stop,
    Status,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VideoMode {
    Bayer,
    Threshold,
    BlueNoise,
}

fn validate_dimensions(width: u16, height: u16) -> Result<(), String> {
    if width == 0 || height == 0 {
        return Err("frame dimensions must be nonzero".to_string());
    }
    Ok(())
}

pub fn parse_dimensions(dimensions: &str) -> Result<(u16, u16), String> {
    let (width, height) = dimensions
        .split_once('x')
        .ok_or_else(|| "dimensions must use <width>x<height>".to_string())?;
    let width = width
        .parse::<u16>()
        .map_err(|_| format!("invalid frame width '{width}'"))?;
    let height = height
        .parse::<u16>()
        .map_err(|_| format!("invalid frame height '{height}'"))?;
    validate_dimensions(width, height)?;
    Ok((width, height))
}

/// Four differently sized filled blocks make every corner distinguishable.
fn corner_marker(x: u16, y: u16, width: u16, height: u16) -> bool {
    let largest = width.min(height).min(256);
    let top_right = (largest * 3 / 4).max(1);
    let bottom_left = (largest / 2).max(1);
    let bottom_right = (largest / 4).max(1);

    (x < largest && y < largest)
        || (x >= width.saturating_sub(top_right) && y < top_right)
        || (x < bottom_left && y >= height.saturating_sub(bottom_left))
        || (x >= width.saturating_sub(bottom_right) && y >= height.saturating_sub(bottom_right))
}

#[cfg(test)]
mod tests {
    use super::*;
    use paper_protocol::{
        Frame, Mono1Pixel, V2DecodeResult, V2Payload, decode_v2_message, decode_v2_payload,
    };

    fn decoded_owned_frame(spec: DiagnosticFrame) -> (u64, Frame) {
        let encoded = spec.encode(42).expect("encode diagnostic frame");
        let V2DecodeResult::Complete { message, consumed } =
            decode_v2_message(&encoded).expect("decode message")
        else {
            panic!("complete message expected");
        };
        assert_eq!(consumed, encoded.len());
        let V2Payload::Frame(frame) = decode_v2_payload(message).expect("decode payload") else {
            panic!("Frame expected");
        };
        let frame_id = frame.frame_id();
        (frame_id, frame.to_owned_frame().expect("owned frame"))
    }

    fn decoded_frame(spec: DiagnosticFrame) -> (u64, Mono1Frame) {
        let (frame_id, frame) = decoded_owned_frame(spec);
        let Frame::Mono1(frame) = frame else {
            panic!("Mono1 frame expected");
        };
        (frame_id, frame)
    }

    fn diagnostic(pattern: DiagnosticPattern, width: u16, height: u16) -> DiagnosticFrame {
        DiagnosticFrame::new(pattern, width, height).expect("diagnostic frame")
    }

    #[test]
    fn viewport_editor_and_frame_constructors_validate_dimensions() {
        assert_eq!(parse_dimensions("1272x1624"), Ok((1272, 1624)));
        assert_eq!(
            OperatorCommand::application_frame(1272, 1624),
            Ok(OperatorCommand::ApplicationFrame {
                width: 1272,
                height: 1624,
            })
        );
        for invalid in ["", "1272", "0x1624", "1272x0", "1272x1624 extra", "65536x1"] {
            assert!(parse_dimensions(invalid).is_err(), "{invalid}");
        }
        assert!(OperatorCommand::application_frame(0, 128).is_err());
        assert!(DiagnosticFrame::new(DiagnosticPattern::Border, 9, 0).is_err());
        let frame = diagnostic(DiagnosticPattern::Border, 9, 2);
        assert_eq!(frame.pattern_name(), "border");
        assert_eq!(frame.dimensions(), (9, 2));
    }

    #[test]
    fn white_black_stripes_and_checkerboard_have_expected_pixels() {
        for (pattern, expected) in [
            (DiagnosticPattern::White, Mono1Pixel::White),
            (DiagnosticPattern::Black, Mono1Pixel::Black),
        ] {
            let (frame_id, frame) = decoded_frame(DiagnosticFrame {
                pattern,
                width: 9,
                height: 2,
            });
            assert_eq!(frame_id, 42);
            assert!((0..2).all(|y| (0..9).all(|x| frame.pixel(x, y) == Some(expected))));
        }

        let (_, horizontal) = decoded_frame(DiagnosticFrame {
            pattern: DiagnosticPattern::Horizontal,
            width: 9,
            height: 2,
        });
        assert_eq!(horizontal.pixel(8, 0), Some(Mono1Pixel::Black));
        assert_eq!(horizontal.pixel(8, 1), Some(Mono1Pixel::White));

        let (_, checkerboard) = decoded_frame(DiagnosticFrame {
            pattern: DiagnosticPattern::Checkerboard,
            width: 9,
            height: 2,
        });
        assert_eq!(checkerboard.pixel(0, 0), Some(Mono1Pixel::Black));
        assert_eq!(checkerboard.pixel(1, 0), Some(Mono1Pixel::White));
        assert_eq!(checkerboard.pixel(0, 1), Some(Mono1Pixel::White));
        assert_eq!(checkerboard.pixel(8, 1), Some(Mono1Pixel::White));
    }

    #[test]
    fn gray8_commands_render_gradient_bars_and_solid_luminance() {
        let gradient = diagnostic(DiagnosticPattern::GrayGradient, 5, 2);
        assert_eq!(gradient.pattern_name(), "gray-gradient");
        assert_eq!(gradient.pixel_format(), PixelFormat::Gray8);
        let (frame_id, gradient) = decoded_owned_frame(gradient);
        let Frame::Gray8(gradient) = gradient else {
            panic!("Gray8 gradient expected");
        };
        assert_eq!(frame_id, 42);
        assert_eq!(gradient.stride(), 5);
        assert_eq!(
            gradient.pixels(),
            &[0, 63, 127, 191, 255, 0, 63, 127, 191, 255]
        );

        let (_, bars) = decoded_owned_frame(diagnostic(DiagnosticPattern::GrayBars, 16, 2));
        let Frame::Gray8(bars) = bars else {
            panic!("Gray8 bars expected");
        };
        let expected: Vec<u8> = (0..16).map(|level| level * 17).collect();
        assert_eq!(&bars.pixels()[..16], expected);
        assert_eq!(&bars.pixels()[16..], expected);

        for value in [0, 64, 128, 192, 255] {
            let solid = diagnostic(DiagnosticPattern::Gray(value), 3, 2);
            assert_eq!(solid.pattern_name(), "gray");
            let (_, solid) = decoded_owned_frame(solid);
            let Frame::Gray8(solid) = solid else {
                panic!("solid Gray8 frame expected");
            };
            assert_eq!(solid.pixels(), &[value; 6]);
        }

        let (_, one_pixel) = decoded_owned_frame(diagnostic(DiagnosticPattern::GrayGradient, 1, 1));
        let Frame::Gray8(one_pixel) = one_pixel else {
            panic!("one-pixel Gray8 gradient expected");
        };
        assert_eq!(one_pixel.pixels(), &[0]);
    }

    #[test]
    fn border_and_asymmetric_corners_cover_exact_edges() {
        let (_, border) = decoded_frame(DiagnosticFrame {
            pattern: DiagnosticPattern::Border,
            width: 17,
            height: 9,
        });
        assert_eq!(border.pixel(0, 4), Some(Mono1Pixel::Black));
        assert_eq!(border.pixel(16, 4), Some(Mono1Pixel::Black));
        assert_eq!(border.pixel(8, 0), Some(Mono1Pixel::Black));
        assert_eq!(border.pixel(8, 8), Some(Mono1Pixel::Black));
        assert_eq!(border.pixel(8, 4), Some(Mono1Pixel::White));

        let (_, corners) = decoded_frame(DiagnosticFrame {
            pattern: DiagnosticPattern::Corners,
            width: 512,
            height: 512,
        });
        assert_eq!(corners.pixel(200, 200), Some(Mono1Pixel::Black));
        assert_eq!(corners.pixel(300, 200), Some(Mono1Pixel::White));
        assert_eq!(corners.pixel(511, 191), Some(Mono1Pixel::Black));
        assert_eq!(corners.pixel(511, 192), Some(Mono1Pixel::White));
        assert_eq!(corners.pixel(127, 511), Some(Mono1Pixel::Black));
        assert_eq!(corners.pixel(128, 511), Some(Mono1Pixel::White));
        assert_eq!(corners.pixel(511, 511), Some(Mono1Pixel::Black));
    }

    #[test]
    fn oversized_frame_is_rejected_before_pixel_allocation() {
        let frame = DiagnosticFrame {
            pattern: DiagnosticPattern::White,
            width: u16::MAX,
            height: u16::MAX,
        };
        assert!(frame.encode(1).expect_err("oversized").contains("maximum"));

        let gray8 = DiagnosticFrame {
            pattern: DiagnosticPattern::GrayGradient,
            width: u16::MAX,
            height: u16::MAX,
        };
        assert!(
            gray8
                .encode(1)
                .expect_err("oversized Gray8")
                .contains("maximum")
        );
    }
}
