//! Renders palette models into static UI textures.

use std::f32::consts::PI;

use bevy::camera::primitives::MeshAabb;
use bevy::prelude::*;
use bones_cubed::actor::asset::Actor;
use bones_cubed::actor::blockbench::BlockbenchModel;
use bones_cubed::block::asset::Block;
use bones_cubed::block::models::culling::Culling;
use bones_cubed::block::shape::{Corner, Edge, Ramp, ShapeKind, ShapeProperties, Slab, Stairs};
use bones_cubed::common::mesh::TerrainMesh;
use bones_cubed::tileset::Tileset;
use bones_cubed::tileset::material::UseTileset;
use bones_cubed::world::fixed_actor::FixedActorTypes;
use neko_maid::prelude::*;

use crate::bookmarks::Bookmarks;
use crate::palette::{Palette, StatesKey, icon_key};

// The editor world and its lights use Bevy's default layer.
const ICON_LAYER: usize = 1;
/// Large enough for the enlarged popup, which shows the icon at this size.
pub(crate) const ICON_SIZE: u32 = 160;

pub(crate) struct PendingIcon {
    scene: Entity,
    key: IconKey,
}

/// What a capture is for.
enum IconKey {
    /// A palette entry's block.
    Entry(AssetId<Block>),
    /// Bookmarked block states.
    States(StatesKey),
}

enum IconMaterial {
    Tileset(Handle<Tileset>),
    ActorAtlas(Handle<Image>),
}

#[allow(clippy::too_many_arguments, reason = "Bevy system parameters")]
pub(crate) fn render_icons(
    mut commands: Commands,
    mut pending: Local<Option<PendingIcon>>,
    mut ready: MessageReader<Neko3dViewReady>,
    mut palette: ResMut<Palette>,
    bookmarks: Res<Bookmarks>,
    blocks: Res<Assets<Block>>,
    (fixed_types, actors, models): (
        Res<FixedActorTypes>,
        Res<Assets<Actor>>,
        Res<Assets<BlockbenchModel>>,
    ),
    (mut images, mut meshes, mut materials): (
        ResMut<Assets<Image>>,
        ResMut<Assets<Mesh>>,
        ResMut<Assets<StandardMaterial>>,
    ),
) {
    for result in ready.read() {
        if let Some(icon) = pending.as_ref()
            && result.scene == icon.scene
        {
            let image = Some(result.image.clone());
            match pending.take().unwrap().key {
                IconKey::Entry(block) => palette.icons.insert(block, image),
                IconKey::States(key) => palette.state_icons.insert(key, image),
            };
        }
    }
    if pending.is_some() {
        return;
    }

    // NekoMaid releases the temporary scene on completion. Reuse the layer
    // for the next block and keep only the finished texture in the palette.
    // The visible palette can switch between pack blocks and schematic markers.
    let entry = palette
        .entries
        .iter()
        .filter(|entry| entry.swatch.is_none() && !palette.icons.contains_key(&entry.block.id()))
        .find_map(|entry| blocks.get(&entry.block).map(|block| (entry, block)));
    let (key, geometry) = if let Some((entry, block)) = entry {
        let geometry = if let Some(actor) = fixed_types.actor(&entry.block) {
            let Some(model) = actors
                .get(actor)
                .and_then(|actor| models.get(actor.model()))
            else {
                return;
            };
            actor_icon_mesh(model, &meshes).map(|part| vec![part])
        } else {
            block_icon_mesh(block).map(|part| vec![part])
        };
        (IconKey::Entry(entry.block.id()), geometry)
    } else {
        // Bookmarked states, once their blocks have loaded.
        let Some(parts) = bookmarks
            .list
            .iter()
            .filter_map(|saved| saved.bookmark.icon_parts())
            .find(|parts| {
                !palette.state_icons.contains_key(&icon_key(parts))
                    && parts.iter().all(|(block, _)| blocks.contains(block))
            })
        else {
            return;
        };
        let geometry = parts
            .iter()
            .filter_map(|(block, state)| {
                let (mesh, tileset) = block_mesh(blocks.get(block)?, *state)?;
                Some((mesh, IconMaterial::Tileset(tileset)))
            })
            .collect::<Vec<_>>();
        (IconKey::States(icon_key(&parts)), Some(geometry))
    };
    // The bounds of every part.
    let bounds = geometry.as_ref().and_then(|parts| {
        parts
            .iter()
            .filter_map(|(mesh, _)| mesh.get_aabb())
            .map(|aabb| {
                let (center, half) = (Vec3::from(aabb.center), Vec3::from(aabb.half_extents));
                (center - half, center + half)
            })
            .reduce(|(min, max), (other_min, other_max)| (min.min(other_min), max.max(other_max)))
    });
    let (Some(parts), Some((min, max))) = (geometry, bounds) else {
        match key {
            IconKey::Entry(block) => palette.icons.insert(block, None),
            IconKey::States(key) => palette.state_icons.insert(key, None),
        };
        return;
    };
    // Show the south side of the model and frame its posed bounds.
    let pose = Transform::from_rotation(Quat::from_rotation_y(PI));
    let center = pose.transform_point((min + max) / 2.0);
    // Frame the model's bounds with padding, including tall actors and props.
    let distance = 3.0 * ((max - min) / 2.0).length().max(0.1);
    let direction = Vec3::new(1.0, 0.85, 1.0).normalize();
    let camera =
        Transform::from_translation(center + direction * distance).looking_at(center, Vec3::Y);

    let view = Neko3dView::new(&mut images, UVec2::splat(ICON_SIZE), ICON_LAYER);
    let scene = view.spawn_once(&mut commands, camera, |scene| {
        for (mesh, material) in parts {
            let mut model = scene.spawn((Mesh3d(meshes.add(mesh)), pose, view.layers()));
            match material {
                IconMaterial::Tileset(tileset) => {
                    model.insert(UseTileset(tileset));
                }
                IconMaterial::ActorAtlas(atlas) => {
                    model.insert(MeshMaterial3d(materials.add(StandardMaterial {
                        base_color_texture: Some(atlas),
                        alpha_mode: AlphaMode::Mask(0.05),
                        perceptual_roughness: 1.0,
                        ..default()
                    })));
                }
            }
        }
        scene.spawn((
            DirectionalLight {
                illuminance: 12_000.0,
                ..default()
            },
            camera,
            view.layers(),
        ));
    });
    *pending = Some(PendingIcon { scene, key });
}

fn block_icon_mesh(block: &Block) -> Option<(Mesh, IconMaterial)> {
    // Shapes show at a size that reads well as an icon.
    let state = match block.shape_kind() {
        Some(ShapeKind::Slab) => ShapeProperties::Slab(Slab {
            height: 3,
            centered: false,
        }),
        Some(ShapeKind::Ramp) => ShapeProperties::Ramp(Ramp::default()),
        Some(ShapeKind::Edge) => ShapeProperties::Edge(Edge {
            thickness: 7,
            face: true,
            center: false,
        }),
        Some(ShapeKind::Corner) => ShapeProperties::Corner(Corner {
            thickness: 7,
            edge: true,
            face: true,
            center: false,
        }),
        Some(ShapeKind::Stairs) => ShapeProperties::Stairs(Stairs::default()),
        None => ShapeProperties::Slab(Slab::default()),
    }
    .apply(0);
    let (mesh, tileset) = block_mesh(block, state)?;
    Some((mesh, IconMaterial::Tileset(tileset)))
}

/// The geometry used by the palette and placement ghost. The state's shape,
/// rotation and mirror bits are interpreted in the same way as world meshing.
pub(crate) fn block_mesh(block: &Block, state: u16) -> Option<(Mesh, Handle<Tileset>)> {
    let tileset = block.model().tileset()?.clone();
    let mut terrain = TerrainMesh::new();
    // Through the block, not its model, so the state's orientation applies.
    block.append_mesh(state, Culling::empty(), Vec3::ZERO, &mut terrain);
    (terrain.tri_count() > 0).then(|| (terrain.into(), tileset))
}

fn actor_icon_mesh(model: &BlockbenchModel, meshes: &Assets<Mesh>) -> Option<(Mesh, IconMaterial)> {
    let (mesh, atlas) = actor_mesh(model, meshes)?;
    Some((mesh, IconMaterial::ActorAtlas(atlas)))
}

pub(crate) fn actor_mesh(
    model: &BlockbenchModel,
    meshes: &Assets<Mesh>,
) -> Option<(Mesh, Handle<Image>)> {
    if !model.has_geometry() {
        return None;
    }
    // The model's vertices are already in the bind pose. Remove the skinning
    // attributes from this copy so it can render without an animated rig.
    let mut mesh = meshes.get(model.mesh())?.clone();
    mesh.remove_attribute(Mesh::ATTRIBUTE_JOINT_INDEX);
    mesh.remove_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT);
    Some((mesh, model.atlas().clone()))
}

#[cfg(test)]
mod tests {
    use bevy::mesh::VertexAttributeValues;
    use bones_cubed::block::models::BlockModel;
    use bones_cubed::block::models::cube::CubeProperties;
    use bones_cubed::block::models::face::FaceProperties;
    use bones_cubed::block::rotation::BlockRotation;

    use super::*;

    #[test]
    fn meshes_follow_the_state_orientation() {
        let face = FaceProperties {
            texture_layer: 0,
            rotation: default(),
        };
        let cube = CubeProperties {
            tileset: Handle::default(),
            top_face: face,
            bottom_face: face,
            north_face: face,
            south_face: face,
            east_face: face,
            west_face: face,
        };
        let slab = Block::new("Slab", BlockModel::Shape(ShapeKind::Slab, cube))
            .with_rotation(BlockRotation::Full);
        let thin = ShapeProperties::Slab(Slab::default()).apply(0);
        let flipped = slab.facing(thin, IVec3::NEG_Y);
        let lowest = |state| {
            let (mesh, _) = block_mesh(&slab, state).unwrap();
            let Some(VertexAttributeValues::Float32x3(positions)) =
                mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else {
                panic!("the mesh has positions");
            };
            positions.iter().map(|p| p[1]).fold(f32::MAX, f32::min)
        };
        // An upside-down slab rests against the top of its cell, as in the
        // world, not on the floor.
        assert_eq!(lowest(thin), 0.0);
        assert!(lowest(flipped) > 0.4, "{}", lowest(flipped));
    }
}
