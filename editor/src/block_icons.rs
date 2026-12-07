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

#[derive(Default)]
pub(crate) struct BlockIconCapture {
    next: usize,
    pending: Option<(Entity, usize)>,
}

pub(crate) fn render_icons(
    mut commands: Commands,
    mut capture: Local<BlockIconCapture>,
    mut ready: MessageReader<Neko3dViewReady>,
    mut palette: ResMut<Palette>,
    blocks: Res<Assets<Block>>,
    mut images: ResMut<Assets<Image>>,
    mut meshes: ResMut<Assets<Mesh>>,
) {
    for result in ready.read() {
        if let Some((scene, index)) = capture.pending
            && result.scene == scene
        {
            palette.entries[index].icon = Some(result.image.clone());
            capture.pending = None;
        }
    }
    if capture.pending.is_some() {
        return;
    }

    // NekoMaid releases the temporary scene on completion. Reuse the layer
    // for the next block and keep only the finished texture in the palette.
    while let Some(entry) = palette.entries.get(capture.next) {
        let index = capture.next;
        capture.next += 1;
        if entry.fixed {
            continue;
        }
        let Some(block) = blocks.get(&entry.block) else {
            continue;
        };
        let Some(tileset) = block.model().tileset() else {
            continue;
        };

        let mut terrain = TerrainMesh::new();
        block
            .model()
            .append_model(Culling::empty(), Transform::IDENTITY, &mut terrain);
        if terrain.tri_count() == 0 {
            continue;
        }
        let Some(bounds) = Aabb::enclosing(terrain.positions().iter().copied().map(Vec3::from))
        else {
            continue;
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
        capture.pending = Some((scene, index));
        break;
    }
}
