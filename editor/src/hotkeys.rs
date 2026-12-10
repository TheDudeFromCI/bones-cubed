//! The shortcuts dialog: every key and mouse control of the editor.

use bevy::prelude::*;
use neko_maid::NekoFocus;
use neko_maid::prelude::*;

use crate::document::{Dialog, Editor};

/// The key that opens and closes the dialog.
pub(crate) const HOTKEYS_KEY: KeyCode = KeyCode::F1;

/// The editor's shortcuts by section: `(section, [(keys, action)])`.
pub(crate) const HOTKEYS: &[(&str, &[(&str, &str)])] = &[
    (
        "General",
        &[
            ("F1", "Show or hide this list"),
            ("Ctrl+S", "Save the open world or schematic"),
            ("Ctrl+Z", "Undo"),
            ("Ctrl+Shift+Z or Ctrl+Y", "Redo"),
            (
                "Escape",
                "Cancel a drag, clear the selection or close a panel",
            ),
        ],
    ),
    (
        "Modes and brushes",
        &[
            ("B", "Place mode"),
            ("E", "Erase mode"),
            ("P", "Paint mode"),
            ("M", "Select mode"),
            ("Hold Shift", "Erase with the current brush or tool"),
            ("Scroll while dragging", "Raise or lower the dragged shape"),
            (
                "[ and ]",
                "Line thickness, or turn a fixed actor left or right",
            ),
            (
                "Ctrl+scroll while drawing a line",
                "Raise or lower both ends",
            ),
        ],
    ),
    (
        "Blocks",
        &[
            ("R", "Turn the hovered block around Y"),
            ("Shift+R", "Turn the hovered block around X"),
            ("Ctrl+R", "Turn the hovered block around Z"),
            ("Ctrl+click", "Apply the shape tool's settings to a block"),
            (
                "Ctrl+D",
                "Bookmark the selected block, or remove its bookmark",
            ),
        ],
    ),
    (
        "Rotate block tool",
        &[
            ("Click", "Quarter turn around Y"),
            ("Shift+click", "Quarter turn around X"),
            ("Ctrl+click", "Quarter turn around Z"),
            ("Alt+click", "Turn the other way"),
            ("H+click", "Half turn"),
        ],
    ),
    (
        "Selection and paste",
        &[
            ("Ctrl+C", "Copy the selection"),
            ("Ctrl+V", "Paste"),
            ("G", "Move the selection"),
            ("Enter", "Confirm the paste or move"),
            ("Escape or Ctrl+Z", "Cancel the paste or move"),
            ("Drag an arrow", "Move the selection or paste"),
            (
                "Click a ring",
                "Turn the selection, paste or inspected block",
            ),
            ("Alt+click a ring", "Turn the other way"),
            (
                "Click a mirror plate",
                "Mirror the selection, paste or inspected block",
            ),
        ],
    ),
    (
        "Layer Slice",
        &[("Up and Down", "Move the slice one block")],
    ),
    (
        "Camera",
        &[
            ("W and S", "Fly forward and backward"),
            ("A and D", "Fly left and right"),
            ("Space and Q", "Rise and descend"),
            ("Hold Alt", "Fly three times faster"),
            ("Right drag", "Pan"),
            ("Middle drag", "Orbit"),
            ("Scroll", "Zoom"),
        ],
    ),
];

/// The shortcuts for the dialog:
/// `[{ name, keys: [{ keys, action }] }]`.
pub(crate) fn hotkeys_value() -> Value {
    Value::list(HOTKEYS.iter().map(|(name, keys)| {
        Value::dict([
            ("name", Value::from(*name)),
            (
                "keys",
                Value::list(keys.iter().map(|(keys, action)| {
                    Value::dict([
                        ("keys", Value::from(*keys)),
                        ("action", Value::from(*action)),
                    ])
                })),
            ),
        ])
    }))
}

/// Opens the dialog with its button or F1, and closes it with Close, F1 or
/// Escape. Runs after the tools, so the key that closes it does nothing else.
pub(crate) fn hotkey_dialog(
    mut events: MessageReader<NekoEvent>,
    keys: Res<ButtonInput<KeyCode>>,
    focus: Res<NekoFocus>,
    mut editor: ResMut<Editor>,
    mut toolbar: Single<&mut NekoUITree>,
) {
    let mut toggle = focus.entity.is_none() && keys.just_pressed(HOTKEYS_KEY);
    let mut close = false;
    for event in events.read() {
        match event.value.as_str() {
            Some("shortcuts") => toggle = true,
            Some("close-panel") => close = true,
            _ => {}
        }
    }
    if editor.dialog == Dialog::Hotkeys {
        if toggle || close || (focus.entity.is_none() && keys.just_pressed(KeyCode::Escape)) {
            editor.dialog = Dialog::None;
        }
    } else if toggle && !editor.is_busy() {
        toolbar.set_var("hotkeys", hotkeys_value());
        editor.dialog = Dialog::Hotkeys;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_section_lists_keys() {
        let value = hotkeys_value();
        let sections = value.as_list().unwrap();
        assert_eq!(sections.len(), HOTKEYS.len());
        for section in sections {
            let keys = section.get("keys").unwrap().as_list().unwrap();
            assert!(!keys.is_empty());
            for key in keys {
                assert!(!key.get("keys").unwrap().as_str().unwrap().is_empty());
                assert!(!key.get("action").unwrap().as_str().unwrap().is_empty());
            }
        }
    }
}
