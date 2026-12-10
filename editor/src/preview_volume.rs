//! Shared translucent bounding boxes for selection and erase previews.

use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::prelude::*;
use bones_cubed::edit::gizmos::ShapePreview;

pub(crate) const SELECT_COLOR: Color = Color::srgb(0.35, 0.8, 1.0);
pub(crate) const ERASE_COLOR: Color = Color::srgb(1.0, 0.35, 0.3);

#[derive(Component)]
pub(crate) enum PreviewVolume {
    Select,
    Erase,
}

#[derive(Default)]
pub(crate) struct VolumeAssets {
    cube: Handle<Mesh>,
    select: Handle<StandardMaterial>,
    erase: Handle<StandardMaterial>,
}

pub(crate) fn show_volumes(
    mut commands: Commands,
    previews: Query<(Entity, &ShapePreview, Option<&PreviewVolume>, Has<Mesh3d>)>,
    worlds: Query<&GlobalTransform>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
    mut assets: Local<VolumeAssets>,
) {
    for (entity, preview, volume, has_mesh) in &previews {
        let Some((volume, world)) = volume.zip(worlds.get(preview.world).ok()) else {
            if has_mesh {
                commands.entity(entity).remove::<Mesh3d>();
            }
            continue;
        };
        if assets.cube == Handle::default() {
            assets.cube = meshes.add(Cuboid::from_size(Vec3::ONE));
            let mut material = |color: Color| {
                materials.add(StandardMaterial {
                    base_color: color.with_alpha(0.10),
                    alpha_mode: AlphaMode::Blend,
                    unlit: true,
                    ..default()
                })
            };
            assets.select = material(SELECT_COLOR);
            assets.erase = material(ERASE_COLOR);
        }
        let material = match volume {
            PreviewVolume::Select => &assets.select,
            PreviewVolume::Erase => &assets.erase,
        };
        let bounds = preview.shape.bounds();
        // Pull the translucent surface just outside the blocks' coplanar faces.
        let local = Transform::from_translation(bounds.center())
            .with_scale(bounds.size().as_vec3() + Vec3::splat(0.012));
        commands.entity(entity).insert((
            Mesh3d(assets.cube.clone()),
            MeshMaterial3d(material.clone()),
            world.mul_transform(local).compute_transform(),
            Pickable::IGNORE,
            NotShadowCaster,
            NotShadowReceiver,
        ));
    }
}
