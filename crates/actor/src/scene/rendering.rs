use std::sync::Arc;

use bevy::camera::visibility::DynamicSkinnedMeshBounds;
use bevy::ecs::system::SystemParam;
use bevy::mesh::skinning::{SkinnedMesh, SkinnedMeshInverseBindposes};
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::render::render_resource::{TextureViewDescriptor, TextureViewDimension};
pub use bones_cubed_blockbench::BoneEditMode;
use bones_cubed_blockbench::{BlockbenchError, BlockbenchModel, BoneEdit, Joint, TextureOverlay};
use bones_cubed_tileset::material::{
    DefaultTilesetMaterial,
    TilesetMaterial,
    TilesetMaterialSettings,
};

use super::ActorInstance;
use crate::asset::Actor;

/// Overrides scoped to a single actor. Replace or remove this component at
/// runtime to update its appearance while the actor continues animating.
#[derive(Clone, Debug, Default, Component, Reflect)]
#[reflect(Component)]
#[type_path = "bones_cubed::actor::scene"]
pub struct ActorAppearance {
    /// Applied in order to the selected base model textures.
    pub overlays: Vec<ActorTextureOverlay>,
    /// Group attachments assembled into the actor's one skinned mesh.
    pub bone_edits: Vec<ActorBoneEdit>,
}

/// An alpha overlay in the pixel layout of a base texture.
#[derive(Clone, Debug, Reflect)]
#[type_path = "bones_cubed::actor::scene"]
pub struct ActorTextureOverlay {
    /// Zero-based texture slot in the base `.bbmodel`.
    pub texture_slot: usize,
    /// An image with the same dimensions as the base texture.
    pub image: Handle<Image>,
}

/// Geometry from a Blockbench group to attach to or replace a base group.
#[derive(Clone, Debug, Reflect)]
#[type_path = "bones_cubed::actor::scene"]
pub struct ActorBoneEdit {
    /// Base group's unique name or UUID.
    pub target: String,
    pub model: Handle<BlockbenchModel>,
    /// Source group's unique name or UUID.
    pub source_group: String,
    pub mode: BoneEditMode,
    /// Optional offset from the target pivot, in Bevy world units.
    pub offset: Transform,
}

#[derive(Component, Default)]
pub(crate) struct ActorModelState {
    pub current: Option<ActorRender>,
    had_appearance: bool,
    waiting_for_assets: bool,
}

pub(crate) struct ActorRender {
    pub root: Entity,
    pub model: Handle<BlockbenchModel>,
    pub default_animation: Option<String>,
    pub entities: Vec<Entity>,
    pub joints: Arc<[Joint]>,
}

/// Materials for actors without appearance overrides, shared by every actor
/// with the same model and face shading strength.
#[derive(Default)]
pub(crate) struct BaseMaterials(
    HashMap<(AssetId<BlockbenchModel>, u32), Handle<DefaultTilesetMaterial>>,
);

#[derive(SystemParam)]
pub(crate) struct ActorAssets<'w> {
    actors: Res<'w, Assets<Actor>>,
    models: Res<'w, Assets<BlockbenchModel>>,
    meshes: ResMut<'w, Assets<Mesh>>,
    images: ResMut<'w, Assets<Image>>,
    bindposes: ResMut<'w, Assets<SkinnedMeshInverseBindposes>>,
    materials: ResMut<'w, Assets<DefaultTilesetMaterial>>,
}

#[derive(SystemParam)]
pub(crate) struct ActorAssetEvents<'w, 's> {
    actors: MessageReader<'w, 's, AssetEvent<Actor>>,
    models: MessageReader<'w, 's, AssetEvent<BlockbenchModel>>,
    images: MessageReader<'w, 's, AssetEvent<Image>>,
}

pub(crate) fn build_actor_models(
    mut assets: ActorAssets,
    mut events: ActorAssetEvents,
    mut base_materials: Local<BaseMaterials>,
    mut actors: Query<(
        Entity,
        Ref<ActorInstance>,
        Option<Ref<ActorAppearance>>,
        &mut ActorModelState,
    )>,
    mut commands: Commands,
) {
    let changed_actors = events
        .actors
        .read()
        .filter_map(changed)
        .collect::<HashSet<_>>();
    let changed_images = events
        .images
        .read()
        .filter_map(changed)
        .collect::<HashSet<_>>();
    let mut changed_models = HashSet::new();
    for event in events.models.read() {
        if let Some(id) = changed(event) {
            base_materials.0.retain(|(model, _), _| *model != id);
            changed_models.insert(id);
        } else if let AssetEvent::Unused { id } = event {
            base_materials.0.retain(|(model, _), _| model != id);
        }
    }

    for (entity, instance, appearance, mut state) in &mut actors {
        let Some(actor) = assets.actors.get(&instance.0) else {
            state.waiting_for_assets = true;
            continue;
        };
        let appearance_changed = appearance.as_ref().is_some_and(|appearance| {
            appearance.is_changed()
                || appearance
                    .overlays
                    .iter()
                    .any(|layer| changed_images.contains(&layer.image.id()))
                || appearance
                    .bone_edits
                    .iter()
                    .any(|edit| changed_models.contains(&edit.model.id()))
        }) || appearance.is_some() != state.had_appearance;

        if !state.waiting_for_assets
            && !instance.is_changed()
            && !appearance_changed
            && !changed_actors.contains(&instance.0.id())
            && !changed_models.contains(&actor.model().id())
        {
            continue;
        }
        state.had_appearance = appearance.is_some();
        state.waiting_for_assets = true;

        let Some(model) = assets.models.get(actor.model()) else {
            continue;
        };
        let Some((overlays, edits)) =
            resolve_appearance(appearance.as_deref(), &assets.models, &assets.images)
        else {
            continue;
        };
        state.waiting_for_assets = false;
        let parts = match prepare_render(model, &overlays, &edits) {
            Ok(parts) => parts,
            Err(error) => {
                error!("Actor {entity} ({actor}) appearance: {error}");
                continue;
            }
        };

        let name = actor.name().to_owned();
        let model_handle = actor.model().clone();
        let default_animation = actor.get_default_animation().map(str::to_owned);
        let face_shading = actor.face_shading();
        let mut make_material = |atlas: Image| {
            let texture = assets.images.add(array_atlas(atlas));
            assets.materials.add(material(texture, face_shading))
        };
        let render_parts = match parts {
            PreparedRender::Base => {
                let key = (model_handle.id(), face_shading.to_bits());
                let material = match base_materials.0.get(&key) {
                    Some(material) => material.clone(),
                    None => match model.compose_atlas(&[]) {
                        Ok(atlas) => {
                            let material = make_material(atlas);
                            base_materials.0.insert(key, material.clone());
                            material
                        }
                        Err(error) => {
                            error!("Actor {entity} ({actor}) atlas: {error}");
                            continue;
                        }
                    },
                };
                RenderParts {
                    mesh: model.mesh().clone(),
                    bindposes: model.inverse_bindposes().clone(),
                    joints: model.joints().clone(),
                    has_geometry: model.has_geometry(),
                    material,
                }
            }
            PreparedRender::Overlay(atlas) => RenderParts {
                mesh: model.mesh().clone(),
                bindposes: model.inverse_bindposes().clone(),
                joints: model.joints().clone(),
                has_geometry: model.has_geometry(),
                material: make_material(atlas),
            },
            PreparedRender::Variant(built) => RenderParts {
                mesh: assets.meshes.add(built.mesh),
                bindposes: assets.bindposes.add(built.inverse_bindposes),
                joints: built.joints,
                has_geometry: built.has_geometry,
                material: make_material(built.atlas),
            },
        };
        if let Some(previous) = &state.current {
            commands.entity(previous.root).despawn();
        }
        commands.entity(entity).insert_if_new(Name::new(name));
        let root = commands
            .spawn((
                Name::new("Actor model"),
                ChildOf(entity),
                // Preserve the facing of the previous actor import for existing
                // transforms.
                Transform::from_rotation(Quat::from_xyzw(0.0, 1.0, 0.0, 0.0)),
                Visibility::Inherited,
            ))
            .id();
        let mut entities = Vec::with_capacity(render_parts.joints.len());
        for joint in render_parts.joints.iter() {
            let parent = joint.parent.map_or(root, |index| entities[index]);
            entities.push(
                commands
                    .spawn((Name::new(joint.name.clone()), joint.rest, ChildOf(parent)))
                    .id(),
            );
        }

        if render_parts.has_geometry {
            commands.entity(root).insert((
                Mesh3d(render_parts.mesh),
                MeshMaterial3d(render_parts.material),
                SkinnedMesh {
                    inverse_bindposes: render_parts.bindposes,
                    joints: entities.clone(),
                },
                DynamicSkinnedMeshBounds,
            ));
        }

        state.current = Some(ActorRender {
            root,
            model: model_handle,
            default_animation,
            entities,
            joints: render_parts.joints,
        });
    }
}

pub(crate) fn remove_actor_models(
    mut removed: RemovedComponents<ActorInstance>,
    states: Query<&ActorModelState, Without<ActorInstance>>,
    mut commands: Commands,
) {
    for entity in removed.read() {
        if let Ok(state) = states.get(entity) {
            if let Some(current) = &state.current {
                commands.entity(current.root).despawn();
            }
            commands.entity(entity).remove::<ActorModelState>();
        }
    }
}

fn changed<A: Asset>(event: &AssetEvent<A>) -> Option<AssetId<A>> {
    match *event {
        AssetEvent::Modified { id } | AssetEvent::Removed { id } => Some(id),
        _ => None,
    }
}

fn resolve_appearance<'a>(
    appearance: Option<&'a ActorAppearance>,
    models: &'a Assets<BlockbenchModel>,
    images: &'a Assets<Image>,
) -> Option<(Vec<TextureOverlay<'a>>, Vec<BoneEdit<'a>>)> {
    let Some(appearance) = appearance else {
        return Some((Vec::new(), Vec::new()));
    };
    let overlays = appearance
        .overlays
        .iter()
        .map(|layer| {
            Some(TextureOverlay {
                texture_slot: layer.texture_slot,
                image: images.get(&layer.image)?,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    let edits = appearance
        .bone_edits
        .iter()
        .map(|edit| {
            Some(BoneEdit {
                target: &edit.target,
                source: models.get(&edit.model)?,
                source_group: &edit.source_group,
                mode: edit.mode,
                offset: edit.offset,
            })
        })
        .collect::<Option<Vec<_>>>()?;
    Some((overlays, edits))
}

enum PreparedRender {
    Base,
    Overlay(Image),
    Variant(bones_cubed_blockbench::BuiltModel),
}

fn prepare_render(
    model: &BlockbenchModel,
    overlays: &[TextureOverlay<'_>],
    edits: &[BoneEdit<'_>],
) -> Result<PreparedRender, BlockbenchError> {
    if !edits.is_empty() {
        return model
            .build_variant(overlays, edits)
            .map(PreparedRender::Variant);
    }
    if !overlays.is_empty() {
        return model.compose_atlas(overlays).map(PreparedRender::Overlay);
    }
    Ok(PreparedRender::Base)
}

struct RenderParts {
    mesh: Handle<Mesh>,
    bindposes: Handle<SkinnedMeshInverseBindposes>,
    joints: Arc<[Joint]>,
    material: Handle<DefaultTilesetMaterial>,
    has_geometry: bool,
}

/// Actors render with the default tileset material, so they are lit and face
/// shaded exactly like the blocks around them.
fn material(atlas: Handle<Image>, face_shading: f32) -> DefaultTilesetMaterial {
    DefaultTilesetMaterial::init(TilesetMaterialSettings {
        texture: atlas,
        alpha_mode: AlphaMode::Mask(0.05),
        face_shading,
    })
}

/// The tileset material samples a texture array, so the atlas is bound as an
/// array with one layer.
fn array_atlas(mut atlas: Image) -> Image {
    atlas.texture_view_descriptor = Some(TextureViewDescriptor {
        dimension: Some(TextureViewDimension::D2Array),
        ..default()
    });
    atlas
}
