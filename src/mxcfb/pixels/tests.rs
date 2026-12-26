use super::*;
use crate::ui::screen::SYSTEM_UI_HEIGHT;

fn screen(width: u16, remote_height: u16) -> ScreenLayout {
    ScreenLayout::new(width, remote_height + SYSTEM_UI_HEIGHT).unwrap()
}

fn spec(screen: ScreenLayout, line_padding: usize) -> FramebufferSpec {
    let (width, height) = screen.physical_size();
    let line_length = usize::from(width) + line_padding;
    FramebufferSpec {
        visible_width: u32::from(width),
        visible_height: u32::from(height),
        virtual_width: u32::from(width),
        virtual_height: u32::from(height),
        xoffset: 0,
        yoffset: 0,
        line_length,
        memory_len: line_length * usize::from(height),
        kind: FB_TYPE_PACKED_PIXELS,
        visual: FB_VISUAL_MONO10,
        bits_per_pixel: 8,
        grayscale: 1,
        nonstd: 0,
    }
}

fn mono(width: u16, height: u16, black: &[(usize, usize)]) -> Vec<u8> {
    let stride = usize::from(width).div_ceil(8);
    let mut pixels = vec![0; stride * usize::from(height)];
    for &(x, y) in black {
        pixels[y * stride + x / 8] |= 0x80 >> (x % 8);
    }
    pixels
}

#[test]
fn awkward_widths_preserve_row_padding_and_local_exit_strip() {
    for width in [1, 7, 8, 9, 1271, 1272] {
        let screen = screen(width, 1);
        let spec = spec(screen, 3);
        let pixels = mono(width, 1, &[(0, 0), (usize::from(width) - 1, 0)]);
        let frame = RemoteFrame::new(
            1,
            width,
            1,
            paper_protocol::PixelFormat::Mono1,
            pixels.len(),
            &pixels,
            0,
        );
        // The test uses a single Mono1 row, so its payload length is its stride.
        let frame = frame.unwrap();
        let mut memory = vec![0x5a; spec.memory_len];

        let region = blit_remote(frame, screen, spec, &mut memory).unwrap();
        assert_eq!(region, screen.remote_viewport);
        for (x, &actual) in memory.iter().take(usize::from(width)).enumerate() {
            let expected = if x == 0 || x == usize::from(width) - 1 {
                0x00
            } else {
                0xff
            };
            assert_eq!(actual, expected, "width={width} x={x}");
        }
        assert!(
            memory[usize::from(width)..]
                .iter()
                .all(|&byte| byte == 0x5a)
        );
    }
}

#[test]
fn last_remote_row_stops_before_system_ui() {
    let screen = screen(9, 2);
    let spec = spec(screen, 3);
    let pixels = mono(9, 2, &[(0, 0), (8, 1)]);
    let frame =
        RemoteFrame::new(2, 9, 2, paper_protocol::PixelFormat::Mono1, 2, &pixels, 0).unwrap();
    let mut memory = vec![0x5a; spec.memory_len];

    blit_remote(frame, screen, spec, &mut memory).unwrap();

    assert_eq!(memory[0], 0x00);
    assert_eq!(memory[spec.line_length + 8], 0x00);
    assert!(
        memory[spec.line_length * 2..]
            .iter()
            .all(|&byte| byte == 0x5a)
    );
}

#[test]
fn gray8_copies_luminance_with_offsets_padding_and_exit_untouched() {
    let screen = screen(5, 2);
    let mut spec = spec(screen, 0);
    spec.xoffset = 2;
    spec.yoffset = 1;
    spec.virtual_width = 7;
    spec.virtual_height += 1;
    spec.line_length = 10;
    spec.memory_len = spec.line_length * usize::try_from(spec.virtual_height).unwrap();

    let pixels = [0, 64, 128, 192, 255, 255, 192, 128, 64, 0];
    let frame =
        RemoteFrame::new(2, 5, 2, paper_protocol::PixelFormat::Gray8, 5, &pixels, 0).unwrap();
    let mut memory = vec![0x5a; spec.memory_len];
    let mut expected = memory.clone();
    expected[spec.line_length + 2..spec.line_length + 7].copy_from_slice(&pixels[..5]);
    expected[spec.line_length * 2 + 2..spec.line_length * 2 + 7].copy_from_slice(&pixels[5..]);

    assert_eq!(
        blit_remote(frame, screen, spec, &mut memory).unwrap(),
        screen.remote_viewport
    );
    assert_eq!(memory, expected);
}

#[test]
fn virtual_offsets_and_stride_are_honored() {
    let screen = screen(9, 1);
    let mut spec = spec(screen, 0);
    spec.xoffset = 2;
    spec.yoffset = 1;
    spec.virtual_width = 11;
    spec.virtual_height += 1;
    spec.line_length = 16;
    spec.memory_len = spec.line_length * usize::try_from(spec.virtual_height).unwrap();
    let pixels = mono(9, 1, &[(0, 0), (8, 0)]);
    let frame =
        RemoteFrame::new(3, 9, 1, paper_protocol::PixelFormat::Mono1, 2, &pixels, 0).unwrap();
    let mut memory = vec![0x5a; spec.memory_len];

    blit_remote(frame, screen, spec, &mut memory).unwrap();

    assert_eq!(memory[spec.line_length + 2], 0x00);
    assert_eq!(memory[spec.line_length + 10], 0x00);
    assert_eq!(memory[spec.line_length + 3], 0xff);
    assert!(
        memory[..spec.line_length + 2]
            .iter()
            .all(|&byte| byte == 0x5a)
    );
    assert!(
        memory[spec.line_length + 11..]
            .iter()
            .all(|&byte| byte == 0x5a)
    );
}

#[test]
fn probed_paperwhite_geometry_keeps_exit_and_second_page_untouched() {
    let screen = ScreenLayout::new(1272, 1696).unwrap();
    let mut spec = spec(screen, 0);
    spec.virtual_height = 3392;
    spec.memory_len = 4_314_624;
    let pixels = mono(1272, 1552, &[(0, 0), (1271, 1551)]);
    let frame = RemoteFrame::new(
        6,
        1272,
        1552,
        paper_protocol::PixelFormat::Mono1,
        159,
        &pixels,
        0,
    )
    .unwrap();
    let mut memory = vec![0x5a; spec.memory_len];

    blit_remote(frame, screen, spec, &mut memory).unwrap();

    assert!(memory[..72 * spec.line_length].iter().all(|&b| b == 0x5a));
    assert_eq!(memory[72 * spec.line_length], 0x00);
    assert_eq!(memory[1623 * spec.line_length + 1271], 0x00);
    assert!(
        memory[1624 * spec.line_length..]
            .iter()
            .all(|&byte| byte == 0x5a)
    );
}

#[test]
fn prepared_rows_match_direct_blit_with_offsets_and_padding() {
    let screen = screen(9, 2);
    let mut spec = spec(screen, 0);
    spec.xoffset = 2;
    spec.yoffset = 1;
    spec.virtual_width = 11;
    spec.virtual_height += 1;
    spec.line_length = 16;
    spec.memory_len = spec.line_length * usize::try_from(spec.virtual_height).unwrap();
    let pixels = mono(9, 2, &[(0, 0), (8, 1)]);
    let frame =
        RemoteFrame::new(7, 9, 2, paper_protocol::PixelFormat::Mono1, 2, &pixels, 0).unwrap();

    let prepared = prepare_remote(frame, screen, spec, spec.memory_len).unwrap();
    let mut actual = vec![0x5a; spec.memory_len];
    let rows: Vec<_> = prepared.rows().collect();
    assert_eq!(rows.len(), 2);
    assert_eq!(rows[0].0, spec.line_length + 2);
    assert_eq!(rows[1].0, spec.line_length * 2 + 2);
    for (offset, bytes) in rows {
        actual[offset..offset + bytes.len()].copy_from_slice(bytes);
    }

    let mut expected = vec![0x5a; spec.memory_len];
    assert_eq!(
        prepared.region(),
        blit_remote(frame, screen, spec, &mut expected).unwrap()
    );
    assert_eq!(actual, expected);
}

#[test]
fn prepared_rows_reject_short_mapping_and_unsupported_format() {
    let screen = screen(9, 1);
    let spec = spec(screen, 3);
    let pixels = mono(9, 1, &[]);
    let frame =
        RemoteFrame::new(8, 9, 1, paper_protocol::PixelFormat::Mono1, 2, &pixels, 0).unwrap();
    assert!(prepare_remote(frame, screen, spec, 8).is_err());
    assert!(prepare_remote(frame, screen, spec, spec.memory_len + 1).is_err());
    assert!(
        prepare_remote(
            frame,
            screen,
            FramebufferSpec { visual: 0, ..spec },
            spec.memory_len
        )
        .is_err()
    );
}

#[test]
fn prepared_paperwhite_rows_stop_at_exit_strip() {
    let screen = ScreenLayout::new(1272, 1696).unwrap();
    let mut spec = spec(screen, 0);
    spec.virtual_height = 3392;
    spec.memory_len = 4_314_624;
    let mapped_len = 1272 * 1696;
    let pixels = mono(1272, 1552, &[(1271, 1551)]);
    let frame = RemoteFrame::new(
        9,
        1272,
        1552,
        paper_protocol::PixelFormat::Mono1,
        159,
        &pixels,
        0,
    )
    .unwrap();
    let prepared = prepare_remote(frame, screen, spec, mapped_len).unwrap();

    assert_eq!(prepared.region(), screen.remote_viewport);
    assert_eq!(prepared.rows().count(), 1552);
    assert_eq!(prepared.rows().next().unwrap().0, 1272 * 72);
    let (last_offset, last_row) = prepared.rows().last().unwrap();
    assert_eq!(last_offset + last_row.len(), 1272 * 1624);
    assert!(last_offset + last_row.len() < mapped_len);
}

#[test]
fn invalid_format_geometry_and_bounds_leave_memory_unchanged() {
    let screen = screen(9, 1);
    let base = spec(screen, 3);
    let pixels = mono(9, 1, &[]);
    let frame =
        RemoteFrame::new(4, 9, 1, paper_protocol::PixelFormat::Mono1, 2, &pixels, 0).unwrap();
    let cases = vec![
        FramebufferSpec {
            bits_per_pixel: 4,
            ..base
        },
        FramebufferSpec { visual: 0, ..base },
        FramebufferSpec {
            xoffset: u32::MAX,
            ..base
        },
        FramebufferSpec {
            line_length: usize::MAX,
            ..base
        },
        FramebufferSpec {
            memory_len: 1,
            ..base
        },
    ];
    for invalid in cases {
        let mut memory = vec![0x5a; base.memory_len];
        assert!(blit_remote(frame, screen, invalid, &mut memory).is_err());
        assert!(memory.iter().all(|&byte| byte == 0x5a));
    }

    let wrong_pixels = mono(8, 1, &[]);
    let wrong_frame = RemoteFrame::new(
        5,
        8,
        1,
        paper_protocol::PixelFormat::Mono1,
        1,
        &wrong_pixels,
        0,
    )
    .unwrap();
    let mut memory = vec![0x5a; base.memory_len];
    assert!(blit_remote(wrong_frame, screen, base, &mut memory).is_err());
    assert!(memory.iter().all(|&byte| byte == 0x5a));

    let mut short = vec![0x5a; 8];
    assert!(blit_remote(frame, screen, base, &mut short).is_err());
    assert!(short.iter().all(|&byte| byte == 0x5a));
}
