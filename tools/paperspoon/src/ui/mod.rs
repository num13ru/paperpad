//! Application layout, input, and software rendering.

pub mod application_input;
pub mod application_renderer;
pub mod application_ui;
pub mod gray_renderer;
pub mod mono_renderer;
mod player;
pub mod text_renderer;
mod track;
mod volume;

/// Half-open rectangle in remote-viewport coordinates.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Rect {
    pub x: u16,
    pub y: u16,
    pub width: u16,
    pub height: u16,
}

impl Rect {
    pub(crate) fn contains(self, x: u16, y: u16) -> bool {
        let x = u32::from(x);
        let y = u32::from(y);
        x >= u32::from(self.x)
            && y >= u32::from(self.y)
            && x < u32::from(self.x) + u32::from(self.width)
            && y < u32::from(self.y) + u32::from(self.height)
    }
}
