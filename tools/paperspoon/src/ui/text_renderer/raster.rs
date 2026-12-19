//! Glyph rasterization, clipping, and coverage buffers.

use cosmic_text::{Color, Shaping, Wrap};

use super::{
    HorizontalAlignment, TextError, TextMeasurement, TextRect, TextRenderer, TextRequest,
    attrs_for, new_buffer,
};

/// Dense coverage clipped to both the request rectangle and canvas bounds.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct CoverageMask {
    origin_x: u16,
    origin_y: u16,
    width: u16,
    height: u16,
    pixels: Vec<u8>,
}

impl CoverageMask {
    pub const fn origin(&self) -> (u16, u16) {
        (self.origin_x, self.origin_y)
    }

    pub const fn dimensions(&self) -> (u16, u16) {
        (self.width, self.height)
    }

    pub fn pixels(&self) -> &[u8] {
        &self.pixels
    }

    fn empty(origin_x: u16, origin_y: u16) -> Self {
        Self {
            origin_x,
            origin_y,
            width: 0,
            height: 0,
            pixels: Vec::new(),
        }
    }

    #[cfg(test)]
    pub(crate) fn for_test(
        origin_x: u16,
        origin_y: u16,
        width: u16,
        height: u16,
        pixels: Vec<u8>,
    ) -> Self {
        assert_eq!(pixels.len(), usize::from(width) * usize::from(height));
        Self {
            origin_x,
            origin_y,
            width,
            height,
            pixels,
        }
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RasterizedText {
    pub measurement: TextMeasurement,
    pub text_origin_x: i32,
    pub baseline_y: i32,
    pub ink_bounds: Option<TextRect>,
    pub mask: CoverageMask,
}

#[derive(Clone, Copy, Debug)]
struct ClippedRect {
    x: u16,
    y: u16,
    width: u16,
    height: u16,
}

fn intersect_canvas(
    area: TextRect,
    canvas_width: u16,
    canvas_height: u16,
) -> Result<Option<ClippedRect>, TextError> {
    let area_right = area
        .x
        .checked_add(i32::from(area.width))
        .ok_or(TextError::CoordinateOverflow)?;
    let area_bottom = area
        .y
        .checked_add(i32::from(area.height))
        .ok_or(TextError::CoordinateOverflow)?;
    let left = area.x.max(0);
    let top = area.y.max(0);
    let right = area_right.min(i32::from(canvas_width));
    let bottom = area_bottom.min(i32::from(canvas_height));
    if left >= right || top >= bottom {
        return Ok(None);
    }
    Ok(Some(ClippedRect {
        x: u16::try_from(left).map_err(|_| TextError::CoordinateOverflow)?,
        y: u16::try_from(top).map_err(|_| TextError::CoordinateOverflow)?,
        width: u16::try_from(right - left).map_err(|_| TextError::CoordinateOverflow)?,
        height: u16::try_from(bottom - top).map_err(|_| TextError::CoordinateOverflow)?,
    }))
}

fn composite_coverage(
    pixels: &mut [u8],
    clip: ClippedRect,
    (horizontal_shift, vertical_shift): (i32, i32),
    (glyph_x, glyph_y): (i32, i32),
    (glyph_width, glyph_height): (u32, u32),
    coverage: u8,
) {
    for offset_y in 0..glyph_height {
        let Some(y) = glyph_y
            .checked_add(vertical_shift)
            .and_then(|value| value.checked_add_unsigned(offset_y))
        else {
            continue;
        };
        let Some(relative_y) = y.checked_sub(i32::from(clip.y)) else {
            continue;
        };
        if relative_y < 0 || relative_y >= i32::from(clip.height) {
            continue;
        }
        for offset_x in 0..glyph_width {
            let Some(x) = glyph_x
                .checked_add(horizontal_shift)
                .and_then(|value| value.checked_add_unsigned(offset_x))
            else {
                continue;
            };
            let Some(relative_x) = x.checked_sub(i32::from(clip.x)) else {
                continue;
            };
            if relative_x < 0 || relative_x >= i32::from(clip.width) {
                continue;
            }
            let Ok(relative_x) = usize::try_from(relative_x) else {
                continue;
            };
            let Ok(relative_y) = usize::try_from(relative_y) else {
                continue;
            };
            let destination = relative_y * usize::from(clip.width) + relative_x;
            pixels[destination] = pixels[destination].max(coverage);
        }
    }
}

fn ink_bounds(mask: &CoverageMask) -> Option<TextRect> {
    let mut minimum_x = mask.width;
    let mut minimum_y = mask.height;
    let mut maximum_x = 0;
    let mut maximum_y = 0;
    let mut found = false;
    for y in 0..mask.height {
        for x in 0..mask.width {
            if mask.pixels[usize::from(y) * usize::from(mask.width) + usize::from(x)] == 0 {
                continue;
            }
            found = true;
            minimum_x = minimum_x.min(x);
            minimum_y = minimum_y.min(y);
            maximum_x = maximum_x.max(x);
            maximum_y = maximum_y.max(y);
        }
    }
    found.then(|| TextRect {
        x: i32::from(mask.origin_x + minimum_x),
        y: i32::from(mask.origin_y + minimum_y),
        width: maximum_x - minimum_x + 1,
        height: maximum_y - minimum_y + 1,
    })
}

impl TextRenderer {
    pub fn rasterize(
        &mut self,
        request: TextRequest<'_>,
        canvas_width: u16,
        canvas_height: u16,
    ) -> Result<RasterizedText, TextError> {
        if canvas_width == 0 || canvas_height == 0 {
            return Err(TextError::InvalidCanvas {
                width: canvas_width,
                height: canvas_height,
            });
        }
        if request.area.width == 0 || request.area.height == 0 {
            return Err(TextError::InvalidArea {
                width: request.area.width,
                height: request.area.height,
            });
        }
        let clip = intersect_canvas(request.area, canvas_width, canvas_height)?;
        let measurement = self.measure(
            request.role,
            request.text,
            request.area.width,
            request.overflow,
        )?;
        let text_origin_x = aligned_origin(request, &measurement)?;

        let Some(clip) = clip else {
            return Ok(RasterizedText {
                measurement,
                text_origin_x,
                baseline_y: request.baseline_y,
                ink_bounds: None,
                mask: CoverageMask::empty(0, 0),
            });
        };
        if measurement.displayed_text.is_empty() {
            return Ok(RasterizedText {
                measurement,
                text_origin_x,
                baseline_y: request.baseline_y,
                ink_bounds: None,
                mask: CoverageMask::empty(clip.x, clip.y),
            });
        }

        let mask = self.render_mask(request, clip, text_origin_x, &measurement)?;
        Ok(RasterizedText {
            measurement,
            text_origin_x,
            baseline_y: request.baseline_y,
            ink_bounds: ink_bounds(&mask),
            mask,
        })
    }

    fn render_mask(
        &mut self,
        request: TextRequest<'_>,
        clip: ClippedRect,
        text_origin_x: i32,
        measurement: &TextMeasurement,
    ) -> Result<CoverageMask, TextError> {
        let pixel_count = usize::from(clip.width)
            .checked_mul(usize::from(clip.height))
            .ok_or(TextError::AllocationOverflow)?;
        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(pixel_count)
            .map_err(|error| TextError::AllocationFailed(error.to_string()))?;
        pixels.resize(pixel_count, 0);

        let style = request.role.style();
        let mut buffer = new_buffer(&mut self.font_system, style);
        let attrs = attrs_for(style);
        {
            let mut buffer = buffer.borrow_with(&mut self.font_system);
            buffer.set_size(None, Some(f32::from(style.line_height)));
            buffer.set_wrap(Wrap::None);
            buffer.set_text(&measurement.displayed_text, &attrs, Shaping::Advanced, None);
            let line_y = buffer
                .layout_runs()
                .next()
                .ok_or(TextError::LayoutUnavailable)?
                .line_y;
            let vertical_shift = request
                .baseline_y
                .checked_sub(line_y.round() as i32)
                .ok_or(TextError::CoordinateOverflow)?;
            buffer.draw(
                &mut self.glyph_cache,
                Color::rgb(0, 0, 0),
                |x, y, pixel_width, pixel_height, color| {
                    composite_coverage(
                        &mut pixels,
                        clip,
                        (text_origin_x, vertical_shift),
                        (x, y),
                        (pixel_width, pixel_height),
                        color.a(),
                    );
                },
            );
        }

        Ok(CoverageMask {
            origin_x: clip.x,
            origin_y: clip.y,
            width: clip.width,
            height: clip.height,
            pixels,
        })
    }
}

fn aligned_origin(
    request: TextRequest<'_>,
    measurement: &TextMeasurement,
) -> Result<i32, TextError> {
    let measured_width = measurement.advance_millipixels as f64 / 1000.0;
    let alignment_offset = match request.alignment {
        HorizontalAlignment::Left => 0.0,
        HorizontalAlignment::Center => (f64::from(request.area.width) - measured_width) / 2.0,
        HorizontalAlignment::Right => f64::from(request.area.width) - measured_width,
    };
    let text_origin_x = request
        .area
        .x
        .checked_add(alignment_offset.round() as i32)
        .ok_or(TextError::CoordinateOverflow)?;
    Ok(text_origin_x)
}
