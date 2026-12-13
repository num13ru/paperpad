use paperspoon::tui::app::TuiKey;
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyEventKind, KeyModifiers};

pub(super) fn translate_key(key: KeyEvent, editing: bool) -> Option<TuiKey> {
    if key.kind == KeyEventKind::Release
        || (key.kind == KeyEventKind::Repeat && key.code == KeyCode::Enter)
    {
        return None;
    }
    match key.code {
        KeyCode::Enter => Some(TuiKey::Enter),
        KeyCode::Esc => Some(TuiKey::Esc),
        KeyCode::Backspace => Some(TuiKey::Backspace),
        KeyCode::Tab => Some(if key.modifiers.contains(KeyModifiers::SHIFT) {
            TuiKey::TabBackward
        } else {
            TuiKey::TabForward
        }),
        KeyCode::BackTab => Some(TuiKey::TabBackward),
        KeyCode::Char(_) => translate_character(key, editing),
        other => navigation_key(other),
    }
}

fn navigation_key(code: KeyCode) -> Option<TuiKey> {
    match code {
        KeyCode::Up => Some(TuiKey::Up),
        KeyCode::Down => Some(TuiKey::Down),
        KeyCode::Left => Some(TuiKey::Left),
        KeyCode::Right => Some(TuiKey::Right),
        KeyCode::PageUp => Some(TuiKey::PageUp),
        KeyCode::PageDown => Some(TuiKey::PageDown),
        KeyCode::Home => Some(TuiKey::Home),
        KeyCode::End => Some(TuiKey::End),
        _ => None,
    }
}

fn translate_character(key: KeyEvent, editing: bool) -> Option<TuiKey> {
    match key.code {
        KeyCode::Char(_)
            if key
                .modifiers
                .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) =>
        {
            None
        }
        KeyCode::Char('f' | 'F') if !editing => Some(TuiKey::FollowToggle),
        KeyCode::Char('c' | 'C') if !editing && key.kind == KeyEventKind::Press => {
            Some(TuiKey::CopyLog)
        }
        KeyCode::Char('q' | 'Q') if !editing => Some(TuiKey::Quit),
        KeyCode::Char(character) => Some(TuiKey::Char(character)),
        _ => None,
    }
}

/// Handle Ctrl+C as a raw-mode key event: quit immediately regardless of
/// editor state.
pub(super) fn is_ctrl_c(key: KeyEvent) -> bool {
    key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn editing_preserves_shortcut_characters() {
        for (ch, shortcut) in [
            ('q', TuiKey::Quit),
            ('C', TuiKey::CopyLog),
            ('f', TuiKey::FollowToggle),
        ] {
            let key = KeyEvent::new(KeyCode::Char(ch), KeyModifiers::NONE);
            assert_eq!(translate_key(key, false), Some(shortcut));
            assert_eq!(translate_key(key, true), Some(TuiKey::Char(ch)));
        }
    }

    #[test]
    fn repeated_enter_and_key_releases_never_activate_controls() {
        let mut key = KeyEvent::new(KeyCode::Enter, KeyModifiers::NONE);
        assert_eq!(translate_key(key, false), Some(TuiKey::Enter));
        for kind in [KeyEventKind::Repeat, KeyEventKind::Release] {
            key.kind = kind;
            assert_eq!(translate_key(key, false), None);
        }
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert!(is_ctrl_c(ctrl_c));
        assert_eq!(translate_key(ctrl_c, true), None);
    }
}
