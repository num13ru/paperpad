//! Native MXCFB display backend.

use std::env;
use std::fs::File;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};

use crate::display::{RemoteFrame, RemoteFrameCache};

use super::controller;
use super::opened::OpenedFramebuffer;
use super::pixels::prepare_remote;
use super::present::{
    present_prepared_remote, present_remote_with_waveform, present_system_ui_with,
};
use super::update_abi::UpdateDataMtk;
use super::update_marker::UpdateMarkerSequence;
use super::update_request::{MxcfbWaveform, next_full_screen_gc16_request, next_remote_request};
use super::waveform_policy::{PreviousPixels, plan_updates};

type SubmitUpdate = fn(&File, &mut UpdateDataMtk, u32, u32) -> Result<()>;
type WaitUpdate = fn(&File, u32) -> Result<()>;
const WHITE: u8 = 0xff;
const STARTUP_REASSERT_DELAY: Duration = Duration::from_millis(750);
const WAVEFORM_ENV: &str = "PAPERPAD_MXCFB_WAVEFORM";

pub(crate) struct MxcfbDisplayBackend {
    opened: OpenedFramebuffer,
    markers: UpdateMarkerSequence,
    remote_frame_cache: RemoteFrameCache<Vec<u8>>,
    submit_update: SubmitUpdate,
    wait_update: WaitUpdate,
    remote_waveform: MxcfbWaveform,
    remote_pixels_known: bool,
    last_remote_update: Option<(MxcfbWaveform, u32)>,
    initial_screen: Option<Vec<u8>>,
    screen_modified: bool,
    startup_refresh_at: Option<Instant>,
    last_connected: Option<bool>,
}

impl MxcfbDisplayBackend {
    pub(crate) fn open() -> Result<Self> {
        let remote_waveform = waveform_from_env()?;
        let opened = OpenedFramebuffer::open().context("initialize MXCFB display backend")?;
        Self::from_opened(
            opened,
            controller::submit_update,
            controller::wait_for_update_complete,
            remote_waveform,
        )
    }

    pub(crate) fn start(&mut self) -> Result<()> {
        self.clear_remote_viewport()
            .context("clear MXCFB remote viewport during startup")?;
        self.startup_refresh_at = Some(Instant::now() + STARTUP_REASSERT_DELAY);
        Ok(())
    }

    fn from_opened(
        opened: OpenedFramebuffer,
        submit_update: SubmitUpdate,
        wait_update: WaitUpdate,
        remote_waveform: MxcfbWaveform,
    ) -> Result<Self> {
        let spec = opened.info.spec;
        let initial_screen = opened
            .mapping
            .snapshot_visible()
            .context("snapshot framebuffer before MXCFB PaperPad")?;
        eprintln!(
            "display backend=mxcfb width={} height={} bpp={} line_length={} visual={} \
             xoffset={} yoffset={} snapshot_bytes={} remote_waveform={}",
            spec.visible_width,
            spec.visible_height,
            spec.bits_per_pixel,
            spec.line_length,
            spec.visual,
            spec.xoffset,
            spec.yoffset,
            initial_screen.len(),
            remote_waveform.name()
        );
        Ok(Self {
            opened,
            markers: UpdateMarkerSequence::for_process(),
            remote_frame_cache: RemoteFrameCache::default(),
            submit_update,
            wait_update,
            remote_waveform,
            initial_screen: Some(initial_screen),
            remote_pixels_known: false,
            last_remote_update: None,
            screen_modified: false,
            startup_refresh_at: None,
            last_connected: None,
        })
    }

    fn restore_initial_screen(&mut self) -> Result<()> {
        if !self.screen_modified {
            return Ok(());
        }
        if let Err(error) = self.wait_on_waveform_change(MxcfbWaveform::Gc16) {
            eprintln!("mxcfb cleanup could not wait for previous remote update: {error:#}");
        }
        let snapshot = self
            .initial_screen
            .as_deref()
            .context("MXCFB PaperPad initial framebuffer snapshot is missing")?;
        self.opened
            .mapping
            .restore_visible(snapshot)
            .context("restore pre-PaperPad framebuffer bytes")?;

        let spec = self.opened.info.spec;
        let mut request = next_full_screen_gc16_request(
            spec.visible_width,
            spec.visible_height,
            &mut self.markers,
        )
        .context("prepare full-screen MXCFB PaperPad restoration refresh")?;
        let marker = request.update_marker;
        (self.submit_update)(
            &self.opened.file,
            &mut request,
            spec.visible_width,
            spec.visible_height,
        )
        .context("submit full-screen MXCFB PaperPad restoration refresh")?;
        let wait_started = Instant::now();
        (self.wait_update)(&self.opened.file, marker)
            .context("wait for full-screen MXCFB PaperPad restoration refresh")?;
        eprintln!(
            "mxcfb cleanup restored_snapshot_bytes={} marker={} wait_us={} \
             ioctl_completion_proven=false visual_completion_verified=false",
            snapshot.len(),
            marker,
            wait_started.elapsed().as_micros()
        );
        self.screen_modified = false;
        self.initial_screen = None;
        self.last_remote_update = None;
        Ok(())
    }

    fn clear_remote_viewport(&mut self) -> Result<()> {
        let info = &self.opened.info;
        let mut request = next_remote_request(
            info.screen,
            info.spec.visible_width,
            info.spec.visible_height,
            &mut self.markers,
            MxcfbWaveform::Gc16,
        )
        .context("prepare full MXCFB startup clear update")?;
        self.screen_modified = true;
        self.opened
            .mapping
            .fill_solid_region(info.screen.remote_viewport, WHITE, info.spec)
            .context("fill MXCFB remote viewport white during startup")?;
        let marker = request.update_marker;
        (self.submit_update)(
            &self.opened.file,
            &mut request,
            info.spec.visible_width,
            info.spec.visible_height,
        )
        .context("submit full MXCFB startup clear update")?;
        self.remote_pixels_known = true;
        self.last_remote_update = Some((MxcfbWaveform::Gc16, marker));
        eprintln!(
            "mxcfb startup remote viewport cleared value=0xff marker={} region=({},{} {}x{})",
            marker,
            info.screen.remote_viewport.x,
            info.screen.remote_viewport.y,
            info.screen.remote_viewport.width,
            info.screen.remote_viewport.height
        );
        Ok(())
    }

    fn present_cached_remote(&mut self, reason: &str) -> Result<bool> {
        // Startup reassertion recovers from a possible write by the Kindle UI.
        // The prior panel pixels are unknown, so use GC16.
        let waveform = MxcfbWaveform::Gc16;
        if self.remote_frame_cache.current().is_none() {
            return Ok(false);
        }
        self.wait_on_waveform_change(waveform)?;
        let Some(cached) = self.remote_frame_cache.current() else {
            return Ok(false);
        };
        let (width, height) = cached.dimensions();
        let frame = RemoteFrame::new(
            cached.frame_id(),
            width,
            height,
            cached.pixel_format(),
            cached.stride(),
            cached.payload(),
            0,
        )
        .context("reconstruct cached MXCFB remote frame")?;

        self.screen_modified = true;
        let submitted = present_remote_with_waveform(
            &mut self.opened,
            &mut self.markers,
            frame,
            waveform,
            self.submit_update,
        )?;
        self.remote_pixels_known = true;
        self.last_remote_update = Some((waveform, submitted.marker));
        eprintln!(
            "mxcfb cached frame submitted id={} format={:?} marker={} region=({},{} {}x{}) reason={reason}",
            frame.frame_id(),
            frame.pixel_format(),
            submitted.marker,
            submitted.region.x,
            submitted.region.y,
            submitted.region.width,
            submitted.region.height
        );
        Ok(true)
    }

    fn wait_on_waveform_change(&self, waveform: MxcfbWaveform) -> Result<()> {
        if let Some((previous, marker)) = self.last_remote_update
            && previous != waveform
        {
            let started = Instant::now();
            (self.wait_update)(&self.opened.file, marker)
                .context("wait for previous MXCFB waveform")?;
            eprintln!(
                "mxcfb waveform transition from={} to={} marker={marker} wait_us={}",
                previous.name(),
                waveform.name(),
                started.elapsed().as_micros()
            );
        }
        Ok(())
    }
}

impl MxcfbDisplayBackend {
    pub(crate) fn dimensions(&self) -> (u16, u16) {
        self.opened.info.screen.physical_size()
    }

    pub(crate) fn pixel_formats(&self) -> paper_protocol::V2PixelFormats {
        paper_protocol::V2PixelFormats::MONO1.with(paper_protocol::PixelFormat::Gray8)
    }

    pub(crate) fn display_remote_frame(&mut self, frame: RemoteFrame<'_>) {
        let viewport = self.opened.info.screen.remote_viewport;
        if (frame.width(), frame.height()) != (viewport.width, viewport.height) {
            eprintln!(
                "mxcfb frame rejected id={} width={} height={} expected={}x{}",
                frame.frame_id(),
                frame.width(),
                frame.height(),
                viewport.width,
                viewport.height
            );
            return;
        }

        let previous = if !self.remote_pixels_known {
            PreviousPixels::Unknown
        } else if let Some(cached) = self.remote_frame_cache.current() {
            let (width, height) = cached.dimensions();
            match RemoteFrame::new(
                cached.frame_id(),
                width,
                height,
                cached.pixel_format(),
                cached.stride(),
                cached.payload(),
                0,
            ) {
                Ok(cached) if (width, height) == (frame.width(), frame.height()) => {
                    PreviousPixels::Frame(cached)
                }
                _ => PreviousPixels::Unknown,
            }
        } else {
            PreviousPixels::White
        };
        let updates = plan_updates(previous, frame, self.remote_waveform);

        // Reserve the cache payload before presentation. After a successful
        // kernel submission, cache replacement itself cannot fail to allocate.
        let mut cached_pixels = Vec::new();
        if let Err(error) = cached_pixels.try_reserve_exact(frame.pixels().len()) {
            eprintln!(
                "mxcfb frame cache allocation failed id={}: {error}",
                frame.frame_id()
            );
            return;
        }
        cached_pixels.extend_from_slice(frame.pixels());

        if updates.is_empty() {
            eprintln!(
                "mxcfb frame unchanged id={} format={:?} cache=updated receive_decode_us={}",
                frame.frame_id(),
                frame.pixel_format(),
                frame.receive_decode_us()
            );
        } else if !self.present_changes(frame, updates) {
            return;
        }
        self.remote_frame_cache.replace(frame, cached_pixels);
        self.remote_pixels_known = true;
    }

    fn present_changes(
        &mut self,
        frame: RemoteFrame<'_>,
        updates: Vec<super::waveform_policy::RemoteUpdate>,
    ) -> bool {
        let info = &self.opened.info;
        let prepared = match prepare_remote(frame, info.screen, info.spec, info.mapping_len) {
            Ok(prepared) => prepared,
            Err(error) => {
                eprintln!(
                    "mxcfb frame preparation failed id={}: {error:#}",
                    frame.frame_id()
                );
                return false;
            }
        };
        self.screen_modified = true;
        for update in updates {
            let started = Instant::now();
            let result = self
                .wait_on_waveform_change(update.waveform)
                .and_then(|()| {
                    present_prepared_remote(
                        &mut self.opened,
                        &mut self.markers,
                        &prepared,
                        update.region,
                        update.waveform,
                        self.submit_update,
                    )
                });
            let submitted = match result {
                Ok(submitted) => submitted,
                Err(error) => {
                    // A partial presentation or a rejected request leaves the panel
                    // unsuitable for a diff against the last accepted frame.
                    self.remote_pixels_known = false;
                    eprintln!(
                        "mxcfb frame failed id={} format={:?}: {error:#}",
                        frame.frame_id(),
                        frame.pixel_format()
                    );
                    return false;
                }
            };
            self.last_remote_update = Some((update.waveform, submitted.marker));
            eprintln!(
                "mxcfb frame submitted id={} format={:?} stride={} bytes={} marker={} \
                     region=({},{} {}x{}) waveform={} receive_decode_us={} present_us={}",
                frame.frame_id(),
                frame.pixel_format(),
                frame.stride(),
                frame.pixels().len(),
                submitted.marker,
                submitted.region.x,
                submitted.region.y,
                submitted.region.width,
                submitted.region.height,
                update.waveform.name(),
                frame.receive_decode_us(),
                started.elapsed().as_micros()
            );
        }
        true
    }

    pub(crate) fn draw_system_ui(&mut self, connected: bool) -> Result<()> {
        self.screen_modified = true;
        let submitted = present_system_ui_with(
            &mut self.opened,
            &mut self.markers,
            connected,
            self.submit_update,
        )?;
        self.last_connected = Some(connected);
        eprintln!(
            "mxcfb local system UI submitted connected={connected} marker={} region=({},{} {}x{})",
            submitted.marker,
            submitted.region.x,
            submitted.region.y,
            submitted.region.width,
            submitted.region.height
        );
        Ok(())
    }

    pub(crate) fn next_maintenance_deadline(&self) -> Option<Instant> {
        self.startup_refresh_at
    }

    pub(crate) fn maintain(&mut self) -> Result<()> {
        let Some(refresh_at) = self.startup_refresh_at else {
            return Ok(());
        };
        if Instant::now() < refresh_at {
            return Ok(());
        }

        // Consume the deadline before touching the framebuffer. A failed
        // reassertion exits the event loop and restores the startup snapshot;
        // it must not be retried implicitly from Drop.
        self.startup_refresh_at = None;
        let content = if self.present_cached_remote("startup_reassert")? {
            "cached_frame"
        } else {
            self.clear_remote_viewport()
                .context("reassert white MXCFB startup viewport")?;
            "white"
        };
        if let Some(connected) = self.last_connected {
            self.draw_system_ui(connected)
                .context("reassert MXCFB startup system UI")?;
        }
        eprintln!(
            "mxcfb startup reasserted content={content} system_ui={}",
            self.last_connected.is_some()
        );
        Ok(())
    }

    /// Restore the launch screen on ordinary exit. During a Kindle power
    /// transition, dropping the backend leaves the display to the firmware.
    pub(crate) fn shutdown(&mut self) -> Result<()> {
        self.restore_initial_screen()
    }
}

fn waveform_from_env() -> Result<MxcfbWaveform> {
    match env::var(WAVEFORM_ENV) {
        Ok(value) => parse_waveform(Some(&value)),
        Err(env::VarError::NotPresent) => parse_waveform(None),
        Err(env::VarError::NotUnicode(_)) => bail!("{WAVEFORM_ENV} is not valid Unicode"),
    }
}

fn parse_waveform(value: Option<&str>) -> Result<MxcfbWaveform> {
    match value {
        None => Ok(MxcfbWaveform::Du),
        Some(name) => MxcfbWaveform::from_name(name).with_context(|| {
            format!("invalid {WAVEFORM_ENV}={name:?}; expected gc16, du, a2, or du4")
        }),
    }
}

#[cfg(test)]
mod tests;
