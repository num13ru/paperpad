use super::{Rect, mono_renderer::MonoCanvas};
use crate::deck::{Audio, Axis, Snapshot, VOLUME};
use paper_protocol::Mono1Pixel;

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Slider {
    pub caption: Rect,
    pub text: String,
    track: Rect,
    axis: Axis,
    level: Option<u8>,
}

impl Slider {
    pub fn new(bounds: Rect, axis: Axis, snapshot: &Snapshot) -> Self {
        let level = snapshot.audio.volume();
        let text = match level {
            None if snapshot.audio == Audio::Unknown => "Volume ?".into(),
            None => "Volume N/A".into(),
            Some(v) if snapshot.busy.contains(VOLUME) => format!("{v}% ..."),
            Some(v) if snapshot.failed.contains(VOLUME) => format!("{v}% !"),
            Some(v) if bounds.width < 190 => format!("{v}%"),
            Some(v) => format!("Volume {v}%"),
        };
        let mut caption = bounds;
        let mut track = Rect {
            width: 0,
            height: 0,
            ..bounds
        };
        if level.is_some() && bounds.width >= 80 && bounds.height >= 110 {
            caption.height = match axis {
                Axis::Horizontal => bounds.height / 2,
                Axis::Vertical => (bounds.height / 4).clamp(40, 90),
            };
            let top = bounds.y + caption.height;
            let height = bounds.height - caption.height;
            track = match axis {
                Axis::Horizontal => Rect {
                    x: bounds.x + 20,
                    y: top + height / 2 - 7,
                    width: bounds.width - 40,
                    height: 14,
                },
                Axis::Vertical => Rect {
                    x: bounds.x + bounds.width / 2 - 7,
                    y: top + 16,
                    width: 14,
                    height: height - 32,
                },
            };
        }
        Self {
            caption,
            text,
            track,
            axis,
            level,
        }
    }

    pub fn hit(&self, x: u16, y: u16, release: bool) -> Option<u8> {
        if self.track.width == 0 || (!release && self.caption.contains(x, y)) {
            return None;
        }
        let t = self.track;
        let (offset, length) = match self.axis {
            Axis::Horizontal => (x.saturating_sub(t.x), t.width - 1),
            Axis::Vertical => ((t.y + t.height - 1).saturating_sub(y), t.height - 1),
        };
        let n = u32::from(length);
        Some(((u32::from(offset.min(length)) * 100 + n / 2) / n) as u8)
    }

    pub fn draw(&self, canvas: &mut MonoCanvas, ink: Mono1Pixel) {
        let t = self.track;
        if t.width == 0 {
            return;
        }
        let level = u32::from(self.level.unwrap_or_default());
        let offset = |span: u16| ((u32::from(span - 1) * level + 50) / 100) as u16;
        canvas.outline_rect(t.x, t.y, t.width, t.height, ink);
        match self.axis {
            Axis::Horizontal => {
                let dx = offset(t.width);
                canvas.fill_rect(t.x, t.y, dx, t.height, ink);
                canvas.fill_rect(t.x + dx - 7, t.y - 12, 15, 38, ink);
            }
            Axis::Vertical => {
                let dy = offset(t.height);
                let y = t.y + t.height - 1 - dy;
                canvas.fill_rect(t.x, y, t.width, dy, ink);
                canvas.fill_rect(t.x - 12, y - 7, 38, 15, ink);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paper_protocol::Mono1Pixel::{Black, White};

    #[test]
    fn fill_and_touch_share_the_same_scale() {
        let bounds = Rect {
            x: 0,
            y: 0,
            width: 240,
            height: 240,
        };
        let mut snapshot = Snapshot::default();
        for axis in [Axis::Horizontal, Axis::Vertical] {
            for level in [None, Some(0), Some(50), Some(100), Some(101)] {
                snapshot.audio = Audio::Known {
                    uid: "out".into(),
                    muted: None,
                    volume: level,
                };
                let slider = Slider::new(bounds, axis, &snapshot);
                let mut canvas = MonoCanvas::new(240, 240).unwrap();
                slider.draw(&mut canvas, Black);
                let frame = canvas.into_frame().unwrap();
                let points = match axis {
                    Axis::Horizontal => [(70, 180), (170, 180)],
                    Axis::Vertical => [(120, 186), (120, 113)],
                };
                for ((x, y), value) in points.into_iter().zip([25, 75]) {
                    let active = level.filter(|v| *v <= 100);
                    assert_eq!(slider.hit(x, y, false), active.map(|_| value));
                    let ink = if active.is_some_and(|v| v > value) {
                        Black
                    } else {
                        White
                    };
                    assert_eq!(frame.pixel(x, y), Some(ink));
                }
            }
        }
    }
}
