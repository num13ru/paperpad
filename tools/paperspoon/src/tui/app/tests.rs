use super::*;
use crate::now_playing_provider::FakeChange;
use crate::operator::ProviderCommand;
use crate::operator_log::{Level, LogBuffer};
use std::path::PathBuf;

fn test_context() -> AppContext {
    AppContext {
        viewport: Some((16, 24)),
        fake_provider_enabled: true,
    }
}

fn app_with_context(context: AppContext) -> TuiApp {
    TuiApp::new(context)
}

fn focus_group(app: &mut TuiApp, group: usize) {
    for _ in 0..50 {
        if app.focus() == &Focus::Group(group) {
            return;
        }
        app.handle_key(TuiKey::TabForward);
    }
    panic!("did not reach group {group}");
}

fn select_button(app: &mut TuiApp, group: usize, button: usize) {
    for _ in 0..50 {
        if app.focus() != &Focus::Group(group) {
            app.handle_key(TuiKey::TabForward);
            continue;
        }
        let current = app.selected[group];
        if current == button {
            return;
        }
        app.handle_key(TuiKey::Right);
    }
    panic!("did not reach button {button} in group {group}");
}

#[test]
fn focus_cycles_through_groups_and_log() {
    let mut app = app_with_context(test_context());
    assert_eq!(app.focus(), &Focus::Group(0));
    app.handle_key(TuiKey::TabForward);
    assert_eq!(app.focus(), &Focus::Group(1));
    app.handle_key(TuiKey::TabBackward);
    assert_eq!(app.focus(), &Focus::Group(0));
    app.handle_key(TuiKey::TabBackward);
    assert_eq!(app.focus(), &Focus::Log);
    app.handle_key(TuiKey::TabForward);
    assert_eq!(app.focus(), &Focus::Group(0));
    // From Log, Shift+Tab stays on the Log.
    app.handle_key(TuiKey::TabBackward);
    assert_eq!(app.focus(), &Focus::Log);
}

#[test]
fn show_ui_dispatches_typed_application_frame() {
    let mut app = app_with_context(test_context());
    focus_group(&mut app, 0);
    let effect = app.handle_key(TuiKey::Enter).unwrap();
    let Effect::Command(OperatorCommand::ApplicationFrame { width, height }) = effect else {
        panic!("expected application frame command, got {effect:?}");
    };
    assert_eq!((width, height), (16, 24));
}

#[test]
fn show_ui_disabled_without_viewport() {
    let mut app = app_with_context(AppContext {
        viewport: None,
        fake_provider_enabled: true,
    });
    focus_group(&mut app, 0);
    let effect = app.handle_key(TuiKey::Enter).unwrap();
    assert!(matches!(effect, Effect::Status(_)));
}

#[test]
fn diagnostic_buttons_dispatch_validated_frames() {
    let mut app = app_with_context(test_context());
    select_button(&mut app, 1, 0); // White
    let effect = app.handle_key(TuiKey::Enter).unwrap();
    let Effect::Command(OperatorCommand::Frame(frame)) = effect else {
        panic!("expected diagnostic frame command, got {effect:?}");
    };
    assert_eq!(frame.pattern_name(), "white");
    assert_eq!(frame.dimensions(), (16, 24));
}

#[test]
fn gray_editor_flow_dispatches_gray_frame() {
    let mut app = app_with_context(test_context());
    select_button(&mut app, 2, 2); // Gray…
    let effect = app.handle_key(TuiKey::Enter).unwrap();
    assert!(matches!(effect, Effect::Status(_)));
    assert!(app.editor().is_some());
    app.handle_key(TuiKey::Char('1'));
    app.handle_key(TuiKey::Char('3'));
    app.handle_key(TuiKey::Char('2'));
    let effect = app.handle_key(TuiKey::Enter).unwrap();
    let Effect::Command(OperatorCommand::Frame(frame)) = effect else {
        panic!("expected diagnostic frame command, got {effect:?}");
    };
    assert_eq!(frame.pattern_name(), "gray");
    assert_eq!(frame.dimensions(), (16, 24));
    assert!(app.editor().is_none());
}

#[test]
fn gray_editor_rejects_invalid_values_without_closing() {
    let mut app = app_with_context(test_context());
    select_button(&mut app, 2, 2);
    app.handle_key(TuiKey::Enter);
    app.handle_key(TuiKey::Char('2'));
    app.handle_key(TuiKey::Char('5'));
    app.handle_key(TuiKey::Char('6'));
    let effect = app.handle_key(TuiKey::Enter).unwrap();
    assert!(matches!(effect, Effect::Error(_)));
    assert!(app.editor().is_some());
    assert_eq!(app.editor().unwrap().value, "256");
}

#[test]
fn gray_editor_esc_cancels() {
    let mut app = app_with_context(test_context());
    select_button(&mut app, 2, 2);
    app.handle_key(TuiKey::Enter);
    app.handle_key(TuiKey::Esc);
    assert!(app.editor().is_none());
}

#[test]
fn jpeg_editor_accepts_spaces_and_dispatches() {
    let mut app = app_with_context(test_context());
    select_button(&mut app, 3, 0);
    app.handle_key(TuiKey::Enter);
    for c in "image with spaces.jpg".chars() {
        app.handle_key(TuiKey::Char(c));
    }
    let effect = app.handle_key(TuiKey::Enter).unwrap();
    let Effect::Command(OperatorCommand::Jpeg(path)) = effect else {
        panic!("expected JPEG command, got {effect:?}");
    };
    assert_eq!(path, PathBuf::from("image with spaces.jpg"));
}

#[test]
fn seek_editor_dispatches_fake_seek() {
    let mut app = app_with_context(test_context());
    select_button(&mut app, 6, 3); // Seek…
    app.handle_key(TuiKey::Enter);
    for c in "15".chars() {
        app.handle_key(TuiKey::Char(c));
    }
    let effect = app.handle_key(TuiKey::Enter).unwrap();
    let Effect::Command(OperatorCommand::Provider(ProviderCommand::Fake(FakeChange::Seek(
        seconds,
    )))) = effect
    else {
        panic!("expected fake seek command, got {effect:?}");
    };
    assert_eq!(seconds, 15.0);
}

#[test]
fn normal_mode_skips_both_provider_groups() {
    let mut app = TuiApp::new(AppContext::default());
    assert_eq!(
        app.groups
            .iter()
            .map(|g| g.title.as_str())
            .collect::<Vec<_>>(),
        ["Application", "Diagnostic", "Gray8", "Images", "Video"]
    );
    focus_group(&mut app, 4);
    app.handle_key(TuiKey::TabForward);
    assert_eq!(app.focus(), &Focus::Log);
    assert!(app.click_button(5, 0).is_none());
    assert!(app.click_button(6, 0).is_none());
}

#[test]
fn provider_controls_do_not_require_a_display() {
    let mut app = TuiApp::new(AppContext {
        viewport: None,
        fake_provider_enabled: true,
    });
    for (index, command) in [ProviderCommand::Status, ProviderCommand::Refresh]
        .into_iter()
        .enumerate()
    {
        select_button(&mut app, 4, index);
        let Some(Effect::Command(actual)) = app.handle_key(TuiKey::Enter) else {
            panic!()
        };
        assert_eq!(actual, OperatorCommand::Provider(command));
        assert!(!actual.requires_target());
    }
}

#[test]
fn quit_key_returns_quit_effect() {
    let mut app = app_with_context(test_context());
    let effect = app.handle_key(TuiKey::Quit);
    assert!(matches!(effect, Some(Effect::Quit)));
}

#[test]
fn log_focus_page_up_pauses_and_end_resumes() {
    let buffer = LogBuffer::new();
    for index in 0..100 {
        buffer.push_str(Level::Info, &format!("record {index}"));
    }
    let mut app = app_with_context(test_context());
    app.set_visible_rows(10);
    app.set_header("PaperSpoon", "");
    app.handle_key(TuiKey::TabForward); // group 0 => group 1 … cycle to Log
    // cycle until Log
    for _ in 0..10 {
        if app.focus() == &Focus::Log {
            break;
        }
        app.handle_key(TuiKey::TabForward);
    }
    assert_eq!(app.focus(), &Focus::Log);

    // initial: follow
    let window = app.log_window(&buffer);
    app.observe_log(&window);
    assert!(app.follow());

    app.handle_key(TuiKey::PageUp);
    assert!(!app.follow());
    let window = app.log_window(&buffer);
    app.observe_log(&window);
    let paused_start = window.start_id;
    assert!(paused_start > 0);

    app.handle_key(TuiKey::End);
    assert!(app.follow());
}

#[test]
fn log_follow_and_unseen_count_are_reported() {
    let buffer = LogBuffer::new();
    for index in 0..50 {
        buffer.push_str(Level::Info, &format!("record {index}"));
    }
    let mut app = app_with_context(test_context());
    app.set_visible_rows(10);
    let window = app.log_window(&buffer);
    app.observe_log(&window);
    assert_eq!(app.unseen(), 0);

    // Pause at the top of the buffer, then add records.
    app.handle_key(TuiKey::Home);
    assert!(!app.follow());
    for index in 50..60 {
        buffer.push_str(Level::Info, &format!("record {index}"));
    }
    let window = app.log_window(&buffer);
    app.observe_log(&window);
    assert!(app.unseen() > 0);
}

#[test]
fn eviction_clamps_anchor_forward() {
    let buffer = LogBuffer::new();
    for index in 0..5005 {
        buffer.push_str(Level::Info, &format!("record {index}"));
    }
    let mut app = app_with_context(test_context());
    app.set_visible_rows(10);
    app.handle_key(TuiKey::Home);
    let window = app.log_window(&buffer);
    app.observe_log(&window);
    // Anchor was 0; after eviction, it clamps to the first retained id.
    assert!(app.anchor_id >= 5);
}

#[test]
fn view_builds_groups_and_selection_markers() {
    let buffer = LogBuffer::new();
    buffer.push_str(Level::Info, "log record");
    let mut app = app_with_context(test_context());
    app.set_visible_rows(10);
    focus_group(&mut app, 0);
    let view = app.view(app.log_window(&buffer));
    assert_eq!(view.groups.len(), 7);
    assert_eq!(view.groups[5].title, "Video");
    assert_eq!(view.focused_group, Some(0));
    assert_eq!(view.selected_button, 0);
    let first_group = &view.groups[0];
    let button = &first_group.buttons[0];
    assert!(button.enabled);
    assert_eq!(button.label, "Show UI");
}
