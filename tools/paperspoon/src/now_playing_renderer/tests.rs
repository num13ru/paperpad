use super::*;
use crate::now_playing_provider::{FakeChange, FakeMusic};

#[test]
fn live_progress_preserves_static_artwork_and_a_backward_seek_restores_pixels() {
    use std::time::Duration;
    let now = Instant::now();
    let mut provider = FakeMusic::default();
    provider.change(FakeChange::Seek(45.0), now);
    let playback = provider.sample_at(now).unwrap();
    let mut renderer = LiveNowPlayingRenderer::new().unwrap();
    let artwork =
        DynamicImage::ImageLuma8(image::GrayImage::from_pixel(48, 48, image::Luma([111])));
    let viewport = (320, 480);
    let frame = renderer
        .render(viewport, &playback, Some(&artwork), 1, None, now)
        .unwrap();
    let later = now + Duration::from_secs(4);
    let advanced = renderer
        .render(viewport, &playback, Some(&artwork), 1, None, later)
        .unwrap();
    let static_pixels = 320 * usize::from(LiveLayout::new(viewport).controls.unwrap().progress.y);
    assert_eq!(
        &frame.pixels()[..static_pixels],
        &advanced.pixels()[..static_pixels]
    );
    assert_ne!(frame, advanced);
    assert_eq!(frame.pixels()[22 * 320 + 160], 111);

    provider.change(FakeChange::Seek(45.0), later);
    let rewound = provider.sample_at(later).unwrap();
    assert_eq!(
        frame,
        renderer
            .render(viewport, &rewound, Some(&artwork), 1, None, later)
            .unwrap()
    );
    let placeholder = renderer
        .render(viewport, &rewound, None, 2, None, later)
        .unwrap();
    assert_ne!(
        &frame.pixels()[..static_pixels],
        &placeholder.pixels()[..static_pixels]
    );
}
use image::{DynamicImage, ImageBuffer, Luma};

#[test]
fn kindle_progress_bar_renders_and_seeks_across_the_full_content_width() {
    let viewport = (1272, 1624);
    let now = Instant::now();
    let playback = FakeMusic::default().sample_at(now).unwrap();
    let layout = LiveLayout::new(viewport);
    let progress = layout.controls.as_ref().unwrap().progress;
    let first = progress.x;
    let last = progress.x + progress.width - 1;
    assert_eq!((first, last), (24, 1247));

    let frame = LiveNowPlayingRenderer::new()
        .unwrap()
        .render(viewport, &playback, None, 0, None, now)
        .unwrap();
    let outline_y = progress.y + (progress.height - 12) / 2;
    let row = frame
        .pixels()
        .chunks_exact(usize::from(viewport.0))
        .nth(usize::from(outline_y))
        .unwrap();
    assert!(
        row[usize::from(first)..=usize::from(last)]
            .iter()
            .all(|&pixel| pixel == BLACK)
    );

    for (x, seconds) in [(first, 0.0), (last, 180.0)] {
        let control = layout.control_at(x, outline_y).unwrap();
        assert_eq!(control, LiveControl::Seek);
        assert_eq!(
            layout.command(control, x, &playback),
            Some(PlaybackCommand::Seek(seconds))
        );
    }
    assert_eq!(layout.control_at(first - 1, outline_y), None);
    assert_eq!(layout.control_at(last + 1, outline_y), None);
}

#[test]
fn live_widget_anchors_the_rendered_buttons_and_hit_boxes_above_the_viewport_edge() {
    let now = Instant::now();
    let playback = FakeMusic::default().sample_at(now).unwrap();
    let mut renderer = LiveNowPlayingRenderer::new().unwrap();
    for (viewport, gap) in [((1272, 1624), 24), ((800, 480), 12), ((240, 420), 6)] {
        let (width, height) = viewport;
        let (layout, header) = LiveLayout::arrange(viewport);
        let (control, button) = layout.controls.as_ref().unwrap().buttons().last().unwrap();
        let button_bottom = height - gap;
        assert_eq!(button.y + button.height, button_bottom);
        let x = button.x + button.width / 2;
        assert_eq!(layout.control_at(x, button_bottom - 1), Some(control));
        assert_eq!(layout.control_at(x, button_bottom), None);

        let frame = renderer
            .render(viewport, &playback, None, 0, None, now)
            .unwrap();
        let width = usize::from(width);
        assert_eq!(
            frame.pixels()[usize::from(button_bottom - 1) * width + usize::from(x)],
            BLACK
        );
        assert!(
            frame.pixels()[usize::from(button_bottom) * width..]
                .iter()
                .all(|&pixel| pixel == u8::MAX)
        );
        assert!(
            frame.pixels()[..usize::from(header.artwork_y) * width]
                .iter()
                .all(|&pixel| pixel == u8::MAX)
        );
        if viewport == (1272, 1624) {
            assert!(header.artwork_y > header.margin);
            assert_eq!(
                header.artwork_side,
                HeaderLayout::new(1272, 1624, 1624).artwork_side
            );
            let artwork_bottom = header.artwork_y + header.artwork_side;
            let title_y = header.text_start();
            assert_eq!(title_y - artwork_bottom, 96);
            assert!(
                frame.pixels()[usize::from(artwork_bottom) * width..usize::from(title_y) * width]
                    .iter()
                    .all(|&pixel| pixel == u8::MAX)
            );
        }
    }
}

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
    let fixture = include_str!("../../../paperview/tests/fixtures/now-playing-viewport.txt");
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
