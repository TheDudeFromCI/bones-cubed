//! Copying a box of a world into a schematic.

use bevy::ecs::system::SystemParam;
use bevy::platform::collections::HashSet;
use bevy::prelude::*;
use bones_cubed_block::asset::Block;
use bones_cubed_edit::shape::BlockBox;
use bones_cubed_world::builtin::BuiltinContent;
use bones_cubed_world::chunk::BChunk;
use bones_cubed_world::fixed_actor::{FixedActor, FixedActorTypes};
use bones_cubed_world::pos::BlockPos;
use bones_cubed_world::world::BWorld;

use crate::marker::SchematicMarker;
use crate::schematic::{ActorConstructor, Schematic};

/// Reads boxes of loaded worlds into schematics.
#[derive(SystemParam)]
pub struct SchematicCapture<'w, 's> {
    worlds: Query<'w, 's, &'static BWorld>,
    chunks: Query<'w, 's, &'static BChunk>,
    actors: Query<'w, 's, (&'static FixedActor, &'static ChildOf)>,
    fixed_types: Res<'w, FixedActorTypes>,
    builtin: Res<'w, BuiltinContent>,
}

impl SchematicCapture<'_, '_> {
    /// Copies the blocks inside `bounds` into a new schematic. Returns `None`
    /// if `world` has no [`BWorld`], or the box has more than
    /// [`MAX_CELLS`](crate::format::MAX_CELLS) cells.
    ///
    /// - A cell in a chunk that is not loaded becomes air with the
    ///   [`SchematicMarker::Any`] marker, so pasting leaves it alone.
    /// - A cell held by a fixed actor becomes air. The actor becomes an
    ///   [`ActorConstructor`] only if its whole footprint is inside the box.
    /// - A composite block's composition is copied into the schematic's own
    ///   list.
    pub fn capture(&self, world: Entity, bounds: BlockBox) -> Option<Schematic> {
        let world = self.worlds.get(world).ok()?;
        crate::format::cell_count(bounds.size()).ok()?;
        let air = self.builtin.air();
        let mut schematic = Schematic::new(bounds.size(), air.clone());
        let mut actors = HashSet::new();
        let min = *bounds.min();
        for pos in bounds.blocks() {
            let cell = (*pos - min).as_uvec3();
            let chunk = world
                .get_chunk(pos.chunk_pos())
                .and_then(|chunk| self.chunks.get(chunk).ok());
            let Some(chunk) = chunk else {
                schematic.set_marker(cell, Some(SchematicMarker::Any));
                continue;
            };
            let local = pos.local_pos();
            if let Some(actor) = chunk.get_fixed_actor(local) {
                actors.insert(actor);
                continue;
            }
            let (block, mut state) = chunk.get_block_with_state(local);
            if block == self.builtin.composite() {
                // Chunk and schematic each have their own composition list.
                let parts = chunk.composition(state).unwrap_or_default().to_vec();
                state = schematic.add_composition(parts)?;
            }
            if self.fixed_types.actor(block).is_none()
                && !schematic.set_block_with_state(cell, block, state)
            {
                return None;
            }
        }

        for entity in actors {
            if let Some(constructor) = self.constructor(entity, bounds) {
                schematic.push_actor(constructor);
            }
        }
        Some(schematic)
    }

    fn constructor(&self, entity: Entity, bounds: BlockBox) -> Option<ActorConstructor> {
        let (fixed, child_of) = self.actors.get(entity).ok()?;
        let chunk = self.chunks.get(child_of.parent()).ok()?;
        let anchor = BlockPos(*chunk.pos() * 16 + IVec3::from(fixed.pos()));
        let max = BlockPos(*anchor + fixed.size().as_ivec3() - IVec3::ONE);
        if !bounds.contains(anchor) || !bounds.contains(max) {
            return None;
        }
        let marker: &Handle<Block> = chunk.get_block(fixed.pos());
        Some(ActorConstructor {
            anchor: (*anchor - *bounds.min()).as_uvec3(),
            size: fixed.size(),
            rotation: fixed.rotation(),
            actor: self.fixed_types.actor(marker)?.clone(),
        })
    }
}
