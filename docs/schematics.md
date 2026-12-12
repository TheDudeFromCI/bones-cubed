# Schematics

A schematic is a box of blocks to copy, save and paste. The schematic crate,
`bones_cubed::schematic`, holds the `Schematic` asset, the `.b3schem` file
format, an undoable paste edit, and a system param that copies a box of a
world.

A schematic acts like one large chunk of any size up to 256³ cells, with no
chunks inside. Each cell has a block and an optional **schematic marker**
that decides whether pasting keeps the world's block. Fixed actors are not
stored as instances: a schematic lists **actor constructors** that say where
to create them.

`BonesCubedPlugin` adds `SchematicPlugin`, which registers the asset and its
loader. The crate has no feature gate.

## Positions

Cell positions are `UVec3`s from the schematic's minimum corner, `0 ..size`
on each axis. Cells are stored in `x`, then `z`, then `y` order: the cell
at `(x, y, z)` is number `x + size.x * (z + size.z * y)`.
`Schematic::cells` iterates in that order.

## Building a schematic

```rust
use bevy::prelude::*;
use bones_cubed::block::asset::Block;
use bones_cubed::schematic::marker::SchematicMarker;
use bones_cubed::schematic::schematic::Schematic;

fn pillar(stone: &Handle<Block>, air: Handle<Block>) -> Schematic {
    let mut schematic = Schematic::new(UVec3::new(1, 4, 1), air);
    for y in 0 .. 3 {
        schematic.set_block(UVec3::new(0, y, 0), stone);
    }
    // Keep whatever is already above the pillar.
    schematic.set_marker(UVec3::new(0, 3, 0), Some(SchematicMarker::Any));
    schematic
}
```

| Method | Does |
| ------ | ---- |
| `new(size, fill)` | A schematic filled with one block. Panics if a dimension is 0 or there are more than `MAX_CELLS` (2²⁴) cells. |
| `size`, `contains` | The size, and whether a position is inside. |
| `block`, `set_block` | Read or write a cell's block. The setter uses state `0`. |
| `block_with_state`, `set_block_with_state` | Read or write a block and its state. Both setters return `false` outside the box or when the palette is full (65536 block and state pairs). |
| `marker`, `set_marker` | Read, set or clear (`None`) a cell's marker. |
| `cells` | Every cell with its block and marker, in file order. |
| `palette` | The blocks cells point to. It can hold blocks no cell uses any more. |
| `compositions`, `composition`, `add_composition` | The schematic's own list of [compositions](worlds-and-chunks.md#composite-blocks). A cell holding `<block:bones3:composite>` shows the composition its state points to. `add_composition` reuses an equal entry and returns `None` when the list has 65536 entries. |
| `actors`, `push_actor`, `remove_actor` | The actor constructors. `push_actor` refuses a footprint that is empty or not inside the box. |
| `rotated(quarter_turns, &blocks)` | A turned copy. See [Rotating and mirroring](#rotating-and-mirroring). |
| `turned(axis, quarter_turns, &blocks)` | A copy turned around any axis, or `None`. See [Rotating and mirroring](#rotating-and-mirroring). |
| `mirrored(axis, &blocks)` | A mirrored copy along an `Axis` from `bones_cubed::edit::shape`. See [Rotating and mirroring](#rotating-and-mirroring). |
| `register_fixed_actors` | Registers the constructors' actors in `FixedActorTypes`. See [Fixed actors](#fixed-actors). |
| `to_file`, `from_file` | Convert to and from `SchematicFile`. See [Files](#files). |

## Markers

`SchematicMarker` has four rules. When a cell with a marker is pasted, the
world's cell stays if it matches the rule. Otherwise the cell's own block is
pasted, as if it had no marker.

| Marker | Name | Keeps the world's cell when it is |
| ------ | ---- | ---------------------------------- |
| `Any` | `any` | anything. |
| `AnySolid` | `any_solid` | a solid block (`Block::is_solid`). |
| `AnyNonSolid` | `any_non_solid` | not solid, air included. |
| `AnyNonAir` | `any_non_air` | anything but the paste queue's air block. |

A cell held by a fixed actor counts as neither solid nor air. A block whose
definition is not loaded counts as not solid. There is no marker for air:
an air block with no marker already replaces anything.

Markers only decide how a schematic is pasted. They are not game content
and do not exist in worlds.

## Pasting

`PasteSchematic` is an [edit](editing.md): push it to a world's
`EditQueue`. It is one undo entry.

```rust
use std::sync::Arc;

use bevy::prelude::*;
use bones_cubed::edit::queue::EditQueue;
use bones_cubed::schematic::paste::PasteSchematic;
use bones_cubed::schematic::schematic::Schematic;
use bones_cubed::world::pos::BlockPos;

fn paste(
    mut queues: Query<&mut EditQueue>,
    schematics: Res<Assets<Schematic>>,
    house: Local<Handle<Schematic>>,
) {
    let Some(schematic) = schematics.get(&*house) else {
        return;
    };
    let schematic = Arc::new(schematic.clone());
    for mut queue in &mut queues {
        queue.push(PasteSchematic {
            schematic: schematic.clone(),
            origin: BlockPos::new(0, 64, 0),
        });
    }
}
```

`origin` is where the schematic's minimum corner goes.
`PasteSchematic::bounds` gives the world box it covers. The paste works in
three steps:

1. Every marker is checked against the world as it was before the paste.
   Cells kept by their marker are left alone.
2. Every other cell is written with the schematic's block. A fixed actor
   holding such a cell is removed first. Removing an actor clears its whole
   footprint, including cells kept by a marker and cells outside the box.
3. The actor constructors are placed.

Writes to chunks that are not loaded and cannot be loaded are clipped, like
any edit's.

To show what a paste would do before it runs, `PasteSchematic::kept_cells`
lists the cells whose marker keeps the world's cell, from the schematic's
minimum corner. It takes a closure that describes the world's cell at a world
position as a `CellState { solid, air }`, or `None` for a chunk that is not
loaded, which is never kept. `CellState::FIXED_ACTOR` describes a cell held
by a fixed actor. The closure is only called for marked cells. The paste
uses the same rules.

## Fixed actors

An `ActorConstructor` has an `anchor` (the minimum corner of the footprint,
from the schematic's minimum corner), the `size` of the footprint when the
schematic was made, the `actor` definition handle, and its `rotation` relative
to that definition.

Pasting uses the registered marker block and applies the saved rotation to
the actor's current registered size through
`EditWriter::place_rotated_fixed_actor`.

- An actor that is not registered is skipped with a warning. Actors of a
  loaded pack are registered by `Pack::resolve_placement`. For others, call
  `Schematic::register_fixed_actors(&actors, &mut blocks, &mut fixed_types)`.
  It returns `false` while a definition is still loading, and skips
  definitions that are not fixed.
- An actor whose footprint is not all air after the blocks are written is
  not placed. Keep a constructor's cells air in the schematic.
- Pasted actors are new instances with new `ActorUuid`s. Actor state is not
  copied.

## Copying from a world

`SchematicCapture` is a system param. `capture(world, bounds)` copies the
blocks of a `BlockBox` of a world into a new schematic. It returns `None`
if the entity has no `BWorld`, or if the box has more than `MAX_CELLS`
cells.

```rust
use bevy::prelude::*;
use bones_cubed::edit::shape::BlockBox;
use bones_cubed::schematic::capture::SchematicCapture;
use bones_cubed::world::pos::BlockPos;
use bones_cubed::world::world::BWorld;

fn copy(worlds: Query<Entity, With<BWorld>>, capture: SchematicCapture) {
    let bounds = BlockBox::from_corners(BlockPos::new(0, 0, 0), BlockPos::new(15, 15, 15));
    for world in &worlds {
        if let Some(schematic) = capture.capture(world, bounds) {
            info!("copied {} cells", schematic.size().element_product());
        }
    }
}
```

- A cell in a chunk that is not loaded becomes air with the `Any` marker, so
  pasting leaves the world's cell alone.
- A cell held by a fixed actor becomes the built-in air,
  `<block:bones3:air>`. The actor becomes a constructor only if its whole
  footprint is inside the box.
- A composite block's parts are copied into the schematic's compositions.
  Pasting adds them to the target chunk's list with
  `EditWriter::set_composite`, so composite blocks paste into any chunk.
- The schematic has no other markers.

## Rotating and mirroring

`rotated(quarter_turns, &blocks)` turns the schematic horizontally. A
positive turn takes east (+X) to north (+Z). An odd number of turns swaps
the X and Z dimensions. Pass the loaded `Assets<Block>` so
`Block::rotate_around` can turn each block according to its rotation mode.
Unavailable block assets keep their stored state. A composite block keeps
its state, and the parts of its composition turn instead.

A fixed actor turns by the same amount and its anchor moves to the
minimum corner of the rotated footprint.

`turned(axis, quarter_turns, &blocks)` turns the schematic around a
`RotationAxis` from `bones_cubed::block::rotation`, the same way
`Block::rotate_around` turns a block: a positive turn is counterclockwise
seen from the axis' positive end, so a positive turn around Y takes east
(+X) to south (−Z), the opposite of `rotated`. The box's dimensions swap to
match. Blocks and composition parts turn according to their rotation modes;
a block that cannot turn that way keeps its state. Around Y it is
`rotated(-quarter_turns, &blocks)`. Around X or Z it returns `None` when the
schematic has fixed actors, because they only turn around Y.

`mirrored(axis, &blocks)` moves the cell at `x` to `size.x - 1 - x` for
`Axis::X`, and likewise for Y and Z. Each block's state is mirrored across
the same plane with `Block::mirror`, within its rotation mode (see
[Mirroring](assets.md#mirroring)). Unavailable block assets, and blocks
whose rotation mode has no mirror image, keep their stored state. A
composite block keeps its state, and the parts of its composition are
mirrored instead. Fixed actors keep their rotation, since they cannot be
mirrored, and move with their footprints.

## Files

Schematic files use the `.b3schem` extension (`format::EXTENSION`). Load
one with the asset server:

```rust
use bevy::prelude::*;
use bones_cubed::schematic::schematic::Schematic;

fn load(server: Res<AssetServer>) {
    let _house: Handle<Schematic> = server.load("structures/house.b3schem");
}
```

The loader loads each block and actor by its content ID, from the same asset
source as the schematic, except `bones3` content, which is embedded. It does
not check pack versions.

To save, convert to a `SchematicFile` and encode it:

```rust
use bones_cubed::schematic::format::SchematicError;
use bones_cubed::schematic::schematic::Schematic;
use bones_cubed::world::pack::ContentRegistry;

fn save(schematic: &Schematic, registry: &ContentRegistry) -> Result<Vec<u8>, SchematicError> {
    schematic.to_file(registry)?.encode()
}
```

`to_file` looks up the content ID of every block and actor in the
`ContentRegistry`, and the version of every pack they come from. A block or
actor with no content ID, such as the marker block `FixedActorTypes`
creates for an actor, fails with `SchematicError::Unregistered`. Palette
entries no cell uses are left out.

`SchematicFile::decode` reads bytes back. `Schematic::from_file` finds the
content in the registry. Every pack in the file must be loaded with a
compatible version (`version_is_compatible`), and every block and actor
must be registered.

| `SchematicError` | Meaning |
| ---------------- | ------- |
| `NotASchematic` | The bytes do not start with the magic bytes. |
| `UnsupportedVersion(v)` | Format version 0, or newer than this build reads. |
| `Invalid(message)` | Corrupt or inconsistent data. |
| `Io` | The file could not be read. |
| `MissingPack(name)` | A pack in the manifest is not loaded. |
| `IncompatiblePack { pack, required, available }` | A loaded pack's version is not compatible. |
| `MissingContent(id)` | A content ID is not registered. |
| `Unregistered` | A block or actor has no content ID. |

### Format

A file starts with a header that is not compressed:

| Bytes | Content |
| ----- | ------- |
| 8 | Magic bytes `B3SCHEM\0` (`format::MAGIC`). |
| 2 | Format version, `u16` little-endian. This version writes `4` (`format::FORMAT_VERSION`). |

The rest of the file is a zlib stream. Once decompressed, it holds, with
every number little-endian and every string a `u32` byte length followed by
UTF-8:

| Field | Encoding |
| ----- | -------- |
| Size | 3 × `u32`: X, Y, Z. Each at least 1, at most 2²⁴ cells in all. |
| Packs | `u32` count, then per pack its name and its version as strings. |
| Palette | `u32` count (1 to 65536), then a block content ID string and a `u16` block state per entry. Version 1 has only the content ID and loads with state `0`. |
| Cells | One palette index per cell, in cell order: `u8` if the palette has 256 entries or fewer, else `u16`. |
| Markers | One `u8` per cell, in cell order: `0` none, `1` `any`, `2` `any_solid`, `3` `any_non_solid`, `4` `any_non_air`. |
| Actors | `u32` count, then per actor the anchor (3 × `u32`), size (3 × `u32`), actor content ID string, and rotation (one `u8` from 0 to 3). Versions 1 and 2 omit actor rotations and load them with zero quarter turns. |
| Compositions | Version 4 and later. `u32` count, then per composition a `u32` part count and one `u16` palette index per part. Palette entries can exist only for parts. |

Readers check that cell and part indices are inside the palette, that palette IDs are
blocks and actor IDs are actors, that every footprint is inside the box, and
that every ID's pack is in the manifest. Unknown marker and rotation codes
or trailing data cause an error. A decompressed body over 256 MiB is refused.

New markers or fields will raise the format version. A reader refuses files
newer than it knows, and keeps reading older versions.
