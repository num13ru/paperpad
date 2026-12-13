//! Protocol framebuffer pixels to the probed 8-bit grayscale layout.
//!
//! This module has no device access. It assumes the standard Linux
//! `FB_VISUAL_MONO10` polarity (`0x00` black, `0xff` white). Mono1 is expanded
//! to those endpoints; Gray8 luminance bytes are copied without inversion.

use crate::display::RemoteFrame;
use crate::ui::screen::{ScreenLayout, ScreenRect};
use anyhow::{Context, Result, ensure};
use paper_protocol::PixelFormat;

const FB_TYPE_PACKED_PIXELS: u32 = 0;
const FB_VISUAL_MONO10: u32 = 1;

#[derive(Clone, Copy, Debug)]
pub(super) struct FramebufferSpec {
    pub visible_width: u32,
    pub visible_height: u32,
    pub virtual_width: u32,
    pub virtual_height: u32,
    pub xoffset: u32,
    pub yoffset: u32,
    pub line_length: usize,
    pub memory_len: usize,
    pub kind: u32,
    pub visual: u32,
    pub bits_per_pixel: u32,
    pub grayscale: u32,
    pub nonstd: u32,
}

impl FramebufferSpec {
    pub(super) fn validate_format(self) -> Result<()> {
        ensure!(
            self.kind == FB_TYPE_PACKED_PIXELS
                && self.visual == FB_VISUAL_MONO10
                && self.bits_per_pixel == 8
                && self.grayscale == 1
                && self.nonstd == 0,
            "unsupported framebuffer format: type={} visual={} bpp={} grayscale={} nonstd={}",
            self.kind,
            self.visual,
            self.bits_per_pixel,
            self.grayscale,
            self.nonstd
        );
        Ok(())
    }
}

/// Convert one validated remote frame into a memory buffer representing
/// `/dev/fb0`. All layout and range checks complete before any byte changes.
/// The returned rectangle is in visible-screen coordinates for a later update
/// submission; this function does not submit one.
pub(super) fn blit_remote(
    frame: RemoteFrame<'_>,
    screen: ScreenLayout,
    spec: FramebufferSpec,
    memory: &mut [u8],
) -> Result<ScreenRect> {
    spec.validate_format()?;

    let (screen_width, screen_height) = screen.physical_size();
    ensure!(
        spec.visible_width == u32::from(screen_width)
            && spec.visible_height == u32::from(screen_height),
        "framebuffer visible dimensions {}x{} do not match screen {}x{}",
        spec.visible_width,
        spec.visible_height,
        screen_width,
        screen_height
    );

    let region = screen.remote_viewport;
    ensure!(
        (frame.width(), frame.height()) == (region.width, region.height),
        "remote frame {}x{} does not match viewport {}x{}",
        frame.width(),
        frame.height(),
        region.width,
        region.height
    );
    ensure!(
        u32::from(region.y) + u32::from(region.height) <= u32::from(screen.system_ui_region.y),
        "remote viewport overlaps PaperPad system UI"
    );

    validate_virtual_bounds(spec)?;

    let first_x = usize::try_from(spec.xoffset)?
        .checked_add(usize::from(region.x))
        .context("remote framebuffer column overflow")?;
    let first_y = usize::try_from(spec.yoffset)?
        .checked_add(usize::from(region.y))
        .context("remote framebuffer row overflow")?;
    let width = usize::from(region.width);
    let height = usize::from(region.height);
    ensure!(width > 0 && height > 0, "empty remote viewport");
    let last_row = first_y
        .checked_add(height - 1)
        .context("remote framebuffer row overflow")?;
    let end = last_row
        .checked_mul(spec.line_length)
        .and_then(|offset| offset.checked_add(first_x))
        .and_then(|offset| offset.checked_add(width))
        .context("remote framebuffer byte offset overflow")?;
    ensure!(
        end <= spec.memory_len && end <= memory.len(),
        "remote frame exceeds mapped framebuffer memory"
    );

    let pixels = frame.pixels();
    for row in 0..height {
        let source = &pixels[row * frame.stride()..][..frame.stride()];
        let destination_start = (first_y + row) * spec.line_length + first_x;
        let destination = &mut memory[destination_start..destination_start + width];
        match frame.pixel_format() {
            PixelFormat::Mono1 => {
                for (column, byte) in destination.iter_mut().enumerate() {
                    let black = source[column / 8] & (0x80 >> (column % 8)) != 0;
                    *byte = if black { 0x00 } else { 0xff };
                }
            }
            PixelFormat::Gray8 => destination.copy_from_slice(source),
        }
    }
    Ok(region)
}

fn validate_virtual_bounds(spec: FramebufferSpec) -> Result<()> {
    let visible_right = spec
        .xoffset
        .checked_add(spec.visible_width)
        .context("framebuffer horizontal bounds overflow")?;
    let visible_bottom = spec
        .yoffset
        .checked_add(spec.visible_height)
        .context("framebuffer vertical bounds overflow")?;
    ensure!(
        visible_right <= spec.virtual_width && visible_bottom <= spec.virtual_height,
        "visible framebuffer lies outside virtual dimensions"
    );
    let virtual_width = usize::try_from(spec.virtual_width)?;
    let virtual_height = usize::try_from(spec.virtual_height)?;
    ensure!(
        spec.line_length >= virtual_width,
        "8-bit framebuffer row is shorter than virtual width"
    );
    let virtual_bytes = spec
        .line_length
        .checked_mul(virtual_height)
        .context("framebuffer byte length overflow")?;
    ensure!(
        virtual_bytes <= spec.memory_len,
        "virtual framebuffer exceeds reported memory length"
    );
    Ok(())
}

/// Fully prepared native rows. Only `rows()` exposes byte ranges for the
/// remote viewport; bytes representing PaperPad's local UI stay private.
pub(super) struct PreparedRemote {
    region: ScreenRect,
    spec: FramebufferSpec,
    buffer: Vec<u8>,
    first_offset: usize,
    line_length: usize,
    width: usize,
    height: usize,
}

impl PreparedRemote {
    pub(super) fn region(&self) -> ScreenRect {
        self.region
    }

    pub(super) fn mapped_len(&self) -> usize {
        self.buffer.len()
    }

    pub(super) fn spec(&self) -> FramebufferSpec {
        self.spec
    }

    pub(super) fn rows(&self) -> impl Iterator<Item = (usize, &[u8])> {
        (0..self.height).map(move |row| {
            let offset = self.first_offset + row * self.line_length;
            (offset, &self.buffer[offset..offset + self.width])
        })
    }
}

/// Prepare every remote byte before a later framebuffer write. The temporary
/// buffer spans only the mapped visible page; reservation errors return before
/// any device write.
pub(super) fn prepare_remote(
    frame: RemoteFrame<'_>,
    screen: ScreenLayout,
    spec: FramebufferSpec,
    mapped_len: usize,
) -> Result<PreparedRemote> {
    ensure!(mapped_len > 0, "empty framebuffer mapping");
    let visible_bottom = spec
        .yoffset
        .checked_add(spec.visible_height)
        .context("framebuffer vertical bounds overflow")?;
    let expected_len = usize::try_from(visible_bottom)?
        .checked_mul(spec.line_length)
        .context("framebuffer visible byte length overflow")?;
    ensure!(
        mapped_len == expected_len,
        "framebuffer mapping length {mapped_len} does not match visible span {expected_len}"
    );
    ensure!(
        mapped_len <= spec.memory_len && mapped_len <= isize::MAX as usize,
        "invalid framebuffer mapping length"
    );
    let mut buffer = Vec::new();
    buffer
        .try_reserve_exact(mapped_len)
        .context("allocate native framebuffer staging buffer")?;
    buffer.resize(mapped_len, 0);
    let region = blit_remote(frame, screen, spec, &mut buffer)?;

    let first_x = usize::try_from(spec.xoffset)?
        .checked_add(usize::from(region.x))
        .context("remote framebuffer column overflow")?;
    let first_y = usize::try_from(spec.yoffset)?
        .checked_add(usize::from(region.y))
        .context("remote framebuffer row overflow")?;
    let first_offset = first_y
        .checked_mul(spec.line_length)
        .and_then(|offset| offset.checked_add(first_x))
        .context("remote framebuffer byte offset overflow")?;
    let width = usize::from(region.width);
    let height = usize::from(region.height);
    let last_end = (height - 1)
        .checked_mul(spec.line_length)
        .and_then(|offset| offset.checked_add(first_offset))
        .and_then(|offset| offset.checked_add(width))
        .context("remote framebuffer byte offset overflow")?;
    ensure!(
        last_end <= mapped_len,
        "remote rows exceed framebuffer mapping"
    );

    Ok(PreparedRemote {
        region,
        spec,
        buffer,
        first_offset,
        line_length: spec.line_length,
        width,
        height,
    })
}

#[cfg(test)]
mod tests;
