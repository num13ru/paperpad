use image::{GrayImage, ImageFormat, ImageReader, Luma};
use std::{path::Path, sync::Arc};

/// Prepared before publication. Rendering selects a size without doing file I/O or scaling.
#[derive(Debug, PartialEq, Eq)]
pub struct Icon(Vec<GrayImage>);

impl Icon {
    pub fn artwork(image: &image::DynamicImage) -> Arc<Self> {
        Arc::new(Self::prepare(&image.to_luma8()))
    }
    pub fn load(path: &Path) -> Option<Arc<Self>> {
        if !path.is_file() {
            return None;
        }
        let mut reader = ImageReader::open(path).ok()?;
        reader.set_format(ImageFormat::Png);
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(4096);
        limits.max_image_height = Some(4096);
        limits.max_alloc = Some(64 * 1024 * 1024);
        reader.limits(limits);
        let source = reader.decode().ok()?.into_luma_alpha8();
        let gray = GrayImage::from_fn(source.width(), source.height(), |x, y| {
            let [l, a] = source.get_pixel(x, y).0;
            Luma([255 - ((255 - u16::from(l)) * u16::from(a) / 255) as u8])
        });
        Some(Arc::new(Self::prepare(&gray)))
    }

    fn prepare(gray: &GrayImage) -> Self {
        const BAYER: [[i16; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
        Self(
            [24, 48, 96, 144, 208]
                .into_iter()
                .map(|limit| {
                    let size = gray.width().max(gray.height());
                    let scaled = |n: u32| (n * limit / size).max(1);
                    let mut mask = image::imageops::thumbnail(
                        gray,
                        scaled(gray.width()),
                        scaled(gray.height()),
                    );
                    for (x, y, pixel) in mask.enumerate_pixels_mut() {
                        let threshold = 96 + 9 * BAYER[(y % 4) as usize][(x % 4) as usize];
                        pixel.0[0] = if i16::from(pixel.0[0]) < threshold {
                            0
                        } else {
                            255
                        };
                    }
                    mask
                })
                .collect(),
        )
    }

    pub(crate) fn fit(&self, limit: u16) -> Option<&GrayImage> {
        self.0
            .iter()
            .rev()
            .find(|image| image.width().max(image.height()) <= u32::from(limit))
    }
}

#[test]
fn scaled_masks_preserve_aspect_and_cache_size() {
    let icon = Icon::prepare(&GrayImage::new(240, 120));
    let mask = icon.fit(100).unwrap();
    assert_eq!(mask.dimensions(), (96, 48));
    assert!(std::ptr::eq(mask, icon.fit(100).unwrap()));
    assert!(icon.fit(12).is_none());
}
