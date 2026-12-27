//! Host-owned application contact tracking and hit testing.

use crate::application_ui::ApplicationUi;
use crate::deck::{Control, Intent};
use paper_protocol::{V2Pointer, V2PointerPhase};

impl Intent {
    // Positions can change during a hold. The target and observation must still match.
    fn release(mut self, mut released: Self) -> Option<Self> {
        self.volume = released.volume;
        if let (Some(down), Some(up)) = (&mut self.media, &mut released.media) {
            match (down.control, up.control) {
                (Control::OpenMusic, Control::OpenMusic) if down.track != up.track => {
                    down.track = None;
                    up.track = None;
                }
                (Control::Seek(_), Control::Seek(_)) => down.control = up.control,
                _ => {}
            }
        }
        (self == released).then_some(released)
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ApplicationActivation {
    pub intent: crate::deck::Intent,
    pub button_id: u8,
    pub action_id: String,
}

#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct ApplicationInputResult {
    pub activation: Option<ApplicationActivation>,
    pub pressed_button: Option<u8>,
    pub visual_changed: bool,
}

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
enum ContactState {
    #[default]
    Idle,
    Armed(u8),
    Cancelled,
}

/// Tracks one remote primary contact against the last host-rendered UI frame.
#[derive(Debug, Default)]
pub struct ApplicationInput {
    armed: Option<crate::deck::Intent>,
    armed_deck: std::sync::Weak<crate::deck::Deck>,
    viewport: Option<(u16, u16)>,
    contact: ContactState,
}

impl ApplicationInput {
    pub fn is_active(&self) -> bool {
        self.viewport.is_some()
    }

    /// Replace the active application viewport and cancel any partial contact.
    /// `None` means the displayed frame is not application UI.
    pub fn set_viewport(&mut self, ui: &mut ApplicationUi, viewport: Option<(u16, u16)>) -> bool {
        self.viewport = viewport.filter(|(width, height)| *width > 0 && *height > 0);
        self.contact = ContactState::Idle;
        self.armed = None;
        ui.set_pressed_button(None)
    }

    pub fn handle_pointer(
        &mut self,
        ui: &mut ApplicationUi,
        pointer: V2Pointer,
    ) -> ApplicationInputResult {
        let Some((width, height)) = self.viewport else {
            self.contact = ContactState::Idle;
            return ApplicationInputResult {
                visual_changed: ui.set_pressed_button(None),
                ..ApplicationInputResult::default()
            };
        };
        let hit = ui.hit(width, height, pointer.x(), pointer.y());

        let activation = match pointer.phase() {
            V2PointerPhase::Down => {
                self.armed_deck = ui.revision();
                self.armed = hit.and_then(|slot| ui.at(slot, pointer.x(), pointer.y(), false));
                self.contact = match self.contact {
                    ContactState::Idle => hit
                        .filter(|_| self.armed.is_some())
                        .map(ContactState::Armed)
                        .unwrap_or(ContactState::Cancelled),
                    ContactState::Armed(_) | ContactState::Cancelled => ContactState::Cancelled,
                };
                None
            }
            V2PointerPhase::Up => {
                let activated = match (self.contact, hit) {
                    (ContactState::Armed(armed_id), Some(released_id))
                        if armed_id == released_id =>
                    {
                        self.armed
                            .take()
                            .filter(|_| self.armed_deck.ptr_eq(&ui.revision()))
                            .and_then(|armed| {
                                let released = ui.at(armed_id, pointer.x(), pointer.y(), true)?;
                                armed.release(released)
                            })
                            .map(|intent| ApplicationActivation {
                                button_id: armed_id,
                                action_id: intent.target.id().into(),
                                intent,
                            })
                    }
                    _ => None,
                };
                self.contact = ContactState::Idle;
                activated
            }
        };
        let pressed_button = match self.contact {
            ContactState::Armed(button_id) => Some(button_id),
            ContactState::Idle | ContactState::Cancelled => None,
        };
        ApplicationInputResult {
            activation,
            pressed_button,
            visual_changed: {
                let media = pressed_button.and_then(|_| self.armed.as_ref()?.media.clone());
                if media
                    .as_ref()
                    .is_some_and(|t| t.control == Control::OpenMusic)
                {
                    ui.set_pressed_button(None)
                } else {
                    ui.press(pressed_button, media)
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn volume_uses_span_and_release_position() {
        use crate::deck::{Audio, Deck, Snapshot, Target};
        use V2PointerPhase::{Down, Up};
        let deck = std::sync::Arc::new(
            Deck::parse(include_str!("../../examples/deck-volume.toml")).unwrap(),
        );
        let mut snapshot = Snapshot {
            audio: Audio::Known {
                uid: "speakers".into(),
                muted: Some(true),
                volume: Some(50),
            },
            ..Default::default()
        };
        deck.publish(1, &snapshot);
        let mut ui = ApplicationUi::new(deck.clone());
        let mut input = tracker(&mut ui);
        let layout = ui.layout(1272, 1624).unwrap();
        let wide = layout.buttons[0].bounds;
        let tall = layout.buttons[1].bounds;
        let mute = layout.buttons[2].bounds;
        assert!(layout.buttons[2].slider.is_none());
        let mut gesture = |from: (u16, u16), to: (u16, u16)| {
            input.handle_pointer(&mut ui, pointer(Down, from.0, from.1));
            input
                .handle_pointer(&mut ui, pointer(Up, to.0, to.1))
                .activation
                .map(|a| a.intent)
        };
        let left = (wide.x + 1, wide.y + wide.height * 3 / 4);
        let right = (wide.x + wide.width - 1, left.1);
        let top = (tall.x + tall.width / 2, tall.y + 95);
        let bottom = (top.0, tall.y + tall.height - 1);
        assert_eq!(gesture(left, right).unwrap().volume, Some(100));
        assert_eq!(gesture(right, left).unwrap().volume, Some(0));
        assert_eq!(gesture(top, bottom).unwrap().volume, Some(0));
        assert_eq!(gesture(bottom, top).unwrap().volume, Some(100));
        assert!(gesture(left, bottom).is_none());
        let tap = gesture((mute.x, mute.y), (mute.x, mute.y)).unwrap();
        assert_eq!(tap.target, Target::Mute);
        assert_eq!(tap.volume, None);
        input.handle_pointer(&mut ui, pointer(Down, left.0, left.1));
        snapshot.audio = Audio::Known {
            uid: "other".into(),
            muted: Some(true),
            volume: Some(50),
        };
        deck.publish(1, &snapshot);
        assert!(
            input
                .handle_pointer(&mut ui, pointer(Up, right.0, right.1))
                .activation
                .is_none()
        );
    }
    #[test]
    fn mute_hold_cancels_on_device_switch() {
        use crate::deck::{Audio, Deck, Snapshot};
        let deck = std::sync::Arc::new(
            Deck::parse(include_str!("../../examples/deck-controls.toml")).unwrap(),
        );
        let mut ui = ApplicationUi::new(deck.clone());
        let mut input = tracker(&mut ui);
        for uid in ["speaker", "headset"] {
            let snapshot = Snapshot {
                audio: Audio::Known {
                    uid: uid.into(),
                    muted: Some(uid == "headset"),
                    volume: None,
                },
                ..Default::default()
            };
            deck.publish(1, &snapshot);
            ui = ui.latest();
            let layout = ui.layout(1272, 1624).unwrap();
            assert_eq!(layout.buttons[1].detail, layout.buttons[3].detail);
            if uid == "speaker" {
                input.handle_pointer(&mut ui, pointer(V2PointerPhase::Down, 500, 140));
            }
        }
        assert!(
            input
                .handle_pointer(&mut ui, pointer(V2PointerPhase::Up, 500, 140))
                .activation
                .is_none()
        );
    }

    const VIEWPORT: (u16, u16) = (1272, 1624);

    fn pointer(phase: V2PointerPhase, x: u16, y: u16) -> V2Pointer {
        V2Pointer::new(phase, x, y)
    }

    fn tracker(ui: &mut ApplicationUi) -> ApplicationInput {
        let mut input = ApplicationInput::default();
        assert!(!input.set_viewport(ui, Some(VIEWPORT)));
        input
    }

    #[test]
    fn player_controls_are_track_scoped() {
        use crate::deck::{Deck, Panel};
        let deck = std::sync::Arc::new(
            Deck::parse(include_str!("../../examples/deck-workspace.toml")).unwrap(),
        );
        deck.navigate(0, Some("music"));
        let mut panel = Panel {
            track: Some(("song".into(), 1)),
            progress: Some(0),
            ..Default::default()
        };
        deck.player(panel.clone());
        let mut ui = ApplicationUi::new(deck.clone());
        let mut input = tracker(&mut ui);
        let layout = ui.layout(1272, 1624).unwrap();
        let bar = layout.buttons[0].player.as_ref().unwrap().seek.unwrap();
        let right = bar.x + bar.width - 1;
        let down = pointer(V2PointerPhase::Down, bar.x, bar.y);
        for (x, value) in [(right, 65535), (bar.x, 0)] {
            input.handle_pointer(&mut ui, down);
            let up = pointer(V2PointerPhase::Up, x, bar.y);
            let tap = input.handle_pointer(&mut ui, up).activation.unwrap();
            assert_eq!(
                tap.intent.media.unwrap().control,
                crate::deck::Control::Seek(value)
            );
            assert!(input.handle_pointer(&mut ui, up).activation.is_none());
        }
        input.handle_pointer(&mut ui, down);
        panel.track = Some(("next".into(), 2));
        deck.player(panel.clone());
        ui = ui.latest();
        assert!(
            input
                .handle_pointer(&mut ui, pointer(V2PointerPhase::Up, right, bar.y))
                .activation
                .is_none()
        );
        input.handle_pointer(&mut ui, pointer(V2PointerPhase::Down, 60, 960));
        panel.progress = Some(300);
        deck.player(panel);
        ui = ui.latest();
        assert_eq!(
            input
                .handle_pointer(&mut ui, pointer(V2PointerPhase::Up, 60, 960))
                .activation
                .unwrap()
                .action_id,
            "home"
        );
    }
    #[test]
    fn held_slot_follows_only_cosmetic_reloads() {
        use crate::deck::Deck;
        let pages = include_str!("../../examples/deck-pages.toml");
        let deck = std::sync::Arc::new(Deck::parse(pages).unwrap());
        let mut ui = ApplicationUi::new(deck.clone());
        let mut input = tracker(&mut ui);
        for cancel in [false, true] {
            input.handle_pointer(&mut ui, pointer(V2PointerPhase::Down, 60, 90));
            if cancel {
                deck.navigate(0, Some("dev"));
            } else {
                deck.install(
                    Deck::parse(&pages.replace("Dev", "Work")).unwrap(),
                    &mut Default::default(),
                );
            }
            ui = ui.latest();
            let result = input.handle_pointer(&mut ui, pointer(V2PointerPhase::Up, 60, 90));
            assert_eq!(result.activation.is_none(), cancel);
        }
    }
    #[test]
    fn every_button_resolves_to_its_host_owned_action() {
        let mut ui = ApplicationUi::default();
        let display = ApplicationUi::default();
        let layout = display
            .layout(VIEWPORT.0, VIEWPORT.1)
            .expect("application layout");
        let expected = [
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

        for (button, action_id) in layout.buttons.into_iter().zip(expected) {
            let x = button.bounds.x + button.bounds.width / 2;
            let y = button.bounds.y + button.bounds.height / 2;
            let mut input = tracker(&mut ui);
            assert_eq!(
                input.handle_pointer(&mut ui, pointer(V2PointerPhase::Down, x, y)),
                ApplicationInputResult {
                    activation: None,
                    pressed_button: Some(button.id),
                    visual_changed: true,
                }
            );
            assert_eq!(
                input.handle_pointer(&mut ui, pointer(V2PointerPhase::Up, x, y)),
                ApplicationInputResult {
                    activation: Some(ApplicationActivation {
                        button_id: button.id,
                        intent: ui.capture(button.id).unwrap(),
                        action_id: action_id.into(),
                    }),
                    pressed_button: None,
                    visual_changed: true,
                }
            );
        }
    }

    #[test]
    fn configured_slots_track_displayed_deck_and_ignore_gaps() {
        let source = include_str!("../../examples/deck-actions.toml");
        let mut ui = ApplicationUi::new(crate::deck::Deck::parse(source).unwrap().into());
        let mut input = tracker(&mut ui);
        assert_eq!(ui.layout(1272, 1624).unwrap().buttons.len(), 3);
        assert_eq!(ui.hit(1272, 1624, 50, 550), None);
        assert_eq!(ui.hit(10, 10, 1, 1), None);
        let down = pointer(V2PointerPhase::Down, 50, 100);
        let up = pointer(V2PointerPhase::Up, 50, 100);
        input.handle_pointer(&mut ui, down);
        ui = ApplicationUi::default();
        assert!(input.handle_pointer(&mut ui, up).activation.is_none());
        input.handle_pointer(&mut ui, down);
        ui.set_status("new status");
        assert_eq!(
            input
                .handle_pointer(&mut ui, up)
                .activation
                .unwrap()
                .action_id,
            "media.play_pause"
        );
        assert!(input.handle_pointer(&mut ui, up).activation.is_none());
    }

    #[test]
    fn gaps_cross_button_releases_and_out_of_bounds_cancel_without_activation() {
        let mut ui = ApplicationUi::default();
        let mut input = tracker(&mut ui);

        assert_eq!(
            input.handle_pointer(&mut ui, pointer(V2PointerPhase::Down, 10, 10)),
            ApplicationInputResult::default()
        );
        assert_eq!(
            input.handle_pointer(&mut ui, pointer(V2PointerPhase::Up, 10, 10)),
            ApplicationInputResult::default()
        );

        let pressed = input.handle_pointer(&mut ui, pointer(V2PointerPhase::Down, 100, 100));
        assert_eq!(pressed.pressed_button, Some(1));
        assert!(pressed.visual_changed);
        assert_eq!(
            input.handle_pointer(&mut ui, pointer(V2PointerPhase::Up, 500, 500)),
            ApplicationInputResult {
                visual_changed: true,
                ..ApplicationInputResult::default()
            }
        );

        assert!(
            input
                .handle_pointer(&mut ui, pointer(V2PointerPhase::Down, 100, 100))
                .visual_changed
        );
        assert_eq!(
            input.handle_pointer(&mut ui, pointer(V2PointerPhase::Up, VIEWPORT.0, VIEWPORT.1),),
            ApplicationInputResult {
                visual_changed: true,
                ..ApplicationInputResult::default()
            }
        );
    }

    #[test]
    fn unmatched_repeated_and_viewport_changes_reset_contact_and_visual_state() {
        let mut ui = ApplicationUi::default();
        let mut input = ApplicationInput::default();
        assert!(!input.is_active());
        assert_eq!(
            input.handle_pointer(&mut ui, pointer(V2PointerPhase::Up, 100, 100)),
            ApplicationInputResult::default()
        );

        assert!(!input.set_viewport(&mut ui, Some(VIEWPORT)));
        assert!(input.is_active());
        assert!(
            input
                .handle_pointer(&mut ui, pointer(V2PointerPhase::Down, 100, 100))
                .visual_changed
        );
        assert_eq!(
            input.handle_pointer(&mut ui, pointer(V2PointerPhase::Down, 100, 100)),
            ApplicationInputResult {
                visual_changed: true,
                ..ApplicationInputResult::default()
            }
        );
        assert_eq!(
            input.handle_pointer(&mut ui, pointer(V2PointerPhase::Up, 100, 100)),
            ApplicationInputResult::default()
        );

        assert!(
            input
                .handle_pointer(&mut ui, pointer(V2PointerPhase::Down, 100, 100))
                .visual_changed
        );
        assert!(input.set_viewport(&mut ui, Some((636, 776))));
        assert_eq!(
            input.handle_pointer(&mut ui, pointer(V2PointerPhase::Up, 100, 100)),
            ApplicationInputResult::default()
        );
        assert!(!input.set_viewport(&mut ui, None));
        assert!(!input.is_active());
        assert_eq!(
            input.handle_pointer(&mut ui, pointer(V2PointerPhase::Down, 100, 100)),
            ApplicationInputResult::default()
        );
    }
}
