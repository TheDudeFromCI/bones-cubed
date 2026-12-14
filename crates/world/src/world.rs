use bevy::platform::collections::HashMap;
use bevy::prelude::*;

use crate::chunk::BChunk;
#[cfg(feature = "render")]
use crate::chunk::BChunkCulling;
#[cfg(feature = "render")]
use crate::pos::BlockFace;
use crate::pos::ChunkPos;
#[cfg(feature = "render")]
use crate::remesh::RenderedChunk;

/// This component acts as the root of a world, containing chunk references as
/// its children.
#[derive(Debug, Default, Component)]
#[require(Transform)]
pub struct BWorld {
    /// A map of chunk positions to their corresponding chunk entities.
    chunks: HashMap<ChunkPos, Entity>,
}

impl BWorld {
    /// Gets the entity of the chunk at the given position, if it exists.
    pub fn get_chunk(&self, pos: ChunkPos) -> Option<Entity> {
        self.chunks.get(&pos).cloned()
    }

    /// Every loaded chunk of this world with its entity, in no particular
    /// order.
    pub fn chunks(&self) -> impl ExactSizeIterator<Item = (ChunkPos, Entity)> + '_ {
        self.chunks.iter().map(|(&pos, &entity)| (pos, entity))
    }

    /// Inserts a chunk at the given position with the given entity.
    ///
    /// If a chunk already exists at that position, it will be replaced and its
    /// entity will be returned. Otherwise, `None` will be returned.
    ///
    /// This function is called internally when a chunk is spawned or despawned,
    /// and should not be called manually in most cases.
    pub fn insert_chunk(&mut self, pos: ChunkPos, entity: Entity) -> Option<Entity> {
        self.chunks.insert(pos, entity)
    }

    /// Removes the chunk at the given position, if it exists, and returns its
    /// entity.
    ///
    /// This function is called internally when a chunk is despawned, and should
    /// not be called manually in most cases.
    pub fn remove_chunk(&mut self, pos: ChunkPos) -> Option<Entity> {
        self.chunks.remove(&pos)
    }

    #[cfg(feature = "render")]
    pub(crate) fn get_neighbour(&self, pos: ChunkPos, face: BlockFace) -> Option<Entity> {
        let direction = face.direction_vector();
        self.get_chunk(ChunkPos::new(
            pos.x.checked_add(direction.x)?,
            pos.y.checked_add(direction.y)?,
            pos.z.checked_add(direction.z)?,
        ))
    }

    #[cfg(feature = "render")]
    fn invalidate_neighbour_edges(
        &self,
        pos: ChunkPos,
        edges: &mut Query<(Option<&mut BChunkCulling>, Option<&mut RenderedChunk>)>,
    ) {
        for face in BlockFace::ALL {
            if let Some(entity) = self.get_neighbour(pos, face)
                && let Ok((culling, rendered)) = edges.get_mut(entity)
            {
                if let Some(mut culling) = culling {
                    culling.invalidate_edge(face.opposite());
                }
                if let Some(mut rendered) = rendered {
                    rendered.is_dirty = true;
                }
            }
        }
    }
}

/// Observer that listens for chunks being spawned, and adds them to their
/// parent world's chunk map.
pub(super) fn chunk_spawned(
    trigger: On<Add<BChunk>>,
    chunks: Query<(Entity, &BChunk, &ChildOf)>,
    mut worlds: Query<&mut BWorld>,
    #[cfg(feature = "render")] mut edges: Query<(
        Option<&mut BChunkCulling>,
        Option<&mut RenderedChunk>,
    )>,
    mut commands: Commands,
) {
    let Ok((chunk_entity, chunk, ChildOf(world_entity))) = chunks.get(trigger.entity) else {
        warn!(
            "Chunk entity {} does not have a parent world",
            trigger.entity
        );
        return;
    };

    let Ok(mut world) = worlds.get_mut(*world_entity) else {
        warn!(
            "World entity {} does not have a BWorld component",
            world_entity
        );
        return;
    };

    if let Some(old_chunk) = world.insert_chunk(chunk.pos(), chunk_entity) {
        warn!(
            "Chunk entity {} at position {} replaced chunk entity {}. Despawning old chunk.",
            chunk_entity,
            chunk.pos(),
            old_chunk
        );
        commands.entity(old_chunk).despawn();
    }
    #[cfg(feature = "render")]
    world.invalidate_neighbour_edges(chunk.pos(), &mut edges);
}

/// Observer that listens for chunks being despawned, and removes them from
/// their parent world's chunk map.
pub(super) fn chunk_despawned(
    trigger: On<Remove<BChunk>>,
    chunks: Query<(&BChunk, &ChildOf)>,
    mut worlds: Query<&mut BWorld>,
    entities: Query<()>,
    #[cfg(feature = "render")] mut edges: Query<(
        Option<&mut BChunkCulling>,
        Option<&mut RenderedChunk>,
    )>,
) {
    let Ok((chunk, ChildOf(world_entity))) = chunks.get(trigger.entity) else {
        return;
    };

    let Ok(mut world) = worlds.get_mut(*world_entity) else {
        // Bevy queues the despawn of linked children after their parent.
        // Once the parent is gone, there is no chunk map left to update.
        if entities.contains(*world_entity) {
            warn!(
                "World entity {} does not have a BWorld component",
                world_entity
            );
        }
        return;
    };

    if world.get_chunk(chunk.pos()) == Some(trigger.entity) {
        world.remove_chunk(chunk.pos());
        #[cfg(feature = "render")]
        world.invalidate_neighbour_edges(chunk.pos(), &mut edges);
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use bevy::log::tracing::{self, Event, Level, Subscriber};
    use bevy::log::tracing_subscriber::Registry;
    use bevy::log::tracing_subscriber::layer::{Context, Layer, SubscriberExt};

    use super::*;

    struct Warnings(Arc<AtomicUsize>);

    impl<S: Subscriber> Layer<S> for Warnings {
        fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
            if event.metadata().target() == module_path!().trim_end_matches("::tests")
                && *event.metadata().level() == Level::WARN
            {
                self.0.fetch_add(1, Ordering::Relaxed);
            }
        }
    }

    #[test]
    fn despawning_a_world_removes_its_chunks_and_leaves_other_worlds_intact() {
        let warnings = Arc::new(AtomicUsize::new(0));
        let _subscriber =
            tracing::subscriber::set_default(Registry::default().with(Warnings(warnings.clone())));
        let mut app = App::new();
        app.add_observer(chunk_spawned)
            .add_observer(chunk_despawned);
        let world = app.world_mut();
        let mut spawn_world = || {
            let root = world.spawn(BWorld::default()).id();
            let pos = ChunkPos::new(0, 0, 0);
            let chunk = world
                .spawn((BChunk::new(pos, Handle::default()), ChildOf(root)))
                .id();
            assert_eq!(
                world.get::<BWorld>(root).unwrap().get_chunk(pos),
                Some(chunk)
            );
            (root, chunk)
        };
        let (root, chunk) = spawn_world();
        let (other_root, other_chunk) = spawn_world();

        assert!(world.despawn(root));
        assert!(world.get_entity(root).is_err());
        assert!(world.get_entity(chunk).is_err());

        let pos = ChunkPos::new(0, 0, 0);
        assert_eq!(
            world.get::<BWorld>(other_root).unwrap().get_chunk(pos),
            Some(other_chunk)
        );
        assert!(world.despawn(other_chunk));
        assert_eq!(
            world.get::<BWorld>(other_root).unwrap().get_chunk(pos),
            None
        );
        assert_eq!(warnings.load(Ordering::Relaxed), 0);

        let invalid_parent = world.spawn_empty().id();
        world.spawn((BChunk::new(pos, Handle::default()), ChildOf(invalid_parent)));
        assert_eq!(warnings.load(Ordering::Relaxed), 1);
    }
}
