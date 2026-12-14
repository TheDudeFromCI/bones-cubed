use bevy::prelude::*;
#[cfg(feature = "render")]
use bones_cubed_actor::ActorSystemSets;
#[cfg(feature = "render")]
use bones_cubed_tileset::TilesetSystemSet;

pub mod bounds;
pub mod builtin;
pub mod chunk;
pub mod deletion;
pub mod fixed_actor;
pub mod generator;
#[cfg(feature = "gizmos")]
pub mod gizmos;
pub mod logical_pos;
pub mod movement;
pub mod pack;
pub mod param;
#[cfg(feature = "render")]
pub mod picking;
pub mod pos;
pub mod raycast;
#[cfg(feature = "render")]
pub mod remesh;
pub mod world;

#[cfg(feature = "render")]
pub use bones_cubed_common::mesh;

pub struct WorldPlugin;
impl Plugin for WorldPlugin {
    fn build(&self, app_: &mut App) {
        app_.init_asset::<pack::Pack>()
            .init_asset_loader::<pack::PackAssetLoader>()
            .init_resource::<pack::ContentRegistry>()
            .init_resource::<generator::WorldGenerators>()
            .register_type::<deletion::MarkedForDeletion>()
            .add_systems(
                PreUpdate,
                pack::update_content_registry.after(bevy::asset::AssetTrackingSystems),
            )
            .init_resource::<fixed_actor::FixedActorTypes>()
            .register_type::<fixed_actor::FixedActor>()
            .register_type::<chunk::BChunk>()
            .register_type::<logical_pos::LogicalPos>()
            .register_type::<raycast::RayCastMode>()
            .register_type::<raycast::RayCastSettings>()
            .add_message::<movement::MoveActorTo>()
            .add_message::<movement::ActorArrived>()
            .add_systems(
                Update,
                (
                    fixed_actor::sync_fixed_actors.in_set(WorldSystemSets::SyncFixedActors),
                    (movement::move_actors, movement::start_actor_moves)
                        .chain()
                        .in_set(WorldSystemSets::MoveActors),
                ),
            )
            .add_observer(fixed_actor::discard_fixed_actors)
            .add_observer(fixed_actor::clear_fixed_actor_footprint)
            .add_observer(logical_pos::init_logical_pos)
            .add_observer(world::chunk_spawned)
            .add_observer(world::chunk_despawned)
            .add_observer(chunk::update_chunk_transform);

        #[cfg(not(feature = "render"))]
        app_.init_asset::<pack::HeadlessPackAsset>()
            .init_asset_loader::<pack::HeadlessPackAssetLoader>();

        builtin::register(app_);

        #[cfg(feature = "render")]
        app_.add_plugins(MeshPickingPlugin)
            .register_type::<chunk::BChunkCulling>()
            .register_type::<remesh::RenderedChunk>()
            .register_type::<remesh::NeedsRemesh>()
            .register_type::<remesh::ChunkSubMesh>()
            .register_type::<picking::PickableChunk>()
            .init_resource::<remesh::RemeshStats>()
            .register_type::<remesh::RemeshStats>()
            .init_resource::<remesh::CompositeCacheSettings>()
            .register_type::<remesh::CompositeCacheSettings>()
            .add_systems(
                Update,
                (
                    remesh::find_dirty_chunks.in_set(WorldSystemSets::FindDirtyChunks),
                    remesh::remesh_chunks.in_set(WorldSystemSets::RemeshChunks),
                    picking::update_hover.in_set(WorldSystemSets::UpdateHover),
                ),
            )
            .configure_sets(
                Update,
                (
                    WorldSystemSets::SyncFixedActors.before(ActorSystemSets::BuildActorModel),
                    WorldSystemSets::MoveActors.before(ActorSystemSets::PlayAnimation),
                    WorldSystemSets::SyncFixedActors.before(WorldSystemSets::FindDirtyChunks),
                    WorldSystemSets::SyncFixedActors.before(WorldSystemSets::UpdateHover),
                    WorldSystemSets::FindDirtyChunks.before(WorldSystemSets::RemeshChunks),
                    WorldSystemSets::RemeshChunks.before(TilesetSystemSet::UpdateMaterialReference),
                    WorldSystemSets::RemeshChunks.before(WorldSystemSets::UpdateHover),
                ),
            );
    }
}

/// System sets for the world plugin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, SystemSet)]
pub enum WorldSystemSets {
    /// Synchronizes actor entities with their backing blocks.
    SyncFixedActors,
    /// Starts actor moves from [`MoveActorTo`](movement::MoveActorTo)
    /// messages and advances moves in progress.
    MoveActors,
    #[cfg(feature = "render")]
    FindDirtyChunks,
    #[cfg(feature = "render")]
    RemeshChunks,
    #[cfg(feature = "render")]
    UpdateHover,
}
