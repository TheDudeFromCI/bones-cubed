//! What an edit changed, so it can be undone and redone.

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bones_cubed_actor::ActorUuid;
use bones_cubed_block::asset::Block;
use bones_cubed_world::fixed_actor::FixedActorRotation;
use bones_cubed_world::pos::{BlockPos, ChunkPos, LocalPos};

/// The blocks and fixed actors one edit changed: one undo entry.
///
/// Block changes are stored per chunk as a palette and the changed cells, with
/// the block before and after, like a world file stores chunks.
#[derive(Debug, Default, Clone)]
pub struct ChangeSet {
    chunks: Vec<ChunkChanges>,
    actors: Vec<ActorChange>,
}

#[derive(Debug, Clone)]
pub(crate) struct ChunkChanges {
    pub pos: ChunkPos,
    pub palette: Vec<(Handle<Block>, u16)>,
    pub cells: Vec<CellChange>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct CellChange {
    pub index: u16,
    pub before: usize,
    pub after: usize,
}

/// A fixed actor an edit placed, removed or turned.
#[derive(Debug, Clone)]
pub(crate) enum ActorChange {
    Placed(FixedActorRecord),
    Removed(FixedActorRecord),
    Turned {
        before: FixedActorRecord,
        after: FixedActorRecord,
    },
}

#[derive(Debug, Clone)]
pub(crate) struct FixedActorRecord {
    pub anchor: BlockPos,
    pub block: Handle<Block>,
    pub size: UVec3,
    pub uuid: ActorUuid,
    pub rotation: FixedActorRotation,
}

impl FixedActorRecord {
    pub fn chunks(&self) -> impl Iterator<Item = ChunkPos> + use<> {
        let max = BlockPos(*self.anchor + self.size.as_ivec3() - IVec3::ONE);
        crate::shape::BlockBox::from_corners(self.anchor, max).chunks()
    }
}

impl ChangeSet {
    /// Whether the edit changed nothing.
    pub fn is_empty(&self) -> bool {
        self.chunks.is_empty() && self.actors.is_empty()
    }

    /// The number of blocks changed, not counting fixed actor footprints.
    pub fn block_count(&self) -> usize {
        self.chunks.iter().map(|chunk| chunk.cells.len()).sum()
    }

    /// The number of fixed actor changes.
    pub fn actor_count(&self) -> usize {
        self.actors.len()
    }

    /// Every chunk the changes touch, including fixed actor footprints.
    pub fn chunks(&self) -> Vec<ChunkPos> {
        let mut chunks: Vec<_> = self
            .chunks
            .iter()
            .map(|chunk| chunk.pos)
            .chain(self.actors.iter().flat_map(|change| {
                let records = match change {
                    ActorChange::Placed(record) | ActorChange::Removed(record) => {
                        [Some(record), None]
                    }
                    ActorChange::Turned { before, after } => [Some(before), Some(after)],
                };
                records
                    .into_iter()
                    .flatten()
                    .flat_map(FixedActorRecord::chunks)
            }))
            .collect();
        chunks.sort_by_key(|pos| pos.to_array());
        chunks.dedup();
        chunks
    }

    pub(crate) fn chunk_changes(&self) -> &[ChunkChanges] {
        &self.chunks
    }

    pub(crate) fn actor_changes(&self) -> &[ActorChange] {
        &self.actors
    }
}

/// Collects changes while an edit runs.
#[derive(Default)]
pub(crate) struct Recorder {
    chunks: HashMap<ChunkPos, ChunkRecording>,
    actors: Vec<ActorChange>,
}

#[derive(Default)]
struct ChunkRecording {
    palette: Vec<(Handle<Block>, u16)>,
    lookup: HashMap<(AssetId<Block>, u16), usize>,
    /// Cell index to the first block before and the latest block after.
    cells: HashMap<u16, (usize, usize)>,
}

impl ChunkRecording {
    fn key(&mut self, (block, state): (&Handle<Block>, u16)) -> usize {
        *self.lookup.entry((block.id(), state)).or_insert_with(|| {
            self.palette.push((block.clone(), state));
            self.palette.len() - 1
        })
    }
}

impl Recorder {
    pub fn block(
        &mut self,
        chunk: ChunkPos,
        local: LocalPos,
        before: (&Handle<Block>, u16),
        after: (&Handle<Block>, u16),
    ) {
        let recording = self.chunks.entry(chunk).or_default();
        let (before, after) = (recording.key(before), recording.key(after));
        recording
            .cells
            .entry(cell_index(local))
            .and_modify(|cell| cell.1 = after)
            .or_insert((before, after));
    }

    pub fn actor(&mut self, change: ActorChange) {
        self.actors.push(change);
    }

    pub fn finish(self) -> ChangeSet {
        let mut chunks: Vec<_> = self
            .chunks
            .into_iter()
            .filter_map(|(pos, recording)| {
                let mut cells: Vec<_> = recording
                    .cells
                    .into_iter()
                    .filter(|(_, (before, after))| before != after)
                    .map(|(index, (before, after))| CellChange {
                        index,
                        before,
                        after,
                    })
                    .collect();
                cells.sort_by_key(|cell| cell.index);
                (!cells.is_empty()).then_some(ChunkChanges {
                    pos,
                    palette: recording.palette,
                    cells,
                })
            })
            .collect();
        chunks.sort_by_key(|chunk| chunk.pos.to_array());
        ChangeSet {
            chunks,
            actors: self.actors,
        }
    }
}

pub(crate) fn cell_index(local: LocalPos) -> u16 {
    (local.x + local.y * 16 + local.z * 256) as u16
}

pub(crate) fn cell_pos(chunk: ChunkPos, index: u16) -> BlockPos {
    let index = i32::from(index);
    BlockPos(*chunk * 16 + IVec3::new(index % 16, index / 16 % 16, index / 256))
}
