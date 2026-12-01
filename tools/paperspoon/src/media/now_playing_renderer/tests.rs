use super::*;
use image::{ImageBuffer, Luma};

fn complete_snapshot(artwork: Option<DynamicImage>) -> NowPlayingSnapshot {
    NowPlayingSnapshot {
        title: "A Track".to_string(),
        artist: Some("An Artist".to_string()),
        album: Some("An Album".to_string()),
        is_playing: Some(true),
        elapsed_time: Some(83.0),
        duration: Some(257.0),
        bundle_id: Some("com.example.player".to_string()),
        bundle_name: Some("Player".to_string()),
        artwork,
    }
}

fn default_now_playing_viewport() -> (u16, u16) {
    let fixture = include_str!("../../../../paperview/tests/fixtures/now-playing-viewport.txt");
    let (width, height) = fixture
        .trim()
        .split_once('x')
        .expect("Now Playing viewport fixture must be WIDTHxHEIGHT");
    (
        width.parse().expect("fixture width must be u16"),
        height.parse().expect("fixture height must be u16"),
    )
}

#[test]
fn complete_track_uses_binary_ui_and_grayscale_artwork() {
    let artwork = DynamicImage::ImageLuma8(ImageBuffer::from_pixel(8, 4, Luma([127])));
    let (width, height) = default_now_playing_viewport();
    let frame = render_now_playing(&complete_snapshot(Some(artwork)), width, height)
        .expect("render Now Playing");
    assert_eq!(
        (frame.width(), frame.height(), frame.stride()),
        (width, height, usize::from(width))
    );
    assert_eq!(
        frame.pixels().len(),
        usize::from(width) * usize::from(height)
    );
    assert!(frame.pixels().contains(&BLACK));
    assert!(frame.pixels().contains(&127));
    let layout = HeaderLayout::new(width, height, height);
    let metadata = usize::from(width) * usize::from(layout.text_start());
    assert!(
        frame.pixels()[metadata..]
            .iter()
            .all(|&pixel| matches!(pixel, 0 | 255))
    );
}

#[test]
fn missing_metadata_and_artwork_render_placeholder() {
    let mut snapshot = complete_snapshot(None);
    snapshot.artist = None;
    snapshot.album = None;
    let frame = render_now_playing(&snapshot, 321, 479).expect("placeholder frame");
    assert_eq!(
        (frame.width(), frame.height(), frame.stride()),
        (321, 479, 321)
    );
    assert!(frame.pixels().contains(&BLACK));
    assert!(frame.pixels().iter().all(|&pixel| matches!(pixel, 0 | 255)));
}

#[test]
fn long_unicode_metadata_is_deterministic_and_reuses_cache() {
    let mut snapshot = complete_snapshot(None);
    snapshot.title = "Café Музыка e\u{301} ".repeat(100);
    snapshot.artist = Some("Long artist ".repeat(100));
    snapshot.album = Some("Long album ".repeat(100));
    let mut renderer = NowPlayingRenderer::new().expect("renderer");
    let first = renderer
        .render(&snapshot, 1273, 1625)
        .expect("first odd frame");
    let cached = renderer.cached_glyph_count();
    let second = renderer
        .render(&snapshot, 1273, 1625)
        .expect("second odd frame");
    assert_eq!(first, second);
    assert_eq!(renderer.cached_glyph_count(), cached);
}

#[test]
fn tiny_and_short_wide_viewports_omit_lower_priority_content() {
    let snapshot = complete_snapshot(None);
    for (width, height) in [(1, 1), (9, 8), (800, 200), (1273, 97)] {
        let frame = render_now_playing(&snapshot, width, height).expect("small frame");
        assert_eq!((frame.width(), frame.height()), (width, height));
        assert_eq!(
            frame.pixels().len(),
            usize::from(width) * usize::from(height)
        );
    }
}

#[test]
fn unsupported_metadata_glyph_returns_contextual_error() {
    let mut snapshot = complete_snapshot(None);
    snapshot.title = "unsupported 😀".to_string();
    let error =
        render_now_playing(&snapshot, 1272, 1624).expect_err("missing glyph must reject frame");
    assert!(error.contains("NowPlayingTitle"));
    assert!(error.contains("no bundled glyph"));
}

#[test]
fn sanitation_replaces_controls_without_splitting_graphemes() {
    let cluster = "e\u{301}";
    let value = format!("line\n{}{}", "a".repeat(253), cluster);
    let sanitized = sanitize_single_line(&value);
    assert!(sanitized.starts_with("line "));
    assert!(!sanitized.ends_with(cluster));
    assert!(sanitized.chars().count() <= MAX_RENDERED_TEXT_CHARS);
}

#[test]
fn pinned_font_fixture_has_stable_pixel_checksum() {
    let snapshot = NowPlayingSnapshot {
        title: "Café Музыка e\u{301}".to_string(),
        artist: Some("Pinned Inter preview".to_string()),
        album: Some("PaperSpoon typography".to_string()),
        is_playing: Some(true),
        elapsed_time: Some(83.0),
        duration: Some(257.0),
        bundle_id: Some("org.paperspoon.preview".to_string()),
        bundle_name: Some("PaperSpoon Preview".to_string()),
        artwork: None,
    };
    let frame = render_now_playing(&snapshot, 1272, 1624).expect("pinned-font fixture");
    let checksum = frame
        .pixels()
        .iter()
        .fold(0xcbf2_9ce4_8422_2325_u64, |hash, &byte| {
            (hash ^ u64::from(byte)).wrapping_mul(0x0000_0100_0000_01b3)
        });
    assert_eq!(checksum, 0xe911_2b92_5887_a885);
}

#[test]
fn progress_rejects_invalid_values_and_clamps_elapsed() {
    let mut snapshot = complete_snapshot(None);
    assert_eq!(valid_progress(&snapshot), Some((83.0, 257.0, 83.0 / 257.0)));
    snapshot.elapsed_time = Some(999.0);
    assert_eq!(valid_progress(&snapshot), Some((257.0, 257.0, 1.0)));
    snapshot.duration = Some(0.0);
    assert_eq!(valid_progress(&snapshot), None);
    snapshot.duration = Some(f64::NAN);
    assert_eq!(valid_progress(&snapshot), None);
    snapshot.elapsed_time = Some(f64::INFINITY);
    snapshot.duration = Some(10.0);
    assert_eq!(valid_progress(&snapshot), None);
}
