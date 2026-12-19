use std::fs::OpenOptions;

use super::*;
use crate::mxcfb::layout::FramebufferGeometry;
use crate::mxcfb::mapped::WritableFramebuffer;
use crate::mxcfb::metadata::FramebufferInfo;
use crate::mxcfb::pixels::FramebufferSpec;
use crate::ui::screen::ScreenLayout;

#[test]
fn runtime_waveform_defaults_to_du_and_accepts_supported_modes() {
    assert_eq!(parse_waveform(None).unwrap(), MxcfbWaveform::Du);
    for (name, expected) in [
        ("gc16", MxcfbWaveform::Gc16),
        ("du", MxcfbWaveform::Du),
        ("a2", MxcfbWaveform::A2),
        ("du4", MxcfbWaveform::Du4),
    ] {
        assert_eq!(parse_waveform(Some(name)).unwrap(), expected);
    }

    let error = parse_waveform(Some("auto")).unwrap_err();
    assert!(format!("{error:#}").contains(WAVEFORM_ENV));
}

fn fake_backend(submit_update: SubmitUpdate) -> MxcfbDisplayBackend {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/zero")
        .unwrap();
    let geometry = FramebufferGeometry {
        xres: 64,
        yres: 73,
        xres_virtual: 64,
        yres_virtual: 73,
        xoffset: 0,
        yoffset: 0,
        bits_per_pixel: 8,
        line_length: 68,
        smem_len: 68 * 73,
    };
    // SAFETY: /dev/zero supports this validated 4,964-byte mapping for
    // the lifetime of the descriptor retained by OpenedFramebuffer.
    let mapping = unsafe { WritableFramebuffer::map_visible(&file, geometry) }.unwrap();
    let info = FramebufferInfo {
        geometry,
        spec: FramebufferSpec {
            visible_width: 64,
            visible_height: 73,
            virtual_width: 64,
            virtual_height: 73,
            xoffset: 0,
            yoffset: 0,
            line_length: 68,
            memory_len: 68 * 73,
            kind: 0,
            visual: 1,
            bits_per_pixel: 8,
            grayscale: 1,
            nonstd: 0,
        },
        screen: ScreenLayout::new(64, 73).unwrap(),
        mapping_len: 68 * 73,
    };
    MxcfbDisplayBackend::from_opened(
        OpenedFramebuffer {
            mapping,
            file,
            info,
        },
        submit_update,
        accept_wait,
        MxcfbWaveform::Gc16,
    )
    .unwrap()
}

fn accept_update(_: &File, _: &mut UpdateDataMtk, _: u32, _: u32) -> Result<()> {
    Ok(())
}

fn reject_update(_: &File, _: &mut UpdateDataMtk, _: u32, _: u32) -> Result<()> {
    anyhow::bail!("simulated update rejection")
}

fn accept_wait(_: &File, _: u32) -> Result<()> {
    Ok(())
}

#[test]
fn rejected_fast_update_after_grayscale_recovers_with_full_gc16() {
    use paper_protocol::PixelFormat;

    let mut backend = fake_backend(accept_update);
    backend.remote_waveform = MxcfbWaveform::Du;
    backend.clear_remote_viewport().unwrap();
    let white = [255; 64];
    backend.display_remote_frame(
        RemoteFrame::new(1, 64, 1, PixelFormat::Gray8, 64, &white, 0).unwrap(),
    );
    let mut mixed = white;
    mixed[2] = 80;
    mixed[60] = 0;
    backend.submit_update = |_, request, _, _| {
        if request.update_region.left == 60 {
            anyhow::bail!("simulated fast update rejection");
        }
        assert_eq!(request.update_region.left, 2);
        assert_eq!(request.update_region.width, 1);
        Ok(())
    };
    backend.display_remote_frame(
        RemoteFrame::new(2, 64, 1, PixelFormat::Gray8, 64, &mixed, 0).unwrap(),
    );
    assert!(!backend.remote_pixels_known);
    assert_eq!(backend.remote_frame_cache.current().unwrap().frame_id(), 1);
    let gray_marker = backend.last_remote_update.unwrap();
    assert_eq!(gray_marker.0, MxcfbWaveform::Gc16);

    backend.submit_update = |_, request, _, _| {
        assert_eq!(request.update_region.left, 0);
        assert_eq!(request.update_region.width, 64);
        Ok(())
    };
    backend.display_remote_frame(
        RemoteFrame::new(3, 64, 1, PixelFormat::Gray8, 64, &white, 0).unwrap(),
    );
    assert!(backend.remote_pixels_known);
    assert_eq!(backend.remote_frame_cache.current().unwrap().frame_id(), 3);
    backend.submit_update = accept_update;
    backend.shutdown().unwrap();
}

#[test]
fn cache_changes_only_after_accepted_remote_update() {
    let mut backend = fake_backend(accept_update);
    assert!(
        backend
            .pixel_formats()
            .supports(paper_protocol::PixelFormat::Mono1)
    );
    assert!(
        backend
            .pixel_formats()
            .supports(paper_protocol::PixelFormat::Gray8)
    );
    let first_pixels = [0x80; 8];
    let first = RemoteFrame::new(
        1,
        64,
        1,
        paper_protocol::PixelFormat::Mono1,
        8,
        &first_pixels,
        0,
    )
    .unwrap();
    backend.display_remote_frame(first);
    assert_eq!(backend.remote_frame_cache.current().unwrap().frame_id(), 1);

    let gray8_pixels = [128; 64];
    let gray8 = RemoteFrame::new(
        2,
        64,
        1,
        paper_protocol::PixelFormat::Gray8,
        64,
        &gray8_pixels,
        0,
    )
    .unwrap();
    backend.submit_update = reject_update;
    backend.display_remote_frame(gray8);
    assert_eq!(backend.remote_frame_cache.current().unwrap().frame_id(), 1);
    assert_eq!(
        backend.remote_frame_cache.current().unwrap().payload(),
        &first_pixels
    );

    backend.submit_update = accept_update;
    let gray8_retry = RemoteFrame::new(
        3,
        64,
        1,
        paper_protocol::PixelFormat::Gray8,
        64,
        &gray8_pixels,
        0,
    )
    .unwrap();
    backend.display_remote_frame(gray8_retry);
    let cached = backend.remote_frame_cache.current().unwrap();
    assert_eq!(cached.frame_id(), 3);
    assert_eq!(cached.pixel_format(), paper_protocol::PixelFormat::Gray8);
    assert_eq!(cached.payload(), &gray8_pixels);

    assert_rejected_frames_preserve_gray8(&mut backend, gray8_pixels);
}

fn assert_rejected_frames_preserve_gray8(
    backend: &mut MxcfbDisplayBackend,
    gray8_pixels: [u8; 64],
) {
    let wrong_pixels = [0x80, 0x00];
    let wrong = RemoteFrame::new(
        4,
        9,
        1,
        paper_protocol::PixelFormat::Mono1,
        2,
        &wrong_pixels,
        0,
    )
    .unwrap();
    backend.display_remote_frame(wrong);
    assert_eq!(backend.remote_frame_cache.current().unwrap().frame_id(), 3);

    backend.submit_update = reject_update;
    let second_pixels = [0x00; 8];
    let second = RemoteFrame::new(
        5,
        64,
        1,
        paper_protocol::PixelFormat::Mono1,
        8,
        &second_pixels,
        0,
    )
    .unwrap();
    backend.display_remote_frame(second);
    assert_eq!(backend.remote_frame_cache.current().unwrap().frame_id(), 3);
    assert_eq!(
        backend.remote_frame_cache.current().unwrap().payload(),
        &gray8_pixels
    );
}

#[test]
fn fixed_geometry_and_local_exit_failures_are_explicit() {
    let mut backend = fake_backend(accept_update);
    assert_eq!(backend.dimensions(), (64, 73));
    backend.draw_system_ui(false).unwrap();
    backend.submit_update = reject_update;
    assert!(backend.draw_system_ui(true).is_err());
}

#[test]
fn shutdown_restores_the_initial_framebuffer_snapshot() {
    let mut backend = fake_backend(accept_update);
    let initial = backend.opened.mapping.snapshot_visible().unwrap();
    backend.draw_system_ui(false).unwrap();
    assert_ne!(backend.opened.mapping.snapshot_visible().unwrap(), initial);
    backend.shutdown().unwrap();
    assert_eq!(backend.opened.mapping.snapshot_visible().unwrap(), initial);
    assert!(!backend.screen_modified);
    assert!(backend.initial_screen.is_none());
    backend.shutdown().unwrap();
}

#[test]
fn handoff_does_not_submit_a_restoration_refresh() {
    let mut backend = fake_backend(accept_update);
    backend.draw_system_ui(false).unwrap();
    backend.submit_update = |_, _, _, _| panic!("handoff submitted a framebuffer update");
    drop(backend);
}

#[test]
fn startup_clear_whitens_only_the_remote_viewport() {
    let mut backend = fake_backend(accept_update);
    backend.clear_remote_viewport().unwrap();
    let pixels = backend.opened.mapping.snapshot_visible().unwrap();
    assert!(pixels[..64].iter().all(|&pixel| pixel == WHITE));
    assert!(pixels[64..].iter().all(|&pixel| pixel == 0));
    assert!(backend.screen_modified);
    backend.shutdown().unwrap();
}

#[test]
fn startup_maintenance_reasserts_white_viewport_once() {
    let mut backend = fake_backend(accept_update);
    backend.clear_remote_viewport().unwrap();
    backend.draw_system_ui(false).unwrap();
    let expected = backend.opened.mapping.snapshot_visible().unwrap();
    let viewport = backend.opened.info.screen.remote_viewport;
    let spec = backend.opened.info.spec;
    backend
        .opened
        .mapping
        .fill_solid_region(viewport, 0, spec)
        .unwrap();

    let deadline = Instant::now();
    backend.startup_refresh_at = Some(deadline);
    assert_eq!(backend.next_maintenance_deadline(), Some(deadline));
    backend.maintain().unwrap();
    assert_eq!(backend.opened.mapping.snapshot_visible().unwrap(), expected);
    assert_eq!(backend.next_maintenance_deadline(), None);

    backend
        .opened
        .mapping
        .fill_solid_region(viewport, 0, spec)
        .unwrap();
    backend.maintain().unwrap();
    let after_second_maintenance = backend.opened.mapping.snapshot_visible().unwrap();
    assert!(
        after_second_maintenance[..64]
            .iter()
            .all(|&pixel| pixel == 0)
    );
    backend.shutdown().unwrap();
}

#[test]
fn startup_maintenance_reasserts_cached_frame_and_system_ui() {
    let mut backend = fake_backend(accept_update);
    let pixels = [0; 8];
    let frame =
        RemoteFrame::new(9, 64, 1, paper_protocol::PixelFormat::Mono1, 8, &pixels, 0).unwrap();
    backend.display_remote_frame(frame);
    backend.draw_system_ui(true).unwrap();
    let expected = backend.opened.mapping.snapshot_visible().unwrap();
    let viewport = backend.opened.info.screen.remote_viewport;
    let spec = backend.opened.info.spec;
    backend
        .opened
        .mapping
        .fill_solid_region(viewport, WHITE, spec)
        .unwrap();

    backend.startup_refresh_at = Some(Instant::now());
    backend.maintain().unwrap();
    assert_eq!(backend.opened.mapping.snapshot_visible().unwrap(), expected);
    assert_eq!(backend.remote_frame_cache.current().unwrap().frame_id(), 9);
    assert_eq!(backend.last_connected, Some(true));
    assert!(backend.startup_refresh_at.is_none());
    backend.shutdown().unwrap();
}

#[test]
fn failed_startup_maintenance_is_not_retried() {
    let mut backend = fake_backend(accept_update);
    backend.startup_refresh_at = Some(Instant::now());
    backend.submit_update = reject_update;
    assert!(backend.maintain().is_err());
    assert!(backend.startup_refresh_at.is_none());

    backend.submit_update = accept_update;
    backend.shutdown().unwrap();
}
