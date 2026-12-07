//! Choose the block for each cell of an edit.

use bevy::prelude::*;
use bones_cubed_block::asset::Block;
use bones_cubed_world::pos::BlockPos;

/// Chooses the block for each cell of a region. Implement it, or pass a
/// closure, to add a filter.
pub trait Filter: Send + Sync + 'static {
    /// The new block for the cell at `pos`, which holds `current`, or `None`
    /// to leave the cell as it is.
    fn block(&self, pos: BlockPos, current: &Handle<Block>) -> Option<Handle<Block>>;
}

impl<F> Filter for F
where
    F: Fn(BlockPos, &Handle<Block>) -> Option<Handle<Block>> + Send + Sync + 'static,
{
    fn block(&self, pos: BlockPos, current: &Handle<Block>) -> Option<Handle<Block>> {
        self(pos, current)
    }
}

/// Sets every cell to one block.
#[derive(Debug, Clone)]
pub struct SingleBlock(pub Handle<Block>);

impl Filter for SingleBlock {
    fn block(&self, _: BlockPos, _: &Handle<Block>) -> Option<Handle<Block>> {
        Some(self.0.clone())
    }
}

/// Replaces one block with another and leaves other cells alone.
#[derive(Debug, Clone)]
pub struct Replace {
    pub from: Handle<Block>,
    pub to: Handle<Block>,
}

impl Filter for Replace {
    fn block(&self, _: BlockPos, current: &Handle<Block>) -> Option<Handle<Block>> {
        (*current == self.from).then(|| self.to.clone())
    }
}

/// Picks a block for each cell at random, in proportion to its weight. The
/// choice depends only on the seed and the cell's position, so running the
/// same filter again gives the same blocks.
#[derive(Debug, Clone)]
pub struct WeightedMix {
    seed: u64,
    blocks: Vec<(Handle<Block>, u32)>,
    total: u64,
}

impl WeightedMix {
    /// A mix of blocks with their weights. Blocks with weight `0` are never
    /// picked.
    ///
    /// # Panics
    ///
    /// Panics if every weight is `0`.
    pub fn new(seed: u64, blocks: impl IntoIterator<Item = (Handle<Block>, u32)>) -> Self {
        let blocks: Vec<_> = blocks
            .into_iter()
            .filter(|(_, weight)| *weight > 0)
            .collect();
        let total = blocks.iter().map(|(_, weight)| u64::from(*weight)).sum();
        assert!(total > 0, "a weighted mix needs a positive weight");
        Self {
            seed,
            blocks,
            total,
        }
    }
}

impl Filter for WeightedMix {
    fn block(&self, pos: BlockPos, _: &Handle<Block>) -> Option<Handle<Block>> {
        let mut pick = hash(self.seed, pos) % self.total;
        for (block, weight) in &self.blocks {
            let weight = u64::from(*weight);
            if pick < weight {
                return Some(block.clone());
            }
            pick -= weight;
        }
        unreachable!("the pick is below the total weight")
    }
}

/// A well-mixed hash of a seed and a position (SplitMix64 rounds).
fn hash(seed: u64, pos: BlockPos) -> u64 {
    let mut value = seed;
    for part in [pos.x, pos.y, pos.z] {
        value ^= u64::from(part as u32);
        value = value.wrapping_add(0x9e37_79b9_7f4a_7c15);
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^= value >> 31;
    }
    value
}

#[cfg(test)]
mod tests {
    use bevy::asset::uuid::Uuid;

    use super::*;

    fn block(n: u128) -> Handle<Block> {
        Handle::Uuid(Uuid::from_u128(n), std::marker::PhantomData)
    }

    #[test]
    fn replace_only_changes_matching_cells() {
        let filter = Replace {
            from: block(1),
            to: block(2),
        };
        let pos = BlockPos::new(0, 0, 0);
        assert_eq!(filter.block(pos, &block(1)), Some(block(2)));
        assert_eq!(filter.block(pos, &block(3)), None);
    }

    #[test]
    fn weighted_mix_is_repeatable_and_follows_weights() {
        let mix = WeightedMix::new(7, [(block(1), 3), (block(2), 1), (block(3), 0)]);
        let positions: Vec<_> = (0 .. 40)
            .flat_map(|x| (0 .. 100).map(move |z| BlockPos::new(x, 0, z)))
            .collect();
        let picks: Vec<_> = positions
            .iter()
            .map(|pos| mix.block(*pos, &block(9)).unwrap())
            .collect();
        let again: Vec<_> = positions
            .iter()
            .map(|pos| mix.block(*pos, &block(9)).unwrap())
            .collect();
        assert_eq!(picks, again);
        let first = picks.iter().filter(|b| **b == block(1)).count() as f32;
        assert!(!picks.contains(&block(3)));
        assert!((first / picks.len() as f32 - 0.75).abs() < 0.03, "{first}");
        let other_seed = WeightedMix::new(8, [(block(1), 3), (block(2), 1)]);
        assert!(
            positions
                .iter()
                .any(|pos| other_seed.block(*pos, &block(9)) != mix.block(*pos, &block(9)))
        );
    }

    #[test]
    fn closures_are_filters() {
        let filter = |pos: BlockPos, _: &Handle<Block>| (pos.y < 0).then(|| block(4));
        assert_eq!(
            filter.block(BlockPos::new(0, -1, 0), &block(1)),
            Some(block(4))
        );
        assert_eq!(
            Filter::block(&filter, BlockPos::new(0, 0, 0), &block(1)),
            None
        );
    }
}
