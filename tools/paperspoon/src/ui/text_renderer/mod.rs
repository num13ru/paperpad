//! Deterministic, host-only OpenType shaping and glyph coverage.
//!
//! This module owns font selection, single-line shaping, measurement, fallback,
//! ellipsis, and rasterization into an 8-bit coverage mask. It does not know
//! about Mono1, Gray8, transport, application layout, or Kindle display state.
//! Callers supply an absolute first-line baseline and generic clipping bounds.
//!
//! Newlines and other control characters are normalized to spaces. The current
//! bundled fonts guarantee the tested Latin, Cyrillic, punctuation, and
//! combining-mark repertoire. Other scripts and emoji fail descriptively when
//! neither bundled face supplies a glyph; no system font is consulted. This
//! single-line API does not promise full bidirectional or complex-script
//! coverage beyond what the bundled faces and focused tests establish.

use std::collections::BTreeSet;
use std::error::Error;
use std::fmt;
use std::sync::Arc;

use cosmic_text::{
    Attrs, Buffer, Fallback, Family, FontSystem, Metrics, Shaping, SwashCache, Weight, Wrap, fontdb,
};
use unicode_script::Script;
use unicode_segmentation::UnicodeSegmentation;

mod raster;

pub use raster::{CoverageMask, RasterizedText};

const IBM_PLEX_MONO_MEDIUM: &[u8] = include_bytes!("../../../assets/fonts/IBMPlexMono-Medium.ttf");
const INTER_VARIABLE: &[u8] = include_bytes!("../../../assets/fonts/InterVariable.ttf");
const IBM_PLEX_MONO_FAMILY: &str = "IBM Plex Mono";
const INTER_FAMILY: &str = "Inter Variable";
const FIXED_LOCALE: &str = "en-US";
const ELLIPSIS: &str = "…";
const MAX_TEXT_BYTES: usize = 16 * 1024;

/// Semantic text role. Font details remain centralized here rather than at UI
/// call sites.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextRole {
    ApplicationTitle,
    ButtonLabel,
    Status,
    NowPlayingTitle,
    NowPlayingMetadata,
    NowPlayingState,
}

/// Bundled face selected by a semantic role.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum FontFace {
    IbmPlexMono,
    Inter,
}

/// Stable style values associated with a [`TextRole`].
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextStyle {
    pub face: FontFace,
    pub weight: u16,
    pub pixel_size: u16,
    pub line_height: u16,
}

impl TextRole {
    pub const fn style(self) -> TextStyle {
        match self {
            Self::ApplicationTitle => mono_style(18, 24),
            Self::ButtonLabel => mono_style(28, 36),
            Self::Status => mono_style(18, 24),
            Self::NowPlayingTitle => inter_style(42, 52),
            Self::NowPlayingMetadata => inter_style(28, 36),
            Self::NowPlayingState => inter_style(24, 32),
        }
    }
}

const fn mono_style(pixel_size: u16, line_height: u16) -> TextStyle {
    TextStyle {
        face: FontFace::IbmPlexMono,
        weight: 500,
        pixel_size,
        line_height,
    }
}

const fn inter_style(pixel_size: u16, line_height: u16) -> TextStyle {
    TextStyle {
        face: FontFace::Inter,
        weight: 400,
        pixel_size,
        line_height,
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum HorizontalAlignment {
    Left,
    Center,
    Right,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TextOverflow {
    Clip,
    Ellipsis,
}

/// Signed origin with nonnegative extent. Rectangles are half-open.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextRect {
    pub x: i32,
    pub y: i32,
    pub width: u16,
    pub height: u16,
}

/// A single-line baseline-anchored raster request.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextRequest<'a> {
    pub role: TextRole,
    pub text: &'a str,
    pub area: TextRect,
    pub baseline_y: i32,
    pub alignment: HorizontalAlignment,
    pub overflow: TextOverflow,
}

/// Measurement uses integer millipixels so results remain exactly comparable.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct TextMeasurement {
    pub displayed_text: String,
    pub truncated: bool,
    pub advance_millipixels: u32,
    pub baseline_from_top_millipixels: u32,
    pub line_height_millipixels: u32,
    pub font_families: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum TextError {
    InvalidCanvas { width: u16, height: u16 },
    InvalidArea { width: u16, height: u16 },
    CoordinateOverflow,
    TextTooLong { bytes: usize, maximum: usize },
    FontLoad { family: &'static str },
    MissingGlyph { byte_index: usize },
    LayoutUnavailable,
    AllocationOverflow,
    AllocationFailed(String),
}

impl fmt::Display for TextError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidCanvas { width, height } => {
                write!(
                    formatter,
                    "text canvas must be nonzero, got {width}x{height}"
                )
            }
            Self::InvalidArea { width, height } => {
                write!(formatter, "text area must be nonzero, got {width}x{height}")
            }
            Self::CoordinateOverflow => write!(formatter, "text rectangle coordinate overflow"),
            Self::TextTooLong { bytes, maximum } => {
                write!(formatter, "text is {bytes} bytes; maximum is {maximum}")
            }
            Self::FontLoad { family } => write!(formatter, "failed to load bundled {family} font"),
            Self::MissingGlyph { byte_index } => {
                write!(
                    formatter,
                    "no bundled glyph for text at byte index {byte_index}"
                )
            }
            Self::LayoutUnavailable => write!(formatter, "text engine produced no layout line"),
            Self::AllocationOverflow => write!(formatter, "text coverage allocation overflow"),
            Self::AllocationFailed(message) => {
                write!(formatter, "failed to allocate text coverage: {message}")
            }
        }
    }
}

impl Error for TextError {}

#[derive(Debug)]
struct EmbeddedFallback;

impl Fallback for EmbeddedFallback {
    fn common_fallback(&self) -> &[&'static str] {
        &[INTER_FAMILY]
    }

    fn forbidden_fallback(&self) -> &[&'static str] {
        &[]
    }

    fn script_fallback(&self, _script: Script, _locale: &str) -> &[&'static str] {
        &[]
    }
}

#[derive(Debug)]
pub struct TextRenderer {
    font_system: FontSystem,
    glyph_cache: SwashCache,
}

impl TextRenderer {
    pub fn new() -> Result<Self, TextError> {
        Self::from_font_bytes(IBM_PLEX_MONO_MEDIUM, INTER_VARIABLE)
    }

    fn from_font_bytes(mono: &[u8], inter: &[u8]) -> Result<Self, TextError> {
        let mut database = fontdb::Database::new();
        let mono_ids = database.load_font_source(fontdb::Source::Binary(Arc::new(mono.to_vec())));
        if mono_ids.is_empty() || !ids_have_family(&database, &mono_ids, IBM_PLEX_MONO_FAMILY) {
            return Err(TextError::FontLoad {
                family: IBM_PLEX_MONO_FAMILY,
            });
        }
        let inter_ids = database.load_font_source(fontdb::Source::Binary(Arc::new(inter.to_vec())));
        if inter_ids.is_empty() || !ids_have_family(&database, &inter_ids, INTER_FAMILY) {
            return Err(TextError::FontLoad {
                family: INTER_FAMILY,
            });
        }
        database.set_monospace_family(IBM_PLEX_MONO_FAMILY);
        database.set_sans_serif_family(INTER_FAMILY);

        Ok(Self {
            font_system: FontSystem::new_with_locale_and_db_and_fallback(
                FIXED_LOCALE.to_string(),
                database,
                EmbeddedFallback,
            ),
            glyph_cache: SwashCache::new(),
        })
    }

    /// External metadata must never make the rest of the application unrenderable.
    /// Inspect all missing clusters in one shaping pass, including mixed scripts.
    pub(crate) fn metadata_line(&mut self, role: TextRole, text: &str) -> String {
        let mut chars = text.chars();
        let mut line: String = chars
            .by_ref()
            .take(512)
            .map(|c| if c.is_control() { ' ' } else { c })
            .collect();
        if chars.next().is_some() {
            line.push('…');
        }
        if line.is_ascii() {
            return line;
        }
        let style = role.style();
        let mut buffer = new_buffer(&mut self.font_system, style);
        let mut buffer = buffer.borrow_with(&mut self.font_system);
        buffer.set_wrap(Wrap::None);
        buffer.set_text(&line, &attrs_for(style), Shaping::Advanced, None);
        let missing = buffer
            .layout_runs()
            .flat_map(|run| run.glyphs.iter())
            .filter(|g| g.glyph_id == 0)
            .map(|g| g.start)
            .collect::<BTreeSet<_>>();
        if missing.is_empty() {
            return line;
        }
        line.grapheme_indices(true)
            .map(|(i, g)| {
                if missing.range(i..i + g.len()).next().is_some() {
                    "?"
                } else {
                    g
                }
            })
            .collect()
    }

    pub fn measure(
        &mut self,
        role: TextRole,
        text: &str,
        maximum_width: u16,
        overflow: TextOverflow,
    ) -> Result<TextMeasurement, TextError> {
        if maximum_width == 0 {
            return Err(TextError::InvalidArea {
                width: 0,
                height: role.style().line_height,
            });
        }
        let normalized = normalize_text(text)?;
        let (displayed_text, truncated) =
            self.fit_text(role, &normalized, maximum_width, overflow)?;
        let raw = self.measure_raw(role, &displayed_text)?;
        Ok(TextMeasurement {
            displayed_text,
            truncated,
            advance_millipixels: raw.advance_millipixels,
            baseline_from_top_millipixels: raw.baseline_from_top_millipixels,
            line_height_millipixels: raw.line_height_millipixels,
            font_families: raw.font_families,
        })
    }

    pub fn cached_glyph_count(&self) -> usize {
        self.glyph_cache.image_cache.len()
    }

    fn fit_text(
        &mut self,
        role: TextRole,
        text: &str,
        maximum_width: u16,
        overflow: TextOverflow,
    ) -> Result<(String, bool), TextError> {
        let full = self.measure_raw(role, text)?;
        if overflow == TextOverflow::Clip
            || full.advance_millipixels <= u32::from(maximum_width) * 1000
        {
            return Ok((text.to_string(), false));
        }

        let ellipsis_width = self.measure_raw(role, ELLIPSIS)?.advance_millipixels;
        if ellipsis_width > u32::from(maximum_width) * 1000 {
            return Ok((String::new(), true));
        }
        let mut boundaries = text
            .grapheme_indices(true)
            .map(|(byte_index, _)| byte_index)
            .collect::<Vec<_>>();
        boundaries.push(text.len());
        let grapheme_count = boundaries.len().saturating_sub(1);
        let mut lower = 0;
        let mut upper = grapheme_count;
        while lower < upper {
            let middle = (lower + upper).div_ceil(2);
            let candidate = format!("{}{}", &text[..boundaries[middle]], ELLIPSIS);
            let width = self.measure_raw(role, &candidate)?.advance_millipixels;
            if width <= u32::from(maximum_width) * 1000 {
                lower = middle;
            } else {
                upper = middle - 1;
            }
        }
        Ok((format!("{}{}", &text[..boundaries[lower]], ELLIPSIS), true))
    }

    fn measure_raw(&mut self, role: TextRole, text: &str) -> Result<RawMeasurement, TextError> {
        let style = role.style();
        let shaping_text = if text.is_empty() { " " } else { text };
        let mut buffer = new_buffer(&mut self.font_system, style);
        let attrs = attrs_for(style);
        let (advance, baseline, line_height, font_ids) = {
            let mut buffer = buffer.borrow_with(&mut self.font_system);
            buffer.set_size(None, Some(f32::from(style.line_height)));
            buffer.set_wrap(Wrap::None);
            buffer.set_text(shaping_text, &attrs, Shaping::Advanced, None);
            let run = buffer
                .layout_runs()
                .next()
                .ok_or(TextError::LayoutUnavailable)?;
            if let Some(glyph) = run.glyphs.iter().find(|glyph| glyph.glyph_id == 0) {
                return Err(TextError::MissingGlyph {
                    byte_index: glyph.start,
                });
            }
            let font_ids = run
                .glyphs
                .iter()
                .map(|glyph| glyph.font_id)
                .collect::<BTreeSet<_>>();
            (
                if text.is_empty() { 0.0 } else { run.line_w },
                run.line_y,
                run.line_height,
                font_ids,
            )
        };
        let font_families = font_ids
            .into_iter()
            .filter_map(|font_id| self.font_system.db().face(font_id))
            .filter_map(|face| face.families.first())
            .map(|(family, _language)| family.clone())
            .collect();
        Ok(RawMeasurement {
            advance_millipixels: to_millipixels(advance),
            baseline_from_top_millipixels: to_millipixels(baseline),
            line_height_millipixels: to_millipixels(line_height),
            font_families,
        })
    }
}

#[derive(Debug)]
struct RawMeasurement {
    advance_millipixels: u32,
    baseline_from_top_millipixels: u32,
    line_height_millipixels: u32,
    font_families: Vec<String>,
}

fn new_buffer(font_system: &mut FontSystem, style: TextStyle) -> Buffer {
    Buffer::new(
        font_system,
        Metrics::new(f32::from(style.pixel_size), f32::from(style.line_height)),
    )
}

fn attrs_for(style: TextStyle) -> Attrs<'static> {
    let family = match style.face {
        FontFace::IbmPlexMono => IBM_PLEX_MONO_FAMILY,
        FontFace::Inter => INTER_FAMILY,
    };
    Attrs::new()
        .family(Family::Name(family))
        .weight(Weight(style.weight))
}

fn normalize_text(text: &str) -> Result<String, TextError> {
    if text.len() > MAX_TEXT_BYTES {
        return Err(TextError::TextTooLong {
            bytes: text.len(),
            maximum: MAX_TEXT_BYTES,
        });
    }
    Ok(text
        .chars()
        .map(|character| {
            if character.is_control() {
                ' '
            } else {
                character
            }
        })
        .collect())
}

fn ids_have_family(database: &fontdb::Database, ids: &[fontdb::ID], expected_family: &str) -> bool {
    ids.iter().any(|font_id| {
        database.face(*font_id).is_some_and(|face| {
            face.families
                .iter()
                .any(|(family, _language)| family == expected_family)
        })
    })
}

fn to_millipixels(value: f32) -> u32 {
    (value.max(0.0) * 1000.0).round() as u32
}

#[cfg(test)]
mod tests;
