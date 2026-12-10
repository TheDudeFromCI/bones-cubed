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

use crate::palette::Palette;

// The editor world and its lights use Bevy's default layer.
const ICON_LAYER: usize = 1;
const ICON_SIZE: u32 = 96;

pub(crate) struct PendingIcon {
    scene: Entity,
    block: AssetId<Block>,
}

enum IconMaterial {
    Tileset(Handle<Tileset>),
    ActorAtlas(Handle<Image>),
}

pub(crate) fn render_icons(
    mut commands: Commands,
    mut pending: Local<Option<PendingIcon>>,
    mut ready: MessageReader<Neko3dViewReady>,
    mut palette: ResMut<Palette>,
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
    let Some((entry, block)) = palette
        .entries
        .iter()
        .filter(|entry| entry.swatch.is_none() && !palette.icons.contains_key(&entry.block.id()))
        .find_map(|entry| blocks.get(&entry.block).map(|block| (entry, block)))
    else {
        return;
    };
    let id = entry.block.id();
    // Show the south side of the model and frame its posed bounds.
    let pose = Transform::from_rotation(Quat::from_rotation_y(PI));
    let geometry = if let Some(actor) = fixed_types.actor(&entry.block) {
        let Some(model) = actors
            .get(actor)
            .and_then(|actor| models.get(actor.model()))
        else {
            return;
        };
        actor_icon_mesh(model, &meshes)
    } else {
        block_icon_mesh(block)
    };
    let Some((mesh, material, bounds)) = geometry
        .and_then(|(mesh, material)| mesh.get_aabb().map(|bounds| (mesh, material, bounds)))
    else {
        palette.icons.insert(id, None);
        return;
    };
    let center = pose.transform_point(Vec3::from(bounds.center));
    // Frame the model's bounds with padding, including tall actors and props.
    let distance = 3.0 * bounds.half_extents.length().max(0.1);
    let direction = Vec3::new(1.0, 0.85, 1.0).normalize();
    let camera =
        Transform::from_translation(center + direction * distance).looking_at(center, Vec3::Y);

    let view = Neko3dView::new(&mut images, UVec2::splat(ICON_SIZE), ICON_LAYER);
    let scene = view.spawn_once(&mut commands, camera, |scene| {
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
    block
        .model()
        .append_model(state, Culling::empty(), Transform::IDENTITY, &mut terrain);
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
