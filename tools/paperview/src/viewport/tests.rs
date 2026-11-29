use paper_protocol::{Frame, Gray8Frame};

use crate::framebuffer::convert_frame;

use super::*;

fn presentation(width: u16, height: u16, pixels: Vec<u8>) -> PresentationBuffer {
    let frame = Gray8Frame::new(width, height, pixels).expect("valid Gray8 frame");
    convert_frame(&Frame::Gray8(frame)).expect("convert frame")
}

#[test]
fn fit_preserves_aspect_ratio_and_centers_letterboxing() {
    assert_eq!(
        fit_rect(2, 4, 8, 4),
        Some(FitRect {
            x: 3,
            y: 0,
            width: 2,
            height: 4,
        })
    );
    assert_eq!(
        fit_rect(4, 2, 4, 8),
        Some(FitRect {
            x: 0,
            y: 3,
            width: 4,
            height: 2,
        })
    );
    assert_eq!(
        fit_rect(4, 2, 8, 4),
        Some(FitRect {
            x: 0,
            y: 0,
            width: 8,
            height: 4,
        })
    );
}

#[test]
fn zero_extent_has_no_fit_rectangle() {
    assert_eq!(fit_rect(0, 2, 8, 8), None);
    assert_eq!(fit_rect(2, 0, 8, 8), None);
    assert_eq!(fit_rect(2, 2, 0, 8), None);
    assert_eq!(fit_rect(2, 2, 8, 0), None);
}

#[test]
fn nearest_neighbor_upscale_repeats_exact_source_pixels() {
    let source = presentation(2, 2, vec![0, 64, 128, 255]);
    let mut target = vec![0; 16];
    assert_eq!(
        render_fit(&source, 4, 4, &mut target).expect("render fit"),
        Some(FitRect {
            x: 0,
            y: 0,
            width: 4,
            height: 4,
        })
    );
    assert_eq!(
        target,
        vec![
            0x0000_0000,
            0x0000_0000,
            0x0040_4040,
            0x0040_4040,
            0x0000_0000,
            0x0000_0000,
            0x0040_4040,
            0x0040_4040,
            0x0080_8080,
            0x0080_8080,
            0x00ff_ffff,
            0x00ff_ffff,
            0x0080_8080,
            0x0080_8080,
            0x00ff_ffff,
            0x00ff_ffff,
        ]
    );
}

#[test]
fn downscale_uses_predictable_floor_sampling() {
    let source = presentation(4, 1, vec![0, 64, 128, 255]);
    let mut target = vec![0; 2];
    render_fit(&source, 2, 1, &mut target).expect("render fit");
    assert_eq!(target, vec![0x0000_0000, 0x0080_8080]);
}

#[test]
fn letterbox_pixels_remain_neutral() {
    let source = presentation(2, 4, vec![255; 8]);
    let mut target = vec![0; 8 * 4];
    render_fit(&source, 8, 4, &mut target).expect("render fit");
    for row in target.chunks_exact(8) {
        assert_eq!(
            row,
            &[
                LETTERBOX_RGB,
                LETTERBOX_RGB,
                LETTERBOX_RGB,
                0x00ff_ffff,
                0x00ff_ffff,
                LETTERBOX_RGB,
                LETTERBOX_RGB,
                LETTERBOX_RGB
            ]
        );
    }
}

#[test]
fn one_to_one_zoom_centers_without_resampling() {
    let source = presentation(2, 2, vec![0, 64, 128, 255]);
    let mut target = vec![0; 4 * 4];
    assert_eq!(
        render_zoom(
            &source,
            4,
            4,
            ZoomLevel::X1,
            PanOffset::default(),
            &mut target,
        )
        .expect("render 1x"),
        Some(ZoomRect {
            target_x: 1,
            target_y: 1,
            width: 2,
            height: 2,
            source_x: 0,
            source_y: 0,
            zoom: ZoomLevel::X1,
        })
    );
    assert_eq!(
        target,
        vec![
            LETTERBOX_RGB,
            LETTERBOX_RGB,
            LETTERBOX_RGB,
            LETTERBOX_RGB,
            LETTERBOX_RGB,
            0x0000_0000,
            0x0040_4040,
            LETTERBOX_RGB,
            LETTERBOX_RGB,
            0x0080_8080,
            0x00ff_ffff,
            LETTERBOX_RGB,
            LETTERBOX_RGB,
            LETTERBOX_RGB,
            LETTERBOX_RGB,
            LETTERBOX_RGB,
        ]
    );
}

#[test]
fn integer_zoom_repeats_each_source_pixel_exactly() {
    let source = presentation(2, 1, vec![0, 255]);
    let mut target = vec![0; 8];
    render_zoom(
        &source,
        8,
        1,
        ZoomLevel::X2,
        PanOffset::default(),
        &mut target,
    )
    .expect("render 2x");
    assert_eq!(
        target,
        vec![
            LETTERBOX_RGB,
            LETTERBOX_RGB,
            0x0000_0000,
            0x0000_0000,
            0x00ff_ffff,
            0x00ff_ffff,
            LETTERBOX_RGB,
            LETTERBOX_RGB,
        ]
    );
}

#[test]
fn oversized_zoom_uses_clamped_source_pixel_pan() {
    let source = presentation(4, 1, vec![0, 64, 128, 255]);
    let mut target = vec![0; 2];
    assert_eq!(
        render_zoom(
            &source,
            2,
            1,
            ZoomLevel::X1,
            PanOffset { x: 99, y: 99 },
            &mut target,
        )
        .expect("render panned 1x"),
        Some(ZoomRect {
            target_x: 0,
            target_y: 0,
            width: 2,
            height: 1,
            source_x: 2,
            source_y: 0,
            zoom: ZoomLevel::X1,
        })
    );
    assert_eq!(target, vec![0x0080_8080, 0x00ff_ffff]);
}

#[test]
fn viewport_state_centers_and_bounds_pan_after_resizes() {
    let mut state = ViewportState::default();
    assert!(state.select(ViewMode::Zoom(ZoomLevel::X2), 10, 8, 8, 8));
    assert_eq!(state.pan(), PanOffset { x: 3, y: 2 });
    assert!(state.pan_by(PAN_STEP_SOURCE_PIXELS, 0, 10, 8, 8, 8));
    assert_eq!(state.pan(), PanOffset { x: 6, y: 2 });
    assert!(!state.pan_by(PAN_STEP_SOURCE_PIXELS, 0, 10, 8, 8, 8));
    assert!(state.pan_by(-PAN_STEP_SOURCE_PIXELS, 0, 10, 8, 8, 8));
    assert_eq!(state.pan(), PanOffset { x: 0, y: 2 });

    assert!(state.clamp(10, 8, 20, 20));
    assert_eq!(state.pan(), PanOffset::default());
    assert!(!state.pan_by(1, 1, 10, 8, 20, 20));
}

#[test]
fn fit_mode_ignores_pan_requests() {
    let mut state = ViewportState::default();
    assert!(!state.pan_by(32, 32, 100, 100, 10, 10));
    assert_eq!(state.pan(), PanOffset::default());
}

#[test]
fn fit_pointer_mapping_matches_render_sampling_and_rejects_letterbox() {
    let state = ViewportState::default();
    assert_eq!(
        map_target_to_source(state, 4, 2, 8, 8, 0.0, 2.0),
        Some(SourcePoint { x: 0, y: 0 })
    );
    assert_eq!(
        map_target_to_source(state, 4, 2, 8, 8, 7.999, 5.999),
        Some(SourcePoint { x: 3, y: 1 })
    );
    assert_eq!(map_target_to_source(state, 4, 2, 8, 8, 0.0, 1.999), None);
    assert_eq!(map_target_to_source(state, 4, 2, 8, 8, 0.0, 6.0), None);
}

#[test]
fn zoom_pointer_mapping_accounts_for_pan_and_centered_letterboxing() {
    let mut panned = ViewportState::default();
    assert!(panned.select(ViewMode::Zoom(ZoomLevel::X2), 10, 8, 8, 8));
    assert_eq!(
        map_target_to_source(panned, 10, 8, 8, 8, 0.0, 0.0),
        Some(SourcePoint { x: 3, y: 2 })
    );
    assert_eq!(
        map_target_to_source(panned, 10, 8, 8, 8, 7.999, 7.999),
        Some(SourcePoint { x: 6, y: 5 })
    );

    let mut centered = ViewportState::default();
    assert!(centered.select(ViewMode::Zoom(ZoomLevel::X2), 2, 2, 8, 8));
    assert_eq!(map_target_to_source(centered, 2, 2, 8, 8, 1.999, 2.0), None);
    assert_eq!(
        map_target_to_source(centered, 2, 2, 8, 8, 2.0, 2.0),
        Some(SourcePoint { x: 0, y: 0 })
    );
    assert_eq!(
        map_target_to_source(centered, 2, 2, 8, 8, 5.999, 5.999),
        Some(SourcePoint { x: 1, y: 1 })
    );
    assert_eq!(map_target_to_source(centered, 2, 2, 8, 8, 6.0, 2.0), None);
}

#[test]
fn pointer_mapping_uses_physical_target_pixels_for_high_dpi_windows() {
    assert_eq!(
        map_target_to_source(ViewportState::default(), 100, 50, 400, 200, 200.0, 100.0,),
        Some(SourcePoint { x: 50, y: 25 })
    );
}

#[test]
fn pointer_mapping_rejects_invalid_coordinates_and_zero_extents() {
    let state = ViewportState::default();
    assert_eq!(map_target_to_source(state, 4, 4, 4, 4, -0.1, 0.0), None);
    assert_eq!(map_target_to_source(state, 4, 4, 4, 4, f64::NAN, 0.0), None);
    assert_eq!(map_target_to_source(state, 4, 4, 4, 4, 4.0, 0.0), None);
    assert_eq!(map_target_to_source(state, 0, 4, 4, 4, 0.0, 0.0), None);
    assert_eq!(map_target_to_source(state, 4, 4, 0, 4, 0.0, 0.0), None);
}

#[test]
fn target_buffer_length_is_validated_before_drawing() {
    let source = presentation(1, 1, vec![255]);
    let mut target = vec![0xdead_beef; 3];
    let error = render_fit(&source, 2, 2, &mut target).expect_err("short buffer must fail");
    assert_eq!(
        error,
        RenderError::BufferLength {
            expected: 4,
            actual: 3,
        }
    );
    assert_eq!(target, vec![0xdead_beef; 3]);
}
