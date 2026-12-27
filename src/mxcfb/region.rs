//! Pure visible-screen update-region validation, separate from HWTCON ioctls.

use anyhow::{Context, Result, ensure};

use crate::ui::screen::{SYSTEM_UI_HEIGHT, ScreenLayout, ScreenRect};

use super::update_abi::UpdateRegion;

pub(super) fn checked_visible_region(
    left: u32,
    top: u32,
    width: u32,
    height: u32,
    visible_width: u32,
    visible_height: u32,
) -> Result<UpdateRegion> {
    ensure!(
        visible_width > 0 && visible_height > 0,
        "empty visible screen"
    );
    ensure!(width > 0 && height > 0, "empty update region");
    let right = left
        .checked_add(width)
        .context("update region x overflow")?;
    let bottom = top
        .checked_add(height)
        .context("update region y overflow")?;
    ensure!(
        right <= visible_width && bottom <= visible_height,
        "update region exceeds visible screen"
    );
    Ok(UpdateRegion {
        top,
        left,
        width,
        height,
    })
}

/// The first MXCFB policy refreshes the entire remote viewport, never the
/// PaperPad-owned Exit strip. `visible_*` must come from framebuffer metadata.
pub(super) fn remote_update_region(
    screen: ScreenLayout,
    visible_width: u32,
    visible_height: u32,
) -> Result<UpdateRegion> {
    let (screen_width, screen_height) = screen.physical_size();
    ensure!(
        (u32::from(screen_width), u32::from(screen_height)) == (visible_width, visible_height),
        "framebuffer visible dimensions do not match PaperPad screen"
    );

    let remote = screen.remote_viewport;
    let remote_bottom = u32::from(remote.y)
        .checked_add(u32::from(remote.height))
        .context("remote viewport bottom overflow")?;
    ensure!(
        remote_bottom <= u32::from(screen.system_ui_region.y),
        "remote update region overlaps PaperPad system UI"
    );
    checked_visible_region(
        u32::from(remote.x),
        u32::from(remote.y),
        u32::from(remote.width),
        u32::from(remote.height),
        visible_width,
        visible_height,
    )
}

/// Translate a non-empty remote-frame rectangle into visible-screen
/// coordinates while proving it cannot overlap PaperPad's local system strip.
pub(super) fn remote_frame_region(
    screen: ScreenLayout,
    region: ScreenRect,
    visible_width: u32,
    visible_height: u32,
) -> Result<ScreenRect> {
    let full_remote = remote_update_region(screen, visible_width, visible_height)?;
    ensure!(
        region.width > 0 && region.height > 0,
        "empty remote frame region"
    );
    let right = region
        .x
        .checked_add(region.width)
        .context("remote frame region x overflow")?;
    let bottom = region
        .y
        .checked_add(region.height)
        .context("remote frame region y overflow")?;
    ensure!(
        right <= screen.remote_viewport.width && bottom <= screen.remote_viewport.height,
        "remote frame region exceeds remote viewport"
    );
    let translated = ScreenRect {
        x: screen
            .remote_viewport
            .x
            .checked_add(region.x)
            .context("remote frame screen x overflow")?,
        y: screen
            .remote_viewport
            .y
            .checked_add(region.y)
            .context("remote frame screen y overflow")?,
        width: region.width,
        height: region.height,
    };
    checked_visible_region(
        u32::from(translated.x),
        u32::from(translated.y),
        u32::from(translated.width),
        u32::from(translated.height),
        visible_width,
        visible_height,
    )?;
    ensure!(
        u32::from(translated.x) >= full_remote.left
            && u32::from(translated.y) >= full_remote.top
            && u32::from(translated.x) + u32::from(translated.width)
                <= full_remote.left + full_remote.width
            && u32::from(translated.y) + u32::from(translated.height)
                <= full_remote.top + full_remote.height,
        "translated remote frame region exceeds remote update region"
    );
    Ok(translated)
}

/// Refresh exactly the PaperPad-owned bottom strip, never remote content.
pub(super) fn system_ui_update_region(
    screen: ScreenLayout,
    visible_width: u32,
    visible_height: u32,
) -> Result<UpdateRegion> {
    let (screen_width, screen_height) = screen.physical_size();
    ensure!(
        (u32::from(screen_width), u32::from(screen_height)) == (visible_width, visible_height),
        "framebuffer visible dimensions do not match PaperPad screen"
    );
    let local = screen.system_ui_region;
    ensure!(
        local.height == SYSTEM_UI_HEIGHT,
        "incomplete system UI update strip"
    );
    let remote_bottom = u32::from(screen.remote_viewport.y)
        .checked_add(u32::from(screen.remote_viewport.height))
        .context("remote viewport bottom overflow")?;
    ensure!(
        remote_bottom <= u32::from(local.y),
        "system UI update overlaps remote viewport"
    );
    checked_visible_region(
        u32::from(local.x),
        u32::from(local.y),
        u32::from(local.width),
        u32::from(local.height),
        visible_width,
        visible_height,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn system_ui_update_is_exactly_the_bottom_strip() {
        let screen = ScreenLayout::new(1272, 1696).unwrap();
        let region = system_ui_update_region(screen, 1272, 1696).unwrap();
        assert_eq!((region.left, region.top), (0, 1624));
        assert_eq!((region.width, region.height), (1272, 72));
        assert!(system_ui_update_region(screen, 1271, 1696).is_err());
        assert!(system_ui_update_region(screen, 1272, 1695).is_err());
        let short = ScreenLayout::new(100, 71).unwrap();
        assert!(system_ui_update_region(short, 100, 71).is_err());
    }

    #[test]
    fn pw6_remote_update_stops_before_exit_strip() {
        let screen = ScreenLayout::new(1272, 1696).unwrap();
        assert_eq!(
            remote_update_region(screen, 1272, 1696).unwrap(),
            UpdateRegion {
                top: 72,
                left: 0,
                width: 1272,
                height: 1552,
            }
        );
        assert_eq!(screen.system_ui_region.y, 1624);
    }

    #[test]
    fn remote_frame_region_translates_and_rejects_local_strip_overlap() {
        let screen = ScreenLayout::new(1272, 1696).unwrap();
        assert_eq!(
            remote_frame_region(
                screen,
                ScreenRect {
                    x: 100,
                    y: 200,
                    width: 300,
                    height: 400,
                },
                1272,
                1696,
            )
            .unwrap(),
            ScreenRect {
                x: 100,
                y: 272,
                width: 300,
                height: 400,
            }
        );
        assert!(
            remote_frame_region(
                screen,
                ScreenRect {
                    x: 0,
                    y: 1552,
                    width: 1,
                    height: 1,
                },
                1272,
                1696,
            )
            .is_err()
        );
    }

    #[test]
    fn local_only_or_mismatched_screens_have_no_remote_update() {
        let local_only = ScreenLayout::new(100, 40).unwrap();
        assert!(remote_update_region(local_only, 100, 40).is_err());

        let screen = ScreenLayout::new(1272, 1696).unwrap();
        assert!(remote_update_region(screen, 1271, 1696).is_err());
        assert!(remote_update_region(screen, 1272, 1695).is_err());
    }

    #[test]
    fn visible_region_accepts_last_pixel_but_rejects_invalid_bounds() {
        assert_eq!(
            checked_visible_region(1271, 1695, 1, 1, 1272, 1696).unwrap(),
            UpdateRegion {
                top: 1695,
                left: 1271,
                width: 1,
                height: 1,
            }
        );
        for (left, top, width, height, visible_width, visible_height) in [
            (0, 0, 0, 1, 1272, 1696),
            (0, 0, 1, 0, 1272, 1696),
            (0, 0, 1, 1, 0, 1696),
            (0, 0, 1, 1, 1272, 0),
            (1272, 0, 1, 1, 1272, 1696),
            (0, 1696, 1, 1, 1272, 1696),
            (u32::MAX, 0, 2, 1, u32::MAX, 1696),
            (0, u32::MAX, 1, 2, 1272, u32::MAX),
        ] {
            assert!(
                checked_visible_region(left, top, width, height, visible_width, visible_height)
                    .is_err(),
                "accepted {left},{top} {width}x{height} in {visible_width}x{visible_height}"
            );
        }
    }
}
