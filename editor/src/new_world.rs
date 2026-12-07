//! Settings of the new world dialog.

use std::sync::Arc;

use bevy::prelude::*;
use bones_cubed::block::asset::Block;
use bones_cubed::common::ContentId;
use bones_cubed::world::bounds::WorldBounds;
use bones_cubed::world::generator::{FlatGenerator, WorldGenerator};
use bones_cubed::world::pack::{ContentRegistry, Pack};
use bones_cubed::world::pos::ChunkPos;
use neko_maid::prelude::*;

/// Picked as the floor when a pack has it.
const PREFERRED_FLOOR: &str = "<block:terrain:grass>";
/// The largest world side the dialog offers, in chunks.
const MAX_SIZE: u32 = 64;

/// A finite world: a box of chunks around the origin, with a flat floor.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct NewWorld {
    /// Chunks along X, Y and Z.
    pub size: UVec3,
    /// Layers of floor blocks, from `y = 0`.
    pub floor_height: u32,
    /// The floor block's content ID.
    pub floor: Option<String>,
    pub lock_chunks: bool,
}

impl Default for NewWorld {
    fn default() -> Self {
        Self {
            size: UVec3::new(5, 2, 5),
            floor_height: 1,
            floor: None,
            lock_chunks: false,
        }
    }
}

impl NewWorld {
    /// Chunks centered on the origin along X and Z, from `y = 0` up.
    pub fn bounds(&self) -> WorldBounds {
        let size = self
            .size
            .clamp(UVec3::ONE, UVec3::splat(MAX_SIZE))
            .as_ivec3();
        let min = IVec3::new(-size.x / 2, 0, -size.z / 2);
        let max = min + size - IVec3::ONE;
        WorldBounds::from_corners(ChunkPos(min), ChunkPos(max))
    }

    /// The flat floor generator, or `None` for an empty world.
    pub fn generator(
        &self,
        registry: &ContentRegistry,
    ) -> Result<Option<Arc<dyn WorldGenerator>>, String> {
        let Some(floor) = &self.floor else {
            return Ok(None);
        };
        if self.floor_height == 0 {
            return Ok(None);
        }
        let id: ContentId = floor
            .parse()
            .map_err(|error| format!("Invalid floor block {floor}: {error}"))?;
        let block = registry
            .handle(&id)
            .and_then(|handle| handle.clone().try_typed::<Block>().ok())
            .ok_or_else(|| format!("The floor block {floor} is not loaded"))?;
        let floor = FlatGenerator::new(registry, block, self.floor_height)
            .map_err(|error| error.to_string())?;
        Ok(Some(Arc::new(floor)))
    }

    /// Applies a `{ name, value }` event from the dialog. Returns whether it
    /// was one of the dialog's fields.
    pub fn apply(&mut self, name: &str, value: &Value) -> bool {
        let count = || value.as_f64().map(|n| n.max(0.0).round() as u32);
        match name {
            "width" => self.size.x = count().unwrap_or(self.size.x),
            "height" => self.size.y = count().unwrap_or(self.size.y),
            "depth" => self.size.z = count().unwrap_or(self.size.z),
            "floor-height" => self.floor_height = count().unwrap_or(self.floor_height),
            "floor-block" => self.floor = value.as_str().map(str::to_owned),
            "lock-chunks" => self.lock_chunks = value.as_bool().unwrap_or(self.lock_chunks),
            _ => return false,
        }
        true
    }

    /// Picks a floor from the offered blocks if the current one is not
    /// among them.
    pub fn choose_floor(&mut self, blocks: &[String]) {
        if self
            .floor
            .as_ref()
            .is_some_and(|floor| blocks.contains(floor))
        {
            return;
        }
        self.floor = blocks
            .iter()
            .find(|block| *block == PREFERRED_FLOOR)
            .or(blocks.first())
            .cloned();
    }

    /// Writes the settings to the UI's variables.
    pub fn show(&self, tree: &mut NekoUITree) {
        tree.set_var("new-width", self.size.x);
        tree.set_var("new-height", self.size.y);
        tree.set_var("new-depth", self.size.z);
        tree.set_var("new-floor-height", self.floor_height);
        tree.set_var(
            "new-floor-block",
            self.floor.clone().map_or(Value::Null, Value::from),
        );
        tree.set_var("new-lock-chunks", self.lock_chunks);
    }
}

/// The content IDs of the blocks in these packs, in pack order.
pub(crate) fn pack_blocks(
    packs: &[Handle<Pack>],
    assets: &Assets<Pack>,
    registry: &ContentRegistry,
) -> Vec<String> {
    packs
        .iter()
        .filter_map(|pack| assets.get(pack))
        .flat_map(Pack::blocks)
        .filter_map(|block| registry.id(block.id()))
        .map(ToString::to_string)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bounds(size: [u32; 3]) -> (IVec3, IVec3) {
        let world = NewWorld {
            size: UVec3::from(size),
            ..default()
        };
        let bounds = world.bounds();
        (*bounds.min(), *bounds.max())
    }

    #[test]
    fn worlds_are_centered_and_start_at_y_zero() {
        assert_eq!(
            bounds([5, 2, 5]),
            (IVec3::new(-2, 0, -2), IVec3::new(2, 1, 2))
        );
        assert_eq!(
            bounds([4, 1, 1]),
            (IVec3::new(-2, 0, 0), IVec3::new(1, 0, 0))
        );
        assert_eq!(bounds([0, 0, 0]), (IVec3::ZERO, IVec3::ZERO));
    }

    #[test]
    fn dialog_events_update_the_settings() {
        let mut world = NewWorld::default();
        assert!(world.apply("width", &Value::from(8.0)));
        assert!(world.apply("lock-chunks", &Value::from(true)));
        assert!(world.apply("floor-block", &Value::from("<block:terrain:dirt>")));
        assert!(!world.apply("other", &Value::from(1.0)));
        assert_eq!(world.size.x, 8);
        assert!(world.lock_chunks);
        assert_eq!(world.floor.as_deref(), Some("<block:terrain:dirt>"));
    }

    #[test]
    fn the_floor_prefers_grass() {
        let mut world = NewWorld::default();
        let blocks = ["<block:terrain:dirt>", PREFERRED_FLOOR].map(String::from);
        world.choose_floor(&blocks);
        assert_eq!(world.floor.as_deref(), Some(PREFERRED_FLOOR));
        world.floor = Some(blocks[0].clone());
        world.choose_floor(&blocks);
        assert_eq!(world.floor.as_deref(), Some("<block:terrain:dirt>"));
        world.choose_floor(&[]);
        assert_eq!(world.floor, None);
    }
}
