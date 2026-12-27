use super::{Rect, mono_renderer::MonoCanvas};
use crate::deck::Axis;
use paper_protocol::Mono1Pixel::Black;

/// Thicken the track around its center on press, keeping the confirmed fill
/// and the surrounding widget unchanged. Layouts reserve eight pixels per side.
pub(super) fn draw(canvas: &mut MonoCanvas, mut bar: Rect, axis: Axis, fill: u16, pressed: bool) {
    let pad = if pressed { 8 } else { 0 };
    let filled = match axis {
        Axis::Horizontal => {
            bar.y -= pad;
            bar.height += 2 * pad;
            Rect { width: fill, ..bar }
        }
        Axis::Vertical => {
            bar.x -= pad;
            bar.width += 2 * pad;
            Rect {
                y: bar.y + bar.height - fill,
                height: fill,
                ..bar
            }
        }
    };
    canvas.outline_rect(bar.x, bar.y, bar.width, bar.height, Black);
    canvas.fill_rect(filled.x, filled.y, filled.width, filled.height, Black);
}
