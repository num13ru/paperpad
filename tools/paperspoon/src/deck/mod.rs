use serde::Deserialize;
mod icons;
mod state;
pub use icons::Icon;
pub use state::*;
use std::sync::Arc;
#[cfg(test)]
mod tests {
    use super::*;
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
        assert_eq!(deck.label(1), "Editor");
        let mut state = Snapshot::default();
        state.observe("com.example.Editor", Status::Focused);
        state.busy.insert("com.example.Editor".into());
        assert_eq!(deck.display(1, &state), deck.display(2, &state));
        assert_eq!(deck.label(2), "Work");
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
    #[serde(default)]
    keys: Vec<Key>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
struct Grid {
    columns: u8,
    rows: u8,
}

#[derive(Debug, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Key {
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

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    App(String, WhenActive),
    Action(String),
    Task(String),
    Mute,
}

impl Target {
    pub fn id(&self) -> &str {
        match self {
            Self::App(id, _) | Self::Action(id) | Self::Task(id) => id,
            Self::Mute => MUTE,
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
        Self {
            columns: 3,
            rows: 3,
            buttons,
            builtin: true,
            state: Default::default(),
        }
    }
}

impl Deck {
    pub(crate) fn slots(&self) -> impl ExactSizeIterator<Item = u8> + '_ {
        self.buttons.keys().copied()
    }

    pub(crate) fn label(&self, slot: u8) -> &str {
        &self.buttons[&slot].label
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
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    pub fn parse(source: &str) -> Result<Self, String> {
        Self::parse_in(source, Path::new("."))
    }

    fn parse_in(source: &str, dir: &Path) -> Result<Self, String> {
        let config: Config = toml::from_str(source).map_err(|e| e.to_string())?;
        config.validate(dir)
    }
}

impl Config {
    fn validate(self, dir: &Path) -> Result<Deck, String> {
        if self.version != 1 {
            return Err(format!("unsupported deck version {}", self.version));
        }
        let Grid { columns, rows } = self.grid;
        let count = columns
            .checked_mul(rows)
            .filter(|n| *n > 0)
            .ok_or("grid must contain 1..=255 slots")?;
        let mut buttons = BTreeMap::new();
        let mut resources = BTreeMap::new();
        for key in self.keys {
            let (slot, button) = match key {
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
            if button.label.trim().is_empty()
                || !(1..=count).contains(&slot)
                || buttons.insert(slot, button).is_some()
            {
                return Err(format!("duplicate, empty or out-of-range slot {slot}"));
            }
        }
        Ok(Deck {
            columns: columns.into(),
            rows: rows.into(),
            buttons,
            builtin: false,
            state: Default::default(),
        })
    }
}
