//! Live Now Playing controls, hit testing, and dynamic rendering.

use std::time::Instant;

use image::DynamicImage;
use paper_protocol::Gray8Frame;

use crate::gray_renderer::GrayCanvas;
use crate::now_playing_provider::{Playback, PlaybackCommand, RepeatMode};
use crate::text_renderer::{HorizontalAlignment, TextRole};

use super::{
    BLACK, ControlRect, HeaderLayout, NowPlayingRenderer, NowPlayingSnapshot, format_time,
};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum LiveControl {
    Cover,
    Previous,
    PlayPause,
    Next,
    Seek,
    Shuffle,
    Repeat,
}

impl LiveControl {
    pub fn enabled(self, playback: &Playback) -> bool {
        playback
            .controllable_track()
            .is_some_and(|track| match self {
                Self::Seek => track.duration().is_some(),
                Self::Shuffle => track.shuffle.is_some(),
                Self::Repeat => track.repeat.is_some(),
                Self::Cover | Self::Previous | Self::PlayPause | Self::Next => true,
            })
    }
}

pub struct LiveLayout {
    cover: ControlRect,
    controls: Option<LiveControls>,
}

struct LiveControls {
    progress: ControlRect,
    time_y: u16,
    text_role: TextRole,
    buttons: [(LiveControl, ControlRect); 3],
    mode_buttons: Option<[(LiveControl, ControlRect); 2]>,
}

impl LiveControls {
    fn buttons(&self) -> impl Iterator<Item = (LiveControl, ControlRect)> {
        self.buttons
            .into_iter()
            .chain(self.mode_buttons.into_iter().flatten())
    }
}

const BUTTON_GAP: u16 = 8;

fn button_row<const N: usize>(
    controls: [LiveControl; N],
    x: u16,
    y: u16,
    width: u16,
    height: u16,
) -> [(LiveControl, ControlRect); N] {
    let button_width = (width - BUTTON_GAP * (N as u16 - 1)) / N as u16;
    std::array::from_fn(|index| {
        (
            controls[index],
            ControlRect {
                x: x + index as u16 * (button_width + BUTTON_GAP),
                y,
                width: button_width,
                height,
            },
        )
    })
}

impl LiveLayout {
    pub fn new(viewport: (u16, u16)) -> Self {
        Self::arrange(viewport).0
    }

    fn arrange((width, height): (u16, u16)) -> (Self, HeaderLayout) {
        const GAP: u16 = 8;
        let short_side = width.min(height);
        let progress_height = (short_side / 18).clamp(28, 66);
        let button_height = (short_side / 10).clamp(44, 96);
        let text_role = if short_side >= 480 {
            TextRole::ButtonLabel
        } else {
            TextRole::Status
        };
        let mut header = HeaderLayout::new(width, height, height);
        let text_height = header.metadata_height()
            + TextRole::NowPlayingState.style().line_height
            + header.line_gap;
        let time_height = text_role.style().line_height;
        let timeline_height = progress_height + time_height;
        let bottom_gap = (short_side / 40).clamp(4, 24);
        let artwork_gap = header.margin * 4;
        let reserved = header.margin
            + artwork_gap
            + text_height
            + timeline_height
            + button_height
            + GAP * 2
            + bottom_gap;
        let modes_height = button_height + BUTTON_GAP;
        let show_modes = header.inner_width >= 260 && height > reserved + modes_height;
        let reserved = reserved + if show_modes { modes_height } else { 0 };
        let artwork_max = height.saturating_sub(reserved);
        let controls = (artwork_max > 0 && header.inner_width >= 88).then(|| {
            header.artwork_side = header.artwork_side.min(artwork_max);
            header.artwork_y += artwork_max - header.artwork_side;
            header.artwork_gap = artwork_gap;
            let timeline_y = header.text_start() + text_height + GAP;
            let progress = ControlRect {
                x: header.margin,
                y: timeline_y,
                width: header.inner_width,
                height: progress_height,
            };
            let buttons_y = timeline_y + timeline_height + GAP;
            let buttons = button_row(
                [
                    LiveControl::Previous,
                    LiveControl::PlayPause,
                    LiveControl::Next,
                ],
                header.margin,
                buttons_y,
                header.inner_width,
                button_height,
            );
            let mode_buttons = show_modes.then(|| {
                button_row(
                    [LiveControl::Shuffle, LiveControl::Repeat],
                    header.margin,
                    buttons_y + modes_height,
                    header.inner_width,
                    button_height,
                )
            });
            LiveControls {
                progress,
                time_y: timeline_y + progress_height,
                text_role,
                buttons,
                mode_buttons,
            }
        });
        let cover = header.artwork_bounds(width);
        (Self { cover, controls }, header)
    }

    pub fn control_at(&self, x: u16, y: u16) -> Option<LiveControl> {
        if self.cover.contains(x, y) {
            return Some(LiveControl::Cover);
        }
        let controls = self.controls.as_ref()?;
        if controls.progress.contains(x, y) {
            return Some(LiveControl::Seek);
        }
        controls
            .buttons()
            .find_map(|(control, rect)| rect.contains(x, y).then_some(control))
    }

    pub fn command(
        &self,
        control: LiveControl,
        x: u16,
        playback: &Playback,
    ) -> Option<PlaybackCommand> {
        if !control.enabled(playback) {
            return None;
        }
        Some(match control {
            LiveControl::Cover => PlaybackCommand::RevealTrack,
            LiveControl::Previous => PlaybackCommand::Previous,
            LiveControl::PlayPause => PlaybackCommand::PlayPause,
            LiveControl::Next => PlaybackCommand::Next,
            LiveControl::Shuffle => PlaybackCommand::ToggleShuffle,
            LiveControl::Repeat => PlaybackCommand::CycleRepeat,
            LiveControl::Seek => {
                let duration = playback.track()?.duration()?;
                let progress = self.controls.as_ref()?.progress;
                let offset = x.saturating_sub(progress.x).min(progress.width - 1);
                let ratio = f64::from(offset) / f64::from(progress.width - 1);
                PlaybackCommand::Seek(duration * ratio)
            }
        })
    }
}

#[derive(PartialEq, Eq)]
struct LiveHeader {
    viewport: (u16, u16),
    title: String,
    artist: Option<String>,
    album: Option<String>,
    artwork_revision: u64,
}

pub struct LiveNowPlayingRenderer {
    renderer: NowPlayingRenderer,
    header: Option<(LiveHeader, GrayCanvas)>,
}

impl LiveNowPlayingRenderer {
    pub fn new() -> Result<Self, String> {
        Ok(Self {
            renderer: NowPlayingRenderer::new()?,
            header: None,
        })
    }

    pub fn render(
        &mut self,
        viewport: (u16, u16),
        playback: &Playback,
        artwork: Option<&DynamicImage>,
        artwork_revision: u64,
        pressed: Option<LiveControl>,
        now: Instant,
    ) -> Result<Gray8Frame, String> {
        let (layout, header_layout) = LiveLayout::arrange(viewport);
        let track = playback.track();
        let header = LiveHeader {
            viewport,
            title: track.map_or_else(|| "Now Playing".into(), |track| track.title.clone()),
            artist: track.and_then(|track| track.artist.clone()),
            album: track.and_then(|track| track.album.clone()),
            artwork_revision,
        };
        if self
            .header
            .as_ref()
            .is_none_or(|(cached, _)| *cached != header)
        {
            let snapshot = NowPlayingSnapshot {
                title: header.title.clone(),
                artist: header.artist.clone(),
                album: header.album.clone(),
                is_playing: None,
                elapsed_time: None,
                duration: None,
                bundle_id: None,
                bundle_name: None,
                artwork: None,
            };
            let canvas =
                self.renderer
                    .render_canvas(&snapshot, artwork, None, viewport, &header_layout)?;
            self.header = Some((header, canvas));
        }
        let mut canvas = self
            .header
            .as_ref()
            .expect("static Now Playing canvas")
            .1
            .clone();
        self.renderer.draw_line(
            &mut canvas,
            playback.label(),
            super::Line {
                x: header_layout.margin,
                y: header_layout
                    .text_start()
                    .saturating_add(header_layout.metadata_height()),
                width: header_layout.inner_width,
                role: TextRole::NowPlayingState,
                alignment: HorizontalAlignment::Left,
                luminance: BLACK,
            },
        )?;
        if let Some(controls) = layout.controls {
            self.draw_live_controls(&mut canvas, controls, playback, pressed, now)?;
        }
        canvas.into_frame()
    }

    fn draw_live_controls(
        &mut self,
        canvas: &mut GrayCanvas,
        controls: LiveControls,
        playback: &Playback,
        pressed: Option<LiveControl>,
        now: Instant,
    ) -> Result<(), String> {
        let ControlRect {
            x,
            y,
            width: bar_width,
            height: hit_height,
        } = controls.progress;
        let bar_height = if pressed == Some(LiveControl::Seek) {
            20
        } else {
            12
        };
        let bar_y = y + (hit_height - bar_height) / 2;
        let position = playback.position(now);
        let duration = playback.track().and_then(|track| track.duration());
        canvas.outline_rect(x, bar_y, bar_width, bar_height, BLACK);
        if LiveControl::Seek.enabled(playback) {
            canvas.outline_rect(x + 1, bar_y + 1, bar_width - 2, bar_height - 2, BLACK);
        }
        if let Some((position, duration)) = position.zip(duration) {
            let filled = (f64::from(bar_width - 4) * (position / duration)).round() as u16;
            canvas.fill_rect(x + 2, bar_y + 2, filled, bar_height - 4, BLACK);
        }
        let elapsed =
            position.map_or_else(|| "--:--".into(), |position| format_time(position.floor()));
        let remaining = duration.zip(position).map_or_else(
            || "- --:--".into(),
            |(duration, position)| format!("-{}", format_time(duration.ceil() - position.floor())),
        );
        for (start, alignment, label) in [
            (x, HorizontalAlignment::Left, elapsed),
            (x + bar_width / 2, HorizontalAlignment::Right, remaining),
        ] {
            self.renderer.draw_line(
                canvas,
                &label,
                super::Line {
                    x: start,
                    y: controls.time_y,
                    width: bar_width / 2,
                    role: controls.text_role,
                    alignment,
                    luminance: BLACK,
                },
            )?;
        }
        self.draw_buttons(canvas, controls, playback, pressed)
    }

    fn draw_buttons(
        &mut self,
        canvas: &mut GrayCanvas,
        controls: LiveControls,
        playback: &Playback,
        pressed: Option<LiveControl>,
    ) -> Result<(), String> {
        for (control, rect) in controls.buttons() {
            let armed = pressed == Some(control);
            canvas.outline_rect(rect.x, rect.y, rect.width, rect.height, BLACK);
            if control.enabled(playback) {
                canvas.outline_rect(
                    rect.x + 1,
                    rect.y + 1,
                    rect.width - 2,
                    rect.height - 2,
                    BLACK,
                );
            }
            if armed {
                canvas.fill_rect(rect.x, rect.y, rect.width, rect.height, BLACK);
            }
            self.renderer.draw_line(
                canvas,
                button_label(control, playback),
                super::Line {
                    x: rect.x + 1,
                    y: rect.y + (rect.height - controls.text_role.style().line_height) / 2,
                    width: rect.width - 2,
                    role: controls.text_role,
                    alignment: HorizontalAlignment::Center,
                    luminance: if armed { u8::MAX } else { BLACK },
                },
            )?;
        }
        Ok(())
    }
}

fn button_label(control: LiveControl, playback: &Playback) -> &'static str {
    let track = playback.track();
    match control {
        LiveControl::Previous => "PREV",
        LiveControl::PlayPause if matches!(playback, Playback::Playing(_)) => "PAUSE",
        LiveControl::PlayPause => "PLAY",
        LiveControl::Next => "NEXT",
        LiveControl::Shuffle => match track.and_then(|track| track.shuffle) {
            Some(true) => "SHUFFLE ON",
            Some(false) => "SHUFFLE OFF",
            None => "SHUFFLE --",
        },
        LiveControl::Repeat => repeat_label(track.and_then(|track| track.repeat)),
        LiveControl::Cover | LiveControl::Seek => unreachable!("not a button"),
    }
}

fn repeat_label(mode: Option<RepeatMode>) -> &'static str {
    match mode {
        Some(RepeatMode::Off) => "REPEAT OFF",
        Some(RepeatMode::All) => "REPEAT ALL",
        Some(RepeatMode::One) => "REPEAT ONE",
        None => "REPEAT --",
    }
}

#[cfg(test)]
mod tests;
