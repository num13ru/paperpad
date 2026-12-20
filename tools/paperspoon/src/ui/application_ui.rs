//! Network- and renderer-independent model of the host-owned application UI.

use crate::text_renderer::{HorizontalAlignment, TextOverflow, TextRole};

use crate::deck::Deck;
use std::{cell::RefCell, sync::Arc};
const CELL_MARGIN: u16 = 20;
const GRID_TOP_INSET: u16 = 60;
const STATUS_BAR_HEIGHT: u16 = 40;
const TITLE_X: u16 = CELL_MARGIN;
const TITLE_BASELINE: u16 = 40;

/// PaperSpoon application title.
pub const TITLE_TEXT: &str = "PaperSpoon button grid: tap 1-9";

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

/// Vertical placement resolved from font metrics by the application renderer.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VerticalTextPlacement {
    Baseline(u16),
    Center,
}

/// Semantic text placed inside a host-owned layout rectangle.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextRun<'a> {
    pub area: Rect,
    pub vertical: VerticalTextPlacement,
    pub role: TextRole,
    pub alignment: HorizontalAlignment,
    pub overflow: TextOverflow,
    pub text: &'a str,
}

/// One host-owned application button. Exit is intentionally not represented.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ButtonLayout<'a> {
    pub player: Option<PlayerLayout<'a>>,
    pub detail: Option<String>,
    pub app: Option<crate::deck::AppDisplay>,
    pub id: u8,
    pub bounds: Rect,
    pub label: TextRun<'a>,
    pub pressed: bool,
}

#[derive(Debug, Clone, Eq, PartialEq)]
pub struct PlayerLayout<'a> {
    pub panel: &'a crate::deck::Panel,
    pub seek: Option<Rect>,
    pub play: Option<Rect>,
    pub title: Rect,
    pub artist: Option<Rect>,
    pub art: Option<Rect>,
}
impl<'a> PlayerLayout<'a> {
    fn new(bounds: Rect, panel: &'a crate::deck::Panel) -> Self {
        let area = horizontal_inset(bounds, 12);
        let controls = area.width >= 220 && area.height >= 154 && panel.track.is_some();
        let bottom = area.y + area.height;
        let play = controls.then(|| Rect {
            x: area.x,
            y: bottom - 84,
            width: 120,
            height: 72,
        });
        let seek = (controls && panel.progress.is_some()).then(|| Rect {
            x: area.x + 136,
            y: bottom - 84,
            width: area.width - 136,
            height: 72,
        });
        let mut title = Rect {
            height: area.height - if controls { 96 } else { 0 },
            ..area
        };
        let art =
            (title.height >= 160 && title.width >= 460 && panel.art.is_some()).then_some(Rect {
                width: 208,
                ..title
            });
        if art.is_some() {
            title.x += 220;
            title.width -= 220;
        }
        let artist = (title.height >= 110 && !panel.artist.is_empty()).then(|| {
            title.height /= 2;
            Rect {
                y: title.y + title.height,
                ..title
            }
        });
        Self {
            panel,
            seek,
            play,
            title,
            artist,
            art,
        }
    }
}

/// Complete host application layout for one remote viewport.
#[derive(Debug, Eq, PartialEq)]
pub struct ApplicationLayout<'a> {
    pub width: u16,
    pub height: u16,
    pub title: TextRun<'static>,
    pub buttons: Vec<ButtonLayout<'a>>,
    pub status_region: Rect,
    pub status: Option<TextRun<'a>>,
}

/// Host-owned application state, independent from transport and rendering.
#[derive(Debug, Clone)]
pub struct ApplicationUi {
    view: crate::deck::View,
    deck: Arc<Deck>,
    geometry: RefCell<Geometry>,
    status: Option<String>,
    pressed_button: Option<u8>,
}

impl Default for ApplicationUi {
    fn default() -> Self {
        Self::new(Arc::new(Deck::default()))
    }
}
impl ApplicationUi {
    pub fn latest(&self) -> Self {
        let mut next = self.clone();
        next.view = self.deck.view();
        if next.view.revision != self.view.revision {
            next.geometry.take();
            next.pressed_button = None
        }
        next
    }
    pub fn new(deck: Arc<Deck>) -> Self {
        Self {
            deck: deck.clone(),
            view: deck.view(),
            geometry: Default::default(),
            status: None,
            pressed_button: None,
        }
    }

    pub(crate) fn revision(&self) -> std::sync::Weak<Deck> {
        Arc::downgrade(&self.deck)
    }

    pub fn player_revision(&self) -> Option<u64> {
        (self.has_player() && self.view.revision == self.deck.revision())
            .then_some(self.view.revision)
    }
    fn has_player(&self) -> bool {
        self.view
            .page
            .slots()
            .any(|id| self.view.page.target(id) == Some(&crate::deck::Target::Player))
    }
    pub(crate) fn at(&self, id: u8, x: u16, y: u16, release: bool) -> Option<crate::deck::Intent> {
        let mut intent = self.capture(id)?;
        if let Some(media) = &mut intent.media {
            let bounds = self
                .geometry
                .borrow()
                .cells
                .iter()
                .find(|(slot, _)| *slot == id)?
                .1;
            let layout = PlayerLayout::new(bounds, &self.view.panel);
            if let Some(bar) = layout.seek.filter(|r| r.contains(x, y)) {
                media.seek = Some(if release {
                    (u32::from(x - bar.x) * 65535 / u32::from(bar.width - 1)) as u16
                } else {
                    0
                });
            } else if !layout.play.is_some_and(|r| r.contains(x, y)) {
                return None;
            }
        }
        Some(intent)
    }
    pub(crate) fn capture(&self, slot: u8) -> Option<crate::deck::Intent> {
        let intent = self.view.capture(slot)?;
        (self.deck.capture(slot).as_ref() == Some(&intent)).then_some(intent)
    }

    pub(crate) fn hit(&self, width: u16, height: u16, x: u16, y: u16) -> Option<u8> {
        self.geometry(width, height)
            .cells
            .iter()
            .find(|(_, rect)| rect.contains(x, y))
            .map(|(slot, _)| *slot)
    }

    fn geometry(&self, width: u16, height: u16) -> std::cell::Ref<'_, Geometry> {
        if self.geometry.borrow().size != (width, height) {
            self.geometry.replace(Geometry {
                size: (width, height),
                cells: button_grid(width, height, &self.view.page),
            });
        }
        self.geometry.borrow()
    }
    /// Replace the host-owned pressed button and report whether rendering changed.
    pub(crate) fn set_pressed_button(&mut self, pressed_button: Option<u8>) -> bool {
        if self.pressed_button == pressed_button {
            return false;
        }
        self.pressed_button = pressed_button;
        true
    }

    /// Replace the remote status text shown in subsequent layouts.
    pub fn set_status(&mut self, status: impl Into<String>) {
        self.status = Some(status.into());
    }

    /// Remove remote status text from subsequent layouts.
    pub fn clear_status(&mut self) {
        self.status = None;
    }

    /// Compute a deterministic layout for a nonzero remote viewport.
    pub fn layout(&self, width: u16, height: u16) -> Option<ApplicationLayout<'_>> {
        if width == 0 || height == 0 {
            return None;
        }

        let status_height = STATUS_BAR_HEIGHT.min(height);
        let status_region = Rect {
            x: 0,
            y: height - status_height,
            width,
            height: status_height,
        };
        let status = self.status.as_deref().map(|text| TextRun {
            area: horizontal_inset(status_region, CELL_MARGIN),
            vertical: VerticalTextPlacement::Center,
            role: TextRole::Status,
            alignment: HorizontalAlignment::Left,
            overflow: TextOverflow::Ellipsis,
            text,
        });
        let title_x = TITLE_X.min(width - 1);

        let snapshot = &self.view.snapshot;
        Some(ApplicationLayout {
            width,
            height,
            title: TextRun {
                area: Rect {
                    x: title_x,
                    y: 0,
                    width: width - title_x,
                    height: GRID_TOP_INSET.min(height).max(1),
                },
                vertical: VerticalTextPlacement::Baseline(TITLE_BASELINE.min(height - 1)),
                role: TextRole::ApplicationTitle,
                alignment: HorizontalAlignment::Left,
                overflow: TextOverflow::Ellipsis,
                text: if self.view.page.builtin {
                    TITLE_TEXT
                } else {
                    "PaperSpoon"
                },
            },
            buttons: self
                .geometry(width, height)
                .cells
                .iter()
                .map(|&(id, bounds)| ButtonLayout {
                    player: (self.view.page.target(id) == Some(&crate::deck::Target::Player))
                        .then(|| PlayerLayout::new(bounds, &self.view.panel)),
                    detail: self.view.detail(id, snapshot),
                    app: self.view.page.display(id, snapshot),
                    id,
                    bounds,
                    pressed: self.pressed_button == Some(id),
                    label: TextRun {
                        area: bounds,
                        vertical: VerticalTextPlacement::Center,
                        role: TextRole::ButtonLabel,
                        alignment: HorizontalAlignment::Center,
                        overflow: if self.view.page.builtin {
                            TextOverflow::Clip
                        } else {
                            TextOverflow::Ellipsis
                        },
                        text: self.view.page.label(id),
                    },
                })
                .collect(),
            status_region,
            status,
        })
    }
}

#[derive(Debug, Default, Clone)]
struct Geometry {
    size: (u16, u16),
    cells: Vec<(u8, Rect)>,
}

fn button_grid(width: u16, height: u16, deck: &crate::deck::Page) -> Vec<(u8, Rect)> {
    let columns = deck.columns;
    let Some(side) = grid_cell_side(width, height, columns, deck.rows) else {
        return Vec::new();
    };
    let row_gap = CELL_MARGIN * 2;
    let inner_width = width - CELL_MARGIN * 2;
    let mut buttons = Vec::with_capacity(deck.slots().len());
    for id in deck.slots() {
        let index = u16::from(id) - 1;
        let (row, column) = (index / columns, index % columns);
        let (cols, rows) = deck.span(id);
        let left = |column: u16| {
            if columns == 1 {
                u32::from(width - side) / 2
            } else {
                u32::from(CELL_MARGIN)
                    + u32::from(inner_width - side) * u32::from(column) / u32::from(columns - 1)
            }
        };
        let x = left(column);
        let y = GRID_TOP_INSET + row * (side + row_gap);
        let bounds = Rect {
            x: x as u16,
            y,
            width: (left(column + cols - 1) - x) as u16 + side,
            height: side + (rows - 1) * (side + row_gap),
        };
        buttons.push((id, bounds));
    }

    buttons
}

fn horizontal_inset(rect: Rect, margin: u16) -> Rect {
    let inset = margin.min(rect.width.saturating_sub(1) / 2);
    Rect {
        x: rect.x.saturating_add(inset),
        y: rect.y,
        width: rect.width.saturating_sub(inset.saturating_mul(2)).max(1),
        height: rect.height,
    }
}

fn grid_cell_side(width: u16, height: u16, columns: u16, rows: u16) -> Option<u16> {
    if width == 0 || height == 0 {
        return None;
    }
    let row_gap = CELL_MARGIN * 2;
    let fixed_vertical_overhead = GRID_TOP_INSET + (rows - 1) * row_gap + STATUS_BAR_HEIGHT;
    let side = (width / columns)
        .saturating_sub(CELL_MARGIN * 2)
        .min(height.saturating_sub(fixed_vertical_overhead) / rows);
    (side > 0).then_some(side)
}

#[cfg(test)]
mod tests {
    use super::*;

    const PORTRAIT_WIDTH: u16 = 1272;
    const PORTRAIT_HEIGHT: u16 = 1624;

    #[test]
    fn spans_include_internal_space_only() {
        let deck =
            Arc::new(Deck::parse(include_str!("../../examples/deck-workspace.toml")).unwrap());
        let ui = ApplicationUi::new(deck);
        assert_eq!(ui.hit(1272, 1624, 420, 500), Some(4));
        assert_eq!(ui.hit(1272, 1624, 850, 500), None);
        for (w, h) in [(1272, 1624), (1624, 1272), (1, 1)] {
            for b in ui.layout(w, h).unwrap().buttons {
                assert!(b.bounds.x + b.bounds.width <= w && b.bounds.y + b.bounds.height <= h)
            }
        }
        let single=ApplicationUi::new(Arc::new(Deck::parse("version=1\ngrid={columns=1,rows=2}\nkeys=[{kind='widget',id='now_playing',slot=1,row_span=2}]").unwrap()));
        assert_eq!(single.hit(640, 800, 320, 400), Some(1));
        assert!(
            single.layout(90, 200).unwrap().buttons[0]
                .player
                .as_ref()
                .unwrap()
                .seek
                .is_none()
        );
    }
    #[test]
    fn portrait_layout_matches_existing_application_geometry_without_exit() {
        let ui = ApplicationUi::default();
        let layout = ui
            .layout(PORTRAIT_WIDTH, PORTRAIT_HEIGHT)
            .expect("portrait layout");

        assert_eq!(
            layout.title,
            TextRun {
                area: Rect {
                    x: 20,
                    y: 0,
                    width: 1252,
                    height: 60,
                },
                vertical: VerticalTextPlacement::Baseline(40),
                role: TextRole::ApplicationTitle,
                alignment: HorizontalAlignment::Left,
                overflow: TextOverflow::Ellipsis,
                text: TITLE_TEXT,
            }
        );
        assert_eq!(layout.buttons.len(), 9);
        for (index, button) in layout.buttons.iter().enumerate() {
            assert_eq!(button.id, index as u8 + 1);
            assert_eq!(
                button.bounds,
                Rect {
                    x: [20, 444, 868][index % 3],
                    y: [60, 484, 908][index / 3],
                    width: 384,
                    height: 384,
                }
            );
            assert_eq!(button.label.text, (index + 1).to_string());
            assert_eq!(button.label.area, button.bounds);
            assert_eq!(button.label.vertical, VerticalTextPlacement::Center);
            assert_eq!(button.label.role, TextRole::ButtonLabel);
            assert_eq!(button.label.alignment, HorizontalAlignment::Center);
            assert_eq!(button.label.overflow, TextOverflow::Clip);
            assert!(!button.pressed);
        }
        assert_eq!(
            layout.status_region,
            Rect {
                x: 0,
                y: 1584,
                width: PORTRAIT_WIDTH,
                height: 40,
            }
        );
        assert_eq!(layout.status, None);
    }

    #[test]
    fn status_state_is_replaceable_clearable_and_borrowed_by_layout() {
        let mut ui = ApplicationUi::default();
        ui.set_status("first");
        ui.set_status("PaperSpoon: ready");

        let layout = ui
            .layout(PORTRAIT_WIDTH, PORTRAIT_HEIGHT)
            .expect("portrait layout");
        assert_eq!(
            layout.status,
            Some(TextRun {
                area: Rect {
                    x: 20,
                    y: 1584,
                    width: 1232,
                    height: 40,
                },
                vertical: VerticalTextPlacement::Center,
                role: TextRole::Status,
                alignment: HorizontalAlignment::Left,
                overflow: TextOverflow::Ellipsis,
                text: "PaperSpoon: ready",
            })
        );

        ui.clear_status();
        assert_eq!(
            ui.layout(PORTRAIT_WIDTH, PORTRAIT_HEIGHT)
                .expect("portrait layout")
                .status,
            None
        );
    }

    #[test]
    fn pressed_state_marks_only_the_matching_button_and_reports_changes() {
        let mut ui = ApplicationUi::default();
        assert!(ui.set_pressed_button(Some(5)));
        assert!(!ui.set_pressed_button(Some(5)));

        let layout = ui
            .layout(PORTRAIT_WIDTH, PORTRAIT_HEIGHT)
            .expect("portrait layout");
        for button in layout.buttons {
            assert_eq!(button.pressed, button.id == 5);
        }

        assert!(ui.set_pressed_button(None));
        assert!(!ui.set_pressed_button(None));
    }

    #[test]
    fn resized_and_small_layouts_stay_inside_remote_viewport() {
        let ui = ApplicationUi::default();
        assert!(ui.layout(0, PORTRAIT_HEIGHT).is_none());
        assert!(ui.layout(PORTRAIT_WIDTH, 0).is_none());

        for (width, height) in [(636, 776), (1273, 1624), (1696, 1200), (123, 263), (1, 1)] {
            let layout = ui.layout(width, height).expect("nonzero layout");
            for button in &layout.buttons {
                assert!(
                    u32::from(button.bounds.x) + u32::from(button.bounds.width) <= width.into()
                );
                assert!(
                    u32::from(button.bounds.y) + u32::from(button.bounds.height)
                        <= u32::from(layout.status_region.y)
                );
            }
            assert!(layout.title.area.x < width);
            assert!(layout.title.area.y < height);
            assert!(
                u32::from(layout.title.area.x) + u32::from(layout.title.area.width)
                    <= u32::from(width)
            );
            assert!(matches!(
                layout.title.vertical,
                VerticalTextPlacement::Baseline(baseline_y) if baseline_y < height
            ));
        }
    }
}
