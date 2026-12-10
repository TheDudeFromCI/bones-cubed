//! Keyboard translation for the editor's orbit camera.

use bevy::prelude::*;
use bevy_panorbit_camera::PanOrbitCamera;
use neko_maid::NekoFocus;

use crate::clipboard::Clipboard;
use crate::document::Editor;

/// Orbit radii per second. A one-block minimum keeps flight usable close up.
const FLIGHT_SPEED: f32 = 0.75;
const FAST_MULTIPLIER: f32 = 3.0;

pub(crate) fn fly(
    editor: Res<Editor>,
    clipboard: Res<Clipboard>,
    focus: Res<NekoFocus>,
    keys: Res<ButtonInput<KeyCode>>,
    time: Res<Time>,
    mut cameras: Query<(&mut Transform, &mut PanOrbitCamera)>,
) {
    if editor.idle_world().is_none()
        || editor.is_busy()
        || clipboard.has_dialog()
        || focus.entity.is_some()
        || keys.any_pressed([
            KeyCode::ControlLeft,
            KeyCode::ControlRight,
            KeyCode::SuperLeft,
            KeyCode::SuperRight,
        ])
    {
        return;
    }
    let Ok((mut transform, mut orbit)) = cameras.get_mut(editor.camera()) else {
        return;
    };
    if !orbit.enabled {
        return;
    }

    let axis =
        |positive, negative| f32::from(keys.pressed(positive)) - f32::from(keys.pressed(negative));
    let direction = transform.forward() * axis(KeyCode::KeyW, KeyCode::KeyS)
        + transform.right() * axis(KeyCode::KeyD, KeyCode::KeyA)
        + Vec3::Y * axis(KeyCode::Space, KeyCode::KeyQ);
    let Some(direction) = direction.try_normalize() else {
        return;
    };

    let radius = orbit
        .radius
        .unwrap_or_else(|| transform.translation.distance(orbit.focus));
    let speed = FLIGHT_SPEED * radius.max(1.0);
    let speed = if keys.any_pressed([KeyCode::AltLeft, KeyCode::AltRight]) {
        speed * FAST_MULTIPLIER
    } else {
        speed
    };
    let translation = direction * speed * time.delta_secs();

    // Move the whole orbit, including any pending mouse pan.
    transform.translation += translation;
    orbit.focus += translation;
    orbit.target_focus += translation;
}
