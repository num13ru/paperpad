//! Pure, deterministic Now Playing snapshot composition into a Gray8 frame.

mod live;

pub use live::{LiveControl, LiveLayout, LiveNowPlayingRenderer};

use image::DynamicImage;
use unicode_segmentation::UnicodeSegmentation;

use crate::gray_renderer::GrayCanvas;
use crate::text_renderer::{
    HorizontalAlignment, TextOverflow, TextRect, TextRenderer, TextRequest, TextRole,
};
use paper_protocol::Gray8Frame;

/// Metadata and artwork for a one-shot Now Playing frame.
#[derive(Clone, Debug, PartialEq)]
pub struct NowPlayingSnapshot {
    pub title: String,
    pub artist: Option<String>,
    pub album: Option<String>,
    pub is_playing: Option<bool>,
    pub elapsed_time: Option<f64>,
    pub duration: Option<f64>,
    pub bundle_id: Option<String>,
    pub bundle_name: Option<String>,
    pub artwork: Option<DynamicImage>,
}

const BLACK: u8 = 0;
const MAX_RENDERED_TEXT_CHARS: usize = 256;

struct HeaderLayout {
    margin: u16,
    inner_width: u16,
    artwork_side: u16,
    artwork_y: u16,
    artwork_gap: u16,
    line_gap: u16,
}

impl HeaderLayout {
    fn new(width: u16, height: u16, artwork_max: u16) -> Self {
        let margin = (width.min(height) / 32).clamp(2, 24);
        let inner_width = width.saturating_sub(margin * 2).max(1);
        let artwork_cap = (u32::from(height) * 11 / 20) as u16;
        Self {
            margin,
            inner_width,
            artwork_side: inner_width.min(artwork_cap).min(artwork_max).max(1),
            artwork_y: margin.min(height.saturating_sub(1)),
            artwork_gap: margin,
            line_gap: (margin / 3).clamp(2, 8),
        }
    }

    fn text_start(&self) -> u16 {
        self.artwork_y
            .saturating_add(self.artwork_side)
            .saturating_add(self.artwork_gap)
    }

    fn artwork_bounds(&self, width: u16) -> ControlRect {
        ControlRect {
            x: width.saturating_sub(self.artwork_side) / 2,
            y: self.artwork_y,
            width: self.artwork_side,
            height: self.artwork_side,
        }
    }

    fn metadata_height(&self) -> u16 {
        TextRole::NowPlayingTitle.style().line_height
            + TextRole::NowPlayingMetadata.style().line_height * 2
            + self.line_gap * 3
    }
}

/// Gray8 Now Playing compositor with reusable pinned-font caches.
#[derive(Debug)]
pub struct NowPlayingRenderer {
    text: TextRenderer,
}

struct Line {
    x: u16,
    y: u16,
    width: u16,
    role: TextRole,
    alignment: HorizontalAlignment,
    luminance: u8,
}

impl NowPlayingRenderer {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            text: TextRenderer::new()
                .map_err(|error| format!("failed to initialize Now Playing text: {error}"))?,
        })
    }

    pub fn render(
        &mut self,
        snapshot: &NowPlayingSnapshot,
        width: u16,
        height: u16,
    ) -> Result<Gray8Frame, String> {
        let state = match snapshot.is_playing {
            Some(true) => "PLAYING",
            Some(false) => "PAUSED",
            None => "PLAYBACK UNKNOWN",
        };
        self.render_canvas(
            snapshot,
            snapshot.artwork.as_ref(),
            Some(state),
            (width, height),
            &HeaderLayout::new(width, height, height),
        )?
        .into_frame()
    }

    fn render_canvas(
        &mut self,
        snapshot: &NowPlayingSnapshot,
        artwork: Option<&DynamicImage>,
        state: Option<&str>,
        (width, height): (u16, u16),
        layout: &HeaderLayout,
    ) -> Result<GrayCanvas, String> {
        let mut canvas = GrayCanvas::new(width, height)?;
        let HeaderLayout {
            margin,
            inner_width,
            line_gap,
            ..
        } = *layout;
        let ControlRect {
            x: artwork_x,
            y: artwork_y,
            width: artwork_side,
            ..
        } = layout.artwork_bounds(width);

        let artwork_rendered = artwork.is_some_and(|artwork| {
            canvas
                .draw_image_fit_contain(artwork, artwork_x, artwork_y, artwork_side, artwork_side)
                .is_ok()
        });
        canvas.outline_rect(artwork_x, artwork_y, artwork_side, artwork_side, BLACK);
        if !artwork_rendered {
            self.draw_artwork_placeholder(&mut canvas, artwork_x, artwork_y, artwork_side)?;
        }

        let mut text_y = layout.text_start();
        let title = sanitize_single_line(&snapshot.title);

        let artist = sanitize_single_line(&format!(
            "Artist: {}",
            snapshot.artist.as_deref().unwrap_or("Unknown")
        ));

        let album = sanitize_single_line(&format!(
            "Album: {}",
            snapshot.album.as_deref().unwrap_or("Unknown")
        ));

        for (text, role) in [
            (title.as_str(), TextRole::NowPlayingTitle),
            (artist.as_str(), TextRole::NowPlayingMetadata),
            (album.as_str(), TextRole::NowPlayingMetadata),
        ]
        .into_iter()
        .chain(state.map(|s| (s, TextRole::NowPlayingState)))
        {
            let line = Line {
                x: margin,
                y: text_y,
                width: inner_width,
                role,
                alignment: HorizontalAlignment::Left,
                luminance: BLACK,
            };
            let Some(bottom) = self.draw_line(&mut canvas, text, line)? else {
                return Ok(canvas);
            };
            text_y = bottom.saturating_add(line_gap);
        }

        if state.is_some()
            && let Some(progress) = valid_progress(snapshot)
        {
            self.draw_progress(&mut canvas, layout, text_y, progress)?;
        }

        Ok(canvas)
    }

    fn draw_line(
        &mut self,
        canvas: &mut GrayCanvas,
        text: &str,
        Line {
            x,
            y,
            width,
            role,
            alignment,
            luminance,
        }: Line,
    ) -> Result<Option<u16>, String> {
        let (canvas_width, canvas_height) = canvas.dimensions();
        let line_height = role.style().line_height;
        if y >= canvas_height || canvas_height - y < line_height {
            return Ok(None);
        }
        let measurement = self
            .text
            .measure(role, text, width, TextOverflow::Ellipsis)
            .map_err(|error| format!("failed to measure {role:?} text: {error}"))?;
        let baseline_offset = (measurement.baseline_from_top_millipixels + 500) / 1_000;
        let baseline_y = i32::from(y)
            .checked_add(
                i32::try_from(baseline_offset)
                    .map_err(|_| format!("{role:?} baseline does not fit coordinates"))?,
            )
            .ok_or_else(|| format!("{role:?} baseline coordinate overflow"))?;
        let raster = self
            .text
            .rasterize(
                TextRequest {
                    role,
                    text,
                    area: TextRect {
                        x: i32::from(x),
                        y: i32::from(y),
                        width,
                        height: line_height,
                    },
                    baseline_y,
                    alignment,
                    overflow: TextOverflow::Ellipsis,
                },
                canvas_width,
                canvas_height,
            )
            .map_err(|error| format!("failed to rasterize {role:?} text: {error}"))?;
        canvas.draw_binary_coverage(&raster.mask, luminance);
        Ok(Some(y.saturating_add(line_height)))
    }

    fn draw_artwork_placeholder(
        &mut self,
        canvas: &mut GrayCanvas,
        x: u16,
        y: u16,
        side: u16,
    ) -> Result<(), String> {
        let line_height = TextRole::NowPlayingState.style().line_height;
        if side < line_height {
            return Ok(());
        }
        let line_y = y.saturating_add((side - line_height) / 2);
        self.draw_line(
            canvas,
            "NO ART",
            Line {
                x,
                y: line_y,
                width: side,
                role: TextRole::NowPlayingState,
                alignment: HorizontalAlignment::Center,
                luminance: BLACK,
            },
        )?;
        Ok(())
    }

    fn draw_progress(
        &mut self,
        canvas: &mut GrayCanvas,
        layout: &HeaderLayout,
        text_y: u16,
        (elapsed, duration, ratio): (f64, f64, f64),
    ) -> Result<(), String> {
        let HeaderLayout {
            margin,
            inner_width,
            ..
        } = *layout;
        let (canvas_width, canvas_height) = canvas.dimensions();
        let gap = (margin / 2).clamp(4, 12);
        let bar_height = (canvas_width.min(canvas_height) / 100).clamp(4, 12);
        let bar_y = text_y.saturating_add(gap);
        let time_height = TextRole::NowPlayingMetadata.style().line_height;
        let required_height = bar_height.saturating_add(gap).saturating_add(time_height);
        if bar_y >= canvas_height || canvas_height - bar_y < required_height {
            return Ok(());
        }

        canvas.outline_rect(margin, bar_y, inner_width, bar_height, BLACK);
        let interior_width = inner_width.saturating_sub(2);
        let filled = (f64::from(interior_width) * ratio).round() as u16;
        if filled > 0 && bar_height > 2 {
            canvas.fill_rect(
                margin.saturating_add(1),
                bar_y.saturating_add(1),
                filled,
                bar_height - 2,
                BLACK,
            );
        }

        let time_y = bar_y.saturating_add(bar_height).saturating_add(gap);
        let times = format!("{} / {}", format_time(elapsed), format_time(duration));
        self.draw_line(
            canvas,
            &times,
            Line {
                x: margin,
                y: time_y,
                width: inner_width,
                role: TextRole::NowPlayingMetadata,
                alignment: HorizontalAlignment::Left,
                luminance: BLACK,
            },
        )?;
        Ok(())
    }

    #[cfg(test)]
    fn cached_glyph_count(&self) -> usize {
        self.text.cached_glyph_count()
    }
}

#[derive(Clone, Copy)]
struct ControlRect {
    x: u16,
    y: u16,
    width: u16,
    height: u16,
}

impl ControlRect {
    fn contains(self, x: u16, y: u16) -> bool {
        (self.x..self.x + self.width).contains(&x) && (self.y..self.y + self.height).contains(&y)
    }
}

/// One-shot helper entry point. Font initialization is intentionally inside
/// this call because production invokes it in the short-lived helper process.
pub fn render_now_playing(
    snapshot: &NowPlayingSnapshot,
    width: u16,
    height: u16,
) -> Result<Gray8Frame, String> {
    NowPlayingRenderer::new()?.render(snapshot, width, height)
}

fn sanitize_single_line(value: &str) -> String {
    let mut output = String::new();
    let mut used_chars = 0_usize;
    for grapheme in value.graphemes(true) {
        let grapheme_chars = grapheme.chars().count();
        if used_chars.saturating_add(grapheme_chars) > MAX_RENDERED_TEXT_CHARS {
            break;
        }
        for character in grapheme.chars() {
            output.push(if character.is_control() {
                ' '
            } else {
                character
            });
        }
        used_chars += grapheme_chars;
    }
    output
}

fn valid_progress(snapshot: &NowPlayingSnapshot) -> Option<(f64, f64, f64)> {
    let elapsed = snapshot.elapsed_time?;
    let duration = snapshot.duration?;
    if !elapsed.is_finite() || !duration.is_finite() || duration <= 0.0 {
        return None;
    }
    let elapsed = elapsed.clamp(0.0, duration);
    Some((elapsed, duration, elapsed / duration))
}

fn format_time(seconds: f64) -> String {
    let seconds = seconds.max(0.0).round() as u64;
    format!("{}:{:02}", seconds / 60, seconds % 60)
}

#[cfg(test)]
mod tests;
