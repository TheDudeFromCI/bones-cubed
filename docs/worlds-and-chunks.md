# Worlds & Chunks

Voxel data in Bones³ is stored in ECS components on ordinary Bevy entities.

```text
BWorld (+ PickableWorld)           ← root entity, owns a ChunkPos → Entity map
├── BChunk + RenderedChunk         ← 16×16×16 blocks, positioned automatically
│   ├── ChunkSubMesh (tileset A)   ← generated: one mesh per tileset
│   └── ChunkSubMesh (tileset B)
└── BChunk + RenderedChunk
    └── ...
```

## Coordinates

All position types live in `bones_cubed::world::pos`.

| Type        | Meaning | Notes |
| ----------- | ------- | ----- |
| `BlockPos`  | A block on the infinite world grid. | `chunk_pos()`, `local_pos()`, `shift(face)`. |
| `ChunkPos`  | A chunk on the infinite chunk grid. | `BlockPos >> 4` on each axis. |
| `LocalPos`  | A block inside a chunk, each axis in `0..16`. | `LocalPos::new` wraps values with `& 15`. `try_add` returns `None` when the result leaves the chunk. |
| `BlockFace` | `Top`, `Bottom`, `North`, `South`, `East`, `West`. | `direction_vector()`, `normal()`, `from_normal(Vec3)`. |

Axes: **+Y is up**, **+Z is north**, **+X is east**. A block occupies the unit
cube from its integer coordinate to coordinate + 1.

## Worlds

`BWorld` is the root of a world. Spawn chunks as its children with
`ChildOf(world)`. Observers keep the world's chunk map up to date:

- When a `BChunk` is added under a `BWorld`, it is registered and its
  `Transform` is set to `chunk_pos * 16`. If a chunk already exists at that
  position, the **old one is despawned** and a warning is logged.
- When a `BChunk` is removed, it is unregistered.

Look up chunks with `BWorld::get_chunk(ChunkPos) -> Option<Entity>`.

A chunk does not need a world. A chunk without a parent `BWorld` keeps whatever
`Transform` you give it, as in the `chunk` and `chunk_updates` examples.
Picking and world-level lookups need a world.

## Chunks

`BChunk::new(pos, fill)` creates a chunk filled with one block handle. The
chunk keeps a count of each block type it contains. It uses this count to wait
for every block asset to load before meshing.

### Rendering

`RenderedChunk`, culling queries, remeshing and picking require the default
`render` feature. Both headless and rendered worlds support
`BChunkReader`, `BChunkWriter`, fixed actors and the same SQLite files.

Add `RenderedChunk` to make a chunk visible. It automatically adds
`BChunkCulling`, `Transform` and `Visibility`.

Each frame:

1. **`FindDirtyChunks`**: dirty chunks whose block assets have all loaded are
   queued for remeshing.
2. **`RemeshChunks`**: queued chunks are meshed in parallel. Each tileset gets
   its own child entity (`ChunkSubMesh`) with a `Mesh3d` and `UseTileset`.
   Unknown culling values are recalculated here.
3. **`UpdateMaterialReference`** (tileset plugin): sub-meshes receive the
   tileset's material.

`RenderedChunk::default()` starts **dirty**, so the chunk is meshed on its first
frame. Use `RenderedChunk::not_dirty()` to delay meshing.

### Culling

A neighbouring full cube hides the face it touches, including across chunk
borders within the same `BWorld`. Faces next to missing chunks remain visible.
Spawning or despawning a chunk invalidates culling along the shared borders
and marks its rendered neighbours for remeshing. Border culling also refreshes
when a neighbouring block asset needed for culling finishes loading.

## Editing blocks

| API | When to use |
| --- | ----------- |
| `BChunk::set_block_unchecked(pos, &handle)` | Filling a chunk **before** spawning it. Does not update culling or mark the chunk dirty. |
| `BChunkWriter::set_block(world, pos, &handle)` | Editing a live chunk by `BlockPos`. |
| `BChunkWriter::chunk_mut(entity)?.set_block(pos, &handle)` | Editing a live chunk by entity and `LocalPos`. |

Both writer methods update culling for the changed block and its neighbours
across chunk borders and mark affected rendered chunks dirty. The world-level
setter returns `None` if the chunk is unavailable and `Some(())` if it is
accessible, even if the block already has the requested handle.

```rust
use bevy::prelude::*;
use bones_cubed::world::param::BChunkWriter;
use bones_cubed::world::pos::BlockPos;
use bones_cubed::world::world::BWorld;

fn place_debug_block(
    asset_server: Res<AssetServer>,
    worlds: Query<&BWorld>,
    mut writer: BChunkWriter,
) {
    let pos = BlockPos::new(3, 2, -7);
    let debug = asset_server.load("placement/blocks/debug.block");

    for world in &worlds {
        let _ = writer.set_block(world, pos, &debug);
    }
}
```

Use `BChunkReader::get_block(world, pos)` to borrow the block handle at a
`BlockPos`. It returns `None` if the chunk is unavailable. Use
`BChunkReader::chunk(entity)` for local block reads, culling information,
fixed actor lookups, and checks for dirty, empty or loading chunks.

## Preloading blocks: `BlockList`

The `BlockList` resource holds block handles so they stay loaded and can be
referred to by a compact `BlockID`.

```rust
fn setup(asset_server: Res<AssetServer>, mut blocks: ResMut<BlockList>) {
    blocks.add_folder(asset_server.load_folder("blocks"));
    let id = blocks.add(asset_server.load("placement/blocks/special.block"));
}

fn wait(blocks: Res<BlockList>) {
    if blocks.is_loading() { return; }
    // every block is ready
}
```

`BlockList::clear()` increments the list's generation. `BlockID`s created
before the clear are then rejected by `get`.

## Standalone blocks

To render a single block outside a chunk (for an inventory icon, a preview or a
falling block), spawn `RenderedBlock(handle)`. The block's mesh is centred on
the entity's origin and updates when the asset loads or changes.

## Picking

Bones³ can raycast from the cursor to find the block under it.

1. Add `B3Camera` to the camera used for picking.
2. Add `PickableWorld` to the `BWorld` entity.
3. Add `PickableChunk` to each chunk that should be hit. Generated sub-meshes
   inherit it.

Each frame, `PickableWorld::hovered` holds `Some(HoveredBlock { pos, face })`
or `None`. To place a block against the hovered face, use
`hovered.pos.shift(hovered.face)`. See `examples/block_placing.rs`.

## Fixed actors

Load a `.pack` as `bones_cubed::world::pack::Pack` for an
[asset-defined palette](assets.md#packs-pack). After the pack and its
dependencies finish loading, call `Pack::resolve_placement` with the
actor assets, block assets and `FixedActorTypes` resource. Each block and each
actor marked `fixed: true` resolves to `PlacementEntry::Block`. Dynamic actors
resolve to `PlacementEntry::DynamicActor` with a handle for spawning an
`ActorInstance`.

`FixedActorTypes::register` creates a one-cell backing block. Use
`FixedActorTypes::register_sized` to supply dimensions from code. Place the
backing block with `BChunkWriter::try_place_block` to reserve the whole
footprint, including across chunk boundaries. The target is the minimum X,
Y and Z corner. All required chunks must exist and every occupied cell must
contain the supplied air block. `BChunkWriterInner::try_place_block` places a
footprint within one chunk.

Replacing or removing any occupied cell with either writer's `set_block`
despawns the actor during sync and restores the other occupied cells, including
those in other chunks, to the air block used at placement. The same cleanup
runs when a chunk containing any part of the footprint is discarded.
`BChunk::get_fixed_actor` and the per-chunk reader and writer methods return
the same entity from each occupied cell. The actor spawns at the bottom center
of its footprint as a child of the anchor chunk.

`PickableWorld::hovered` reports the specific cell hit for placement and removal. The
`HoveredFixedActor` component on the same world also detects animated model
bounds beyond the footprint for interaction.

Run `cargo run --example fixed_actors`. Use **1–3** to select the first three
items or **Tab** to cycle through the whole palette. Press **F** to place the
selected item next to the targeted cell, **Q** to remove that cell's block
or fixed actor, or **E** to operate a door or read a sign.

## Debug gizmos

With the `gizmos` feature, `B3GizmosPlugin` is added automatically. Enable
individual gizmos through the `B3GizmosSettings` resource:

| Field             | Draws |
| ----------------- | ----- |
| `chunk_borders`   | Yellow wireframe around every chunk. |
| `orphaned_chunks` | Red wireframe around chunks with no parent `BWorld`. |
| `hovered_block`   | Aqua outline on the hovered block face. |

The `gizmos-all` feature turns all of them on by default.

## System sets

The content registry refreshes in `PreUpdate` after Bevy's
`AssetTrackingSystems`. It registers packs whose assets have loaded and whose
[pack dependencies](assets.md#packs-pack) are valid.

`SyncFixedActors` also runs in headless worlds. The remeshing and hover
sets require `render`.

`WorldSystemSets` (in `Update`) runs `FindDirtyChunks` → `RemeshChunks` →
`UpdateHover`, and `RemeshChunks` runs before
`TilesetSystemSet::UpdateMaterialReference`. To read a chunk's new mesh in the
same frame as an edit, run your edit system before `FindDirtyChunks`.

`SyncFixedActors` runs before `FindDirtyChunks`, `UpdateHover` and
`ActorSystemSets::BuildActorModel`.

## Saving and loading SQLite worlds

Enable the `sqlite` feature and add
`bones_cubed::sqlite::SqliteWorldPlugin` after `BonesCubedPlugin`. Spawn a
`BWorld` and keep strong handles to its packs. Once the packs have loaded,
open the file with `SqliteWorld::open(path, world_entity, air_handle)` and
insert the returned resource. The air block must come from a loaded pack.
It is used when saving one-cell markers that were placed directly into
chunk data.

Call `SqliteWorld::save_world()` to queue all modified chunks in one
transaction. The save includes any chunks reached by a fixed actor's live
footprint. Use `save_chunks([pos, ...])` to select chunks explicitly. The
saved palette contains the replacement blocks underneath the footprint.

Call `SqliteWorld::save_actors()` to queue new and modified actors. A free
actor should be a direct child of the world or one of its chunks. Transform
edits update the saved position and chunk. A chunk or actor carries
`bones_cubed::sqlite::Unsaved` after it changes. Reading a chunk through
`BChunkWriter` or setting a block to its current type leaves the chunk's
save status unchanged. Taking a save snapshot clears the marker. A failed
write restores the marker so the next save can retry.

Use `SqliteWorld::load(pos)` to load one chunk into an empty position in the
world. Its actors are read by chunk position. A fixed actor's anchor chunk
reports as loaded once its blocks and free actors are ready. Its footprint
is restored when every occupied chunk has loaded. While a fixed actor waits
for another chunk, saving writes the chunk cells and preserves the actor row.

Always use `SqliteWorld::unload(pos)` to unload chunks of a world with an open
`SqliteWorld`. It unloads the chunk, free actors in that chunk, and fixed actors
whose footprints touch it. Fixed actors wait for
the missing chunks before their footprints are restored. The database keeps
the actor rows. With auto-save enabled, unloading first commits modified
chunks and actors that it will despawn. A failed write leaves them loaded.
With auto-save disabled, unloading discards their unsaved changes and logs
a warning. An unload waits for saves that include its chunk or its actors.
Loads and saves for unrelated chunks continue, and requests for the same
chunk run in order.

Despawning a chunk directly logs a warning and also despawns its child actors
and any fixed actors whose footprints touch it. SQLite treats those actors as
deleted and removes their rows on the next save.

Save, load and unload methods return a request ID. Poll `SqliteWorld::poll()` to receive the
open, save, load and unload results and any fixed actor placement errors. Opening the
database and committing transactions run on the SQLite writer thread. A
separate reader can load unrelated chunks during a write. A forced load
that needs to delete missing actor rows completes through the writer. The
ECS plugin takes save snapshots and applies loaded chunks in `Last`.

SQLite opens a filesystem path. Use `bones_cubed::sqlite::copy_world` before
opening a bundled world to copy its committed contents to a writable path.

Use `bones_cubed::sqlite::list_world_chunks` to read the saved chunk
positions without opening a writable connection. It reads synchronously
and works with both current and version 1 worlds. Use
`SqliteWorld::open_existing` when opening a file must never create or
initialize it. Opening a version 1 world still migrates it.

Run `cargo run --features sqlite --example save_load` and press **S** to
save the demo chunk or **L** to reload it. Pass a path after `--` to choose
the database file.


### Auto-save

Auto-save starts disabled. Enable it with
`SqliteWorld::set_auto_save(Some(AutoSave { ... }))`. Set `delay` to the
quiet period after the latest change and `max_delay` to the maximum time
from the first change. Both are measured with Bevy's `Time`. Set
`max_batch_size` to a nonzero number of chunks and actors per scheduled
transaction. An explicit unload flushes its modified entities together.
See `examples/save_load.rs` for a configuration.


### Pack compatibility and forced loading

The SQLite manifest records the version of each pack used in a save and all
block and actor IDs declared by that pack. Later saves add entries and keep
the highest version recorded for each pack. A version 1 file is migrated
automatically. Its pack versions are unknown until a save supplies them.

The default `PackLoadMode::Safe` requires a compatible registered version
and every recorded block and actor ID. Compatibility follows the
[pack dependency rule](assets.md#packs-pack). An open failure reports all
Safe pack problems together in `WorldFileEvent::Opened`.

Use `SqliteWorld::open_with_options` and `PackLoadOptions` to allow a known
incompatibility. Use `with_mode("terrain", PackLoadMode::Force)` for a named
pack, or `with_default_mode(PackLoadMode::Force)` to change the default.
`with_pack(handle)` lets opening wait for a pack requested under a custom
filename or asset source. Keep the pack handles alive for the open world.

Force mode logs a warning for an incompatible or missing pack and for each
missing block or actor ID. As chunks load, missing blocks use the air
handle passed when opening the world. Loading deletes missing actor rows
from the file and logs each deletion.
