//! Pure application state for the Ratatui operator console.
//!
//! Owns focus, button selection, editors, log viewport state and typed
//! command construction. Owns NO terminal state, NO dispatch and NO log
//! buffer; the binary drives it and executes the returned effects through
//! the shared dispatcher.

mod controls;
mod editor;

pub use controls::{Button, ButtonKind, Group};
pub use editor::{EditorKind, EditorState};

use crate::operator::{DiagnosticFrame, LiveCommand, OperatorCommand, VideoCommand};
use crate::operator_log::{LogBuffer, LogPosition, LogWindow};
use crate::tui::log_selection::{LogPoint, LogSelection};

// ---------- Keys ----------

/// Terminal-independent key input. The binary translates crossterm events
/// into this enum at the edge; everything else stays free of terminal crates.
#[derive(Clone, Debug, PartialEq)]
pub enum TuiKey {
    TabForward,
    TabBackward,
    Up,
    Down,
    Left,
    Right,
    PageUp,
    PageDown,
    Home,
    End,
    Enter,
    Esc,
    Backspace,
    Char(char),
    CopyLog,
    /// Toggle follow-tail of the log.
    FollowToggle,
    /// Non-editing quit shortcut (q/Q).
    Quit,
}

// ---------- Focus ----------

#[derive(Clone, Debug, PartialEq)]
pub enum Focus {
    /// The log pane.
    Log,
    /// An action group, by index.
    Group(usize),
}

// ---------- Effects ----------

#[derive(Clone, Debug, PartialEq)]
pub enum Effect {
    /// The operator pressed Q. Main should shut down.
    Quit,
    /// A validated, typed command ready for the shared dispatcher.
    Command(OperatorCommand),
    CopyLog(LogSelection),
    /// A message to log as an operator error.
    Error(String),
    /// A compact status update for the footer line.
    Status(String),
}

/// Runtime context the app needs to decide availability.
#[derive(Clone, Debug, Default, Eq, PartialEq)]
pub struct AppContext {
    /// Negotiated remote viewport in Auto mode; None when disconnected.
    pub viewport: Option<(u16, u16)>,
    /// Whether the selected live provider is a fake provider.
    pub fake_provider_enabled: bool,
}

// ---------- App ----------

pub struct TuiApp {
    context: AppContext,
    formats: Option<paper_protocol::V2PixelFormats>,
    explicit_viewport: Option<(u16, u16)>,
    groups: Vec<Group>,
    focus: Focus,
    selected: Vec<usize>,
    editor: Option<EditorState>,
    /// False = viewport paused; anchor_id is the first visible record id.
    follow: bool,
    anchor_id: u64,
    first_id: u64,
    next_id: u64,
    unseen: u64,
    log_column: u16,
    log_selection: Option<LogSelection>,
    drag_anchor: Option<LogPoint>,
    visible_rows: usize,
    /// Footer status line.
    status: String,
    /// Header bar text (left and right sides plus subtitle line).
    header_left: String,
    header_right: String,
    header_subtitle: String,
}

impl TuiApp {
    pub fn new(context: AppContext) -> Self {
        let groups = Self::build_groups();
        let selected = vec![0; groups.len()];
        Self {
            formats: context.viewport.map(|_| {
                paper_protocol::V2PixelFormats::MONO1.with(paper_protocol::PixelFormat::Gray8)
            }),
            context,
            explicit_viewport: None,
            groups,
            focus: Focus::Group(0),
            selected,
            editor: None,
            follow: true,
            anchor_id: 0,
            first_id: 0,
            next_id: 0,
            unseen: 0,
            log_column: 0,
            log_selection: None,
            drag_anchor: None,
            visible_rows: 1,
            status: "Ready".to_string(),
            header_left: "PaperSpoon".to_string(),
            header_right: "".to_string(),
            header_subtitle: "".to_string(),
        }
    }

    // ---- runtime context ----

    pub fn set_display(&mut self, display: Option<((u16, u16), paper_protocol::V2PixelFormats)>) {
        self.context.viewport = display.map(|(viewport, _)| viewport);
        self.formats = display.map(|(_, formats)| formats);
    }

    fn frame_dimensions(&self) -> Option<(u16, u16)> {
        self.explicit_viewport.or(self.context.viewport)
    }

    pub fn set_fake_provider_enabled(&mut self, enabled: bool) {
        self.context.fake_provider_enabled = enabled;
    }

    pub fn set_header(&mut self, left: impl Into<String>, right: impl Into<String>) {
        self.header_left = left.into();
        self.header_right = right.into();
    }

    pub fn set_subtitle(&mut self, subtitle: impl Into<String>) {
        self.header_subtitle = subtitle.into();
    }

    pub fn set_status(&mut self, status: impl Into<String>) {
        self.status = status.into();
    }

    pub fn set_visible_rows(&mut self, rows: u16) {
        self.visible_rows = rows as usize;
    }

    // ---- log window observation ----

    /// Observe the latest emitted log window and derive unseen/eviction state.
    /// Call once per render.
    pub fn observe_log(&mut self, window: &LogWindow) {
        self.first_id = window.first_id;
        self.next_id = window.next_id;

        if self.follow {
            self.unseen = 0;
            return;
        }

        // Anchor eviction: if the visible records now start later than the
        // stored anchor, clamp it forward instead of resurrecting a stale id.
        if window.start_id != self.anchor_id {
            self.anchor_id = window.start_id;
        }

        let visible_end = window.start_id.saturating_add(window.records.len() as u64);
        self.unseen = self.next_id.saturating_sub(visible_end);
    }

    // ---- button availability ----

    fn button_enabled(&self, kind: &ButtonKind) -> bool {
        use paper_protocol::PixelFormat;
        let supports = |format| self.formats.is_some_and(|formats| formats.supports(format));
        match kind {
            ButtonKind::Viewport => true,
            ButtonKind::Diagnostic(pattern) => {
                self.frame_dimensions().is_some() && supports(pattern.pixel_format())
            }
            ButtonKind::Application => {
                self.frame_dimensions().is_some() && supports(PixelFormat::Mono1)
            }
            ButtonKind::GrayEditor => {
                self.frame_dimensions().is_some() && supports(PixelFormat::Gray8)
            }
            ButtonKind::JpegEditor => supports(PixelFormat::Gray8),
            ButtonKind::NowPlaying => cfg!(target_os = "macos") && supports(PixelFormat::Gray8),
            ButtonKind::Live(LiveCommand::Fake(_)) => self.context.fake_provider_enabled,
            ButtonKind::Live(_) => true,
            ButtonKind::Video(VideoCommand::PlayBayer | VideoCommand::PlayThreshold) => {
                supports(PixelFormat::Mono1)
            }
            ButtonKind::Video(_) => true,
            ButtonKind::SeekEditor => self.context.fake_provider_enabled,
        }
    }

    fn selected_button_enabled(&self, group_index: usize, button_index: usize) -> bool {
        self.groups
            .get(group_index)
            .and_then(|group| group.buttons.get(button_index))
            .is_some_and(|button| self.button_enabled(&button.kind))
    }

    // ---- navigation ----

    fn next_focus(&mut self, forward: bool) {
        let last = self.groups.len().saturating_sub(1);
        let current = self.focus.clone();
        self.focus = match (current, forward) {
            (Focus::Log, true) => Focus::Group(0),
            (Focus::Log, false) => Focus::Group(last),
            (Focus::Group(i), true) => {
                if i >= last {
                    Focus::Log
                } else {
                    Focus::Group(i + 1)
                }
            }
            (Focus::Group(0), false) => Focus::Log,
            (Focus::Group(i), false) => Focus::Group(i - 1),
        };
    }

    fn navigate(&mut self, delta: i64) {
        match self.focus {
            Focus::Log => {
                self.scroll_log(delta);
            }
            Focus::Group(i) => {
                let buttons = self.groups[i].buttons.len();
                if buttons == 0 {
                    return;
                }
                let mut candidate = self.selected[i] as i64;
                for _ in 0..buttons {
                    candidate = (candidate + delta).rem_euclid(buttons as i64);
                    if self.selected_button_enabled(i, candidate as usize) {
                        self.selected[i] = candidate as usize;
                        return;
                    }
                }
                // No enabled button reachable; keep the current selection.
            }
        }
    }

    fn scroll_log(&mut self, delta: i64) {
        if delta == 0 {
            return;
        }
        let rows = self.visible_rows.max(1) as i64;
        let max_start = self.next_id.saturating_sub(rows as u64) as i64;
        let start = if self.follow {
            max_start
        } else {
            self.anchor_id as i64
        };
        let new_start =
            (start + delta).clamp(self.first_id as i64, max_start.max(self.first_id as i64));
        let wants_follow = new_start + rows >= self.next_id as i64 && self.next_id > 0;
        self.anchor_id = new_start as u64;
        self.follow = wants_follow;
        if self.follow {
            self.anchor_id = 0;
            self.unseen = 0;
        }
    }

    fn log_home(&mut self) {
        self.follow = false;
        self.anchor_id = self.first_id;
    }

    fn log_end(&mut self) {
        self.follow = true;
        self.anchor_id = 0;
        self.unseen = 0;
    }

    fn toggle_follow(&mut self) {
        if self.follow {
            self.follow = false;
            let rows = self.visible_rows.max(1);
            self.anchor_id = self.next_id.saturating_sub(rows as u64);
        } else {
            self.log_end();
        }
    }

    fn activate(&mut self) -> Option<Effect> {
        match self.focus {
            Focus::Log => None,
            Focus::Group(i) => {
                let button_index = self.selected[i];
                if !self.selected_button_enabled(i, button_index) {
                    return Some(Effect::Status("Action disabled".to_string()));
                }
                let kind = self.groups[i].buttons[button_index].kind.clone();
                self.dispatch(kind)
            }
        }
    }

    pub fn click_button(&mut self, group: usize, button: usize) -> Option<Effect> {
        if self.editor.is_some() || !self.selected_button_enabled(group, button) {
            return None;
        }
        self.focus = Focus::Group(group);
        self.selected[group] = button;
        self.activate()
    }

    pub fn scroll_log_by(&mut self, rows: i64) {
        self.scroll_log(rows);
    }

    pub fn begin_log_selection(&mut self, point: LogPoint, first_visible: u64) {
        if self.editor.is_none() {
            self.focus = Focus::Log;
            self.follow = false;
            self.anchor_id = first_visible;
            self.drag_anchor = Some(point);
            self.log_selection = None;
        }
    }

    pub fn extend_log_selection(&mut self, point: LogPoint) {
        if let Some(anchor) = self.drag_anchor {
            self.log_selection = (anchor != point).then(|| LogSelection::new(anchor, point));
        }
    }

    pub fn finish_log_selection(&mut self) {
        self.drag_anchor = None;
    }

    fn dispatch(&mut self, kind: ButtonKind) -> Option<Effect> {
        match kind {
            ButtonKind::Viewport => {
                self.open_editor(EditorKind::Viewport);
                Some(Effect::Status("Viewport: WIDTHxHEIGHT or Auto".into()))
            }
            ButtonKind::Diagnostic(pattern) => {
                let (width, height) = match self.frame_dimensions() {
                    Some((w, h)) => (w, h),
                    None => {
                        return Some(Effect::Error(
                            "No active viewport; cannot send a dimension-dependent frame"
                                .to_string(),
                        ));
                    }
                };
                match DiagnosticFrame::new(pattern, width, height) {
                    Ok(frame) => Some(Effect::Command(OperatorCommand::Frame(frame))),
                    Err(error) => Some(Effect::Error(error)),
                }
            }
            ButtonKind::Application => {
                let (width, height) = match self.frame_dimensions() {
                    Some((w, h)) => (w, h),
                    None => {
                        return Some(Effect::Error(
                            "No active viewport; cannot send the application frame".to_string(),
                        ));
                    }
                };
                match OperatorCommand::application_frame(width, height) {
                    Ok(command) => Some(Effect::Command(command)),
                    Err(error) => Some(Effect::Error(error)),
                }
            }
            ButtonKind::GrayEditor => {
                self.open_editor(EditorKind::GrayValue);
                Some(Effect::Status(
                    "Enter gray value 0-255 — Enter to send, Esc to cancel".to_string(),
                ))
            }
            ButtonKind::JpegEditor => {
                self.open_editor(EditorKind::JpegPath);
                Some(Effect::Status(
                    "Enter JPEG path — Enter to send, Esc to cancel".to_string(),
                ))
            }
            ButtonKind::NowPlaying => Some(Effect::Command(OperatorCommand::NowPlaying)),
            ButtonKind::Video(command) => Some(Effect::Command(OperatorCommand::Video(command))),
            ButtonKind::Live(command) => {
                if matches!(command, LiveCommand::Fake(_)) && !self.context.fake_provider_enabled {
                    return Some(Effect::Error(
                        "Fake provider actions are only available with --now-playing-fake"
                            .to_string(),
                    ));
                }
                Some(Effect::Command(OperatorCommand::LiveNowPlaying(command)))
            }
            ButtonKind::SeekEditor => {
                if !self.context.fake_provider_enabled {
                    return Some(Effect::Error(
                        "Fake provider actions are only available with --now-playing-fake"
                            .to_string(),
                    ));
                }
                self.open_editor(EditorKind::SeekSeconds);
                Some(Effect::Status(
                    "Enter seek position in seconds — Enter to send, Esc to cancel".to_string(),
                ))
            }
        }
    }

    // ---- keys ----

    pub fn handle_key(&mut self, key: TuiKey) -> Option<Effect> {
        if self.editor.is_some() {
            return self.handle_editor_key(key);
        }

        match key {
            TuiKey::Quit => return Some(Effect::Quit),
            TuiKey::CopyLog if self.focus == Focus::Log => {
                return Some(self.log_selection.map_or_else(
                    || Effect::Status("Drag across the log to select text".into()),
                    Effect::CopyLog,
                ));
            }
            TuiKey::Esc => {
                self.finish_log_selection();
                self.log_selection = None;
            }
            TuiKey::TabForward => self.next_focus(true),
            TuiKey::TabBackward => self.next_focus(false),
            TuiKey::Left if self.focus == Focus::Log => {
                self.log_column = self.log_column.saturating_sub(8);
            }
            TuiKey::Right if self.focus == Focus::Log => {
                self.log_column = self.log_column.saturating_add(8);
            }
            TuiKey::Up | TuiKey::Left => self.navigate(-1),
            TuiKey::Down | TuiKey::Right => self.navigate(1),
            TuiKey::PageUp => self.scroll_log(-(self.visible_rows.max(1) as i64)),
            TuiKey::PageDown => self.scroll_log(self.visible_rows.max(1) as i64),
            TuiKey::Home => self.log_home(),
            TuiKey::End => self.log_end(),
            TuiKey::FollowToggle => self.toggle_follow(),
            TuiKey::Enter => return self.activate(),
            _ => {}
        }
        None
    }

    // ---- views ----

    fn viewport_label(&self) -> String {
        self.explicit_viewport.map_or_else(
            || "Viewport: Auto".into(),
            |(width, height)| format!("Viewport: {width}x{height}"),
        )
    }

    pub fn resize_log(&mut self, area: ratatui::layout::Rect) {
        self.set_visible_rows(crate::tui::view::log_rows(area, self.groups.len()));
    }

    /// Build the pure view data model for one frame.
    pub fn view(&self, window: LogWindow) -> crate::tui::view::TuiView<'_> {
        let records: Vec<String> = window
            .records
            .into_iter()
            .map(|record| record.message)
            .collect();
        let (focused_group, selected_button) = match self.focus {
            Focus::Log => (None, 0),
            Focus::Group(i) => (Some(i), self.selected[i]),
        };
        crate::tui::view::TuiView {
            header_left: &self.header_left,
            header_right: &self.header_right,
            header_subtitle: &self.header_subtitle,
            records,
            first_visible_record: window.start_id,
            log_selection: self.log_selection,
            follow: self.follow,
            unseen: self.unseen,
            log_column: self.log_column,
            evicted: window.first_id,
            dropped: window.dropped,
            groups: self
                .groups
                .iter()
                .enumerate()
                .map(|(index, group)| crate::tui::view::GroupSpec {
                    title: group.title.clone(),
                    buttons: group
                        .buttons
                        .iter()
                        .enumerate()
                        .map(|(button_index, button)| crate::tui::view::ButtonSpec {
                            label: if matches!(button.kind, ButtonKind::Viewport) {
                                self.viewport_label()
                            } else {
                                button.label.clone()
                            },
                            enabled: self.selected_button_enabled(index, button_index),
                        })
                        .collect(),
                })
                .collect(),
            status: &self.status,
            editor: self.editor.as_ref().map(|editor| editor.value.as_str()),
            hints: match self.focus {
                Focus::Log => "Drag: select  C: copy  Esc: clear  F: follow  Q: quit",
                Focus::Group(_) => "Tab: group  Arrows: select  Enter: run  F: follow  Q: quit",
            },
            focused_group,
            selected_button,
        }
    }

    /// The app's current log window, e.g. for status-line signals.
    pub fn log_window(&self, buffer: &LogBuffer) -> LogWindow {
        let position = if self.follow {
            LogPosition::Follow
        } else {
            LogPosition::From(self.anchor_id)
        };
        buffer.window(position, self.visible_rows.max(1))
    }

    pub fn editor(&self) -> Option<&EditorState> {
        self.editor.as_ref()
    }

    pub fn is_editing(&self) -> bool {
        self.editor.is_some()
    }

    pub fn focus(&self) -> &Focus {
        &self.focus
    }

    pub fn follow(&self) -> bool {
        self.follow
    }

    pub fn unseen(&self) -> u64 {
        self.unseen
    }

    pub fn status(&self) -> &str {
        &self.status
    }
}

#[cfg(test)]
mod tests;
