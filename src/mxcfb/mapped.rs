//! Owned writable framebuffer mapping for the MXCFB display backend.

use std::fs::File;
use std::io;
use std::os::fd::AsRawFd;
use std::ptr::NonNull;

use anyhow::{Context, Result, bail, ensure};

use super::layout::{FramebufferGeometry, visible_mapping_len};
use super::pixels::{FramebufferSpec, PreparedRemote};
use super::region::checked_visible_region;
use super::system_pixels::SystemUiPixels;
use crate::ui::screen::{SYSTEM_UI_HEIGHT, ScreenLayout, ScreenRect};

pub(super) struct WritableFramebuffer {
    address: NonNull<u8>,
    len: usize,
    geometry: FramebufferGeometry,
}

impl WritableFramebuffer {
    /// # Safety
    /// `geometry` must be current metadata for `file`, and its backing memory
    /// must remain valid for the mapped span until this owner is dropped.
    pub(super) unsafe fn map_visible(file: &File, geometry: FramebufferGeometry) -> Result<Self> {
        let len = visible_mapping_len(geometry).context("writable framebuffer geometry")?;
        ensure!(len <= isize::MAX as usize, "framebuffer mapping too large");

        // SAFETY: `file` remains open during this call. The caller guarantees
        // geometry describes its stable backing memory. MAP_SHARED makes
        // later writes visible to the framebuffer driver, but mmap itself
        // does not change pixels.
        let address = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                len,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                file.as_raw_fd(),
                0,
            )
        };
        if address == libc::MAP_FAILED {
            return Err(io::Error::last_os_error()).context("mmap writable framebuffer");
        }
        let Some(address) = NonNull::new(address.cast::<u8>()) else {
            // SAFETY: even a null address would be a successful mapping here;
            // it cannot form Rust references, so release it before failing.
            let result = unsafe { libc::munmap(address, len) };
            if result != 0 {
                return Err(io::Error::last_os_error()).context("munmap null framebuffer mapping");
            }
            bail!("mmap returned a null framebuffer address");
        };
        Ok(Self {
            address,
            len,
            geometry,
        })
    }

    /// Copy the entire validated mapped span before any direct framebuffer
    /// writes. Volatile loads preserve the device-memory access semantics.
    pub(super) fn snapshot_visible(&self) -> Result<Vec<u8>> {
        let mut snapshot = Vec::new();
        snapshot
            .try_reserve_exact(self.len)
            .context("allocate framebuffer snapshot")?;
        snapshot.resize(self.len, 0);
        for (offset, byte) in snapshot.iter_mut().enumerate() {
            // SAFETY: `offset` is bounded by the live mapping length. Volatile
            // loads avoid treating driver-owned memory as ordinary RAM.
            *byte = unsafe { std::ptr::read_volatile(self.address.as_ptr().add(offset)) };
        }
        Ok(snapshot)
    }

    /// Restore a snapshot created for this exact mapped span. Length is
    /// checked before the first device-memory store.
    pub(super) fn restore_visible(&mut self, snapshot: &[u8], top: u16) -> Result<usize> {
        ensure!(
            snapshot.len() == self.len,
            "framebuffer snapshot length {} differs from mapping length {}",
            snapshot.len(),
            self.len
        );
        // The native clock can change after the startup snapshot.
        let row = self
            .geometry
            .yoffset
            .checked_add(u32::from(top))
            .context("restore row overflow")?;
        let offset = usize::try_from(row)?
            .checked_mul(usize::try_from(self.geometry.line_length)?)
            .context("restore offset overflow")?;
        let bytes = snapshot.get(offset..).context("restore outside snapshot")?;
        self.write_at(offset, bytes)?;
        Ok(bytes.len())
    }

    /// Write a fully in-bounds byte run. A bad range changes no bytes.
    pub(super) fn write_at(&mut self, offset: usize, bytes: &[u8]) -> Result<()> {
        self.check_range(offset, bytes.len())?;

        for (index, &byte) in bytes.iter().enumerate() {
            // SAFETY: the checked end is within the live mapping, and `&mut
            // self` excludes other Rust writers through this owner. Volatile
            // stores avoid assuming the driver-owned bytes are ordinary RAM.
            unsafe { std::ptr::write_volatile(self.address.as_ptr().add(offset + index), byte) };
        }
        Ok(())
    }

    /// Write only the remote rows of a fully prepared frame. All ranges are
    /// checked before the first store. A successful write is not a panel update.
    #[cfg(test)]
    pub(super) fn write_prepared(&mut self, prepared: &PreparedRemote) -> Result<ScreenRect> {
        self.write_prepared_region(prepared, prepared.region())?;
        Ok(prepared.region())
    }

    pub(super) fn write_prepared_region(
        &mut self,
        prepared: &PreparedRemote,
        region: ScreenRect,
    ) -> Result<()> {
        ensure!(
            self.matches_spec(prepared.spec()),
            "prepared frame and writable mapping geometry differ"
        );
        ensure!(
            prepared.mapped_len() == self.len,
            "prepared frame and writable mapping lengths differ"
        );
        let full = prepared.region();
        let x = usize::from(
            region
                .x
                .checked_sub(full.x)
                .context("region starts before prepared columns")?,
        );
        let y = usize::from(
            region
                .y
                .checked_sub(full.y)
                .context("region starts before prepared rows")?,
        );
        let right = x + usize::from(region.width);
        let height = usize::from(region.height);
        ensure!(
            right <= usize::from(full.width) && y + height <= usize::from(full.height),
            "write region exceeds prepared frame"
        );
        let rows = || prepared.rows().skip(y).take(height);
        for (offset, _) in rows() {
            self.check_range(offset + x, usize::from(region.width))?;
        }
        for (offset, row) in rows() {
            self.write_at(offset + x, &row[x..right])?;
        }
        Ok(())
    }

    /// Fill only an explicitly validated 8-bit rectangle. All row
    /// ranges and the reusable source row are allocated before the first
    /// framebuffer store, so validation and allocation failures change no
    /// bytes.
    pub(super) fn fill_solid_region(
        &mut self,
        region: ScreenRect,
        value: u8,
        spec: FramebufferSpec,
    ) -> Result<ScreenRect> {
        spec.validate_format()?;
        ensure!(
            self.matches_spec(spec),
            "solid region and writable mapping geometry differ"
        );
        checked_visible_region(
            u32::from(region.x),
            u32::from(region.y),
            u32::from(region.width),
            u32::from(region.height),
            spec.visible_width,
            spec.visible_height,
        )?;

        let width = usize::from(region.width);
        let height = usize::from(region.height);
        let first_x = usize::try_from(spec.xoffset)?
            .checked_add(usize::from(region.x))
            .context("solid region horizontal offset overflow")?;
        let first_y = usize::try_from(spec.yoffset)?
            .checked_add(usize::from(region.y))
            .context("solid region vertical offset overflow")?;
        let mut offsets = Vec::new();
        offsets
            .try_reserve_exact(height)
            .context("allocate solid region row offsets")?;
        for row in 0..height {
            let offset = first_y
                .checked_add(row)
                .and_then(|y| y.checked_mul(spec.line_length))
                .and_then(|start| start.checked_add(first_x))
                .context("solid region row offset overflow")?;
            self.check_range(offset, width)?;
            offsets.push(offset);
        }

        let mut pixels = Vec::new();
        pixels
            .try_reserve_exact(width)
            .context("allocate solid region row")?;
        pixels.resize(width, value);
        for offset in offsets {
            self.write_at(offset, &pixels)?;
        }
        Ok(region)
    }

    /// Write only the local system strip. Geometry, payload length, and every
    /// mapped row are checked before the first framebuffer store. This does
    /// not request a physical panel refresh.
    pub(super) fn write_system_ui(
        &mut self,
        pixels: &SystemUiPixels,
        spec: FramebufferSpec,
    ) -> Result<ScreenRect> {
        spec.validate_format()?;
        ensure!(
            self.matches_spec(spec),
            "system UI and writable mapping geometry differ"
        );
        let screen = ScreenLayout::new(
            u16::try_from(spec.visible_width)?,
            u16::try_from(spec.visible_height)?,
        )
        .context("empty system UI screen")?;
        ensure!(
            pixels.region == screen.system_ui_region && pixels.region.height == SYSTEM_UI_HEIGHT,
            "system UI pixels do not cover exactly the local strip"
        );
        let width = usize::from(pixels.region.width);
        let height = usize::from(pixels.region.height);
        ensure!(pixels.stride == width, "system UI pixel stride mismatch");
        ensure!(
            pixels.bytes.len()
                == width
                    .checked_mul(height)
                    .context("system UI byte length overflow")?,
            "system UI pixel length mismatch"
        );

        let first_x = usize::try_from(spec.xoffset)?
            .checked_add(usize::from(pixels.region.x))
            .context("system UI horizontal offset overflow")?;
        let first_y = usize::try_from(spec.yoffset)?
            .checked_add(usize::from(pixels.region.y))
            .context("system UI vertical offset overflow")?;
        let mut offsets = Vec::new();
        offsets
            .try_reserve_exact(height)
            .context("allocate system UI row offsets")?;
        for row in 0..height {
            let offset = first_y
                .checked_add(row)
                .and_then(|y| y.checked_mul(spec.line_length))
                .and_then(|start| start.checked_add(first_x))
                .context("system UI row offset overflow")?;
            self.check_range(offset, width)?;
            offsets.push(offset);
        }
        for (row, offset) in offsets.into_iter().enumerate() {
            self.write_at(offset, &pixels.bytes[row * width..(row + 1) * width])?;
        }
        Ok(pixels.region)
    }

    fn check_range(&self, offset: usize, length: usize) -> Result<()> {
        let end = offset
            .checked_add(length)
            .context("framebuffer write offset overflow")?;
        ensure!(end <= self.len, "framebuffer write exceeds mapping");
        Ok(())
    }

    fn matches_spec(&self, spec: FramebufferSpec) -> bool {
        let geometry = self.geometry;
        spec.visible_width == geometry.xres
            && spec.visible_height == geometry.yres
            && spec.virtual_width == geometry.xres_virtual
            && spec.virtual_height == geometry.yres_virtual
            && spec.xoffset == geometry.xoffset
            && spec.yoffset == geometry.yoffset
            && spec.bits_per_pixel == geometry.bits_per_pixel
            && usize::try_from(geometry.line_length).ok() == Some(spec.line_length)
            && usize::try_from(geometry.smem_len).ok() == Some(spec.memory_len)
    }
}

impl Drop for WritableFramebuffer {
    fn drop(&mut self) {
        // SAFETY: this owner holds the original successful mmap address and
        // length, and no method retains a pointer after the owner is dropped.
        if unsafe { libc::munmap(self.address.as_ptr().cast(), self.len) } != 0 {
            eprintln!(
                "mxcfb: munmap writable framebuffer failed: {}",
                io::Error::last_os_error()
            );
        }
    }
}

#[cfg(test)]
mod tests;
