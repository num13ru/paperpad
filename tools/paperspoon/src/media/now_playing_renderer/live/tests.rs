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
