//! PaperPad viewport and local Exit decisions.

use crate::ui::button::{PRIMARY_BUTTON_DETAIL, PointerEvent, PointerEventKind};
use crate::ui::screen::{RemotePoint, ScreenLayout};
use crate::ui::system::{SystemAction, SystemUi};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) enum Activation {
    Exit,
}

/// One normalized primary-pointer record for the PaperSpoon-owned viewport.
///
/// A release that ends outside the viewport uses its exclusive bottom-right
/// boundary as an out-of-bounds cancellation coordinate. This preserves the
/// Down/Up pair without exposing coordinates from PaperPad's local UI.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct RemotePointerEvent {
    kind: PointerEventKind,
    point: RemotePoint,
}

impl RemotePointerEvent {
    pub(crate) fn kind(self) -> PointerEventKind {
        self.kind
    }

    pub(crate) fn point(self) -> RemotePoint {
        self.point
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct PointerOutcome {
    activation: Option<Activation>,
    remote: Option<RemotePointerEvent>,
}

impl PointerOutcome {
    pub(crate) fn activation(self) -> Option<Activation> {
        self.activation
    }

    pub(crate) fn remote(self) -> Option<RemotePointerEvent> {
        self.remote
    }
}

pub(crate) struct AppState {
    width: u16,
    height: u16,
    remote_contact_active: bool,
    system_ui: SystemUi,
}

impl AppState {
    pub(crate) fn new((width, height): (u16, u16)) -> Self {
        Self {
            width,
            height,
            remote_contact_active: false,
            system_ui: SystemUi::default(),
        }
    }

    pub(crate) fn handle_pointer(&mut self, event: PointerEvent) -> PointerOutcome {
        let system_action = self
            .system_ui
            .handle_pointer(event, self.width, self.height);
        let (remote_point, remote_size) = match ScreenLayout::new(self.width, self.height) {
            Some(layout) => (
                layout.physical_to_remote(event.point),
                (layout.remote_viewport.width, layout.remote_viewport.height),
            ),
            None => (None, (0, 0)),
        };
        let activation = system_action.map(|SystemAction::Exit| Activation::Exit);
        let remote = self.handle_remote_pointer(event, remote_point, remote_size);
        PointerOutcome { activation, remote }
    }

    pub(crate) fn cancel_contact(&mut self) {
        self.remote_contact_active = false;
        self.system_ui.cancel_contact();
    }

    fn handle_remote_pointer(
        &mut self,
        event: PointerEvent,
        remote_point: Option<RemotePoint>,
        remote_size: (u16, u16),
    ) -> Option<RemotePointerEvent> {
        if event.detail != PRIMARY_BUTTON_DETAIL {
            return None;
        }

        let cancel_point = RemotePoint {
            x: remote_size.0,
            y: remote_size.1,
        };
        match event.kind {
            PointerEventKind::Press if self.remote_contact_active => {
                self.remote_contact_active = false;
                Some(RemotePointerEvent {
                    kind: PointerEventKind::Release,
                    point: cancel_point,
                })
            }
            PointerEventKind::Press => {
                let point = remote_point?;
                self.remote_contact_active = true;
                Some(RemotePointerEvent {
                    kind: PointerEventKind::Press,
                    point,
                })
            }
            PointerEventKind::Release if self.remote_contact_active => {
                self.remote_contact_active = false;
                Some(RemotePointerEvent {
                    kind: PointerEventKind::Release,
                    point: remote_point.unwrap_or(cancel_point),
                })
            }
            PointerEventKind::Release => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::button::{PRIMARY_BUTTON_DETAIL, PointerEventKind};
    use crate::ui::screen::PhysicalPoint;
    use crate::ui::system::exit_bounds;

    const SIZE: (u16, u16) = (1272, 1696);

    fn remote_point(size: (u16, u16)) -> PhysicalPoint {
        let screen = ScreenLayout::new(size.0, size.1).expect("screen layout");
        PhysicalPoint {
            x: (screen.remote_viewport.x + screen.remote_viewport.width / 2) as i16,
            y: (screen.remote_viewport.y + screen.remote_viewport.height / 2) as i16,
        }
    }

    fn pointer(kind: PointerEventKind, point: PhysicalPoint) -> PointerEvent {
        PointerEvent {
            kind,
            detail: PRIMARY_BUTTON_DETAIL,
            point,
        }
    }

    #[test]
    fn remote_pointer_does_not_activate_locally_and_exit_stays_local() {
        let mut state = AppState::new(SIZE);
        let remote_point = remote_point(SIZE);
        assert_eq!(
            state
                .handle_pointer(pointer(PointerEventKind::Press, remote_point))
                .activation(),
            None
        );
        assert_eq!(
            state
                .handle_pointer(pointer(PointerEventKind::Release, remote_point))
                .activation(),
            None
        );
        let exit = exit_bounds(SIZE.0, SIZE.1).expect("Exit bounds");
        let exit_point = PhysicalPoint {
            x: (exit.x + exit.width / 2) as i16,
            y: (exit.y + exit.height / 2) as i16,
        };
        assert_eq!(
            state
                .handle_pointer(pointer(PointerEventKind::Press, exit_point))
                .activation(),
            None
        );
        assert_eq!(
            state
                .handle_pointer(pointer(PointerEventKind::Release, exit_point))
                .activation(),
            Some(Activation::Exit)
        );
    }

    #[test]
    fn application_and_exit_contacts_cannot_cross_activate() {
        let application_point = remote_point(SIZE);
        let exit = exit_bounds(SIZE.0, SIZE.1).expect("Exit bounds");
        let exit_point = PhysicalPoint {
            x: (exit.x + exit.width / 2) as i16,
            y: (exit.y + exit.height / 2) as i16,
        };
        let mut state = AppState::new(SIZE);

        assert_eq!(
            state
                .handle_pointer(pointer(PointerEventKind::Press, application_point))
                .activation(),
            None
        );
        assert_eq!(
            state
                .handle_pointer(pointer(PointerEventKind::Release, exit_point))
                .activation(),
            None
        );
        assert_eq!(
            state
                .handle_pointer(pointer(PointerEventKind::Press, exit_point))
                .activation(),
            None
        );
        assert_eq!(
            state
                .handle_pointer(pointer(PointerEventKind::Release, application_point))
                .activation(),
            None
        );
    }

    #[test]
    fn remote_pointer_pair_uses_viewport_coordinates_without_local_activation() {
        let point = remote_point(SIZE);
        let remote_point = ScreenLayout::new(SIZE.0, SIZE.1)
            .expect("screen layout")
            .physical_to_remote(point)
            .expect("remote point");
        let mut state = AppState::new(SIZE);

        assert_eq!(
            state
                .handle_pointer(pointer(PointerEventKind::Press, point))
                .remote(),
            Some(RemotePointerEvent {
                kind: PointerEventKind::Press,
                point: remote_point,
            })
        );
        let released = state.handle_pointer(pointer(PointerEventKind::Release, point));
        assert_eq!(
            released.remote(),
            Some(RemotePointerEvent {
                kind: PointerEventKind::Release,
                point: remote_point,
            })
        );
        assert_eq!(released.activation(), None);
    }

    #[test]
    fn exit_owned_contact_never_becomes_remote_and_cross_release_cancels_remote() {
        let remote_point = remote_point(SIZE);
        let exit = exit_bounds(SIZE.0, SIZE.1).expect("Exit bounds");
        let exit_point = PhysicalPoint {
            x: (exit.x + exit.width / 2) as i16,
            y: (exit.y + exit.height / 2) as i16,
        };
        let mut state = AppState::new(SIZE);

        assert!(
            state
                .handle_pointer(pointer(PointerEventKind::Press, exit_point))
                .remote()
                .is_none()
        );
        assert!(
            state
                .handle_pointer(pointer(PointerEventKind::Release, remote_point))
                .remote()
                .is_none()
        );

        let down = state.handle_pointer(pointer(PointerEventKind::Press, remote_point));
        assert_eq!(
            down.remote().expect("remote down").kind(),
            PointerEventKind::Press
        );
        let cancelled = state.handle_pointer(pointer(PointerEventKind::Release, exit_point));
        assert_eq!(
            cancelled.remote(),
            Some(RemotePointerEvent {
                kind: PointerEventKind::Release,
                point: RemotePoint { x: SIZE.0, y: 1552 },
            })
        );
        assert_eq!(cancelled.activation(), None);
    }

    #[test]
    fn kindle_status_bar_cannot_start_a_remote_contact() {
        let mut state = AppState::new(SIZE);
        let status = PhysicalPoint { x: 100, y: 71 };
        let first = PhysicalPoint { x: 100, y: 72 };
        let down = state.handle_pointer(pointer(PointerEventKind::Press, status));
        assert_eq!(down.remote(), None);
        let up = state.handle_pointer(pointer(PointerEventKind::Release, first));
        assert_eq!(up.remote(), None);
        assert_eq!(up.activation(), None);
        let down = state.handle_pointer(pointer(PointerEventKind::Press, first));
        assert_eq!(down.remote().unwrap().point, RemotePoint { x: 100, y: 0 });
        let up = state.handle_pointer(pointer(PointerEventKind::Release, status));
        assert_eq!(up.remote().unwrap().point, RemotePoint { x: 1272, y: 1552 });
    }

    #[test]
    fn auxiliary_unmatched_and_repeated_contacts_do_not_create_remote_pairs() {
        let point = remote_point(SIZE);
        let mut state = AppState::new(SIZE);
        let auxiliary = |kind| PointerEvent {
            kind,
            detail: 6,
            point,
        };

        assert!(
            state
                .handle_pointer(auxiliary(PointerEventKind::Press))
                .remote()
                .is_none()
        );
        assert!(
            state
                .handle_pointer(auxiliary(PointerEventKind::Release))
                .remote()
                .is_none()
        );
        assert!(
            state
                .handle_pointer(pointer(PointerEventKind::Release, point))
                .remote()
                .is_none()
        );

        assert_eq!(
            state
                .handle_pointer(pointer(PointerEventKind::Press, point))
                .remote()
                .expect("initial remote down")
                .kind(),
            PointerEventKind::Press
        );
        let repeated = state.handle_pointer(pointer(PointerEventKind::Press, point));
        assert_eq!(
            repeated.remote(),
            Some(RemotePointerEvent {
                kind: PointerEventKind::Release,
                point: RemotePoint { x: SIZE.0, y: 1552 },
            })
        );
        let release = state.handle_pointer(pointer(PointerEventKind::Release, point));
        assert_eq!(release.remote(), None);
        assert_eq!(release.activation(), None);
    }
}
