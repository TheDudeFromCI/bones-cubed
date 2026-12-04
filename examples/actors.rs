//! Two actors share Proto. Press Space to crossfade between idle and walk.

use std::f32::consts::FRAC_PI_4;
use std::time::Duration;

use bevy::dev_tools::fps_overlay::FpsOverlayPlugin;
use bevy::prelude::*;
use bevy_panorbit_camera::{PanOrbitCamera, PanOrbitCameraPlugin};
use bones_cubed::BonesCubedPlugin;
use bones_cubed::actor::anim::ActorAnimation;
use bones_cubed::actor::scene::{
    ActorAppearance,
    ActorBoneEdit,
    ActorInstance,
    ActorTextureOverlay,
    BoneEditMode,
};

fn main() {
    App::new()
        .add_plugins(DefaultPlugins)
        .add_plugins(PanOrbitCameraPlugin)
        .add_plugins(FpsOverlayPlugin::default())
        .add_plugins(BonesCubedPlugin)
        .add_systems(Startup, setup)
        .add_systems(Update, change_animation)
        .run();
}

fn setup(
    asset_server: Res<AssetServer>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut commands: Commands,
) {
    let focus = Vec3::Y;
    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(2.7, 2.3, 5.0).looking_at(focus, Vec3::Y),
        PanOrbitCamera { focus, ..default() },
    ));

    commands.spawn((
        Mesh3d(meshes.add(Mesh::from(Plane3d::new(Vec3::Y, Vec2::new(4.0, 3.2))))),
        MeshMaterial3d(materials.add(Color::srgb(0.25, 0.36, 0.29))),
    ));

    commands.spawn((
        DirectionalLight {
            illuminance: 7_000.,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_rotation(Quat::from_euler(EulerRot::ZYX, 0.0, FRAC_PI_4, -FRAC_PI_4)),
    ));

    let proto = asset_server.load("placement/actors/proto.actor");
    let parts = asset_server.load("placement/models/proto-parts.bbmodel");
    commands.spawn((
        ActorInstance(proto.clone()),
        Transform::from_xyz(-0.85, 0.0, 0.0),
        ActorAppearance {
            overlays: vec![ActorTextureOverlay {
                texture_slot: 0,
                image: asset_server.load("placement/textures/proto-tattoo.png"),
            }],
            bone_edits: vec![ActorBoneEdit {
                target: "head".into(),
                model: parts.clone(),
                source_group: "hat".into(),
                mode: BoneEditMode::Extend,
                offset: Transform::IDENTITY,
            }],
        },
    ));

    commands.spawn((
        ActorInstance(proto),
        Transform::from_xyz(0.85, 0.0, 0.0),
        ActorAppearance {
            bone_edits: vec![ActorBoneEdit {
                target: "right arm".into(),
                model: parts,
                source_group: "right arm".into(),
                mode: BoneEditMode::Replace,
                offset: Transform::IDENTITY,
            }],
            ..default()
        },
    ));
}

fn change_animation(
    keys: Res<ButtonInput<KeyCode>>,
    mut actors: Query<&mut ActorAnimation, With<ActorInstance>>,
) {
    if keys.just_pressed(KeyCode::Space) {
        for mut animation in &mut actors {
            let next = if animation.playing() == "idle" {
                "walk"
            } else {
                "idle"
            };
            animation
                .play(next)
                .repeat()
                .transition_time(Duration::from_millis(400));
        }
    }
}
