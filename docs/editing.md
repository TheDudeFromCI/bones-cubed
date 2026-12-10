# Editing

The edit crate, `bones_cubed::edit`, changes worlds through queued, undoable
edits. It fills shapes with blocks, places and removes fixed actors, waits
for the chunks an edit needs, and keeps an undo history. It never reads
input: an app turns its own input into edits.

`BonesCubedPlugin` adds `EditPlugin`. The crate has no feature gate. Outline
gizmos need the `gizmos` feature.

For direct block writes without history, see
[Editing blocks](worlds-and-chunks.md#editing-blocks).

## Queueing edits

Insert an `EditQueue` on a `BWorld` entity and push edits to it. Each push
returns an `EditId`. `EditQueue::poll` reports finished work as
`EditEvent`s:

```rust
use bevy::prelude::*;
use bones_cubed::block::asset::Block;
use bones_cubed::edit::edit::RegionModify;
use bones_cubed::edit::filter::SingleBlock;
use bones_cubed::edit::queue::{EditEvent, EditQueue};
use bones_cubed::edit::shape::{BlockBox, Cuboid};
use bones_cubed::world::pos::BlockPos;

fn fill(mut queues: Query<&mut EditQueue>, dirt: Handle<Block>) {
    let bounds = BlockBox::from_corners(BlockPos::new(0, 0, 0), BlockPos::new(7, 3, 7));
    for mut queue in &mut queues {
        queue.push(RegionModify::new(Cuboid(bounds), SingleBlock(dirt.clone())));
    }
}

fn report(mut queues: Query<&mut EditQueue>) {
    for mut queue in &mut queues {
        while let Some(event) = queue.poll() {
            if let EditEvent::Applied(id, summary) = event {
                info!("{id:?} changed {} blocks", summary.changed);
            }
        }
    }
}
```

Each queue runs one edit, undo or redo per frame, in the order it was
queued. A queued item waits until every chunk it needs is loaded or known to
be unavailable, and later items never overtake it. `is_idle` and
`waiting_for` show what a queue is doing.

| Event | Meaning |
| ----- | ------- |
| `Applied(id, summary)` | An edit ran. If it changed anything, it is the newest undo entry. |
| `Undone(id, summary)` | The newest undo entry was undone and can be redone. |
| `Redone(id, summary)` | The newest redo entry was redone. |
| `NothingToUndo(id)` / `NothingToRedo(id)` | The history was empty when the undo or redo ran. |

`EditSummary::changed` counts the blocks and fixed actors that changed.
`EditSummary::clipped` counts writes skipped because their chunk was not
available or they were outside the queue's limit.

## Chunks and clipping

An edit lists the chunks it may change. Before it runs, the queue asks the
world's *chunk source* to load or create the missing ones. Writes to chunks
that are still missing when the edit runs are clipped: they are skipped and
counted, not an error.

Without a chunk source, edits only reach chunks that are already loaded.
`SqliteWorldPlugin` makes `SqliteWorld` a chunk source, so an edit on a
world with an open file:

- loads chunks the file has, even outside `bones3.max-world-size`;
- creates other chunks with the world's generator, flagged `Unsaved`,
  unless `bones3.lock-chunks` is `true` or they are outside the bounds (see
  [World settings](worlds-and-chunks.md#world-settings));
- clips chunks that fail to load or cannot be created.

The queue's requests are not reported by `SqliteWorld::poll`. To add another
chunk source, implement `bones_cubed::edit::queue::ChunkSource` for a
component on the world entity and register it with
`EditAppExt::add_chunk_source`.

### Limits

A queue can also keep edits inside a `BlockBox`: build it with
`EditQueue::default().with_limit(bounds)`, or call `set_limit(Some(bounds))`.
Edits that run while a limit is set clip block writes outside the box, and
place a fixed actor only if its whole footprint is inside. Undo and redo
ignore the limit and write the history back as it was. `limit()` returns the
current box, on both `EditQueue` and `EditWriter`.

## Shapes and filters

`RegionModify::new(shape, filter)` is the core edit. For each block of the
shape, the filter picks the new block. `RegionModify::single(pos, block)`
sets one block.

Shapes are in `bones_cubed::edit::shape`. A `BlockBox` is an inclusive box of
blocks, made with `BlockBox::from_corners` (any two opposite corners) or
`BlockBox::single`.

| Shape | Blocks |
| ----- | ------ |
| `Cuboid(bounds)` | Every block of the box. |
| `Sphere(bounds)` | The ellipsoid inscribed in the box. `Sphere::around(center, radius)` makes a sphere. |
| `Cylinder { bounds, axis }` | The elliptic cylinder inscribed in the box, along `Axis::X`, `Y` (default) or `Z`. |
| `Cone { bounds, axis, tip_positive }` | A cone whose base fills one end of the box. `tip_positive` puts the tip at the positive end of the axis. |
| `Hollow { shape, thickness }` | The blocks of any shape within `thickness` blocks of its surface. A hollow sphere is a shell. |
| `Walls { shape, thickness }` | Like `Hollow`, but only along X and Z, so the top and bottom stay open. |

A block belongs to a curved shape when its center is inside the curve.

Filters are in `bones_cubed::edit::filter`:

| Filter | Picks |
| ------ | ----- |
| `SingleBlock(block)` | One block everywhere. |
| `Replace { from, to }` | `to` where the cell holds `from`; other cells stay. |
| `WeightedMix::new(seed, [(block, weight), ...])` | A random block in proportion to its weight. The choice depends only on the seed and the position, so the same filter gives the same blocks. Panics if every weight is `0`. |

A filter returns `None` to leave a cell as it is. Any
`Fn(BlockPos, &Handle<Block>) -> Option<Handle<Block>>` closure is a filter:

```rust
use bevy::prelude::*;
use bones_cubed::block::asset::Block;
use bones_cubed::edit::edit::RegionModify;
use bones_cubed::edit::shape::{Hollow, Sphere};
use bones_cubed::world::pos::BlockPos;

fn striped_shell(a: Handle<Block>, b: Handle<Block>) -> RegionModify {
    let shell = Hollow {
        shape: Sphere::around(BlockPos::new(0, 8, 0), 6),
        thickness: 1,
    };
    RegionModify::new(shell, move |pos: BlockPos, _: &Handle<Block>| {
        Some(if pos.y % 2 == 0 { a.clone() } else { b.clone() })
    })
}
```

Region edits never write over a cell a fixed actor occupies, and never write
a fixed actor's marker block. Use the fixed actor edits below for those.

## Fixed actors

`PlaceFixedActor { anchor, block }` places a registered fixed actor (see
[Fixed actors](worlds-and-chunks.md#fixed-actors)) with its minimum corner at
`anchor`. Nothing is placed if a cell of its footprint is not the queue's air
block, or if one of its chunks is missing.

`RemoveFixedActor(pos)` removes the fixed actor occupying any cell of its
footprint. Every footprint cell becomes the actor's replacement block, or
air. The actor is despawned with `MarkedForDeletion`, so an open
`SqliteWorld` deletes it from the file.

Use `PlaceFixedActor::with_rotation` to set an orientation when queueing a
placement. The anchor is the minimum corner of the rotated footprint.

`EditWriter::rotate_fixed_actor(anchor, entity, rotation)` turns an existing
actor without replacing it. The queue's history restores the orientation and
footprint on undo and redo.

Undoing a removal places the actor again with the same orientation and
`ActorUuid`. The new instance starts with its initial gameplay state.

The queue uses the built-in `<block:bones3:air>` as air. For worlds with
another air block, use `EditQueue::default().with_air(air)`.

## Block states, rotation and composites

Region edits write state `0`. These edits in `bones_cubed::edit::edit` work
on one cell and keep or set its state:

| Edit | Does |
| ---- | ---- |
| `SetBlock { pos, block, state }` | Sets one block with a state, such as a [shape](assets.md#shapes) with its size and orientation. |
| `RotateBlock { pos, axis }` | Turns the block 90 degrees around a chunk axis (`RotationAxis::X`, `Y` or `Z`) within its rotation mode. A composite block turns every part. |
| `AddToComposite { pos, block, state }` | Adds a block to the cell and keeps what is there: the cell becomes a [composite block](worlds-and-chunks.md#composite-blocks) of its old blocks and the new one, last in the list, so it is drawn over the others. Adding to air places the block. |

Like region edits, they leave cells held by fixed actors alone.

## Undo and redo

`EditQueue::undo` and `EditQueue::redo` queue like edits. Each one acts on
the history as it is when it reaches the front of the queue, after
everything queued before it. Undoing a change in a chunk that was unloaded
loads it first through the chunk source.

- One edit is one undo entry, whatever its size. Edits that change nothing
  add no entry.
- Running a new edit clears the redo history.
- The history keeps 256 entries (`DEFAULT_HISTORY_LIMIT`). Change it with
  `set_history_limit`, and empty it with `clear_history`. `undo_len` and
  `redo_len` count the entries.

`history_state` returns a `HistoryState` to compare with a later one, to
tell whether a world changed since, for example since it was saved. An edit
that changes something, an undo or a redo gives a new state, and undoing or
redoing back gives the earlier state again. `clear_history` keeps the
state. Undoing never comes back to a state whose entry fell out of the
history, and with a history limit of `0` every change gives a new state.

Each entry stores the cells that changed, with a palette of block handles
and states per chunk. Undo and redo restore both values, including edits
made with random filters.

## Writing your own edits

Implement `bones_cubed::edit::edit::Edit`:

- `chunks` lists every chunk the edit may change. It gets an `EditContext`
  with the `FixedActorTypes` resource.
- `apply` makes the change through an `EditWriter`, which records every
  write for undo.

```rust
use bevy::prelude::*;
use bones_cubed::block::asset::Block;
use bones_cubed::edit::edit::{Edit, EditContext};
use bones_cubed::edit::writer::EditWriter;
use bones_cubed::world::pos::{BlockPos, ChunkPos};

/// Stacks blocks upwards from a position until it reaches a non-air block.
struct Pillar {
    base: BlockPos,
    block: Handle<Block>,
    max_height: i32,
}

impl Edit for Pillar {
    fn chunks(&self, _: &EditContext) -> Vec<ChunkPos> {
        let top = BlockPos::new(self.base.x, self.base.y + self.max_height - 1, self.base.z);
        (self.base.chunk_pos().y ..= top.chunk_pos().y)
            .map(|y| ChunkPos::new(self.base.chunk_pos().x, y, self.base.chunk_pos().z))
            .collect()
    }

    fn apply(&self, writer: &mut EditWriter) {
        for y in 0 .. self.max_height {
            let pos = BlockPos::new(self.base.x, self.base.y + y, self.base.z);
            if writer.get_block(pos).as_ref() != Some(writer.air()) {
                break;
            }
            writer.set_block(pos, &self.block);
        }
    }
}
```

| `EditWriter` method | Does |
| ------------------- | ---- |
| `get_block(pos)` | The block at a position, or `None` if its chunk is not loaded. |
| `fixed_actor_at(pos)` | The fixed actor occupying a cell. |
| `modify(pos, choose)` | Writes the block `choose` returns for the current one. Same rules as region edits. |
| `set_block(pos, block)` | `modify` with a fixed block. |
| `modify_with_state(pos, choose)` | Reads the block and state and writes the pair returned by `choose`. |
| `set_block_with_state(pos, block, state)` | Writes the block and state as one change. |
| `get_block_with_state(pos)` | The block and state at a position, or `None` if its chunk is not loaded. |
| `parts_at(pos)` | The blocks in a cell: a composite block's parts, the cell's own block and state, or an empty list for air. |
| `set_composite(pos, parts)` | Fills a cell with several blocks. It adds the composition to the cell's chunk and writes the composite block. No parts writes air and one part writes that block. Composite parts are replaced by their own parts and air is left out. |
| `rotate(pos, axis)` | Like `RotateBlock`. |
| `rotate_by(pos, axis, turns)` | Turns a block or all composite parts by signed quarter turns. |
| `composite()` | The composite block, `<block:bones3:composite>`. |
| `place_fixed_actor(anchor, block)` | Like `PlaceFixedActor`. |
| `place_rotated_fixed_actor(anchor, block, rotation)` | Places an actor with the given orientation. |
| `remove_fixed_actor(pos)` | Like `RemoveFixedActor`. |
| `air()` | The queue's air block. |
| `block_asset(block)` | The block's definition, or `None` if it is not loaded. Use it for `Block::is_solid`. |
| `fixed_types()` | The `FixedActorTypes` resource. |
| `limit()` | The queue's limit, if any. Writes outside it are clipped. |

An edit may remove a fixed actor and then write blocks into its footprint,
or write air and then place an actor. Undo and redo keep that order: they
remove actors first, then write blocks, then place actors.

To add a shape, implement `bones_cubed::edit::shape::Shape` (`bounds` and
`contains`). To add a filter, implement `bones_cubed::edit::filter::Filter`
or pass a closure.

## Outline gizmos

With the `gizmos` feature, spawn a `bones_cubed::edit::gizmos::ShapePreview`
to draw a shape's outline in a world every frame:

```rust
use std::sync::Arc;

use bevy::prelude::*;
use bones_cubed::edit::gizmos::ShapePreview;
use bones_cubed::edit::shape::{BlockBox, Cuboid};

fn preview(commands: &mut Commands, world: Entity, bounds: BlockBox) -> Entity {
    commands
        .spawn(ShapePreview {
            world,
            shape: Arc::new(Cuboid(bounds)),
            color: Color::WHITE,
        })
        .id()
}
```

Despawn the entity, or remove the component, to stop drawing. Every default
shape draws its own outline. A custom shape draws its bounds unless it
overrides `Shape::draw_outline`. Its `&mut dyn Outline` draws segments in
either preview gizmo group. `Shape::draw` also supports custom drawing in
the default group. Use `draw_box`, `draw_sphere`, or `draw_cylinder` from
the same module. Spheres show layer cross-sections
alongside the three great ellipses, sampling up to 32 layers.

Add `bones_cubed::edit::gizmos::ThickOutline` to the preview entity to use
the dedicated wider line group. Other previews keep the default width.

## System sets

`EditSystems` runs in `Update`: `Start` → `RequestChunks` → `Apply`, chained,
before `WorldSystemSets::SyncFixedActors`. Queue edits before `Start` to run
them in the same frame. Gizmo previews draw in `PostUpdate` after transform
propagation.
