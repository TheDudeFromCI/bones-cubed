//! Camera-relative positive world axes in the bottom-left of the editor.

use bevy::prelude::*;
use bevy::ui::FocusPolicy;

use crate::document::Editor;

const SIDE: f32 = 92.0;
const CENTER: Vec2 = Vec2::splat(SIDE / 2.0);
const AXIS_LENGTH: f32 = 31.0;
const LINE_WIDTH: f32 = 2.5;
const LABEL_SIZE: f32 = 15.0;

#[derive(Component)]
pub(crate) struct AxisPanel;

#[derive(Component)]
pub(crate) struct AxisLine(Vec3);

#[derive(Component)]
pub(crate) struct AxisLabel(Vec3);

pub(crate) fn spawn(mut commands: Commands) {
    commands
        .spawn((
            AxisPanel,
            Node {
                position_type: PositionType::Absolute,
                left: px(66.0),
                bottom: px(32.0),
                width: px(SIDE),
                height: px(SIDE),
                border_radius: BorderRadius::all(px(SIDE / 2.0)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.07, 0.11, 0.17, 0.86)),
            Visibility::Hidden,
            Pickable::IGNORE,
            FocusPolicy::Pass,
        ))
        .with_children(|parent| {
            for (direction, label, color) in [
                (Vec3::X, "X", Color::srgb(1.0, 0.40, 0.34)),
                (Vec3::Y, "Y", Color::srgb(0.43, 0.91, 0.53)),
                (Vec3::Z, "Z", Color::srgb(0.37, 0.65, 1.0)),
            ] {
                parent.spawn((
                    AxisLine(direction),
                    Node {
                        position_type: PositionType::Absolute,
                        height: px(LINE_WIDTH),
                        ..default()
                    },
                    BackgroundColor(color),
                    Pickable::IGNORE,
                    FocusPolicy::Pass,
                ));
                parent.spawn((
                    AxisLabel(direction),
                    Node {
                        position_type: PositionType::Absolute,
                        width: px(LABEL_SIZE),
                        height: px(LABEL_SIZE),
                        justify_content: JustifyContent::Center,
                        align_items: AlignItems::Center,
                        ..default()
                    },
                    Text::new(label),
                    TextFont {
                        font_size: FontSize::Px(LABEL_SIZE),
                        ..default()
                    },
                    TextColor(color),
                    Pickable::IGNORE,
                    FocusPolicy::Pass,
                ));
            }
        });
}

fn project(rotation: Quat, axis: Vec3) -> Vec2 {
    let view = rotation.inverse() * axis;
    Vec2::new(view.x, -view.y) * AXIS_LENGTH
}

pub(crate) fn update(
    editor: Res<Editor>,
    cameras: Query<&Transform, With<Camera3d>>,
    mut panel: Single<&mut Visibility, With<AxisPanel>>,
    mut lines: Query<(&AxisLine, &mut Node, &mut UiTransform), Without<AxisLabel>>,
    mut labels: Query<(&AxisLabel, &mut Node), Without<AxisLine>>,
) {
    let Some(camera) = cameras
        .get(editor.camera())
        .ok()
        .filter(|_| editor.idle_world().is_some() && !editor.is_busy())
    else {
        **panel = Visibility::Hidden;
        return;
    };
    **panel = Visibility::Inherited;
    for (axis, mut node, mut transform) in &mut lines {
        let end = project(camera.rotation, axis.0);
        let length = end.length();
        node.left = px(CENTER.x + (end.x - length) * 0.5);
        node.top = px(CENTER.y + (end.y - LINE_WIDTH) * 0.5);
        node.width = px(length.max(LINE_WIDTH));
        transform.rotation = Rot2::radians(end.y.atan2(end.x));
    }
    for (axis, mut node) in &mut labels {
        let end = project(camera.rotation, axis.0);
        // Keep the letter a little beyond the tip, even for a foreshortened
        // axis.
        let outward = end.try_normalize().unwrap_or(Vec2::Y);
        let center = CENTER + end + outward * 9.0;
        node.left = px(center.x - LABEL_SIZE * 0.5);
        node.top = px(center.y - LABEL_SIZE * 0.5);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn axes_follow_camera_rotation_without_flipping_up() {
        assert_eq!(project(Quat::IDENTITY, Vec3::X), Vec2::X * AXIS_LENGTH);
        assert_eq!(project(Quat::IDENTITY, Vec3::Y), Vec2::NEG_Y * AXIS_LENGTH);
        let camera = Quat::from_rotation_y(std::f32::consts::FRAC_PI_2);
        assert!(project(camera, Vec3::Z).abs_diff_eq(Vec2::NEG_X * AXIS_LENGTH, 0.0001));
    }
}
