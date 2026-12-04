use bevy::prelude::*;
use bones_cubed_actor::ActorSystemSets;
use bones_cubed_tileset::TilesetSystemSet;

pub mod chunk;
pub mod fixed_actor;
#[cfg(feature = "gizmos")]
pub mod gizmos;
pub mod pack;
pub mod param;
pub mod picking;
pub mod pos;
pub mod remesh;
pub mod world;

pub use bones_cubed_common::mesh;

pub struct WorldPlugin;
impl Plugin for WorldPlugin {
    fn build(&self, app_: &mut App) {
        app_.add_plugins(MeshPickingPlugin)
            .init_asset::<pack::Pack>()
            .init_asset_loader::<pack::PackAssetLoader>()
            .init_resource::<pack::ContentRegistry>()
            .add_systems(PreUpdate, pack::update_content_registry)
            .init_resource::<fixed_actor::FixedActorTypes>()
            .register_type::<fixed_actor::FixedActor>()
            .register_type::<chunk::BChunk>()
            .register_type::<chunk::BChunkCulling>()
            .register_type::<remesh::RenderedChunk>()
            .register_type::<remesh::NeedsRemesh>()
            .register_type::<remesh::ChunkSubMesh>()
            .register_type::<picking::PickableChunk>()
            .add_systems(
                Update,
                (
                    fixed_actor::sync_fixed_actors.in_set(WorldSystemSets::SyncFixedActors),
                    remesh::find_dirty_chunks.in_set(WorldSystemSets::FindDirtyChunks),
                    remesh::remesh_chunks.in_set(WorldSystemSets::RemeshChunks),
                    picking::update_hover.in_set(WorldSystemSets::UpdateHover),
                ),
            )
            .configure_sets(
                Update,
                (
                    WorldSystemSets::SyncFixedActors.before(ActorSystemSets::BuildActorModel),
                    WorldSystemSets::SyncFixedActors.before(WorldSystemSets::FindDirtyChunks),
                    WorldSystemSets::SyncFixedActors.before(WorldSystemSets::UpdateHover),
                    WorldSystemSets::FindDirtyChunks.before(WorldSystemSets::RemeshChunks),
                    WorldSystemSets::RemeshChunks.before(TilesetSystemSet::UpdateMaterialReference),
                    WorldSystemSets::RemeshChunks.before(WorldSystemSets::UpdateHover),
                ),
            )
            .add_observer(fixed_actor::discard_fixed_actors)
            .add_observer(fixed_actor::clear_fixed_actor_footprint)
            .add_observer(world::chunk_spawned)
            .add_observer(world::chunk_despawned)
            .add_observer(chunk::update_chunk_transform);
    }
}

/// System sets for the world plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, SystemSet)]
pub enum WorldSystemSets {
    /// Synchronizes actor entities with their backing blocks.
    SyncFixedActors,
    FindDirtyChunks,
    RemeshChunks,
    UpdateHover,
}
