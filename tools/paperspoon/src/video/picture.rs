use paper_protocol::{Mono1Frame, Mono1Pixel};
use paperspoon::mono_renderer::MonoCanvas;
use paperspoon::operator::VideoMode;

use super::Rotation;

const SOURCE_WIDTH: u32 = 480;
const SOURCE_HEIGHT: u32 = 360;
const BAYER4: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

const BLUE_NOISE_512: &[u8; 512 * 512] = include_bytes!("../../assets/blue-noise-512.raw");
const BLUE_NOISE_1024: &[u8; 1024 * 1024] = include_bytes!("../../assets/blue-noise-1024.raw");

#[derive(Clone, Copy)]
pub(super) enum Conversion {
    Threshold(u8),
    Bayer4,
    BlueNoise512,
    BlueNoise1024,
}

impl Conversion {
    pub(super) fn new(mode: VideoMode, threshold: u8, (width, height): (u16, u16)) -> Self {
        match mode {
            VideoMode::Threshold => Self::Threshold(threshold),
            VideoMode::Bayer => Self::Bayer4,
            VideoMode::BlueNoise if width.max(height) <= 512 => Self::BlueNoise512,
            VideoMode::BlueNoise => Self::BlueNoise1024,
        }
    }

    pub(super) fn label(self) -> String {
        match self {
            Self::Threshold(value) => format!("threshold {value}"),
            Self::Bayer4 => "Bayer 4×4".into(),
            Self::BlueNoise512 => "Blue noise 512×512".into(),
            Self::BlueNoise1024 => "Blue noise 1024×1024".into(),
        }
    }

    fn is_black(self, luminance: u8, x: u16, y: u16) -> bool {
        let cutoff = match self {
            Self::Threshold(value) => value,
            Self::Bayer4 => 16 * BAYER4[usize::from(y % 4)][usize::from(x % 4)] + 8,
            Self::BlueNoise512 => BLUE_NOISE_512[usize::from(y % 512) * 512 + usize::from(x % 512)],
            Self::BlueNoise1024 => {
                BLUE_NOISE_1024[usize::from(y % 1024) * 1024 + usize::from(x % 1024)]
            }
        };
        luminance < cutoff
    }
}

#[derive(Clone, Copy)]
pub(super) struct Picture {
    viewport: (u16, u16),
    size: (u16, u16),
}

impl Picture {
    pub(super) fn new(viewport: (u16, u16), full_width: bool, rotation: Rotation) -> Self {
        let (source_width, source_height) = match rotation {
            Rotation::Clockwise90 | Rotation::Clockwise270 => (SOURCE_HEIGHT, SOURCE_WIDTH),
            Rotation::None | Rotation::HalfTurn => (SOURCE_WIDTH, SOURCE_HEIGHT),
        };
        let (w, h) = viewport;
        let (mut w, mut h) = (u32::from(w), u32::from(h));
        if !full_width {
            w = w.min(source_width);
            h = h.min(source_height);
        }
        let size = (
            w.min(h * source_width / source_height).max(1) as u16,
            h.min(w * source_height / source_width).max(1) as u16,
        );
        Self { viewport, size }
    }

    pub(super) fn size(self) -> (u16, u16) {
        self.size
    }

    pub(super) fn compose(
        self,
        pixels: &[u8],
        conversion: Conversion,
    ) -> Result<Mono1Frame, String> {
        let (w, h) = self.size;
        let (vw, vh) = self.viewport;
        let mut canvas = MonoCanvas::new(vw, vh).map_err(|error| error.to_string())?;
        if pixels.len() != usize::from(w) * usize::from(h) {
            return Err("Decoded video frame has an unexpected size".into());
        }
        let (left, top) = ((vw - w) / 2, (vh - h) / 2);
        for (y, row) in (0..h).zip(pixels.chunks_exact(usize::from(w))) {
            for (x, &luminance) in (0..w).zip(row) {
                if conversion.is_black(luminance, x, y) {
                    canvas.set_pixel(left + x, top + y, Mono1Pixel::Black);
                }
            }
        }
        canvas.into_frame().map_err(|error| error.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use Mono1Pixel::{Black, White};

    fn native_picture(viewport: (u16, u16)) -> Picture {
        Picture::new(viewport, false, Rotation::None)
    }

    #[test]
    fn centers_native_size_and_scales_to_fit_small_viewports() {
        let picture = native_picture((1272, 1624));
        assert_eq!(picture.size(), (480, 360));
        let frame = picture
            .compose(&vec![0; 480 * 360], Conversion::Threshold(128))
            .unwrap();
        assert_eq!(frame.stride(), 159);
        for y in 0..1624 {
            for x in 0..1272 {
                let expected = if (396..876).contains(&x) && (632..992).contains(&y) {
                    Black
                } else {
                    White
                };
                assert_eq!(frame.pixel(x, y), Some(expected));
            }
        }
        assert_eq!(native_picture((127, 60)).size(), (80, 60));
        assert_eq!(native_picture((100, 100)).size(), (100, 75));
        assert_eq!(native_picture((1, 1)).size(), (1, 1));
    }

    #[test]
    fn full_width_fits_the_rotated_aspect_ratio() {
        let viewport = (1272, 1624);
        assert_eq!(
            Picture::new(viewport, true, Rotation::None).size(),
            (1272, 954)
        );
        assert_eq!(
            Picture::new(viewport, true, Rotation::HalfTurn).size(),
            (1272, 954)
        );
        assert_eq!(
            Picture::new(viewport, true, Rotation::Clockwise90).size(),
            (1218, 1624)
        );
        assert_eq!(
            Picture::new(viewport, false, Rotation::Clockwise270).size(),
            (360, 480)
        );
        assert_eq!(
            Picture::new((127, 60), true, Rotation::Clockwise90).size(),
            (45, 60)
        );
    }

    #[test]
    fn threshold_uses_msb_first_packing_with_white_padding() {
        let frame = native_picture((5, 1))
            .compose(&[127], Conversion::Threshold(128))
            .unwrap();
        assert_eq!(frame.pixels(), &[0b0010_0000]);
        let frame = native_picture((5, 1))
            .compose(&[128], Conversion::Threshold(128))
            .unwrap();
        assert_eq!(frame.pixels(), &[0]);
    }

    #[test]
    fn bayer_is_anchored_to_the_video_and_preserves_binary_endpoints() {
        let picture = native_picture((11, 3));
        let compose = |value| picture.compose(&[value; 12], Conversion::Bayer4).unwrap();
        let gray = compose(128);
        assert_eq!(gray, compose(128));
        assert_eq!(
            gray.pixels(),
            &[0b0000_1010, 0, 0b0001_0100, 0, 0b0000_1010, 0]
        );
        assert_eq!(
            compose(0).pixels(),
            &[0b0001_1110, 0, 0b0001_1110, 0, 0b0001_1110, 0]
        );
        assert_eq!(compose(255).pixels(), &[0; 6]);
    }

    #[test]
    fn blue_noise_is_static_and_tiles_at_the_selected_size() {
        let small = Conversion::new(VideoMode::BlueNoise, 128, (480, 360));
        let large = Conversion::new(VideoMode::BlueNoise, 128, (1218, 1624));
        assert!(matches!(small, Conversion::BlueNoise512));
        assert!(matches!(large, Conversion::BlueNoise1024));

        for (conversion, side) in [(small, 512), (large, 1024)] {
            let mut black = 0;
            for y in 0..side {
                for x in 0..side {
                    assert!(conversion.is_black(0, x, y));
                    assert!(!conversion.is_black(255, x, y));
                    let pixel = conversion.is_black(128, x, y);
                    assert_eq!(pixel, conversion.is_black(128, x + side, y));
                    assert_eq!(pixel, conversion.is_black(128, x, y + side));
                    black += usize::from(pixel);
                }
            }
            let area = usize::from(side) * usize::from(side);
            assert!((49 * area / 100..=51 * area / 100).contains(&black));
        }

        let picture = native_picture((11, 3));
        let gray = picture.compose(&[128; 12], small).unwrap();
        assert_eq!(gray, picture.compose(&[128; 12], small).unwrap());
    }
}
