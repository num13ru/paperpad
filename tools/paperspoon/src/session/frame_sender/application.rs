//! Sending application frames and keeping input aligned with the visible viewport.

use paper_protocol::{PixelFormat, encode_v2_frame};
use paperspoon::application_input::ApplicationInput;
use paperspoon::application_renderer::ApplicationRenderer;
use paperspoon::application_ui::ApplicationUi;

use crate::session::server::FrameTarget;

use super::{ApplicationSend, AuthoritativeFrame, FrameSender, FrameSenderState, SentFrame};

pub(crate) fn matching_application_viewport(
    reported_viewport: (u16, u16),
    rendered_application_viewport: Option<(u16, u16)>,
) -> Option<(u16, u16)> {
    rendered_application_viewport.filter(|viewport| *viewport == reported_viewport)
}

pub(crate) fn replace_application_frame(
    frame_sender: &FrameSender,
    ui: &mut ApplicationUi,
    input: &mut ApplicationInput,
    rendered_viewport: &mut Option<(u16, u16)>,
    viewport: (u16, u16),
) -> Result<Option<SentFrame>, String> {
    *rendered_viewport = None;
    input.set_viewport(ui, None);
    let sent = frame_sender.send_application_for_viewport_change(ui, viewport)?;
    if sent.is_some() {
        *rendered_viewport = Some(viewport);
        input.set_viewport(ui, Some(viewport));
    }
    Ok(sent)
}

impl FrameSender {
    fn application_visible(&self, state: &FrameSenderState) -> bool {
        matches!(
            state.authoritative,
            Some(AuthoritativeFrame::Application { .. })
        )
    }

    pub(crate) fn feedback(
        &self,
        ui: &ApplicationUi,
        viewport: (u16, u16),
    ) -> Result<ApplicationSend, String> {
        let mut state = self.state.lock().expect("frame sender lock");
        let Some((target, _)) = &state.application_display else {
            return Ok(ApplicationSend::NoConnection);
        };
        if !self.application_visible(&state) || target.viewport() != viewport {
            return Ok(ApplicationSend::Unchanged);
        }
        let expected = target.clone();
        self.send_application_locked(&mut state, ui, viewport, true, Some(&expected))
    }
    pub(crate) fn player_target(&self) -> Option<(FrameTarget, u64, u64)> {
        let state = self.state.lock().unwrap();
        if !self.application_visible(&state) {
            return None;
        }
        let (target, ui) = state.application_display.as_ref()?;
        let revision = ui.player_revision()?;
        self.frame_target(PixelFormat::Mono1)
            .ok()?
            .is_same(target)
            .then(|| (target.clone(), revision, state.application_epoch))
    }
    pub(crate) fn presented(&self, viewport: (u16, u16)) -> Option<ApplicationUi> {
        let state = self.state.lock().unwrap();
        let (target, ui) = state.application_display.as_ref()?;
        if !self.application_visible(&state)
            || viewport != target.viewport()
            || !self.frame_target(PixelFormat::Mono1).ok()?.is_same(target)
        {
            return None;
        }
        Some(ui.clone())
    }
    /// Replay only the current application presentation, including its press feedback.
    /// A cosmetic update never publishes a viewport change to the input tracker.
    pub(crate) fn refresh_deck(&self) -> Result<ApplicationSend, String> {
        let mut state = self.state.lock().expect("frame sender lock");
        let Some(AuthoritativeFrame::Application { viewport }) = state.authoritative else {
            return Ok(ApplicationSend::Unchanged);
        };
        let Some((target, ui)) = state.application_display.clone() else {
            return Ok(ApplicationSend::NoConnection);
        };
        if viewport != target.viewport() {
            return Ok(ApplicationSend::Unchanged);
        }
        if !self
            .frame_target(PixelFormat::Mono1)
            .is_ok_and(|now| now.is_same(&target))
        {
            return Ok(ApplicationSend::NoConnection);
        }
        self.send_application_locked(&mut state, &ui, target.viewport(), true, Some(&target))
    }

    #[cfg(test)]
    pub(crate) fn send_application(
        &self,
        ui: &ApplicationUi,
        viewport: (u16, u16),
    ) -> Result<ApplicationSend, String> {
        self.send_application_to(ui, viewport, None)
    }

    pub(crate) fn send_application_to(
        &self,
        ui: &ApplicationUi,
        viewport: (u16, u16),
        target: Option<&FrameTarget>,
    ) -> Result<ApplicationSend, String> {
        let mut state = self.state.lock().expect("frame sender lock");
        self.send_application_locked(&mut state, ui, viewport, true, target)
    }

    pub(crate) fn send_application_locked(
        &self,
        state: &mut FrameSenderState,
        ui: &ApplicationUi,
        viewport: (u16, u16),
        suppress_unchanged: bool,
        target: Option<&FrameTarget>,
    ) -> Result<ApplicationSend, String> {
        if state.application_renderer.is_none() {
            state.application_renderer = Some(ApplicationRenderer::new()?);
        }
        let ui = ui.latest();
        let candidate = state
            .application_renderer
            .as_mut()
            .ok_or_else(|| "application renderer initialization was lost".to_string())?
            .render_bounded(&ui, viewport.0, viewport.1)?;
        if !self.current.is_active() {
            return Ok(ApplicationSend::NoConnection);
        }
        if suppress_unchanged
            && target.is_none_or(|expected| {
                self.frame_target(PixelFormat::Mono1)
                    .is_ok_and(|target| expected.is_same(&target))
            })
            && matches!(
                state.authoritative.as_ref(),
                Some(AuthoritativeFrame::Application { viewport: current }) if *current == viewport
            )
            && state.last_application_frame.as_ref() == Some(&candidate)
        {
            if let Some((_, presented)) = &mut state.application_display {
                *presented = ui
            }
            return Ok(ApplicationSend::Unchanged);
        }
        let display = self.frame_target(PixelFormat::Mono1).ok();
        let continuing = self.application_visible(state)
            && state
                .application_display
                .as_ref()
                .zip(display.as_ref())
                .is_some_and(|((old, _), new)| old.is_same(new));
        let sent = self.send_locked(
            state,
            PixelFormat::Mono1,
            target,
            |frame_id| {
                encode_v2_frame(frame_id, &candidate)
                    .map_err(|error| format!("failed to encode application frame: {error}"))
            },
            Some(AuthoritativeFrame::Application { viewport }),
        )?;
        match sent {
            Some(sent) => {
                if !continuing {
                    state.application_epoch = sent.frame_id;
                }
                state.application_display = display.map(|target| (target, ui.clone()));
                state.last_application_frame = Some(candidate);
                Ok(ApplicationSend::Sent(sent))
            }
            None => Ok(ApplicationSend::NoConnection),
        }
    }

    pub(crate) fn send_application_for_viewport_change(
        &self,
        ui: &ApplicationUi,
        viewport: (u16, u16),
    ) -> Result<Option<SentFrame>, String> {
        let mut state = self.state.lock().expect("frame sender lock");
        state.last_application_frame = None;
        match self.send_application_locked(&mut state, ui, viewport, false, None)? {
            ApplicationSend::Sent(sent) => Ok(Some(sent)),
            ApplicationSend::NoConnection => Ok(None),
            ApplicationSend::Unchanged => {
                Err("viewport replacement was unexpectedly suppressed".to_string())
            }
        }
    }
}
