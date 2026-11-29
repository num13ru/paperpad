//! Editing and validation of typed operator commands.

use std::path::PathBuf;

use crate::now_playing_provider::FakeChange;
use crate::operator::{DiagnosticFrame, DiagnosticPattern, LiveCommand, OperatorCommand};

use super::{Effect, TuiApp, TuiKey};

// ---------- Editors ----------

#[derive(Clone, Debug, PartialEq)]
pub enum EditorKind {
    Viewport,
    /// Gray… — unsigned integer 0..=255.
    GrayValue,
    /// JPEG… — local path (spaces, Unicode).
    JpegPath,
    /// Seek… — finite nonnegative seconds.
    SeekSeconds,
}

#[derive(Clone, Debug, PartialEq)]
pub struct EditorState {
    pub kind: EditorKind,
    pub value: String,
}

impl TuiApp {
    pub(super) fn open_editor(&mut self, kind: EditorKind) {
        self.editor = Some(EditorState {
            kind,
            value: String::new(),
        });
    }

    // ---- editors ----

    pub(super) fn handle_editor_key(&mut self, key: TuiKey) -> Option<Effect> {
        let editor = self.editor.as_mut().unwrap();
        match key {
            TuiKey::Esc => {
                self.editor = None;
                Some(Effect::Status("Cancelled".to_string()))
            }
            TuiKey::Enter => self.confirm_editor(),
            TuiKey::Backspace => {
                editor.value.pop();
                None
            }
            TuiKey::Char(c) if !c.is_control() => {
                editor.value.push(c);
                None
            }
            _ => None,
        }
    }

    fn confirm_editor(&mut self) -> Option<Effect> {
        let editor = self.editor.as_ref()?;
        let kind = editor.kind.clone();
        let value = editor.value.trim().to_string();
        match kind {
            EditorKind::Viewport => {
                self.explicit_viewport = if value.is_empty() || value.eq_ignore_ascii_case("auto") {
                    None
                } else {
                    match crate::operator::parse_dimensions(&value) {
                        Ok(dimensions) => Some(dimensions),
                        Err(error) => return Some(Effect::Error(error)),
                    }
                };
                self.editor = None;
                Some(Effect::Status(self.viewport_label()))
            }
            EditorKind::GrayValue => {
                let parsed = value.parse::<u8>();
                let Ok(gray) = parsed else {
                    let err_value = value.clone();
                    self.editor = Some(EditorState {
                        kind: EditorKind::GrayValue,
                        value,
                    });
                    return Some(Effect::Error(format!(
                        "Invalid gray value '{err_value}'; expected an integer 0 through 255"
                    )));
                };
                self.editor = None;
                let (width, height) = match self.frame_dimensions() {
                    Some((w, h)) => (w, h),
                    None => {
                        return Some(Effect::Error(
                            "No active viewport; cannot send a Gray8 frame".to_string(),
                        ));
                    }
                };
                match DiagnosticFrame::new(DiagnosticPattern::Gray(gray), width, height) {
                    Ok(frame) => Some(Effect::Command(OperatorCommand::Frame(frame))),
                    Err(error) => Some(Effect::Error(error)),
                }
            }
            EditorKind::JpegPath => {
                if value.is_empty() {
                    self.editor = Some(EditorState {
                        kind: EditorKind::JpegPath,
                        value,
                    });
                    return Some(Effect::Error("JPEG path cannot be empty".to_string()));
                }
                self.editor = None;
                Some(Effect::Command(OperatorCommand::Jpeg(PathBuf::from(value))))
            }
            EditorKind::SeekSeconds => {
                let parsed = value
                    .parse::<f64>()
                    .ok()
                    .filter(|seconds| seconds.is_finite() && *seconds >= 0.0);
                let Some(seconds) = parsed else {
                    let err_value = value.clone();
                    self.editor = Some(EditorState {
                        kind: EditorKind::SeekSeconds,
                        value,
                    });
                    return Some(Effect::Error(format!(
                        "Invalid seek position '{err_value}'; expected finite nonnegative seconds"
                    )));
                };
                self.editor = None;
                Some(Effect::Command(OperatorCommand::LiveNowPlaying(
                    LiveCommand::Fake(FakeChange::Seek(seconds)),
                )))
            }
        }
    }
}
