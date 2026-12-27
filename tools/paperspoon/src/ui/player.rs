//! Resolve player content and touch regions in viewport coordinates.
use super::Rect;
use crate::deck::{Control, MediaTap, Panel};
use crate::now_playing_provider::RepeatMode;
use crate::text_renderer::TextRole;

#[cfg(test)]
mod tests;

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PlayerLayout<'a> {
    pub panel: &'a Panel,
    pub cover: Rect,
    pub cover_hit: Rect,
    pub lines: Vec<(Rect, TextRole, &'a str)>,
    pub buttons: Vec<(Rect, Control, &'static str)>,
    pub seek: Option<Rect>,
    pub times: Option<Rect>,
    pub pressed: Option<Control>,
}

impl Panel {
    /// Scale the original grayscale artwork to the reserved square and dither
    /// in cover coordinates. Call from the projection worker, outside rendering.
    pub fn prepare_cover(source: &image::DynamicImage, side: u16) -> image::GrayImage {
        const BAYER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];
        let side = u32::from(side);
        let mut gray = source
            .resize(side, side, image::imageops::FilterType::Triangle)
            .into_luma8();
        for (x, y, p) in gray.enumerate_pixels_mut() {
            let threshold = BAYER[y as usize % 4][x as usize % 4] * 16 + 7;
            p.0[0] = if p.0[0] > threshold { 255 } else { 0 };
        }
        gray
    }

    pub fn accepts(&self, tap: &MediaTap) -> bool {
        use Control::*;
        if tap.control == OpenMusic {
            return true;
        }
        self.track.is_some()
            && self.track == tap.track
            && match tap.control {
                Seek(_) => self.progress.is_some(),
                PlayPause(value) => self.playing == value,
                Shuffle(value) => self.shuffle == Some(value),
                Repeat(value) => self.repeat == Some(value),
                _ => true,
            }
    }
}

impl<'a> PlayerLayout<'a> {
    pub(super) fn with_feedback(mut self, pressed: Option<&MediaTap>) -> Self {
        self.pressed = pressed.map(|tap| tap.control);
        self
    }
    pub fn new(bounds: Rect, panel: &'a Panel) -> Self {
        use Control::*;
        use TextRole::{NowPlayingMetadata as Meta, NowPlayingTitle as Title};
        let gap = 16;
        let cover_gap = 2 * gap;
        let line = Meta.style().line_height;
        let title = Title.style().line_height;
        let touch = 2 * line + gap;
        let min_label = 6 * line;
        let min_cover = 2 * touch;
        let mut layout = Self {
            panel,
            cover: bounds,
            cover_hit: bounds,
            lines: vec![],
            buttons: vec![],
            seek: None,
            times: None,
            pressed: None,
        };
        let w = bounds.width.saturating_sub(2 * gap);
        let h = bounds.height.saturating_sub(2 * gap);
        let horizontal = w >= min_cover + cover_gap + min_label && h >= min_cover && w >= h;
        let stacked =
            !horizontal && w >= min_label && h >= min_cover + cover_gap + title + line && h > w;
        if !horizontal && !stacked {
            let short = bounds.width.min(bounds.height);
            let side = short - 2 * gap.min(short / 8);
            layout.cover = Rect {
                x: bounds.x + (bounds.width - side) / 2,
                y: bounds.y + (bounds.height - side) / 2,
                width: side,
                height: side,
            };
            return layout;
        }
        let x = bounds.x + gap;
        let y = bounds.y + gap;
        let bottom = y + h;
        let row = touch + gap;
        let timeline = touch + line;
        let transport_width = 3 * (4 * line) + 2 * gap;
        let header = if stacked {
            min_cover + title + 2 * line + cover_gap
        } else {
            min_cover
        };
        let full =
            w >= transport_width && h >= header + timeline + row && (stacked || w >= 4 * min_label);
        let modes = full && h >= header + timeline + 2 * row + min_cover;
        let compact = horizontal && !full && h >= touch + title + line + gap;
        let timed = full
            || (compact && h >= row + title + line + timeline && w >= min_cover + 2 * min_label);
        let mut end = bottom;
        let mut buttons = |items: &[(Control, &'static str)]| {
            let count = items.len() as u16;
            let width = (w - (count - 1) * gap) / count;
            for (i, &(control, label)) in items.iter().enumerate() {
                layout.buttons.push((
                    Rect {
                        x: x + i as u16 * (width + gap),
                        y: end - touch,
                        width,
                        height: touch,
                    },
                    control,
                    label,
                ));
            }
            end -= row;
        };
        let play = (
            PlayPause(panel.playing),
            if panel.playing { "Pause" } else { "Play" },
        );
        if modes {
            buttons(&[
                (
                    Shuffle(panel.shuffle.unwrap_or(false)),
                    match panel.shuffle {
                        Some(true) => "Shuffle On",
                        Some(false) => "Shuffle Off",
                        None => "Shuffle —",
                    },
                ),
                (
                    Repeat(panel.repeat.unwrap_or(RepeatMode::Off)),
                    match panel.repeat {
                        Some(RepeatMode::Off) => "Repeat Off",
                        Some(RepeatMode::All) => "Repeat All",
                        Some(RepeatMode::One) => "Repeat One",
                        None => "Repeat —",
                    },
                ),
            ]);
        }
        if full {
            buttons(&[(Previous, "Previous"), play, (Next, "Next")]);
        }
        if timed {
            end -= timeline;
            layout.seek = Some(Rect {
                x,
                y: end,
                width: w,
                height: touch,
            });
            layout.times = Some(Rect {
                x,
                y: end + touch,
                width: w,
                height: line,
            });
        }
        let album =
            full || (horizontal && end - y >= title + 2 * line + row + gap && w >= 3 * min_label);
        let metadata = title + line + if album { line } else { 0 };
        let side = if stacked {
            w.min(end - y - metadata - cover_gap)
        } else {
            (end - y).min(w - min_label - cover_gap)
        };
        layout.cover = Rect {
            x: if stacked { x + (w - side) / 2 } else { x },
            y: if stacked {
                y + (end - y - side - cover_gap - metadata) / 2
            } else {
                y + (end - y - side) / 2
            },
            width: side,
            height: side,
        };
        layout.cover_hit = layout.cover;
        let left = if stacked { x } else { x + side + cover_gap };
        let width = w - (left - x);
        if compact {
            layout.buttons.push((
                Rect {
                    x: left,
                    y: end - touch,
                    width,
                    height: touch,
                },
                play.0,
                play.1,
            ));
            end -= row;
        }
        let mut top = if stacked {
            layout.cover.y + side + cover_gap
        } else {
            y + (end - y - metadata) / 2
        };
        let mut add = |role: TextRole, text: &'a str| {
            let height = role.style().line_height;
            layout.lines.push((
                Rect {
                    x: left,
                    y: top,
                    width,
                    height,
                },
                role,
                text,
            ));
            top += height;
        };
        add(
            Title,
            if panel.title.is_empty() {
                "Music unavailable"
            } else {
                &panel.title
            },
        );
        add(Meta, &panel.artist);
        if album {
            add(Meta, &panel.album);
        }
        layout
    }

    pub fn hit(&self, x: u16, y: u16, release: bool) -> Option<MediaTap> {
        if self.cover_hit.width < 2 || self.cover_hit.height < 2 {
            return None;
        }
        let control = if self.cover_hit.contains(x, y) {
            Control::OpenMusic
        } else if let Some(bar) = self.seek.filter(|r| r.width > 1 && r.contains(x, y)) {
            Control::Seek(if release {
                (u32::from(x - bar.x) * 65535 / u32::from(bar.width - 1)) as u16
            } else {
                0
            })
        } else {
            self.buttons
                .iter()
                .find(|(area, _, _)| area.contains(x, y))?
                .1
        };
        let tap = MediaTap {
            control,
            track: self.panel.track.clone(),
        };
        self.panel.accepts(&tap).then_some(tap)
    }
}
