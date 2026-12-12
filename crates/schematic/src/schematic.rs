//! The [`Schematic`] asset: a box of blocks with markers and fixed actor
//! constructors.

use std::collections::{BTreeMap, HashMap};

use bevy::asset::{UntypedAssetId, VisitAssetDependencies};
use bevy::prelude::*;
use bones_cubed_actor::asset::Actor;
use bones_cubed_block::asset::Block;
use bones_cubed_block::rotation::RotationAxis;
use bones_cubed_common::ContentId;
use bones_cubed_edit::shape::Axis;
use bones_cubed_world::fixed_actor::{FixedActorRotation, FixedActorTypes};
use bones_cubed_world::pack::{ContentRegistry, version_is_compatible};

use crate::format::{ActorConstructorData, MAX_PALETTE, SchematicError, SchematicFile, cell_count};
use crate::marker::SchematicMarker;

/// A fixed actor to create when a schematic is pasted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActorConstructor {
    /// The minimum corner of its footprint, from the schematic's minimum
    /// corner.
    pub anchor: UVec3,
    /// Its occupied footprint when the schematic was made. Pasting applies
    /// the rotation to the base size registered in [`FixedActorTypes`].
    pub size: UVec3,
    pub actor: Handle<Actor>,
    /// Its orientation relative to the actor definition.
    pub rotation: FixedActorRotation,
}

/// A box of blocks that acts like one large chunk, with an optional
/// [`SchematicMarker`] per cell and the fixed actors to create.
///
/// Positions are from the minimum corner, `0 ..size` on each axis. Load one
/// from a `.b3schem` file with the asset server, or convert a
/// [`SchematicFile`] with [`Self::from_file`].
#[derive(Debug, Clone, TypePath)]
#[type_path = "bones_cubed::schematic"]
pub struct Schematic {
    size: UVec3,
    palette: Vec<Handle<Block>>,
    states: Vec<u16>,
    lookup: HashMap<(AssetId<Block>, u16), u16>,
    cells: Vec<u16>,
    markers: Vec<Option<SchematicMarker>>,
    actors: Vec<ActorConstructor>,
    /// Like a chunk's compositions: a composite block's state is an index
    /// into this list.
    compositions: Vec<Vec<(Handle<Block>, u16)>>,
}

impl Asset for Schematic {}

impl VisitAssetDependencies for Schematic {
    fn visit_dependencies(&self, visit: &mut impl FnMut(UntypedAssetId)) {
        for block in &self.palette {
            visit(block.id().untyped());
        }
        for (block, _) in self.compositions.iter().flatten() {
            visit(block.id().untyped());
        }
        for actor in &self.actors {
            visit(actor.actor.id().untyped());
        }
    }
}

impl Schematic {
    /// A schematic filled with one block, with no markers or actors.
    ///
    /// Panics if a dimension is zero or the size has more than
    /// [`MAX_CELLS`](crate::format::MAX_CELLS) cells.
    pub fn new(size: UVec3, fill: Handle<Block>) -> Self {
        let cells = cell_count(size).unwrap_or_else(|error| panic!("{error}"));
        Self {
            size,
            lookup: HashMap::from([((fill.id(), 0), 0)]),
            palette: vec![fill],
            states: vec![0],
            cells: vec![0; cells],
            markers: vec![None; cells],
            actors: Vec::new(),
            compositions: Vec::new(),
        }
    }

    /// The schematic's compositions. A cell holding the composite block
    /// (`<block:bones3:composite>`) shows the composition its state points
    /// to.
    pub fn compositions(&self) -> &[Vec<(Handle<Block>, u16)>] {
        &self.compositions
    }

    /// The parts of one composition.
    pub fn composition(&self, index: u16) -> Option<&[(Handle<Block>, u16)]> {
        self.compositions.get(usize::from(index)).map(Vec::as_slice)
    }

    /// Adds a composition, or finds an equal one, and returns the state for
    /// a composite block that shows it. Returns `None` when the list has
    /// 65536 entries.
    pub fn add_composition(&mut self, parts: Vec<(Handle<Block>, u16)>) -> Option<u16> {
        if let Some(index) = self.compositions.iter().position(|c| *c == parts) {
            return Some(index as u16);
        }
        if self.compositions.len() >= MAX_PALETTE {
            return None;
        }
        self.compositions.push(parts);
        Some((self.compositions.len() - 1) as u16)
    }

    /// The number of cells along each axis.
    pub fn size(&self) -> UVec3 {
        self.size
    }

    /// The blocks the cells point to. It may hold blocks no cell uses any
    /// more; [`Self::to_file`] leaves those out.
    pub fn palette(&self) -> &[Handle<Block>] {
        &self.palette
    }

    fn index(&self, pos: UVec3) -> Option<usize> {
        pos.cmplt(self.size).all().then(|| {
            pos.x as usize
                + self.size.x as usize * (pos.z as usize + self.size.z as usize * pos.y as usize)
        })
    }

    /// Whether the position is inside the schematic.
    pub fn contains(&self, pos: UVec3) -> bool {
        pos.cmplt(self.size).all()
    }

    /// The block of a cell, or `None` outside the schematic.
    pub fn block(&self, pos: UVec3) -> Option<&Handle<Block>> {
        self.block_with_state(pos).map(|(block, _)| block)
    }

    /// The block and state of a cell, or `None` outside the schematic.
    pub fn block_with_state(&self, pos: UVec3) -> Option<(&Handle<Block>, u16)> {
        let entry = usize::from(self.cells[self.index(pos)?]);
        Some((&self.palette[entry], self.states[entry]))
    }

    /// Sets the block of a cell. Returns `false` outside the schematic, or if
    /// the palette is full (65536 blocks).
    pub fn set_block(&mut self, pos: UVec3, block: &Handle<Block>) -> bool {
        self.set_block_with_state(pos, block, 0)
    }

    /// Sets a cell's block and state. Returns `false` outside the schematic
    /// or when the palette has 65536 distinct block and state pairs.
    pub fn set_block_with_state(&mut self, pos: UVec3, block: &Handle<Block>, state: u16) -> bool {
        let Some(index) = self.index(pos) else {
            return false;
        };
        let Some(entry) = self.palette_entry(block, state) else {
            return false;
        };
        self.cells[index] = entry;
        true
    }

    fn palette_entry(&mut self, block: &Handle<Block>, state: u16) -> Option<u16> {
        let key = (block.id(), state);
        if let Some(&entry) = self.lookup.get(&key) {
            return Some(entry);
        }
        if self.palette.len() >= MAX_PALETTE {
            return None;
        }
        let entry = self.palette.len() as u16;
        self.palette.push(block.clone());
        self.states.push(state);
        self.lookup.insert(key, entry);
        Some(entry)
    }

    /// The marker of a cell. `None` outside the schematic or without one.
    pub fn marker(&self, pos: UVec3) -> Option<SchematicMarker> {
        self.markers[self.index(pos)?]
    }

    /// Sets or clears the marker of a cell. Returns `false` outside the
    /// schematic.
    pub fn set_marker(&mut self, pos: UVec3, marker: Option<SchematicMarker>) -> bool {
        let Some(index) = self.index(pos) else {
            return false;
        };
        self.markers[index] = marker;
        true
    }

    /// Every cell with its block and marker, in file order.
    pub fn cells(&self) -> impl Iterator<Item = (UVec3, &Handle<Block>, Option<SchematicMarker>)> {
        self.cells_with_states()
            .map(|(pos, block, _, marker)| (pos, block, marker))
    }

    /// Every cell with its block, state and marker, in file order.
    pub fn cells_with_states(
        &self,
    ) -> impl Iterator<Item = (UVec3, &Handle<Block>, u16, Option<SchematicMarker>)> {
        let size = self.size;
        self.cells
            .iter()
            .zip(&self.markers)
            .enumerate()
            .map(move |(index, (&cell, &marker))| {
                let index = index as u32;
                let pos = UVec3::new(
                    index % size.x,
                    index / (size.x * size.z),
                    index / size.x % size.z,
                );
                let entry = usize::from(cell);
                (pos, &self.palette[entry], self.states[entry], marker)
            })
    }

    /// The fixed actors to create.
    pub fn actors(&self) -> &[ActorConstructor] {
        &self.actors
    }

    /// Adds a fixed actor. Returns `false`, and adds nothing, if its
    /// footprint is empty or not inside the schematic.
    pub fn push_actor(&mut self, actor: ActorConstructor) -> bool {
        let fits = actor.size.min_element() > 0
            && (actor.anchor.as_u64vec3() + actor.size.as_u64vec3())
                .cmple(self.size.as_u64vec3())
                .all();
        if fits {
            self.actors.push(actor);
        }
        fits
    }

    /// Removes and returns the actor at an index of [`Self::actors`].
    ///
    /// Panics if the index is out of bounds.
    pub fn remove_actor(&mut self, index: usize) -> ActorConstructor {
        self.actors.remove(index)
    }

    /// Registers every fixed actor of the schematic in [`FixedActorTypes`],
    /// with the size and name from its definition, so
    /// [`PasteSchematic`](crate::paste::PasteSchematic) can place it. Actors
    /// whose definitions are not fixed are skipped. Returns `false` if a
    /// definition is not loaded yet; call it again once it is.
    pub fn register_fixed_actors(
        &self,
        actors: &Assets<Actor>,
        blocks: &mut Assets<Block>,
        fixed_types: &mut FixedActorTypes,
    ) -> bool {
        let mut ready = true;
        for constructor in &self.actors {
            match actors.get(&constructor.actor) {
                Some(definition) if definition.is_fixed() => {
                    fixed_types.register_sized(
                        blocks,
                        constructor.actor.clone(),
                        definition.name(),
                        definition.size(),
                    );
                }
                Some(_) => {}
                None => ready = false,
            }
        }
        ready
    }

    /// Builds a schematic of another size, moving each cell with `map`.
    fn remap(
        &self,
        size: UVec3,
        map: impl Fn(UVec3) -> UVec3,
        map_actor: impl Fn(&ActorConstructor) -> ActorConstructor,
    ) -> Self {
        let mut out = Self {
            size,
            palette: self.palette.clone(),
            states: self.states.clone(),
            lookup: self.lookup.clone(),
            cells: self.cells.clone(),
            markers: self.markers.clone(),
            actors: Vec::new(),
            compositions: self.compositions.clone(),
        };
        for (pos, _, marker) in self.cells() {
            let from = self.index(pos).unwrap();
            let to = out.index(map(pos)).unwrap();
            out.cells[to] = self.cells[from];
            out.markers[to] = marker;
        }
        out.actors = self.actors.iter().map(map_actor).collect();
        out
    }

    /// The schematic turned horizontally by quarter turns. A positive turn
    /// takes east (+X) to north (+Z).
    ///
    /// Blocks turn according to their rotation modes, and so do the parts of
    /// compositions. Blocks whose assets are unavailable keep their states.
    /// Fixed actors turn with their footprints.
    #[must_use]
    pub fn rotated(&self, quarter_turns: i32, blocks: &Assets<Block>) -> Self {
        let old = self.size;
        let rotation = FixedActorRotation::new(quarter_turns);
        if rotation == FixedActorRotation::None {
            return self.clone();
        }
        let turn = move |pos: UVec3| match rotation {
            FixedActorRotation::Left => UVec3::new(old.z - 1 - pos.z, pos.y, pos.x),
            FixedActorRotation::Half => UVec3::new(old.x - 1 - pos.x, pos.y, old.z - 1 - pos.z),
            FixedActorRotation::Right => UVec3::new(pos.z, pos.y, old.x - 1 - pos.x),
            FixedActorRotation::None => pos,
        };
        let mut out = self.remap(rotation.size(old), turn, |actor| ActorConstructor {
            anchor: turn(actor.anchor).min(turn(actor.anchor + actor.size - UVec3::ONE)),
            size: rotation.size(actor.size),
            rotation: actor.rotation.then(rotation),
            actor: actor.actor.clone(),
        });

        // Schematic left turns send +X to +Z, the inverse of the block API's +Y
        // turn.
        let turns = 4 - rotation.turns();
        out.restate(blocks, |block, state| {
            (0 .. turns).fold(state, |state, _| {
                block.rotate_around(state, RotationAxis::Y)
            })
        });
        out
    }

    /// The schematic turned by quarter turns around a chunk axis, the same
    /// way [`Block::rotate_around`] turns a block: a positive turn around
    /// [`RotationAxis::Y`] takes east (+X) to south (−Z), the opposite of
    /// [`Self::rotated`].
    ///
    /// Blocks turn according to their rotation modes, and so do the parts of
    /// compositions; a block that cannot turn that way keeps its state.
    /// Returns `None` for a turn around X or Z when the schematic has fixed
    /// actors, which only turn around Y.
    #[must_use]
    pub fn turned(
        &self,
        axis: RotationAxis,
        quarter_turns: i32,
        blocks: &Assets<Block>,
    ) -> Option<Self> {
        let turns = quarter_turns.rem_euclid(4);
        if axis == RotationAxis::Y {
            return Some(self.rotated(-turns, blocks));
        }
        if !self.actors.is_empty() {
            return None;
        }
        if turns == 0 {
            return Some(self.clone());
        }
        let direction = match axis {
            RotationAxis::X => IVec3::X,
            RotationAxis::Y => IVec3::Y,
            RotationAxis::Z => IVec3::Z,
        };
        let turn = move |vector: IVec3| {
            (0 .. turns).fold(vector, |vector, _| {
                direction.cross(vector) + direction * direction.dot(vector)
            })
        };
        let old = self.size.as_ivec3();
        let corner = turn(old - IVec3::ONE);
        // Moves the turned cells back to start at zero.
        let offset = -corner.min(IVec3::ZERO);
        let size = turn(old).abs().as_uvec3();
        let mut out = self.remap(
            size,
            |pos| (turn(pos.as_ivec3()) + offset).as_uvec3(),
            |_| unreachable!("checked for actors above"),
        );
        out.restate(blocks, |block, state| {
            block.rotate_around_by(state, axis, turns)
        });
        Some(out)
    }

    /// Changes the state of every palette entry and composition part whose
    /// block asset is loaded, and rebuilds the palette lookup. Composite
    /// blocks keep their states, which index the compositions.
    fn restate(&mut self, blocks: &Assets<Block>, change: impl Fn(&Block, u16) -> u16) {
        self.lookup.clear();
        for (index, (handle, state)) in self.palette.iter().zip(&mut self.states).enumerate() {
            if let Some(block) = blocks.get(handle) {
                *state = change(block, *state);
            }
            self.lookup
                .entry((handle.id(), *state))
                .or_insert(index as u16);
        }
        for (handle, state) in self.compositions.iter_mut().flatten() {
            if let Some(block) = blocks.get(handle) {
                *state = change(block, *state);
            }
        }
    }

    /// The schematic mirrored along an axis: the cell at `x` moves to
    /// `size.x - 1 - x` for [`Axis::X`].
    ///
    /// Blocks are mirrored according to their rotation modes (see
    /// [`Block::mirror`]), and so are the parts of compositions. Blocks whose
    /// assets are unavailable keep their states. Fixed actors keep their
    /// rotations, because they cannot be mirrored.
    #[must_use]
    pub fn mirrored(&self, axis: Axis, blocks: &Assets<Block>) -> Self {
        let size = self.size;
        let mask = match axis {
            Axis::X => UVec3::X,
            Axis::Y => UVec3::Y,
            Axis::Z => UVec3::Z,
        };
        let flip = move |pos: UVec3, width: UVec3| {
            let flipped = size - pos - width;
            pos * (UVec3::ONE - mask) + flipped * mask
        };
        let mut out = self.remap(
            size,
            |pos| flip(pos, UVec3::ONE),
            |actor| ActorConstructor {
                anchor: flip(actor.anchor, actor.size),
                ..actor.clone()
            },
        );
        let normal = match axis {
            Axis::X => RotationAxis::X,
            Axis::Y => RotationAxis::Y,
            Axis::Z => RotationAxis::Z,
        };
        out.restate(blocks, |block, state| block.mirror(state, normal));
        out
    }

    /// Converts to file data, with the content ID of every block and actor
    /// and the version of every pack they come from. Unused palette entries
    /// are left out.
    pub fn to_file(&self, registry: &ContentRegistry) -> Result<SchematicFile, SchematicError> {
        let mut palette: Vec<ContentId> = Vec::new();
        let mut states = Vec::new();
        let mut entries = HashMap::new();
        let mut entry = |block: &Handle<Block>, state: u16| -> Result<u16, SchematicError> {
            if let Some(&index) = entries.get(&(block.id(), state)) {
                return Ok(index);
            }
            if palette.len() >= MAX_PALETTE {
                return Err(SchematicError::Invalid(
                    "the palette must have 1 to 65536 entries".into(),
                ));
            }
            let id = registry.id(block).ok_or(SchematicError::Unregistered)?;
            palette.push(id.clone());
            states.push(state);
            let index = (palette.len() - 1) as u16;
            entries.insert((block.id(), state), index);
            Ok(index)
        };
        let mut cells = Vec::with_capacity(self.cells.len());
        for &cell in &self.cells {
            let cell = usize::from(cell);
            cells.push(entry(&self.palette[cell], self.states[cell])?);
        }
        let compositions = self
            .compositions
            .iter()
            .map(|parts| {
                parts
                    .iter()
                    .map(|(block, state)| entry(block, *state))
                    .collect()
            })
            .collect::<Result<Vec<Vec<u16>>, SchematicError>>()?;
        let actors = self
            .actors
            .iter()
            .map(|actor| {
                Ok(ActorConstructorData {
                    anchor: actor.anchor,
                    size: actor.size,
                    rotation: actor.rotation,
                    actor: registry
                        .id(&actor.actor)
                        .ok_or(SchematicError::Unregistered)?
                        .clone(),
                })
            })
            .collect::<Result<Vec<_>, SchematicError>>()?;
        let mut packs = BTreeMap::new();
        let ids = palette
            .iter()
            .chain(actors.iter().map(|actor| &actor.actor));
        for id in ids {
            if !packs.contains_key(id.pack()) {
                let version = registry
                    .pack_version(id.pack())
                    .ok_or_else(|| SchematicError::MissingPack(id.pack().to_owned()))?;
                packs.insert(id.pack().to_owned(), version.clone());
            }
        }
        Ok(SchematicFile {
            size: self.size,
            packs,
            palette,
            states,
            cells,
            markers: self.markers.clone(),
            actors,
            compositions,
        })
    }

    /// Converts file data, finding each block and actor in the registry.
    /// Every pack in the file's manifest must be loaded with a compatible
    /// version.
    pub fn from_file(
        file: &SchematicFile,
        registry: &ContentRegistry,
    ) -> Result<Self, SchematicError> {
        file.validate()?;
        for (pack, required) in &file.packs {
            let available = registry
                .pack_version(pack)
                .ok_or_else(|| SchematicError::MissingPack(pack.clone()))?;
            if !version_is_compatible(available, required) {
                return Err(SchematicError::IncompatiblePack {
                    pack: pack.clone(),
                    required: required.clone(),
                    available: available.clone(),
                });
            }
        }
        let find = |id: &ContentId| {
            registry
                .handle(id)
                .ok_or_else(|| SchematicError::MissingContent(id.clone()))
        };
        let palette = file
            .palette
            .iter()
            .map(|id| {
                find(id)?
                    .clone()
                    .try_typed::<Block>()
                    .map_err(|_| SchematicError::MissingContent(id.clone()))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let actors = file
            .actors
            .iter()
            .map(|actor| {
                Ok(ActorConstructor {
                    anchor: actor.anchor,
                    size: actor.size,
                    rotation: actor.rotation,
                    actor: find(&actor.actor)?
                        .clone()
                        .try_typed::<Actor>()
                        .map_err(|_| SchematicError::MissingContent(actor.actor.clone()))?,
                })
            })
            .collect::<Result<Vec<_>, SchematicError>>()?;
        Ok(Self::from_parts(file, palette, actors))
    }

    /// Builds a schematic from validated file data and resolved handles.
    pub(crate) fn from_parts(
        file: &SchematicFile,
        palette: Vec<Handle<Block>>,
        actors: Vec<ActorConstructor>,
    ) -> Self {
        // Two IDs can resolve to one block. Their cells can share an entry
        // when the states also match.
        let mut lookup = HashMap::new();
        let remap: Vec<u16> = palette
            .iter()
            .zip(&file.states)
            .enumerate()
            .map(|(index, (block, &state))| {
                *lookup.entry((block.id(), state)).or_insert(index as u16)
            })
            .collect();
        Self {
            size: file.size,
            palette: palette.clone(),
            states: file.states.clone(),
            lookup,
            cells: file
                .cells
                .iter()
                .map(|&cell| remap[usize::from(cell)])
                .collect(),
            markers: file.markers.clone(),
            actors,
            compositions: file
                .compositions
                .iter()
                .map(|parts| {
                    parts
                        .iter()
                        .map(|&part| {
                            let part = usize::from(part);
                            (palette[part].clone(), file.states[part])
                        })
                        .collect()
                })
                .collect(),
        }
    }
}

#[cfg(test)]
mod tests {
    use bevy::asset::uuid::Uuid;

    use super::*;

    fn block(n: u128) -> Handle<Block> {
        Handle::Uuid(Uuid::from_u128(n), default())
    }

    fn actor(n: u128) -> Handle<Actor> {
        Handle::Uuid(Uuid::from_u128(n), default())
    }

    /// A 3×2×2 schematic whose block at (x, y, z) is block `1 + x + 3z + 6y`.
    fn numbered() -> Schematic {
        let mut schematic = Schematic::new(UVec3::new(3, 2, 2), block(0));
        for (pos, ..) in schematic.clone().cells() {
            let n = 1 + pos.x + 3 * pos.z + 6 * pos.y;
            assert!(schematic.set_block(pos, &block(u128::from(n))));
        }
        schematic
    }

    fn number(schematic: &Schematic, pos: UVec3) -> u128 {
        let Handle::Uuid(uuid, _) = schematic.block(pos).unwrap() else {
            unreachable!()
        };
        uuid.as_u128()
    }

    #[test]
    fn cells_are_in_file_order() {
        let schematic = numbered();
        let order: Vec<_> = schematic
            .cells()
            .map(|(pos, ..)| number(&schematic, pos))
            .collect();
        assert_eq!(order, (1 ..= 12).collect::<Vec<_>>());
        assert!(schematic.block(UVec3::new(3, 0, 0)).is_none());
        assert!(!schematic.clone().set_block(UVec3::new(0, 2, 0), &block(1)));
    }

    #[test]
    fn turning_works_around_every_axis() {
        let blocks = Assets::default();
        let schematic = numbered();
        // Around Y, it is `rotated` the other way.
        for turns in -2 ..= 5 {
            let turned = schematic.turned(RotationAxis::Y, turns, &blocks).unwrap();
            assert_eq!(turned.cells, schematic.rotated(-turns, &blocks).cells);
        }
        // A positive turn around X takes up (+Y) to north (+Z).
        let turned = schematic.turned(RotationAxis::X, 1, &blocks).unwrap();
        assert_eq!(turned.size(), UVec3::new(3, 2, 2));
        assert_eq!(number(&turned, UVec3::new(0, 0, 0)), 4);
        assert_eq!(number(&turned, UVec3::new(0, 0, 1)), 10);
        // A positive turn around Z takes east (+X) to up (+Y).
        let turned = schematic.turned(RotationAxis::Z, 1, &blocks).unwrap();
        assert_eq!(turned.size(), UVec3::new(2, 3, 2));
        assert_eq!(number(&turned, UVec3::new(1, 2, 0)), 3);
        for axis in [RotationAxis::X, RotationAxis::Z] {
            let back = schematic
                .turned(axis, 1, &blocks)
                .and_then(|turned| turned.turned(axis, -1, &blocks))
                .unwrap();
            assert_eq!(back.cells, schematic.cells);
            assert_eq!(back.size(), schematic.size());
            let full = schematic.turned(axis, 4, &blocks).unwrap();
            assert_eq!(full.cells, schematic.cells);
        }
    }

    #[test]
    fn rotating_turns_east_to_north() {
        let blocks = Assets::default();
        let mut schematic = numbered();
        schematic.set_marker(UVec3::new(2, 0, 0), Some(SchematicMarker::Any));
        let turned = schematic.rotated(1, &blocks);
        assert_eq!(turned.size(), UVec3::new(2, 2, 3));
        // The east end of the south row is now the north end of the east row.
        assert_eq!(number(&turned, UVec3::new(1, 0, 2)), 3);
        assert_eq!(
            turned.marker(UVec3::new(1, 0, 2)),
            Some(SchematicMarker::Any)
        );
        assert_eq!(number(&turned, UVec3::new(1, 0, 0)), 1);
        assert_eq!(number(&turned, UVec3::new(0, 1, 0)), 10);
        for turns in [4, -4, 8] {
            assert_eq!(schematic.rotated(turns, &blocks).cells, schematic.cells);
        }
        assert_eq!(
            schematic.rotated(-1, &blocks).cells,
            schematic.rotated(3, &blocks).cells
        );
    }

    #[test]
    fn rotated_actors_turn_with_their_footprints() {
        let blocks = Assets::default();
        let mut schematic = Schematic::new(UVec3::new(4, 1, 2), block(0));
        assert!(schematic.push_actor(ActorConstructor {
            anchor: UVec3::new(2, 0, 1),
            size: UVec3::new(2, 1, 1),
            actor: actor(1),
            rotation: FixedActorRotation::None,
        }));
        let turned = schematic.rotated(1, &blocks);
        assert_eq!(turned.size(), UVec3::new(2, 1, 4));
        // Footprint x 2..=3, z 1 turns to x 0, z 2..=3.
        assert_eq!(turned.actors()[0].anchor, UVec3::new(0, 0, 2));
        assert_eq!(turned.actors()[0].size, UVec3::new(1, 1, 2));
        assert_eq!(turned.actors()[0].rotation, FixedActorRotation::Left);
        assert_eq!(turned.rotated(-1, &blocks).actors(), schematic.actors());

        let mut wide = Schematic::new(UVec3::new(4, 1, 1), block(0));
        wide.push_actor(ActorConstructor {
            anchor: UVec3::ZERO,
            size: UVec3::new(4, 1, 1),
            actor: actor(1),
            rotation: FixedActorRotation::None,
        });
        assert_eq!(
            wide.rotated(1, &blocks).actors()[0].size,
            UVec3::new(1, 1, 4)
        );
        assert_eq!(
            wide.rotated(2, &blocks).actors()[0].rotation,
            FixedActorRotation::Half
        );
    }

    #[test]
    fn rotating_turns_the_parts_of_compositions() {
        use bones_cubed_block::models::BlockModel;
        use bones_cubed_block::rotation::BlockRotation;
        use bones_cubed_block::shape::{property_bits, rotation_bits, with_property_bits};

        let mut blocks = Assets::default();
        let stairs =
            blocks.add(Block::new("Stairs", BlockModel::Empty).with_rotation(BlockRotation::Y));
        let composite = block(9);
        let mut schematic = Schematic::new(UVec3::ONE, block(0));
        let part = with_property_bits(0, 0b101);
        let index = schematic
            .add_composition(vec![(stairs.clone(), part), (block(1), 0)])
            .unwrap();
        schematic.set_block_with_state(UVec3::ZERO, &composite, index);

        let turned = schematic.rotated(1, &blocks);
        // The composite cell keeps its index; the turnable part turns and
        // keeps its shape bits.
        assert_eq!(
            turned.block_with_state(UVec3::ZERO),
            Some((&composite, index))
        );
        let (_, state) = turned.composition(index).unwrap()[0];
        assert_ne!(rotation_bits(state), 0);
        assert_eq!(property_bits(state), 0b101);
        assert_eq!(turned.composition(index).unwrap()[1], (block(1), 0));
        assert_eq!(
            turned.rotated(-1, &blocks).compositions(),
            schematic.compositions()
        );
    }

    #[test]
    fn mirroring_flips_cells_and_actor_footprints() {
        let blocks = Assets::default();
        let mut schematic = numbered();
        schematic.push_actor(ActorConstructor {
            anchor: UVec3::new(0, 0, 0),
            size: UVec3::new(2, 2, 1),
            actor: actor(1),
            rotation: FixedActorRotation::None,
        });
        let mirrored = schematic.mirrored(Axis::X, &blocks);
        assert_eq!(number(&mirrored, UVec3::new(0, 0, 0)), 3);
        assert_eq!(number(&mirrored, UVec3::new(2, 1, 1)), 10);
        assert_eq!(mirrored.actors()[0].anchor, UVec3::new(1, 0, 0));
        let mirrored = schematic.mirrored(Axis::Y, &blocks);
        assert_eq!(number(&mirrored, UVec3::ZERO), 7);
        assert_eq!(mirrored.actors()[0].anchor, UVec3::ZERO);
        assert_eq!(
            schematic
                .mirrored(Axis::Z, &blocks)
                .mirrored(Axis::Z, &blocks)
                .cells,
            schematic.cells
        );
    }

    #[test]
    fn mirroring_mirrors_block_states_and_composition_parts() {
        use bones_cubed_block::models::BlockModel;
        use bones_cubed_block::rotation::{BlockRotation, is_mirrored};
        use bones_cubed_block::shape::{property_bits, with_property_bits};

        let mut blocks = Assets::default();
        let stairs =
            blocks.add(Block::new("Stairs", BlockModel::Empty).with_rotation(BlockRotation::Y));
        let fixed = blocks.add(Block::new("Fixed", BlockModel::Empty));
        let part = with_property_bits(1, 0b101);
        let mut schematic = Schematic::new(UVec3::new(3, 1, 1), block(0));
        schematic.set_block_with_state(UVec3::ZERO, &stairs, part);
        schematic.set_block_with_state(UVec3::X, &fixed, 0);
        let index = schematic
            .add_composition(vec![(stairs.clone(), part), (fixed.clone(), 0)])
            .unwrap();
        let composite = block(9);
        schematic.set_block_with_state(UVec3::new(2, 0, 0), &composite, index);

        let mirrored = schematic.mirrored(Axis::X, &blocks);
        let (handle, state) = mirrored.block_with_state(UVec3::new(2, 0, 0)).unwrap();
        assert_eq!(handle, &stairs);
        assert!(is_mirrored(state));
        assert_eq!(property_bits(state), 0b101);
        // East-west mirroring turns a stair facing east to face west.
        assert_eq!(
            blocks.get(&stairs).unwrap().basis(state)[2],
            -blocks.get(&stairs).unwrap().basis(part)[2]
        );
        assert_eq!(mirrored.block_with_state(UVec3::X), Some((&fixed, 0)));
        assert_eq!(
            mirrored.block_with_state(UVec3::ZERO),
            Some((&composite, index))
        );
        assert_eq!(
            mirrored.composition(index).unwrap()[0],
            (stairs.clone(), state)
        );
        assert_eq!(mirrored.composition(index).unwrap()[1], (fixed, 0));
        // Mirroring twice gives the original states back, and the palette
        // lookup finds them again.
        let back = mirrored.mirrored(Axis::X, &blocks);
        assert_eq!(
            back.block_with_state(UVec3::new(2, 0, 0)),
            Some((&composite, index))
        );
        assert_eq!(back.composition(index).unwrap()[0], (stairs.clone(), part));
        assert_eq!(back.block_with_state(UVec3::ZERO), Some((&stairs, part)));
    }

    #[test]
    fn actors_must_fit() {
        let mut schematic = numbered();
        let mut constructor = ActorConstructor {
            anchor: UVec3::new(2, 0, 0),
            size: UVec3::new(2, 1, 1),
            actor: actor(1),
            rotation: FixedActorRotation::None,
        };
        assert!(!schematic.push_actor(constructor.clone()));
        constructor.size = UVec3::new(1, 0, 1);
        assert!(!schematic.push_actor(constructor));
        assert!(schematic.actors().is_empty());
    }
}
