use serde::Deserialize;
mod icons;
mod pages;
mod state;
pub use icons::Icon;
use pages::Book;
pub use state::*;
use std::sync::Arc;
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_rejects_unspecified_shapes() {
        for (cols, rows) in [(2, 2), (3, 1), (1, 3)] {
            let config = format!(
                "version=1\ngrid={{columns=3,rows=3}}\nkeys=[{{kind='widget',id='audio.output_volume',slot=1,col_span={cols},row_span={rows}}}]"
            );
            assert!(Deck::parse(&config).is_err());
        }
    }
    #[test]
    fn spans() {
        Deck::parse(include_str!("../../examples/deck-workspace.toml")).unwrap();
        let parse = |slot, cols, rows, extra: &str| {
            Deck::parse(&format!(
                "version=1\ngrid={{columns=3,rows=3}}\nkeys=[{{kind='widget',id='now_playing',slot={slot},col_span={cols},row_span={rows}}}{extra}]"
            ))
        };
        for (slot, c, r) in [
            (1, 0, 1),
            (1, 1, 0),
            (3, 2, 1),
            (9, 1, 2),
            (2, 255, 1),
            (1, 1, 256),
        ] {
            assert!(parse(slot, c, r, "").is_err())
        }
        let e = parse(1, 3, 2, ",{kind='follow',label='x',slot=5}").unwrap_err();
        assert!(e.contains("home") && e.contains('1') && e.contains('5'));
    }
    #[test]
    fn page_validation() {
        Deck::parse(include_str!("../../examples/deck-pages.toml")).unwrap();
        for invalid in [
            "pages=[]",
            "keys=[]\npages=[{id='p'}]",
            "pages=[{id='p'},{id='p'}]",
            "pages=[{id='p'}]\ndefault_page='bad'",
            "pages=[{id='p',keys=[{slot=1,kind='page',label='x',target='bad'}]}]",
            "profiles=[{bundle_id='x',page='p'},{bundle_id='x',page='p'}]\npages=[{id='p'}]",
        ] {
            assert!(
                Deck::parse(&format!("version=1\ngrid={{columns=2,rows=1}}\n{invalid}")).is_err()
            );
        }
    }
    #[test]
    fn controls_are_strict_and_share_ids() {
        let deck = Deck::parse(include_str!("../../examples/deck-controls.toml")).unwrap();
        assert_eq!(deck.target(2), deck.target(5));
        for key in [
            "kind='task',id='build',argv=['bad']",
            "kind='toggle',id='unsupported'",
        ] {
            assert!(
                Deck::parse(&format!(
                    "version=1\ngrid={{columns=1,rows=1}}\nkeys=[{{slot=1,label='test',{key}}}]"
                ))
                .is_err()
            );
        }
    }
    #[test]
    fn invalid_config() {
        for grid in ["0,rows=1", "16,rows=16", "1,rows=256", "1,rows=1,extra=0"] {
            assert!(Deck::parse(&format!("version=1\ngrid={{columns={grid}}}")).is_err());
        }
        for key in [
            "slot=0,kind='action',id='x'",
            "slot=2,kind='action',id='x'",
            "slot=1,kind='action',id='x',foo=1",
            "slot=1,kind='action',id='bad&x'",
            "slot=1,kind='action',id=''",
            "slot=1,kind='unknown',id='x'",
        ] {
            assert!(
                Deck::parse(&format!(
                    "version=1\ngrid={{columns=1,rows=1}}\nkeys=[{{label='Test',{key}}}]"
                ))
                .is_err()
            );
        }
        let key = "[[keys]]\nslot=1\nkind='action'\nid='x'\nlabel='ab'\n";
        assert!(Deck::parse(&format!("version=1\ngrid={{columns=1,rows=1}}\n{key}{key}")).is_err());
        assert!(Deck::parse("version=2\ngrid={columns=1,rows=1}").is_err());
    }
    #[test]
    fn duplicate_targets_share_state_but_keep_slot_policies() {
        let header = "version=1\ngrid={columns=2,rows=1}\n";
        let app = "kind='app',bundle_id='com.example.Editor'";
        assert!(
            Deck::parse(&format!(
                "{header}keys=[{{slot=1,{app},when_active='quit'}}]"
            ))
            .is_err()
        );
        let deck = Deck::parse(&format!(
            "{header}keys=[{{slot=1,{app}}},{{slot=2,{app},label='Work',when_active='hide'}}]"
        ))
        .unwrap();
        assert_eq!(deck.bundles().len(), 1);
        assert!(matches!(
            deck.target(1),
            Some(Target::App(_, WhenActive::Keep))
        ));
        assert!(matches!(
            deck.target(2),
            Some(Target::App(_, WhenActive::Hide))
        ));
        assert_eq!(deck.view().page.label(1), "Editor");
        let mut state = Snapshot::default();
        state.observe("com.example.Editor", Status::Focused);
        state.busy.insert("com.example.Editor".into());
        let view = deck.view();
        assert_eq!(view.page.display(1, &state), view.page.display(2, &state));
        assert_eq!(view.page.label(2), "Work");
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn custom_png_is_relative_transparent_and_optional() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("deck.toml");
        let png = dir.path().join("app.png");
        fs::write(&path,"version=1\ngrid={columns=1,rows=1}\nkeys=[{slot=1,kind='app',bundle_id='com.test',icon='app.png'}]").unwrap();
        let load = || {
            Deck::load(Some(&path))
                .unwrap()
                .view()
                .page
                .display(1, &Snapshot::default())
                .unwrap()
                .metadata
                .icon
        };
        fs::write(&png, b"invalid PNG").unwrap();
        assert!(load().is_none());
        image::RgbaImage::new(24, 24).save(&png).unwrap();
        let icon = load().unwrap();
        assert!(icon.fit(24).unwrap().pixels().all(|p| p.0 == [255]));
    }

    #[test]
    fn single_column_and_long_label() {
        for rows in [1, 2] {
            let source = format!(
                "version=1\ngrid={{columns=1,rows={rows}}}\nkeys=[{{slot=1,kind='action',id='a',label='{}'}}]",
                "abc".repeat(80)
            );
            let deck = Deck::parse(&source).unwrap();
            let ui = crate::application_ui::ApplicationUi::new(deck.into());
            assert_eq!(ui.hit(400, 400, 200, 70), Some(1));
            crate::application_renderer::ApplicationRenderer::new()
                .unwrap()
                .render(&ui, 400, 400)
                .unwrap();
        }
    }
}
use std::{
    collections::BTreeMap,
    env, fs,
    path::{Path, PathBuf},
};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    version: u8,
    grid: Grid,
    keys: Option<Vec<Placement>>,
    pages: Option<Vec<PageConfig>>,
    default_page: Option<String>,
    #[serde(default)]
    profiles: Vec<Profile>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Profile {
    bundle_id: String,
    page: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct PageConfig {
    id: String,
    #[serde(default)]
    keys: Vec<Placement>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Grid {
    columns: u8,
    rows: u8,
}

#[derive(Debug, Deserialize)]
struct Placement {
    #[serde(default = "one")]
    col_span: u8,
    #[serde(default = "one")]
    row_span: u8,
    #[serde(flatten)]
    key: Key,
}
fn one() -> u8 {
    1
}
#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Key {
    Widget {
        slot: u8,
        id: String,
    },
    Page {
        slot: u8,
        label: String,
        target: String,
    },
    Follow {
        slot: u8,
        label: String,
    },
    Toggle {
        slot: u8,
        id: String,
        label: String,
    },
    Task {
        slot: u8,
        id: String,
        label: String,
    },
    Action {
        slot: u8,
        id: String,
        label: String,
    },
    App {
        icon: Option<PathBuf>,
        slot: u8,
        bundle_id: String,
        label: Option<String>,
        #[serde(default)]
        when_active: WhenActive,
    },
}

#[derive(Debug, Default, Deserialize, Clone, Copy, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum WhenActive {
    #[default]
    Keep,
    Hide,
}

pub const MUTE: &str = "audio.output_muted";
pub const VOLUME: &str = "audio.output_volume";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Axis {
    Horizontal,
    Vertical,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    Volume(Axis),
    Player,
    Page(String),
    Follow,
    App(String, WhenActive),
    Action(String),
    Task(String),
    Mute,
}

impl Target {
    pub fn id(&self) -> &str {
        match self {
            Self::Player => "now_playing",
            Self::Page(id) => id,
            Self::Follow => "follow",
            Self::App(id, _) | Self::Action(id) | Self::Task(id) => id,
            Self::Mute => MUTE,
            Self::Volume(_) => VOLUME,
        }
    }
}

#[derive(Debug)]
struct Button {
    icon: Option<Arc<Icon>>,
    automatic_label: bool,
    target: Target,
    pub label: String,
}

#[derive(Debug)]
pub struct Deck {
    state: state::Shared,
    source: Option<PathBuf>,
}

#[derive(Debug)]
pub(crate) struct Page {
    spans: BTreeMap<u8, (u16, u16)>,
    pub(crate) columns: u16,
    pub(crate) rows: u16,
    buttons: BTreeMap<u8, Button>,
    pub(crate) builtin: bool,
}

impl Default for Deck {
    fn default() -> Self {
        let actions = [
            "media.play_pause",
            "media.next",
            "media.previous",
            "terminal.new_window",
            "tmux.work",
            "zoom.toggle_mute",
            "stub.button_7",
            "stub.button_8",
            "stub.button_9",
        ];
        let buttons = (1u8..)
            .zip(actions)
            .map(|(slot, id)| {
                (
                    slot,
                    Button {
                        target: Target::Action(id.into()),
                        automatic_label: false,
                        icon: None,
                        label: slot.to_string(),
                    },
                )
            })
            .collect();
        Self::from_book(Book::single(Page {
            columns: 3,
            rows: 3,
            buttons,
            builtin: true,
            spans: Default::default(),
        }))
    }
}

impl Page {
    pub(crate) fn span(&self, id: u8) -> (u16, u16) {
        self.spans.get(&id).copied().unwrap_or((1, 1))
    }
    pub(crate) fn slots(&self) -> impl ExactSizeIterator<Item = u8> + '_ {
        self.buttons.keys().copied()
    }

    pub(crate) fn label(&self, slot: u8) -> &str {
        &self.buttons[&slot].label
    }
}

impl Deck {
    pub fn source(&self) -> Option<&Path> {
        self.source.as_deref()
    }
    pub fn load(explicit: Option<&Path>) -> Result<Self, String> {
        let default = env::var_os("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .filter(|p| p.is_absolute())
            .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
            .map(|dir| dir.join("paperspoon/deck.toml"));
        let Some(path) = explicit.or(default.as_deref()) else {
            return Ok(Self::default());
        };
        if explicit.is_none()
            && fs::symlink_metadata(path).is_err_and(|e| e.kind() == std::io::ErrorKind::NotFound)
        {
            return Ok(Self::default());
        }
        fs::read_to_string(path)
            .map_err(|e| e.to_string())
            .and_then(|s| Self::parse_in(&s, path.parent().unwrap_or(Path::new("."))))
            .map(|mut deck| {
                deck.source = Some(path.to_owned());
                deck
            })
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(source: &str) -> Result<Self, String> {
        Self::parse_in(source, Path::new("."))
    }

    fn parse_in(source: &str, dir: &Path) -> Result<Self, String> {
        let config: Config = toml::from_str(source).map_err(|e| e.to_string())?;
        Book::validate(config, dir).map(Self::from_book)
    }
}

impl PageConfig {
    fn validate(
        self,
        dir: &Path,
        grid: &Grid,
        resources: &mut BTreeMap<PathBuf, Option<Arc<Icon>>>,
    ) -> Result<Page, String> {
        let Grid { columns, rows } = *grid;
        let count = columns
            .checked_mul(rows)
            .filter(|n| *n > 0)
            .ok_or("grid must contain 1..=255 slots")?;
        let mut buttons = BTreeMap::new();
        let mut spans = BTreeMap::new();
        let mut occupied = [0u8; 256];
        for Placement {
            col_span,
            row_span,
            key,
        } in self.keys
        {
            let (slot, button) = match key {
                Key::Widget { slot, id } => {
                    let (target, label) = match (id.as_str(), col_span, row_span) {
                        ("now_playing", _, _) => (Target::Player, "Now Playing"),
                        (VOLUME, 1, 1) => (Target::Mute, "Mute"),
                        (VOLUME, 2, 1) => (Target::Volume(Axis::Horizontal), "Volume"),
                        (VOLUME, 1, 2) => (Target::Volume(Axis::Vertical), "Volume"),
                        (VOLUME, _, _) => {
                            return Err(format!("volume at slot {slot} requires 1x1, 2x1 or 1x2"));
                        }
                        _ => return Err(format!("unsupported widget at slot {slot}")),
                    };
                    (
                        slot,
                        Button {
                            target,
                            label: label.into(),
                            icon: None,
                            automatic_label: false,
                        },
                    )
                }
                Key::Page {
                    slot,
                    label,
                    target,
                } => (
                    slot,
                    Button {
                        target: Target::Page(target),
                        label,
                        icon: None,
                        automatic_label: false,
                    },
                ),
                Key::Follow { slot, label } => (
                    slot,
                    Button {
                        target: Target::Follow,
                        label,
                        icon: None,
                        automatic_label: false,
                    },
                ),
                Key::Task { slot, id, label } => (
                    slot,
                    Button {
                        target: Target::Task(id),
                        label,
                        automatic_label: false,
                        icon: None,
                    },
                ),
                Key::Toggle { slot, id, label } if id == MUTE => (
                    slot,
                    Button {
                        target: Target::Mute,
                        label,
                        automatic_label: false,
                        icon: None,
                    },
                ),
                Key::Toggle { slot, .. } => {
                    return Err(format!("unsupported toggle at slot {slot}"));
                }
                Key::Action { slot, id, label } => (
                    slot,
                    Button {
                        target: Target::Action(id),
                        label,
                        automatic_label: false,
                        icon: None,
                    },
                ),
                Key::App {
                    icon,
                    slot,
                    bundle_id,
                    label,
                    when_active,
                } => (
                    slot,
                    Button {
                        icon: icon.and_then(|path| {
                            resources
                                .entry(dir.join(path))
                                .or_insert_with_key(|path| Icon::load(path))
                                .clone()
                        }),
                        automatic_label: label.is_none(),
                        label: label.unwrap_or_else(|| {
                            bundle_id.rsplit('.').next().unwrap_or_default().into()
                        }),
                        target: Target::App(bundle_id, when_active),
                    },
                ),
            };
            // Only URL-unreserved ASCII. Trace query values are integers.
            let id = button.target.id();
            if id.is_empty()
                || id.len() > 255
                || !id
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b"._-".contains(&b))
            {
                return Err(format!("invalid identifier at slot {slot}"));
            }
            if button.label.trim().is_empty() || !(1..=count).contains(&slot) {
                return Err(format!("duplicate, empty or out-of-range slot {slot}"));
            }
            let x = (slot - 1) % columns;
            let y = (slot - 1) / columns;
            if col_span == 0
                || row_span == 0
                || x.checked_add(col_span).is_none_or(|end| end > columns)
                || y.checked_add(row_span).is_none_or(|end| end > rows)
            {
                return Err(format!("invalid span at slot {slot}"));
            }
            for row in y..y + row_span {
                for col in x..x + col_span {
                    let anchor = &mut occupied[usize::from(row * columns + col)];
                    if *anchor != 0 {
                        return Err(format!("overlap between slots {anchor} and {slot}"));
                    }
                    *anchor = slot;
                }
            }
            spans.insert(slot, (col_span.into(), row_span.into()));
            buttons.insert(slot, button);
        }
        Ok(Page {
            spans,
            columns: columns.into(),
            rows: rows.into(),
            buttons,
            builtin: false,
        })
    }
}
