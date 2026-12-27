use super::*;

#[test]
fn metadata_preserves_supported_scripts_around_missing_glyphs() {
    let mut renderer = TextRenderer::new().unwrap();
    assert_eq!(
        renderer.metadata_line(TextRole::NowPlayingTitle, "Привет 界\nMusic"),
        "Привет ? Music"
    );
    let line = renderer.metadata_line(TextRole::NowPlayingMetadata, &"a".repeat(20000));
    assert!(line.ends_with('…'));
    assert!(line.len() < MAX_TEXT_BYTES);
}

fn renderer() -> TextRenderer {
    TextRenderer::new().expect("bundled fonts")
}

fn request<'a>(text: &'a str) -> TextRequest<'a> {
    TextRequest {
        role: TextRole::ApplicationTitle,
        text,
        area: TextRect {
            x: 0,
            y: 0,
            width: 240,
            height: 40,
        },
        baseline_y: 24,
        alignment: HorizontalAlignment::Left,
        overflow: TextOverflow::Clip,
    }
}

#[test]
fn semantic_styles_are_explicit_and_distinct() {
    assert_eq!(TextRole::ApplicationTitle.style(), mono_style(18, 24));
    assert_eq!(TextRole::ButtonLabel.style(), mono_style(28, 36));
    assert_eq!(TextRole::NowPlayingTitle.style(), inter_style(42, 52));
    assert_eq!(TextRole::NowPlayingMetadata.style(), inter_style(28, 36));
}

#[test]
fn mono_advances_match_and_inter_is_proportional_and_kerned() {
    let mut renderer = renderer();
    let mono_i = renderer
        .measure(TextRole::ApplicationTitle, "iiii", 500, TextOverflow::Clip)
        .expect("mono i");
    let mono_w = renderer
        .measure(TextRole::ApplicationTitle, "WWWW", 500, TextOverflow::Clip)
        .expect("mono W");
    assert_eq!(mono_i.advance_millipixels, mono_w.advance_millipixels);

    let inter_i = renderer
        .measure(
            TextRole::NowPlayingMetadata,
            "iiii",
            500,
            TextOverflow::Clip,
        )
        .expect("Inter i");
    let inter_w = renderer
        .measure(
            TextRole::NowPlayingMetadata,
            "WWWW",
            500,
            TextOverflow::Clip,
        )
        .expect("Inter W");
    assert_ne!(inter_i.advance_millipixels, inter_w.advance_millipixels);
    let a = renderer
        .measure(TextRole::NowPlayingMetadata, "A", 500, TextOverflow::Clip)
        .expect("A")
        .advance_millipixels;
    let v = renderer
        .measure(TextRole::NowPlayingMetadata, "V", 500, TextOverflow::Clip)
        .expect("V")
        .advance_millipixels;
    let av = renderer
        .measure(TextRole::NowPlayingMetadata, "AV", 500, TextOverflow::Clip)
        .expect("AV")
        .advance_millipixels;
    assert!(av < a + v);
}

#[test]
fn baseline_whitespace_and_empty_text_have_defined_metrics() {
    let mut renderer = renderer();
    let empty = renderer
        .measure(TextRole::Status, "", 100, TextOverflow::Clip)
        .expect("empty measurement");
    assert_eq!(empty.advance_millipixels, 0);
    assert!(empty.baseline_from_top_millipixels > 0);
    assert_eq!(empty.line_height_millipixels, 24_000);

    let spaces = renderer
        .measure(TextRole::Status, "   ", 100, TextOverflow::Clip)
        .expect("spaces");
    assert!(spaces.advance_millipixels > 0);
    let raster = renderer
        .rasterize(request("   "), 240, 40)
        .expect("whitespace raster");
    assert!(raster.mask.pixels().iter().all(|coverage| *coverage == 0));
    assert_eq!(raster.ink_bounds, None);
}

#[test]
fn bundled_fallback_handles_greek_without_system_fonts() {
    let mut renderer = renderer();
    let measurement = renderer
        .measure(TextRole::ApplicationTitle, "Ω", 100, TextOverflow::Clip)
        .expect("Greek fallback");
    assert_eq!(measurement.font_families, [INTER_FAMILY.to_string()]);
}

#[test]
fn clipping_handles_negative_origins_descenders_and_canvas_edges() {
    let mut renderer = renderer();
    let raster = renderer
        .rasterize(
            TextRequest {
                area: TextRect {
                    x: -12,
                    y: -5,
                    width: 40,
                    height: 28,
                },
                baseline_y: 18,
                ..request("gyp")
            },
            25,
            20,
        )
        .expect("clipped raster");
    assert_eq!(raster.mask.origin(), (0, 0));
    assert_eq!(raster.mask.dimensions(), (25, 20));
    assert_eq!(raster.mask.pixels().len(), 25 * 20);
    let bounds = raster.ink_bounds.expect("visible ink");
    assert!(bounds.x >= 0 && bounds.y >= 0);
    assert!(bounds.x + i32::from(bounds.width) <= 25);
    assert!(bounds.y + i32::from(bounds.height) <= 20);
}

#[test]
fn alignment_changes_origin_without_changing_measurement() {
    let mut renderer = renderer();
    let left = renderer
        .rasterize(request("center"), 240, 40)
        .expect("left");
    let center = renderer
        .rasterize(
            TextRequest {
                alignment: HorizontalAlignment::Center,
                ..request("center")
            },
            240,
            40,
        )
        .expect("center");
    let right = renderer
        .rasterize(
            TextRequest {
                alignment: HorizontalAlignment::Right,
                ..request("center")
            },
            240,
            40,
        )
        .expect("right");
    assert_eq!(left.measurement, center.measurement);
    assert_eq!(center.measurement, right.measurement);
    assert!(left.text_origin_x < center.text_origin_x);
    assert!(center.text_origin_x < right.text_origin_x);
}

#[test]
fn ellipsis_uses_measured_width_and_preserves_graphemes() {
    let mut renderer = renderer();
    let source = "Cafe\u{301} Cafe\u{301} Cafe\u{301}";
    let measurement = renderer
        .measure(
            TextRole::NowPlayingMetadata,
            source,
            90,
            TextOverflow::Ellipsis,
        )
        .expect("ellipsized text");
    assert!(measurement.truncated);
    assert!(measurement.displayed_text.ends_with(ELLIPSIS));
    assert!(measurement.advance_millipixels <= 90_000);
    let prefix = measurement.displayed_text.trim_end_matches(ELLIPSIS);
    assert!(source.starts_with(prefix));
    assert!(
        prefix.len() == source.len()
            || source
                .grapheme_indices(true)
                .any(|(byte_index, _)| byte_index == prefix.len()),
        "prefix ends at a source grapheme boundary"
    );
}

#[test]
fn controls_are_single_line_and_cache_is_reused() {
    let mut renderer = renderer();
    let first = renderer
        .rasterize(request("first\nsecond\tthird"), 240, 40)
        .expect("first raster");
    assert_eq!(first.measurement.displayed_text, "first second third");
    let cached = renderer.cached_glyph_count();
    assert!(cached > 0);
    let second = renderer
        .rasterize(request("first\nsecond\tthird"), 240, 40)
        .expect("second raster");
    assert_eq!(first, second);
    assert_eq!(renderer.cached_glyph_count(), cached);
}

#[test]
fn invalid_and_unsupported_inputs_fail_descriptively() {
    let mut renderer = renderer();
    assert_eq!(
        renderer.rasterize(request("x"), 0, 40),
        Err(TextError::InvalidCanvas {
            width: 0,
            height: 40
        })
    );
    assert_eq!(
        renderer.rasterize(
            TextRequest {
                area: TextRect {
                    width: 0,
                    ..request("x").area
                },
                ..request("x")
            },
            40,
            40
        ),
        Err(TextError::InvalidArea {
            width: 0,
            height: 40
        })
    );
    assert_eq!(
        renderer.measure(
            TextRole::Status,
            &"x".repeat(MAX_TEXT_BYTES + 1),
            100,
            TextOverflow::Clip
        ),
        Err(TextError::TextTooLong {
            bytes: MAX_TEXT_BYTES + 1,
            maximum: MAX_TEXT_BYTES
        })
    );
    assert!(matches!(
        renderer.measure(TextRole::Status, "😀", 100, TextOverflow::Clip),
        Err(TextError::MissingGlyph { .. })
    ));
}

#[test]
fn corrupt_font_data_is_rejected() {
    assert!(matches!(
        TextRenderer::from_font_bytes(b"not a font", INTER_VARIABLE),
        Err(TextError::FontLoad {
            family: IBM_PLEX_MONO_FAMILY
        })
    ));
    assert!(matches!(
        TextRenderer::from_font_bytes(IBM_PLEX_MONO_MEDIUM, b"not a font"),
        Err(TextError::FontLoad {
            family: INTER_FAMILY
        })
    ));
    assert!(matches!(
        TextRenderer::from_font_bytes(INTER_VARIABLE, INTER_VARIABLE),
        Err(TextError::FontLoad {
            family: IBM_PLEX_MONO_FAMILY
        })
    ));
}

#[test]
fn baseline_moves_ink_and_off_canvas_or_overflowing_areas_stay_safe() {
    let mut renderer = renderer();
    let upper = renderer
        .rasterize(request("baseline"), 240, 80)
        .expect("upper baseline");
    let lower = renderer
        .rasterize(
            TextRequest {
                baseline_y: 44,
                area: TextRect {
                    height: 80,
                    ..request("baseline").area
                },
                ..request("baseline")
            },
            240,
            80,
        )
        .expect("lower baseline");
    assert_eq!(
        lower.ink_bounds.expect("lower ink").y - upper.ink_bounds.expect("upper ink").y,
        20
    );

    let outside = renderer
        .rasterize(
            TextRequest {
                area: TextRect {
                    x: -100,
                    y: -100,
                    width: 20,
                    height: 20,
                },
                ..request("outside")
            },
            40,
            40,
        )
        .expect("off-canvas request");
    assert_eq!(outside.mask.dimensions(), (0, 0));
    assert_eq!(outside.ink_bounds, None);

    assert_eq!(
        renderer.rasterize(
            TextRequest {
                area: TextRect {
                    x: i32::MAX,
                    width: 2,
                    ..request("overflow").area
                },
                ..request("overflow")
            },
            40,
            40,
        ),
        Err(TextError::CoordinateOverflow)
    );
}
