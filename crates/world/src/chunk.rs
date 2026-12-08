use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bones_cubed_block::asset::Block;
#[cfg(feature = "render")]
use bones_cubed_block::models::BlockModel;
#[cfg(feature = "render")]
use bones_cubed_block::models::culling::Culling;

#[cfg(feature = "render")]
use crate::pos::BlockFace;
use crate::pos::{ChunkPos, LocalPos};
use crate::world::BWorld;

/// A chunk of blocks in the world, represented as a 16x16x16 grid of block
/// handles and states.
#[derive(Debug, Component, Reflect)]
#[type_path = "bones_cubed::world::chunk"]
#[require(Transform)]
pub struct BChunk {
    /// The position of the chunk in the world.
    pos: ChunkPos,

    /// A small data container that tracks the unique block types present in
    /// this chunk.
    unique: UniqueBlockTypes,

    /// The blocks in this chunk, stored as a flat vector of length 4096
    /// (16x16x16).
    #[reflect(ignore)]
    blocks: Vec<(Handle<Block>, u16)>,

    #[reflect(ignore)]
    pub(crate) fixed_actors: HashMap<LocalPos, Entity>,
    #[reflect(ignore)]
    pub(crate) removed_fixed_actors: HashSet<Entity>,
}

/// Marks a visual copy of a chunk whose blocks should not spawn fixed actors.
#[derive(Component)]
pub struct RenderOnlyChunk;

impl BChunk {
    /// Creates a new chunk filled with the given block type.
    pub fn new(pos: ChunkPos, fill: Handle<Block>) -> Self {
        Self {
            pos,
            unique: UniqueBlockTypes {
                types: {
                    let mut map = HashMap::default();
                    map.insert(fill.clone(), 16 * 16 * 16);
                    map
                },
            },
            blocks: vec![(fill, 0); 16 * 16 * 16],
            fixed_actors: HashMap::default(),
            removed_fixed_actors: HashSet::default(),
        }
    }

    /// Gets the position of this chunk in the world.
    pub fn pos(&self) -> ChunkPos {
        self.pos
    }

    /// Gets the block at the given position in this chunk.
    pub fn get_block(&self, pos: LocalPos) -> &Handle<Block> {
        self.get_block_with_state(pos).0
    }

    /// Gets the block handle and state at the given position.
    pub fn get_block_with_state(&self, pos: LocalPos) -> (&Handle<Block>, u16) {
        let (block, state) = &self.blocks[index(pos)];
        (block, *state)
    }

    /// Gets the fixed actor occupying this slot. After an edit, the world
    /// plugin clears references in the other occupied cells during sync.
    pub fn get_fixed_actor(&self, pos: LocalPos) -> Option<Entity> {
        self.fixed_actors.get(&pos).copied()
    }

    /// Sets the block at the given position with its default state.
    ///
    /// Returns `true` if either the handle or state changed.
    ///
    /// When rendering, use [`BChunkWriter`](crate::param::BChunkWriter) to
    /// update culling and mark live chunks for remeshing. The first remesh
    /// calculates culling for chunks built with this method before spawning.
    /// Use the writer's placement methods to reserve a multi-cell actor's
    /// full footprint.
    pub fn set_block_unchecked(&mut self, pos: LocalPos, block: &Handle<Block>) -> bool {
        self.set_block_with_state_unchecked(pos, block, 0)
    }

    /// Sets the block handle and state without updating the chunk mesh.
    /// Returns `true` if either value changed. Use the chunk writer on live
    /// chunks to schedule a remesh.
    pub fn set_block_with_state_unchecked(
        &mut self,
        pos: LocalPos,
        block: &Handle<Block>,
        state: u16,
    ) -> bool {
        let index = index(pos);
        let (current, current_state) = &mut self.blocks[index];
        if current == block {
            return std::mem::replace(current_state, state) != state;
        }
        if let Some(entity) = self.fixed_actors.remove(&pos) {
            self.removed_fixed_actors.insert(entity);
        }
        self.unique.decrement(current);
        *current = block.clone();
        *current_state = state;
        self.unique.increment(block);
        true
    }

    /// Visits all cells in storage order, with X changing fastest, then Y and
    /// Z.
    pub fn blocks(&self) -> impl Iterator<Item = (LocalPos, &Handle<Block>)> {
        self.blocks_with_states()
            .map(|(pos, block, _)| (pos, block))
    }

    /// Visits all cells with their states, with X changing fastest, then Y
    /// and Z.
    pub fn blocks_with_states(&self) -> impl Iterator<Item = (LocalPos, &Handle<Block>, u16)> {
        self.blocks
            .iter()
            .enumerate()
            .map(|(index, (block, state))| {
                let index = index as i32;
                (
                    LocalPos::new(index % 16, index / 16 % 16, index / 256),
                    block,
                    *state,
                )
            })
    }

    /// Gets an iterator over the unique block types present in this chunk.
    pub fn unique_block_types(&self) -> impl Iterator<Item = &Handle<Block>> {
        self.unique.types.keys()
    }

    /// Gets each block type present in this chunk with the number of cells
    /// that hold it. The counts add up to 4096.
    pub fn block_counts(&self) -> impl Iterator<Item = (&Handle<Block>, usize)> {
        self.unique
            .types
            .iter()
            .map(|(block, count)| (block, *count))
    }
}

/// Stores the model culling information for each block within the chunk. This
/// is used to optimize mesh generation and rendering by determining which faces
/// of a block are visible based on the adjacent blocks.
#[cfg(feature = "render")]
#[derive(Debug, Component, Reflect)]
#[type_path = "bones_cubed::world::chunk"]
pub struct BChunkCulling {
    #[reflect(ignore)]
    blocks: Vec<Culling>,
}

#[cfg(feature = "render")]
impl BChunkCulling {
    /// Creates a new BChunkCulling with all blocks initialized to `UNKNOWN`
    /// culling value.
    ///
    /// Any `UNKNOWN` culling values will be recalculated during remeshing, or
    /// can be manually recalculated using the [`Self::recalculate_culling_at`]
    /// method.
    pub fn new() -> Self {
        Self {
            blocks: vec![Culling::UNKNOWN; 16 * 16 * 16],
        }
    }

    /// Gets the culling information for the block at the given position in this
    /// chunk.
    pub fn get_culling(&self, pos: LocalPos) -> Culling {
        let index = index(pos);
        self.blocks[index]
    }

    /// Sets the culling information for the block at the given position to the
    /// given culling value.
    ///
    /// Returns `true` if the culling value was changed, or `false` if the new
    /// culling value matches the existing culling value.
    ///
    /// This method does not account for the block stored at the given position,
    /// which may lead to odd rendering if used incorrectly. It is recommended
    /// to use the [`Self::recalculate_culling_at`] method instead, which will
    /// calculate the correct culling value based on the correct block models.
    pub fn set_culling_unchecked(&mut self, pos: LocalPos, culling: Culling) -> bool {
        let index = index(pos);
        let old_culling = self.blocks[index];
        self.blocks[index] = culling;
        old_culling != culling
    }

    /// Recalculates the culling information for the block at the given position
    /// based on the adjacent blocks within this chunk.
    ///
    /// Use [`BChunkWriterInner::recalculate_culling_at`](crate::param::BChunkWriterInner::recalculate_culling_at)
    /// to include adjacent chunks in the parent world.
    ///
    /// Returns true if the culling value was modified, or false if the culling
    /// value was already correct.
    pub fn recalculate_culling_at(
        &mut self,
        blocks: &Res<Assets<Block>>,
        chunk: &BChunk,
        pos: LocalPos,
    ) -> bool {
        self.recalculate_with_neighbours(blocks, chunk, pos, |_| None, |_| {})
    }

    pub(crate) fn recalculate_with_neighbours<'a>(
        &mut self,
        blocks: &Assets<Block>,
        chunk: &BChunk,
        pos: LocalPos,
        neighbour: impl Fn(BlockFace) -> Option<&'a BChunk>,
        mut on_missing_neighbour_block: impl FnMut(AssetId<Block>),
    ) -> bool {
        let mut adjacent_model = |face: BlockFace| {
            let direction = face.direction_vector();
            if let Some(local) = pos.try_add(direction) {
                return blocks.get(chunk.get_block(local)).map(Block::model);
            }

            let Some(neighbour) = neighbour(face) else {
                return Some(&BlockModel::Empty);
            };
            let block = neighbour.get_block((IVec3::from(pos) + direction).into());
            let model = blocks.get(block).map(Block::model);
            if model.is_none() {
                on_missing_neighbour_block(block.id());
            }
            model
        };

        let cull_value = Culling::calculate_culling(
            blocks
                .get(chunk.get_block(pos))
                .map_or(&BlockModel::Empty, Block::model),
            adjacent_model(BlockFace::Top),
            adjacent_model(BlockFace::Bottom),
            adjacent_model(BlockFace::North),
            adjacent_model(BlockFace::South),
            adjacent_model(BlockFace::East),
            adjacent_model(BlockFace::West),
        );
        self.set_culling_unchecked(pos, cull_value)
    }

    /// Marks a boundary for recalculation during the next remesh.
    pub fn invalidate_edge(&mut self, face: BlockFace) {
        for v in 0 .. 16 {
            for u in 0 .. 16 {
                let pos = match face {
                    BlockFace::Top => LocalPos::new(u, 15, v),
                    BlockFace::Bottom => LocalPos::new(u, 0, v),
                    BlockFace::North => LocalPos::new(u, v, 15),
                    BlockFace::South => LocalPos::new(u, v, 0),
                    BlockFace::East => LocalPos::new(15, u, v),
                    BlockFace::West => LocalPos::new(0, u, v),
                };
                self.set_culling_unchecked(pos, Culling::UNKNOWN);
            }
        }
    }
}

#[cfg(feature = "render")]
impl Default for BChunkCulling {
    fn default() -> Self {
        Self::new()
    }
}

/// A small data container that tracks the unique block types present in a
/// chunk, along with their counts.
#[derive(Debug, Default, Reflect)]
#[type_path = "bones_cubed::world::chunk"]
struct UniqueBlockTypes {
    /// A map of block types to the number of times they appear in a chunk. This
    /// is used to efficiently track which block types are present in a chunk,
    /// which can be useful for optimization purposes such as waiting for blocks
    /// to load before remeshing a chunk.
    types: HashMap<Handle<Block>, usize>,
}

impl UniqueBlockTypes {
    /// Increments the count of the given block type, adding it to the map if it
    /// is not already present.
    fn increment(&mut self, block: &Handle<Block>) {
        if !self.types.contains_key(block) {
            self.types.insert(block.clone(), 1);
        } else {
            *self.types.get_mut(block).unwrap() += 1;
        }
    }

    /// Decrements the count of the given block type, and removes it from the
    /// map if the count reaches zero.
    fn decrement(&mut self, block: &Handle<Block>) {
        if let Some(count) = self.types.get_mut(block) {
            *count -= 1;
            if *count == 0 {
                self.types.remove(block);
            }
        }
    }
}

/// Converts a block position within a chunk to an index in the blocks vector.
fn index(pos: LocalPos) -> usize {
    (pos.x + pos.y * 16 + pos.z * 16 * 16) as usize
}

/// An observer that listens for chunks being spawned, and updates their
/// transforms based on their chunk positions.
pub(super) fn update_chunk_transform(
    trigger: On<Add<BChunk>>,
    worlds: Query<&BWorld>,
    mut chunks: Query<(&BChunk, &mut Transform, &ChildOf)>,
) {
    let Ok((chunk, mut transform, ChildOf(world_entity))) = chunks.get_mut(trigger.entity) else {
        return;
    };

    // If this chunk isn't part of a world, don't update its transform.
    if worlds.get(*world_entity).is_err() {
        return;
    }

    let chunk_pos = chunk.pos();
    transform.translation = Vec3::new(
        chunk_pos.x as f32 * 16.0,
        chunk_pos.y as f32 * 16.0,
        chunk_pos.z as f32 * 16.0,
    );
}
