use super::*;
use crate::shortcut::Shortcut;
use pinyin_profiles::Shortcuts;

#[test]
fn shell_order_states_and_bindings_match_dispatch() {
    let keys = Shortcuts {
        toggle_language: Some("Ctrl + Alt + J".into()),
        rare_character: None,
        handwriting: Some("Ctrl + Alt + H".into()),
        ..Shortcuts::default()
    };
    let bindings = Bindings::new(&keys);
    let mut state = MenuState {
        editable: true,
        modes: Modes {
            english: true,
            traditional: true,
            rare: true,
            ..Modes::default()
        },
        bindings: Some(bindings.clone()),
        ..MenuState::default()
    };
    let rows = state.rows();
    let sequence: Vec<_> = rows
        .iter()
        .map(|row| match row {
            Row::Item { action, .. } => Some(*action),
            _ => None,
        })
        .collect();
    use Action::*;
    assert_eq!(
        sequence,
        [
            Some(Account),
            Some(Language),
            Some(Punctuation),
            Some(Script),
            None,
            Some(Rare),
            Some(Handwriting),
            Some(Symbols),
            Some(Pending),
            Some(Settings)
        ]
    );
    assert!(matches!(rows[4], Row::Separator));
    assert!(
        matches!(&rows[1], Row::Item { selected: Some("英文"), shortcut: Some(key), .. } if key == "Ctrl + Alt + J")
    );
    assert!(matches!(
        &rows[3],
        Row::Item {
            selected: Some("繁体"),
            ..
        }
    ));
    assert!(matches!(
        &rows[5],
        Row::Item {
            selected: Some(""),
            shortcut: None,
            ..
        }
    ));
    for row in rows {
        if let Row::Item {
            action,
            shortcut: Some(label),
            ..
        } = row
        {
            assert_eq!(
                bindings.action(Shortcut::parse(&label).unwrap()),
                action.ui_action()
            );
        }
    }
    state.editable = false;
    let rows = state.rows();
    assert!(rows.iter().any(|row| matches!(row, Row::Hint)));
    for row in rows {
        if let Row::Item {
            action, enabled, ..
        } = row
        {
            assert_eq!(enabled, matches!(action, Account | Pending | Settings));
        }
    }
}
