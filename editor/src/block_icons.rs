//! Renders the palette's block models into static UI textures.

use bevy::camera::primitives::Aabb;
use bevy::prelude::*;
use bones_cubed::block::asset::Block;
use bones_cubed::block::models::culling::Culling;
use bones_cubed::common::mesh::TerrainMesh;
use bones_cubed::tileset::material::UseTileset;
use neko_maid::prelude::*;

use crate::palette::Palette;

// The editor world and its lights use Bevy's default layer.
const ICON_LAYER: usize = 1;
const ICON_SIZE: u32 = 96;

pub(crate) struct PendingIcon {
    scene: Entity,
    block: AssetId<Block>,
}

pub(crate) fn render_icons(
    mut commands: Commands,
    mut pending: Local<Option<PendingIcon>>,
    mut ready: MessageReader<Neko3dViewReady>,
    mut palette: ResMut<Palette>,
    blocks: Res<Assets<Block>>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    for result in ready.read() {
        if let Some(icon) = pending.as_ref()
            && result.scene == icon.scene
        {
            palette.icons.insert(icon.block, Some(result.image.clone()));
            *pending = None;
        }
    }
    if pending.is_some() {
        return;
    }

    // NekoMaid releases the temporary scene on completion. Reuse the layer
    // for the next block and keep only the finished texture in the palette.
    // The visible palette can switch between pack blocks and schematic markers.
    let Some((id, block)) = palette
        .entries
        .iter()
        .filter(|entry| !entry.fixed && !palette.icons.contains_key(&entry.block.id()))
        .find_map(|entry| {
            blocks
                .get(&entry.block)
                .map(|block| (entry.block.id(), block))
        })
    else {
        return;
    };
    let Some(tileset) = block.model().tileset() else {
        palette.icons.insert(id, None);
        return;
    };
    let mut terrain = TerrainMesh::new();
    block
        .model()
        .append_model(Culling::empty(), Transform::IDENTITY, &mut terrain);
    let bounds = Aabb::enclosing(terrain.positions().iter().copied().map(Vec3::from));
    let Some(bounds) = bounds.filter(|_| terrain.tri_count() > 0) else {
        palette.icons.insert(id, None);
        return;
    };
    let center = Vec3::from(bounds.center);
    // Fit custom models as well as cubes, leaving padding around the icon.
    let distance = 3.0 * bounds.half_extents.length().max(0.1);
    let direction = Vec3::new(1.0, 0.85, 1.0).normalize();
    let camera =
        Transform::from_translation(center + direction * distance).looking_at(center, Vec3::Y);

    let view = Neko3dView::new(&mut images, UVec2::splat(ICON_SIZE), ICON_LAYER);
    let scene = view.spawn_once(&mut commands, camera, |scene| {
        scene.spawn((
            Mesh3d(meshes.add(terrain)),
            UseTileset(tileset.clone()),
            view.layers(),
        ));
        scene.spawn((
            DirectionalLight {
                illuminance: 12_000.0,
                ..default()
            },
            camera,
            view.layers(),
        ));
    });
    *pending = Some(PendingIcon { scene, block: id });
}
