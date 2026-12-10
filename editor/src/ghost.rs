//! Non-interactive translucent geometry for previews.

use bevy::ecs::system::SystemParam;
use bevy::light::{NotShadowCaster, NotShadowReceiver};
use bevy::mesh::VertexAttributeValues;
use bevy::prelude::*;
use bones_cubed::actor::asset::Actor;
use bones_cubed::actor::blockbench::BlockbenchModel;
use bones_cubed::block::asset::Block;
use bones_cubed::tileset::material::{DefaultTilesetMaterial, Tileset, UseTileset};
use bones_cubed::world::chunk::Composition;
use bones_cubed::world::fixed_actor::{FixedActorRotation, FixedActorTypes};
use bones_cubed::world::pos::BlockPos;

use crate::block_icons::{actor_mesh, block_mesh};
use crate::clipboard::Clipboard;

const OPACITY: f32 = 0.46;

/// The geometry of one placement, in block coordinates.
#[derive(Clone, Debug, PartialEq)]
pub(crate) enum GhostModel {
    Block(Handle<Block>, u16),
    Composite(Composition),
    Actor(Handle<Block>, FixedActorRotation),
}

#[derive(Component)]
pub(crate) struct GhostTarget {
    pub world: Entity,
    pub pos: BlockPos,
    pub model: GhostModel,
}

#[derive(Default)]
pub(crate) struct ActiveGhost {
    entity: Option<Entity>,
    model: Option<GhostModel>,
}

#[derive(SystemParam)]
pub(crate) struct GhostMeshes<'w> {
    blocks: Res<'w, Assets<Block>>,
    actors: Res<'w, Assets<Actor>>,
    models: Res<'w, Assets<BlockbenchModel>>,
    fixed: Res<'w, FixedActorTypes>,
    meshes: ResMut<'w, Assets<Mesh>>,
    materials: ResMut<'w, Assets<StandardMaterial>>,
    tilesets: ResMut<'w, Assets<Tileset>>,
    tileset_materials: ResMut<'w, Assets<DefaultTilesetMaterial>>,
}

impl GhostMeshes<'_> {
    /// Builds child meshes under a preview root in local block coordinates.
    pub fn spawn(&mut self, commands: &mut Commands, root: Entity, model: &GhostModel) -> bool {
        match model {
            GhostModel::Block(block, state) => self.block(commands, root, block, *state),
            GhostModel::Composite(parts) => {
                let mut visible = false;
                for (block, state) in parts {
                    visible |= self.block(commands, root, block, *state);
                }
                visible
            }
            GhostModel::Actor(block, rotation) => {
                let Some((mesh, atlas, size)) = self
                    .fixed
                    .actor(block)
                    .and_then(|actor| self.actors.get(actor))
                    .and_then(|actor| self.models.get(actor.model()))
                    .and_then(|model| {
                        let (mesh, atlas) = actor_mesh(model, &self.meshes)?;
                        Some((mesh, atlas, self.fixed.size(block)?))
                    })
                else {
                    return false;
                };
                let material = self.materials.add(StandardMaterial {
                    base_color: Color::WHITE.with_alpha(OPACITY),
                    base_color_texture: Some(atlas),
                    alpha_mode: AlphaMode::Blend,
                    unlit: true,
                    ..default()
                });
                commands.spawn((
                    Self::part(root, self.meshes.add(mesh), actor_pose(size, *rotation)),
                    MeshMaterial3d(material),
                ));
                true
            }
        }
    }

    fn part(root: Entity, mesh: Handle<Mesh>, transform: Transform) -> impl Bundle {
        (
            ChildOf(root),
            Mesh3d(mesh),
            transform,
            Pickable::IGNORE,
            NotShadowCaster,
            NotShadowReceiver,
        )
    }

    fn block(
        &mut self,
        commands: &mut Commands,
        root: Entity,
        block: &Handle<Block>,
        state: u16,
    ) -> bool {
        let Some((mut mesh, tileset)) = self
            .blocks
            .get(block)
            .and_then(|asset| block_mesh(asset, state))
        else {
            return false;
        };
        let Some(tileset) = self.tilesets.get(&tileset) else {
            return false;
        };
        let Some(material) = tileset.default_material() else {
            // Registered custom materials may have no default texture material.
            // In that case the solid-color mesh still shows the exact geometry.
            let material = self.materials.add(StandardMaterial {
                base_color: Color::WHITE.with_alpha(OPACITY),
                alpha_mode: AlphaMode::Blend,
                unlit: true,
                ..default()
            });
            commands.spawn((
                Self::part(root, self.meshes.add(mesh), Transform::IDENTITY),
                MeshMaterial3d(material),
            ));
            return true;
        };
        let Some(material) = self.tileset_materials.get(&material).cloned() else {
            return false;
        };
        if let Some(VertexAttributeValues::Float32x4(colors)) =
            mesh.attribute_mut(Mesh::ATTRIBUTE_COLOR)
        {
            for color in colors {
                color[3] *= OPACITY;
            }
        }
        let name = tileset.name().to_owned();
        let material = self
            .tileset_materials
            .add(material.with_alpha_mode(AlphaMode::Blend));
        let tileset = self
            .tilesets
            .add(Tileset::new(name, vec![], material).with_alpha_mode(AlphaMode::Blend));
        commands.spawn((
            Self::part(root, self.meshes.add(mesh), Transform::IDENTITY),
            UseTileset(tileset),
        ));
        true
    }
}

fn actor_pose(size: UVec3, rotation: FixedActorRotation) -> Transform {
    let size = rotation.size(size).as_vec3();
    Transform::from_translation(size * Vec3::new(0.5, 0.0, 0.5))
        .with_rotation(rotation.quaternion())
}

pub(crate) fn show_placement(
    mut commands: Commands,
    targets: Query<&GhostTarget>,
    live: Query<(), With<GhostRoot>>,
    clipboard: Res<Clipboard>,
    mut meshes: GhostMeshes,
    mut active: Local<ActiveGhost>,
) {
    let Some(target) = targets.single().ok().filter(|_| !clipboard.is_pasting()) else {
        if let Some(entity) = active.entity.filter(|entity| live.contains(*entity)) {
            commands.entity(entity).insert(Visibility::Hidden);
        }
        return;
    };
    let transform = Transform::from_translation(target.pos.as_vec3());
    if let Some(entity) = active.entity.take().filter(|entity| live.contains(*entity)) {
        if active.model.as_ref() == Some(&target.model) {
            commands.entity(entity).insert((
                ChildOf(target.world),
                transform,
                Visibility::Inherited,
            ));
            active.entity = Some(entity);
            return;
        }
        commands.entity(entity).despawn();
    }
    let entity = commands
        .spawn((
            GhostRoot,
            ChildOf(target.world),
            transform,
            Visibility::Inherited,
        ))
        .id();
    if meshes.spawn(&mut commands, entity, &target.model) {
        active.entity = Some(entity);
        active.model = Some(target.model.clone());
    } else {
        commands.entity(entity).despawn();
    }
}

#[derive(Component)]
pub(crate) struct GhostRoot;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_actor_mesh_pivots_at_the_center_of_its_rotated_footprint() {
        let pose = actor_pose(UVec3::new(3, 2, 1), FixedActorRotation::Left);
        assert_eq!(pose.translation, Vec3::new(0.5, 0.0, 1.5));
        assert!((pose.rotation * Vec3::X).abs_diff_eq(Vec3::Z, 0.00001));
    }
}
