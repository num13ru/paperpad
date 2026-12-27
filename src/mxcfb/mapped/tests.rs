use std::fs::OpenOptions;

use super::super::pixels::prepare_remote;
use super::super::system_pixels::rasterize_system_ui;
use super::*;
use crate::display::RemoteFrame;
use crate::ui::screen::ScreenLayout;

fn geometry() -> FramebufferGeometry {
    FramebufferGeometry {
        xres: 4,
        yres: 2,
        xres_virtual: 4,
        yres_virtual: 2,
        xoffset: 0,
        yoffset: 0,
        bits_per_pixel: 8,
        line_length: 4,
        smem_len: 8,
    }
}

fn remote_geometry(height: u32) -> FramebufferGeometry {
    FramebufferGeometry {
        xres: 9,
        yres: height,
        xres_virtual: 9,
        yres_virtual: height,
        xoffset: 0,
        yoffset: 0,
        bits_per_pixel: 8,
        line_length: 12,
        smem_len: 12 * height,
    }
}

fn prepared_remote() -> PreparedRemote {
    let screen = ScreenLayout::new(9, 73).unwrap();
    let spec = FramebufferSpec {
        visible_width: 9,
        visible_height: 73,
        virtual_width: 9,
        virtual_height: 73,
        xoffset: 0,
        yoffset: 0,
        line_length: 12,
        memory_len: 12 * 73,
        kind: 0,
        visual: 1,
        bits_per_pixel: 8,
        grayscale: 1,
        nonstd: 0,
    };
    let pixels = [0x80, 0x80];
    let frame =
        RemoteFrame::new(1, 9, 1, paper_protocol::PixelFormat::Mono1, 2, &pixels, 0).unwrap();
    prepare_remote(frame, screen, spec, 12 * 73).unwrap()
}

fn system_geometry() -> FramebufferGeometry {
    FramebufferGeometry {
        xres: 64,
        yres: 73,
        xres_virtual: 64,
        yres_virtual: 73,
        xoffset: 0,
        yoffset: 0,
        bits_per_pixel: 8,
        line_length: 68,
        smem_len: 68 * 73,
    }
}

fn system_spec() -> FramebufferSpec {
    FramebufferSpec {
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
    }
}

#[test]
fn writes_only_checked_bytes() {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/zero")
        .unwrap();
    // SAFETY: /dev/zero supports an eight-byte shared mapping for this test.
    let mut mapping = unsafe { WritableFramebuffer::map_visible(&file, geometry()) }.unwrap();
    mapping.write_at(2, &[0x12, 0x34]).unwrap();
    mapping.write_at(7, &[0x56]).unwrap();

    // SAFETY: these offsets are within the live eight-byte mapping.
    unsafe {
        assert_eq!(std::ptr::read_volatile(mapping.address.as_ptr().add(1)), 0);
        assert_eq!(
            std::ptr::read_volatile(mapping.address.as_ptr().add(2)),
            0x12
        );
        assert_eq!(
            std::ptr::read_volatile(mapping.address.as_ptr().add(3)),
            0x34
        );
        assert_eq!(std::ptr::read_volatile(mapping.address.as_ptr().add(4)), 0);
    }

    assert!(mapping.write_at(7, &[1, 2]).is_err());
    assert!(mapping.write_at(usize::MAX, &[1]).is_err());
    // SAFETY: the rejected writes must leave the last mapped byte intact.
    assert_eq!(
        unsafe { std::ptr::read_volatile(mapping.address.as_ptr().add(7)) },
        0x56
    );
}

#[test]
fn solid_region_fill_writes_only_selected_rows() {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/zero")
        .unwrap();
    // SAFETY: /dev/zero supports the validated eight-byte shared mapping.
    let mut mapping = unsafe { WritableFramebuffer::map_visible(&file, geometry()) }.unwrap();
    let spec = FramebufferSpec {
        visible_width: 4,
        visible_height: 2,
        virtual_width: 4,
        virtual_height: 2,
        xoffset: 0,
        yoffset: 0,
        line_length: 4,
        memory_len: 8,
        kind: 0,
        visual: 1,
        bits_per_pixel: 8,
        grayscale: 1,
        nonstd: 0,
    };
    let region = ScreenRect {
        x: 1,
        y: 0,
        width: 2,
        height: 2,
    };
    assert_eq!(
        mapping.fill_solid_region(region, 0x5a, spec).unwrap(),
        region
    );
    assert_eq!(
        mapping.snapshot_visible().unwrap(),
        [0, 0x5a, 0x5a, 0, 0, 0x5a, 0x5a, 0]
    );

    let before = mapping.snapshot_visible().unwrap();
    let invalid = ScreenRect {
        x: 3,
        y: 0,
        width: 2,
        height: 1,
    };
    assert!(mapping.fill_solid_region(invalid, 0xff, spec).is_err());
    assert_eq!(mapping.snapshot_visible().unwrap(), before);
}

#[test]
fn snapshot_restore_round_trip_and_rejects_wrong_length() {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/zero")
        .unwrap();
    // SAFETY: /dev/zero supports the validated eight-byte shared mapping.
    let mut mapping = unsafe { WritableFramebuffer::map_visible(&file, geometry()) }.unwrap();
    mapping.write_at(0, &[1, 2, 3, 4, 5, 6, 7, 8]).unwrap();
    let snapshot = mapping.snapshot_visible().unwrap();

    mapping.write_at(0, &[8, 7, 6, 5, 4, 3, 2, 1]).unwrap();
    assert!(mapping.restore_visible(&snapshot[..7], 0).is_err());
    assert_eq!(
        mapping.snapshot_visible().unwrap(),
        [8, 7, 6, 5, 4, 3, 2, 1]
    );

    assert_eq!(mapping.restore_visible(&snapshot, 1).unwrap(), 4);
    assert_eq!(
        mapping.snapshot_visible().unwrap(),
        [8, 7, 6, 5, 5, 6, 7, 8]
    );
    mapping.restore_visible(&snapshot, 0).unwrap();
    assert_eq!(mapping.snapshot_visible().unwrap(), snapshot);
}

#[test]
fn rejects_bad_geometry_and_read_only_descriptors() {
    let file = File::open("/dev/zero").unwrap();
    let mut invalid = geometry();
    invalid.smem_len = 7;
    // SAFETY: the invalid geometry is rejected before mmap, and /dev/zero
    // otherwise supports the requested eight-byte mapping.
    assert!(unsafe { WritableFramebuffer::map_visible(&file, invalid) }.is_err());
    assert!(unsafe { WritableFramebuffer::map_visible(&file, geometry()) }.is_err());
}

#[test]
fn prepared_write_preserves_padding_and_local_exit_rows() {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/zero")
        .unwrap();
    // SAFETY: /dev/zero supports this 876-byte shared mapping.
    let mut mapping =
        unsafe { WritableFramebuffer::map_visible(&file, remote_geometry(73)) }.unwrap();
    mapping.write_at(0, &vec![0x5a; 12 * 73]).unwrap();
    let prepared = prepared_remote();
    assert_eq!(
        mapping.write_prepared(&prepared).unwrap(),
        prepared.region()
    );

    // SAFETY: every offset read is within the live 876-byte mapping.
    let actual: Vec<u8> = (0..12 * 73)
        .map(|offset| unsafe { std::ptr::read_volatile(mapping.address.as_ptr().add(offset)) })
        .collect();
    assert_eq!(actual[0], 0x00);
    assert!(actual[1..8].iter().all(|&byte| byte == 0xff));
    assert_eq!(actual[8], 0x00);
    assert!(actual[9..].iter().all(|&byte| byte == 0x5a));
}

#[test]
fn mismatched_mapping_rejects_prepared_frame_without_writing() {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/zero")
        .unwrap();
    // SAFETY: /dev/zero supports this 12-byte shared mapping.
    let mut mapping =
        unsafe { WritableFramebuffer::map_visible(&file, remote_geometry(1)) }.unwrap();
    mapping.write_at(0, &[0x5a; 12]).unwrap();
    assert!(mapping.write_prepared(&prepared_remote()).is_err());
    // SAFETY: these offsets cover exactly the live 12-byte mapping.
    for offset in 0..12 {
        assert_eq!(
            unsafe { std::ptr::read_volatile(mapping.address.as_ptr().add(offset)) },
            0x5a
        );
    }
}

#[test]
fn same_length_but_different_geometry_is_rejected() {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/zero")
        .unwrap();
    let mut geometry = remote_geometry(73);
    geometry.xres = 8;
    // SAFETY: /dev/zero supports this 876-byte shared mapping.
    let mut mapping = unsafe { WritableFramebuffer::map_visible(&file, geometry) }.unwrap();
    mapping.write_at(0, &vec![0x5a; 12 * 73]).unwrap();
    let error = mapping.write_prepared(&prepared_remote()).unwrap_err();
    assert!(error.to_string().contains("geometry"));
    // SAFETY: these offsets cover exactly the live 876-byte mapping.
    for offset in 0..12 * 73 {
        assert_eq!(
            unsafe { std::ptr::read_volatile(mapping.address.as_ptr().add(offset)) },
            0x5a
        );
    }
}

#[test]
fn system_ui_write_preserves_remote_row_and_padding() {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/zero")
        .unwrap();
    // SAFETY: /dev/zero supports this validated 4,964-byte mapping.
    let mut mapping =
        unsafe { WritableFramebuffer::map_visible(&file, system_geometry()) }.unwrap();
    mapping.write_at(0, &vec![0x5a; 68 * 73]).unwrap();
    let ui = rasterize_system_ui(ScreenLayout::new(64, 73).unwrap(), false).unwrap();
    assert_eq!(
        mapping.write_system_ui(&ui, system_spec()).unwrap(),
        ui.region
    );

    // SAFETY: all offsets below lie within the live 4,964-byte mapping.
    let byte = |offset| unsafe { std::ptr::read_volatile(mapping.address.as_ptr().add(offset)) };
    assert!((0..68).all(|offset| byte(offset) == 0x5a));
    assert_eq!(byte(68), 0xff);
    assert_eq!(byte(68 + 20), 0x00);
    assert_eq!(byte(68 + 43), 0x00);
    assert_eq!(byte(68 + 44), 0xff);
    assert!((64..68).all(|x| byte(68 + x) == 0x5a));
    assert_eq!(byte(68 * 72 + 20), 0x00);
}

#[test]
fn system_ui_write_honors_virtual_page_offsets() {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/zero")
        .unwrap();
    let geometry = FramebufferGeometry {
        xres_virtual: 65,
        yres_virtual: 75,
        xoffset: 1,
        yoffset: 2,
        smem_len: 68 * 75,
        ..system_geometry()
    };
    let spec = FramebufferSpec {
        virtual_width: 65,
        virtual_height: 75,
        xoffset: 1,
        yoffset: 2,
        memory_len: 68 * 75,
        ..system_spec()
    };
    // SAFETY: /dev/zero supports this validated 5,100-byte mapping.
    let mut mapping = unsafe { WritableFramebuffer::map_visible(&file, geometry) }.unwrap();
    mapping.write_at(0, &vec![0x5a; 68 * 75]).unwrap();
    let ui = rasterize_system_ui(ScreenLayout::new(64, 73).unwrap(), false).unwrap();
    mapping.write_system_ui(&ui, spec).unwrap();

    // SAFETY: each offset below lies within the live 5,100-byte mapping.
    let byte = |offset| unsafe { std::ptr::read_volatile(mapping.address.as_ptr().add(offset)) };
    assert_eq!(byte(0), 0x5a);
    assert_eq!(byte(2 * 68 + 1 + 20), 0x5a); // remote row
    assert_eq!(byte(3 * 68), 0x5a); // horizontal virtual offset
    assert_eq!(byte(3 * 68 + 1), 0xff);
    assert_eq!(byte(3 * 68 + 1 + 20), 0x00);
    assert_eq!(byte(3 * 68 + 65), 0x5a); // row padding
    assert_eq!(byte(74 * 68 + 1 + 20), 0x00);
}

#[test]
fn invalid_system_ui_geometry_and_payload_write_nothing() {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/zero")
        .unwrap();
    // SAFETY: /dev/zero supports this validated 4,964-byte mapping.
    let mut mapping =
        unsafe { WritableFramebuffer::map_visible(&file, system_geometry()) }.unwrap();
    mapping.write_at(0, &vec![0x5a; 68 * 73]).unwrap();
    let mut ui = rasterize_system_ui(ScreenLayout::new(64, 73).unwrap(), false).unwrap();
    let mut spec = system_spec();
    spec.visual = 0;
    assert!(mapping.write_system_ui(&ui, spec).is_err());
    spec = system_spec();
    ui.region.y = 0;
    assert!(mapping.write_system_ui(&ui, spec).is_err());
    ui.region.y = 1;
    ui.bytes.pop();
    assert!(mapping.write_system_ui(&ui, spec).is_err());
    // SAFETY: all offsets lie within the live 4,964-byte mapping.
    for offset in 0..68 * 73 {
        assert_eq!(
            unsafe { std::ptr::read_volatile(mapping.address.as_ptr().add(offset)) },
            0x5a
        );
    }
}
