//! Connection status and the latest drawable frame for the preview window.

use std::path::Path;

use paperview::export::{export_source_png, source_png_filename};
use paperview::framebuffer::{ConversionError, PresentationBuffer, convert_frame};
use paperview::receiver::ReceivedFrame;
use paperview::viewport::{LETTERBOX_RGB, RenderError, ViewportState, render_view};
use paperview::worker::{ConnectionStatus, WorkerUpdates};

pub(crate) struct NetworkState {
    target_label: String,
    status: ConnectionStatus,
    frame: Option<PreviewFrame>,
}

impl NetworkState {
    pub(crate) fn new(target_label: String) -> Self {
        Self {
            target_label,
            status: ConnectionStatus::Connecting,
            frame: None,
        }
    }

    pub(crate) fn apply(&mut self, updates: WorkerUpdates) -> Result<bool, ConversionError> {
        if let Some(status) = updates.status {
            self.status = status;
        }
        let Some(frame) = updates.frame else {
            return Ok(false);
        };
        if let Some(preview) = &mut self.frame {
            preview.update(frame)?;
        } else {
            self.frame = Some(PreviewFrame::new(frame)?);
        }
        Ok(true)
    }

    pub(crate) fn is_connected(&self) -> bool {
        self.status == ConnectionStatus::Connected
    }

    pub(crate) fn frame_dimensions(&self) -> Option<(u16, u16)> {
        self.frame.as_ref().map(PreviewFrame::dimensions)
    }

    pub(crate) fn title(&self, view_label: &str) -> String {
        let status = match self.status {
            ConnectionStatus::Connecting => "connecting",
            ConnectionStatus::Connected => "connected",
            ConnectionStatus::Disconnected => "disconnected",
            ConnectionStatus::Error(_) => "error",
            ConnectionStatus::Stopped => "stopped",
        };
        let frame = self
            .frame
            .as_ref()
            .map_or_else(String::new, PreviewFrame::caption);
        format!(
            "PaperView — {status}{frame} — view {view_label} — {}",
            self.target_label
        )
    }

    pub(crate) fn draw(
        &self,
        viewport: ViewportState,
        width: u32,
        height: u32,
        target: &mut [u32],
    ) -> Result<(), RenderError> {
        if let Some(frame) = &self.frame {
            frame.draw(viewport, width, height, target)
        } else {
            target.fill(LETTERBOX_RGB);
            Ok(())
        }
    }

    pub(crate) fn save_source_frame(&self, directory: &Path) {
        if let Some(frame) = &self.frame {
            frame.save_to(directory);
        } else {
            eprintln!("paperview: cannot save source PNG before a valid frame is received");
        }
    }
}

struct PreviewFrame {
    source: ReceivedFrame,
    presentation: PresentationBuffer,
}

impl PreviewFrame {
    fn new(source: ReceivedFrame) -> Result<Self, ConversionError> {
        let presentation = convert_frame(source.frame())?;
        Ok(Self {
            source,
            presentation,
        })
    }

    fn update(&mut self, source: ReceivedFrame) -> Result<(), ConversionError> {
        self.presentation.update_from_frame(source.frame())?;
        self.source = source;
        Ok(())
    }

    fn dimensions(&self) -> (u16, u16) {
        (self.presentation.width(), self.presentation.height())
    }

    fn caption(&self) -> String {
        format!(
            " — frame {} {:?}",
            self.source.frame_id(),
            self.source.frame().pixel_format()
        )
    }

    fn draw(
        &self,
        viewport: ViewportState,
        width: u32,
        height: u32,
        target: &mut [u32],
    ) -> Result<(), RenderError> {
        render_view(viewport, &self.presentation, width, height, target)
    }

    fn save_to(&self, directory: &Path) {
        let frame_id = self.source.frame_id();
        let frame = self.source.frame();
        let path = directory.join(source_png_filename(frame_id, frame));
        match export_source_png(frame, &path) {
            Ok(()) => eprintln!(
                "paperview: saved source frame {frame_id} to {}",
                path.display()
            ),
            Err(error) => eprintln!("paperview: could not save source frame {frame_id}: {error}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::Cursor;

    use paper_protocol::{Gray8Frame, encode_v2_frame};
    use paperview::receiver::read_next_frame;

    use super::*;

    fn received_frame(frame_id: u64, luminance: u8) -> ReceivedFrame {
        let frame = Gray8Frame::new(2, 2, vec![luminance; 4]).expect("valid Gray8 frame");
        let encoded = encode_v2_frame(frame_id, &frame).expect("encode frame");
        read_next_frame(&mut Cursor::new(encoded), 2, 2)
            .expect("read frame")
            .expect("frame present")
    }

    #[test]
    fn network_state_retains_last_frame_across_errors_without_claiming_display() {
        let mut state = NetworkState::new("test endpoint".to_string());
        assert_eq!(state.frame_dimensions(), None);
        let mut target = [0; 4];
        state
            .draw(ViewportState::default(), 2, 2, &mut target)
            .expect("draw empty view");
        assert_eq!(target, [LETTERBOX_RGB; 4]);
        assert!(
            state
                .apply(WorkerUpdates {
                    status: Some(ConnectionStatus::Connected),
                    frame: Some(received_frame(7, 128)),
                })
                .expect("convert frame")
        );
        assert!(state.is_connected());
        assert!(state.title("fit").contains("connected"));
        assert!(state.title("fit").contains("frame 7 Gray8"));
        assert_eq!(state.frame_dimensions(), Some((2, 2)));

        assert!(
            state
                .apply(WorkerUpdates {
                    status: None,
                    frame: Some(received_frame(8, 75)),
                })
                .expect("reuse presentation buffer")
        );
        assert!(state.title("fit").contains("frame 8 Gray8"));

        assert!(
            !state
                .apply(WorkerUpdates {
                    status: Some(ConnectionStatus::Error("connection lost".to_string())),
                    frame: None,
                })
                .expect("status-only update")
        );
        assert!(!state.is_connected());
        assert!(state.title("fit").contains("error"));
        assert!(state.title("fit").contains("frame 8 Gray8"));
        state
            .draw(ViewportState::default(), 2, 2, &mut target)
            .expect("draw retained frame");
        assert_eq!(target, [0x004b_4b4b; 4]);
    }
}
