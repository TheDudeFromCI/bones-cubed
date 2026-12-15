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

### Several worlds

An app can have any number of `BWorld` entities, for example a large ground
world and an airship that flies over it. Each world has its own chunk map,
so the same chunk and block positions can exist in every world. Block reads
and edits, culling and fixed actor footprints stay within one world. Give a
world a `Transform` to place it: rotations and offsets that are not whole
blocks are fine. Its chunks, actors and fixed actors follow it, and their
own transforms stay relative to it. Despawning one world leaves the others
alone. Each world can have its own SQLite file open at the same time (see
below). `tests/multi_world.rs` covers these cases.

## Chunks

`BChunk::new(pos, fill)` creates a chunk filled with one block handle. The
cells also store a `u16` block state, initialized to `0`. The chunk keeps a
count of each block type it contains. It uses this count to wait
for every block asset to load before meshing. `unique_block_types()` lists the
types, and `block_counts()` pairs each type with its number of cells.
`referenced_block_types()` also lists the parts of the chunk's
[compositions](#composite-blocks); meshing waits for those too.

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

The `bones_cubed::world::remesh::RemeshStats` resource counts the chunks
`FindDirtyChunks` queued in the current frame (`queued`) and the dirty chunks
still waiting for block assets (`waiting`), across every world.
[Chunk streaming](#streaming-chunks) reads it to hold back new chunks while
the mesher is busy.

### Culling

A neighbouring full cube hides the face it touches, including across chunk
borders within the same `BWorld`. A [shape](assets.md#shapes) hides a
neighbour's face only when, at its current state and orientation, it covers
that whole face; `Block::occludes(state, direction)` answers this per face.
A composite cell hides a face when any of its parts does. Inside a composite
cell, parts are drawn in [list order](#composite-blocks). A shape surrounded
by neighbours that hide all six of its faces is not meshed. Faces next to missing chunks remain visible.
Spawning or despawning a chunk invalidates culling along the shared borders
and marks its rendered neighbours for remeshing. Border culling also refreshes
when a neighbouring block asset needed for culling finishes loading.

`ChunkRenderNeighbour` overrides one neighbour for meshing. The override
can name a chunk in another world or treat the edge as air. Mark the
`RenderedChunk` dirty when changing an override or its neighbour. When
removing the override, also call `BChunkCulling::invalidate_edge` on the
affected face. `RenderOnlyChunk` skips fixed actor synchronization for a
visual copy of block data.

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

Use `get_block_with_state` on the chunk, reader, or local writer to read the
handle and state together. For a live edit, pass the new state to
`BChunkWriter::set_block_with_state(world, pos, &handle, state)` or the
local writer's `set_block_with_state`. Changing the state schedules a
remesh. For a chunk that has yet to spawn, use
`BChunk::set_block_with_state_unchecked`. The handle-only setters write
state `0`.

The [block asset](assets.md#block-rotation) sets the rotation mode. Call
`Block::rotate(state)` on the loaded asset to get its next orientation.
`Block::facing(state, up)` gives the first orientation whose local up points
along `up`, which places a shape against a clicked face. Run
`cargo run --example block_rotation` to see rotated cubes and vases.

The low 6 bits of a state hold the orientation: a rotation index and, in
bit 5, the [mirror flag](assets.md#mirroring). The other 10 hold the
properties of [shape blocks](assets.md#shapes). `Block::mirror(state,
normal)` gives the mirror image of a state across a chunk plane. Use
`ShapeProperties::apply(state)` and `Block::shape(state)` from
`bones_cubed::block::shape` to write and read them.

### Composite blocks

A composite cell holds several blocks, for example two slabs or stairs with
an edge. The cell's block is the built-in `<block:bones3:composite>`
(`BuiltinContent::composite()`), and its state is an index into the chunk's
list of compositions. Each composition is a list of `(Handle<Block>, u16)`
parts, and each part keeps its own state.

The order of the list matters: later parts are drawn over earlier ones.
Where a later part has a face in the same plane as an earlier part's face,
facing the same way, the mesher cuts the covered piece out of the earlier
face, so the two faces do not flicker against each other. Triangles along
the cut get vertices where the cut meets their edges, so no cracks open
between the parts. A floor slab
listed before a wall slab on the same edge loses its edge under the wall's
face; listed after it, the floor's edge shows over the foot of the wall.
List a glass pane before the window frame that crosses it, so the frame
shows on top. Faces count as in the same plane when they are within a
thousandth of a block of it. Parts are only cut against other parts of the
same cell. The mesher caches the result; see
[Composite cache](#composite-cache).

| API | Description |
| --- | ----------- |
| `BChunk::compositions()` | The chunk's list, indexed by composite block states. |
| `BChunk::composition(index)` | The parts of one composition. Also on the chunk reader and local writer. |
| `BChunk::add_composition(parts)` | Adds a composition, or finds an equal one, and returns its index. `None` when the list has 65536 entries. Also on the local writer. |
| `BChunk::set_compositions_unchecked(list)` | Replaces the whole list, in order, when restoring a saved chunk. |

```rust
use bevy::prelude::*;
use bones_cubed::block::asset::Block;
use bones_cubed::world::builtin::BuiltinContent;
use bones_cubed::world::param::BChunkWriter;
use bones_cubed::world::pos::LocalPos;

fn stack_two_slabs(
    In((chunk, slab, top, bottom)): In<(Entity, Handle<Block>, u16, u16)>,
    builtin: Res<BuiltinContent>,
    mut writer: BChunkWriter,
) {
    let Ok(mut chunk) = writer.chunk_mut(chunk) else {
        return;
    };
    let parts = vec![(slab.clone(), bottom), (slab, top)];
    if let Some(index) = chunk.add_composition(parts) {
        chunk.set_block_with_state(LocalPos::new(1, 2, 3), builtin.composite(), index);
    }
}
```

The list only grows while the chunk is loaded, so a composite state stays
valid for undo. A composition's parts must not be composite blocks. Indices
belong to one chunk: copy the parts, not the state, to move a composite
block. `EditWriter::set_composite` and schematics do this for you (see
[Editing](editing.md) and [Schematics](schematics.md)).

### Composite cache

Meshing a composite cell costs far more than meshing a plain block: every
part is sliced against the parts after it, and the seams are closed. So the
mesher keeps the meshes it builds in a cache, local to its system, and
reuses them.

A cached mesh is found by its **recipe**: the cell's parts, as block asset
IDs and states, in order, and the cell's culling. Any cell with the same
recipe, in any chunk, reuses the cached mesh, moved to the cell. The same
parts against a wall and in the open are two recipes, because their culling
differs. The cache holds asset IDs, not handles, so it keeps no block asset
loaded.

Each run of the mesher looks up every composite cell. A recipe met for the
first time is meshed once and reused by the rest of that chunk. After the
run, the new recipes join the cache and the cache is trimmed to its
capacity. The cache forgets everything when a block asset changes or is
removed, since the same ID may then mesh differently.

The `CompositeCacheSettings` resource from `bones_cubed::world::remesh`
sets the size of the cache and which recipes it keeps. With the `render`
feature, `WorldPlugin` adds it with the defaults; change it like any
resource:

| Field | Default | Description |
| ----- | ------- | ----------- |
| `capacity` | `1024` | The most recipes to keep. `0` turns the cache off. |
| `keep` | `CacheKeep::Latest` | Which recipes stay when there are more: `CacheKeep::Latest` keeps those used most recently, `CacheKeep::MostComplex` those whose meshes have the most triangles. Ties go to the recipes cached longest. |

```rust
use bevy::prelude::*;
use bones_cubed::world::remesh::{CacheKeep, CompositeCacheSettings};

fn bigger_cache(mut settings: ResMut<CompositeCacheSettings>) {
    settings.capacity = 4096;
    settings.keep = CacheKeep::MostComplex;
}
```

Size the cache for the distinct recipes in the chunks that remesh, counting
each culling variant. While they all fit, remeshing a chunk of composites
costs little more than appending the cached meshes. Once there are more
recipes than the capacity, every remesh slices again the recipes that did
not fit, so the time grows back towards the uncached cost in proportion to
the recipes left out. A cache that holds a quarter of the recipes saves
about a quarter of the work. `CacheKeep::MostComplex` spends the space on
the recipes that are most expensive to slice, which helps most when a few
recipes are much heavier than the rest. Each recipe keeps the meshes of its
parts, so memory grows with the capacity and the size of the parts.

Measure with the benchmark, which remeshes a chunk of 1024 random composite
blocks every frame and prints the average frame rate and mesher time:

```sh
cargo run --release --example composite_stress -- --cache all-1024
```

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

## Ray casts

`bones_cubed::world::raycast::BRayCast` is a system parameter that casts rays
against the blocks in a world's loaded chunks. It reads the chunk data
directly, so it needs no camera, no `PickableChunk` and no meshes, and it
works on headless servers.

Rays are in the world's local space, where block `(x, y, z)` spans `(x, y, z)`
to `(x + 1, y + 1, z + 1)` and distances are in blocks. Hits come back nearest
first.

```rust
use bevy::prelude::*;
use bones_cubed::world::raycast::{BRayCast, RayCastMode, RayCastSettings, RayTarget};
use bones_cubed::world::world::BWorld;

fn look(raycast: BRayCast, world: Single<Entity, With<BWorld>>, camera: Single<Entity, With<Camera>>) {
    let settings = RayCastSettings::default()
        .with_mode(RayCastMode::Grid)
        .with_max_distance(8.0);
    let Ok(hits) = raycast.cast_from_camera_center(*world, *camera, &settings) else {
        return;
    };
    if let Some(hit) = hits.first()
        && let RayTarget::Block { .. } = hit.target
    {
        // Place against the face that was hit.
        let target = hit.pos.shift(hit.face);
        // ...
    }
}
```

| Method | Ray |
| ------ | --- |
| `cast_ray(world, ray, settings)` | A `Ray3d` in the world's local space. |
| `cast_global_ray(world, ray, settings)` | A `Ray3d` in Bevy's global space, moved into the world's space. |
| `cast_from_camera(world, camera, viewport_position, settings)` | From a camera through a viewport position, such as the cursor (`render` feature). |
| `cast_from_camera_center(world, camera, settings)` | From a camera through the centre of its viewport, as for a crosshair (`render` feature). |

`RayCastSettings` fields:

| Field | Default | Meaning |
| ----- | ------- | ------- |
| `max_distance` | `64.0` | How far to look, in blocks. Capped at `MAX_RAY_DISTANCE` (4096). |
| `mode` | `Shape` | `Grid`: every non-empty block fills its cell. `Shape`: shapes use their exact rotated volume, custom models their triangles, and composite cells each part. |
| `fixed_actors` | `true` | Fixed actors stop the ray. `Grid` fills every cell of the footprint; `Shape` uses the box around the actor's model in its rest pose, cut to the footprint. When off, the ray tests the (usually empty) marker blocks in those cells. |
| `dynamic_actors` | `false` | Actors with a `LogicalPos` and no `FixedActor` stop the ray, if they are children of the world or one of its chunks. `Grid` uses the cells from `LogicalPos` up to the actor's `size`; `Shape` uses a box of that size standing at the actor's transform. |
| `hidden_actors` | `false` | Hidden fixed and dynamic actors stop the ray. By default they are passed through and the ray tests the blocks in their cells. See below. |
| `max_hits` | `1` | Stop after this many hits. `usize::MAX` collects everything in range. |

Each `RayHit` has the `distance`, `point`, surface `normal`, the cell `pos`,
the nearest axis-aligned `face`, and a `target`: `RayTarget::Block` with the
block (or the composite part) and its state, `RayTarget::FixedActor` or
`RayTarget::DynamicActor`. A ray that starts inside a block hits it at
distance `0.0`.

Unloaded chunks and blocks whose asset has not loaded are passed through.
Without the `render` feature, custom models are not loaded, so `Shape` mode
tests their whole cell. For the same reason, and while an actor's model is
still loading or has no geometry, `Shape` mode tests a fixed actor's whole
footprint. A fixed actor's model box ignores animations and appearance edits.

An actor is hidden when its `Visibility` is `Hidden`, or when it is
`Inherited` and the nearest ancestor (its chunk, then the world) that is not
`Inherited` is `Hidden`. These are the rules of Bevy's `InheritedVisibility`,
but the cast reads `Visibility` itself, so a change made earlier in the same
frame counts and apps without Bevy's visibility systems work too. Without the
`render` feature there is no `Visibility`, and every actor counts as visible.
A hidden chunk hides its actors but not its blocks.

`GridRay` walks the cells a ray crosses, with the distances where it enters
and leaves each one, for custom queries. Single-block tests are available as
`Block::ray_intersection` in `bones_cubed::block::raycast`.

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

Use `BChunkWriter::try_place_rotated_fixed_actor` to reserve the footprint in
a chosen `bones_cubed::world::fixed_actor::FixedActorRotation` orientation.
The target is the minimum corner of the rotated footprint.

`BChunkWriter::try_rotate_fixed_actor` turns an existing actor at its anchor.
A changed footprint is reserved only when every added cell is loaded and
air. A turn preserves the actor's entity and persistent ID.
`FixedActor::rotation` returns the orientation used at placement and
`FixedActor::size` returns its occupied dimensions.

Replacing or removing any occupied cell with either writer's `set_block`
deletes the actor: it is despawned during sync with `MarkedForDeletion`, so
an open `SqliteWorld` deletes its row. The other occupied cells, including
those in other chunks, are restored to the air block used at placement.
Discarding a chunk that holds any part of the footprint despawns the actor
without deleting it (an unload) and clears the footprint the same way.
`BChunk::get_fixed_actor` and the per-chunk reader and writer methods return
the same entity from each occupied cell. The actor spawns at the bottom center
of its footprint as a child of the anchor chunk. Its
`bones_cubed::world::logical_pos::LogicalPos` is the anchor in world
coordinates (see [Logical and visual positions](actors.md#logical-and-visual-positions)).
Turning the actor keeps it.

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
open the file with `SqliteWorld::open(path)` and insert the returned
component on the `BWorld` entity:

```rust
use bevy::prelude::*;
use bones_cubed::sqlite::SqliteWorld;

fn open(mut commands: Commands, world: Entity) {
    let file = SqliteWorld::open("world.b3world").expect("start SQLite worker");
    commands.entity(world).insert(file);
}
```

Each world entity can have its own `SqliteWorld`, so several files can be
open at once. Removing the component or despawning its world stops its
worker threads after the writes already sent. One-cell markers placed
directly into chunk data are
saved as the built-in `<block:bones3:air>` (see
[Built-in pack](assets.md#built-in-pack)). Use
`PackLoadOptions::with_air(handle)` with `SqliteWorld::open_with_options` to
choose another air block from a loaded pack.

Call `SqliteWorld::save_world()` to queue all modified chunks in one
transaction. The save includes any chunks reached by a fixed actor's live
footprint. Use `save_chunks([pos, ...])` to select chunks explicitly. The
saved palette contains the replacement blocks underneath the footprint.

Call `SqliteWorld::save_actors()` to queue new and modified actors. A free
actor should be a direct child of the world or one of its chunks. Transform
edits update the saved transform. `LogicalPos` edits update the saved logical
position and the chunk the actor is saved in. A chunk or actor carries
`bones_cubed::sqlite::Unsaved` after it changes. Reading a chunk through
`BChunkWriter` or setting a block to its current type leaves the chunk's
save status unchanged. Taking a save snapshot clears the marker. A failed
write restores the marker so the next save can retry.

To show save progress, check `SqliteWorld::is_saving()`, which is `true`
from a save request (including auto-saves and the saves of `unload` and
`close`) until its result, and `SqliteWorld::has_unsaved_changes()`, which
is `true` while setting changes or deletions wait for a save. Together with
any `Unsaved` chunk or actor, they tell whether everything is saved.

Use `SqliteWorld::load(pos)` to load one chunk into an empty position in the
world. Its actors are read by chunk position. A fixed actor's anchor chunk
reports as loaded once its blocks and free actors are ready. Its footprint
is restored when every occupied chunk has loaded. While a fixed actor waits
for another chunk, saving writes the chunk cells and preserves the actor row.

### Creating chunks

`SqliteWorld::request_chunk(pos)` makes sure a chunk is loaded and reports
it with `WorldFileEvent::Loaded`, like `load`:

- A chunk that is already loaded is reported as it is.
- A chunk the file has (see [Chunk index and closing](#chunk-index-and-closing))
  is loaded.
- Otherwise a new chunk is spawned as a child of the world, filled by the
  world's generator, and flagged `Unsaved`. It joins the chunk index once it
  is saved. The generator runs on Bevy's `AsyncComputeTaskPool`, so the chunk
  spawns on a later update. Without a generator, the air chunk spawns in the
  same update.

Creating a chunk fails with `WorldFileError::ChunksLocked` when
`bones3.lock-chunks` is `true`, and with `WorldFileError::OutOfBounds`
outside `bones3.max-world-size` (see [World settings](#world-settings)).
Loading a chunk the file already has is never refused, even outside the
bounds. A request waits for earlier requests, loads, saves and deletions of
the same chunk.

`SqliteWorld::is_chunk_pending(pos)` is `true` while a `load` or
`request_chunk` for the chunk is queued, in flight or generating. `SqliteWorldPlugin`
also makes `SqliteWorld` a chunk source for [edit queues](editing.md#chunks-and-clipping),
which load and create the chunks their edits need this way. Their requests
are not reported by `poll`.

A generator implements `bones_cubed::world::generator::WorldGenerator`. It
fills a new chunk, which starts as the world's air, before the chunk spawns.
Without a generator, new chunks stay air. The world plugin registers
`FlatGenerator`, which fills every block with `0 <= y < height` with one
block:

```rust
use std::sync::Arc;

use bevy::prelude::*;
use bones_cubed::block::asset::Block;
use bones_cubed::sqlite::SqliteWorld;
use bones_cubed::world::generator::FlatGenerator;
use bones_cubed::world::pack::ContentRegistry;
use bones_cubed::world::pos::ChunkPos;

fn grow(file: &mut SqliteWorld, registry: &ContentRegistry, grass: Handle<Block>) {
    let floor = FlatGenerator::new(registry, grass, 1).expect("grass is in a loaded pack");
    file.set_generator(Some(Arc::new(floor))).unwrap();
    file.request_chunk(ChunkPos::new(0, 0, 0));
}
```

`set_generator` saves the generator's kind and parameters as world settings.
When the world opens again, the factory registered under that kind in the
`WorldGenerators` resource rebuilds it. Register your own generator with
`WorldGenerators::register(kind, factory)` before opening worlds that use
it. Generators run on the main thread when the chunk is created.

### World settings

A world file stores string settings by key. They are read when the world
opens and kept in memory. Read them with `setting(key)` and `settings()`,
and change them with `set_setting(key, value)` and `remove_setting(key)`.
Changes are written with the next save of any kind, including auto-saves.
Settings cannot change before the world has opened
(`WorldFileError::NotOpen`).

Keys without the `bones3.` prefix belong to apps and are never interpreted.
Bones³ reads these keys, listed in `bones_cubed::sqlite::keys`:

| Key | Value | Default | Meaning |
| --- | ----- | ------- | ------- |
| `bones3.lock-chunks` | `true` or `false` | `false` | `true` stops new chunks being created. Existing chunks still load and edit. Typed API: `chunks_locked()`, `set_chunks_locked(bool)`. |
| `bones3.max-world-size` | `null`, a radius, half-extents or two corners | `null` | The cuboid of chunks new chunks can be created in. Chunks already in the file outside it still load. Typed API: `bounds()`, `set_bounds(Option<WorldBounds>)`. |
| `bones3.generator` | A generator kind, such as `flat` | unset | The world generator. Unset means new chunks are air. Set it with `set_generator`. |
| `bones3.generator.<name>` | Generator-specific | | One per generator parameter. `flat` uses `block` (a block content ID) and `height` (layers from `y = 0` up). |

`bones3.max-world-size` is counted in chunks:

| Value | Bounds |
| ----- | ------ |
| `null` | No limit. |
| `3` | A radius: the same half-extent on every axis, `-3..=3`, so 7×7×7 chunks. |
| `(1,2,1)` | Half-extents around the origin chunk, not counting it: 3×5×3 chunks. |
| `(1,2,3,4,5,6)` | Two corners, `(1,2,3)` to `(4,5,6)`, both inclusive, in any order. |

Negative radii and half-extents are invalid. `WorldBounds` in
`bones_cubed::world::bounds` holds parsed bounds; `set_bounds` writes the
two-corner form.

`set_setting` checks `bones3.` keys and applies them at once. It refuses
invalid values, unknown `bones3.` keys and the generator keys, with
`WorldFileError::Setting`. When a world opens, an invalid value or a
generator that cannot be rebuilt fails the open with
`WorldFileError::Setting`. Unknown `bones3.` keys from newer versions are
kept and logged.

### Chunk data

Store per-chunk game state, such as fog of war, in the `ChunkData`
component from `bones_cubed::sqlite` rather than in world settings. It maps
string keys to byte values and is saved with its chunk in the file's
`chunk_data` table. Chunks that a `SqliteWorld` loads or creates have it,
empty when the file has no data for them. Insert it on chunks you spawn
yourself.

```rust
use bevy::prelude::*;
use bones_cubed::sqlite::ChunkData;

fn reveal(mut chunks: Query<&mut ChunkData>, chunk: Entity, explored: Vec<u8>) {
    if let Ok(mut data) = chunks.get_mut(chunk) {
        data.insert("game.fog", explored);
    }
}
```

Changing `ChunkData` marks the chunk as unsaved, like a block edit. A save
writes only the keys whose values changed and deletes removed keys. A chunk
without the component saves as having no data, but removing the component
does not mark the chunk as unsaved, so remove keys instead. Deleting a chunk
deletes its data. Keys under `bones3.` are reserved.

### File format

World files use SQLite in WAL mode. Every connection enables
`foreign_keys` and `synchronous = NORMAL`, and `auto_vacuum` stays `NONE`.
Chunks are stored by a 63-bit Z-order key of their position, so chunks that
are close in all three axes are close in the file. The key covers chunk
coordinates from `MIN_CHUNK_COORD` (-1,048,576) to `MAX_CHUNK_COORD`
(1,048,575) on each axis. Chunks outside that range cannot be created and
fail to save with `WorldFileError::OutOfBounds`. `chunk_key(pos)` and
`chunk_from_key(key)` convert between the two.

Opening a file from an older version of Bones³ migrates it to the current
format in one transaction. Older versions of Bones³ cannot open migrated
files.

### Raw SQL

The `sqlite-raw` feature adds `bones_cubed::sqlite::raw` for content the API
cannot express. `SqliteWorld::execute_raw(closure)` runs the closure on the
world's writer connection, in its own transaction, after the requests
queued before it. It reports `WorldFileEvent::Raw(id, result)`. The module
also re-exports `rusqlite`, and has `schema()` and `FORMAT_VERSION` for the
tables Bones³ owns.

```rust
use bones_cubed::sqlite::{SqliteWorld, chunk_key};
use bones_cubed::world::pos::ChunkPos;

fn add_marker(file: &mut SqliteWorld, pos: ChunkPos) {
    let key = chunk_key(pos).unwrap();
    file.execute_raw(move |tx| {
        tx.execute_batch(
            "CREATE TABLE IF NOT EXISTS game_markers (
                 chunk INTEGER NOT NULL REFERENCES chunks(id) ON DELETE CASCADE,
                 label TEXT NOT NULL
             )",
        )?;
        tx.execute("INSERT INTO game_markers VALUES (?1, 'camp')", [key])?;
        Ok(())
    });
}
```

Give your tables a prefix of your own, and treat Bones³ tables as
read-only: their layout can change between format versions, and loaded
chunks do not see rows changed under them. A foreign key to `chunks(id)`
with `ON DELETE CASCADE`, as above, deletes your rows with the chunk, but the
chunk row must exist first, so save the chunk before the closure runs. The
closure blocks saves while it runs. Send results out through a channel it
captures.

### Unloading

Prefer `SqliteWorld::unload(pos)` to unload chunks of a world with an open
`SqliteWorld`. It unloads the chunk, free actors in that chunk, and fixed actors
whose footprints touch it. Fixed actors wait for
the missing chunks before their footprints are restored. The database keeps
the actor rows. With auto-save enabled, unloading first commits modified
chunks and actors that it will despawn. A failed write leaves them loaded.
With auto-save disabled, unloading discards their unsaved changes and logs
a warning. An unload waits for saves that include its chunk or its actors.
Loads and saves for unrelated chunks continue, and requests for the same
chunk run in order.

Despawning a chunk or actor directly also unloads it: the database keeps its
rows. A despawned chunk also despawns its child actors and any fixed actors
whose footprints touch it, and their rows stay too. Unsaved changes are lost,
and a fixed actor that crosses into the despawned chunk stays unloaded until
its anchor chunk loads again. `unload` avoids both. Despawning the `BWorld`
entity unloads everything in it.

### Streaming chunks

`SqliteWorldPlugin` also streams chunks around anchors, for worlds larger
than memory. All the types below are in `bones_cubed::sqlite`.

A `ChunkLoadAnchor` loads the chunks around it. A `ChunkUnloadAnchor` keeps
the chunks around it loaded. Unloading is opt-in: only a world with the
`ChunkUnloading` marker unloads chunks. It unloads every chunk outside all of
its unload anchors with `SqliteWorld::unload`, whatever loaded it, so with
auto-save off, changes to those chunks are discarded (see
[Unloading](#unloading)). Without the marker, load anchors only load, and a
small world can stay loaded whole. While a world with the marker has no
unload anchors, all of its chunks unload.

```rust
use bevy::prelude::*;
use bones_cubed::sqlite::{ChunkLoadAnchor, ChunkUnloading, StreamRadius};

fn follow_player(mut commands: Commands, player: Entity, world: Entity) {
    commands.entity(world).insert(ChunkUnloading);
    commands.entity(player).insert(
        ChunkLoadAnchor::new(world, StreamRadius::new(8, 4)).with_generation(true),
    );
}
```

Adding a load anchor also adds an unload anchor to the same entity, unless it
has one, and `ChunkStreaming` to the world, unless it has one.
`ChunkUnloading` also adds `ChunkStreaming`. The unload
anchor keeps the load radius plus `ChunkUnloadAnchor::DEFAULT_MARGIN` (two
chunks horizontally, one vertically), so chunks at the edge do not unload and
reload as the anchor moves a little.

An area is a `StreamRadius { horizontal, vertical }`, in chunks: a vertical
cylinder around the anchor's chunk. A chunk is inside when
`dx² + dz² <= horizontal²` and `|dy| <= vertical`. A radius of zero covers
only the anchor's own chunk.

| `ChunkLoadAnchor` field | Default | Meaning |
| ----------------------- | ------- | ------- |
| `world` | | The `BWorld` entity, with a `SqliteWorld`. |
| `radius` | | The chunks to load. |
| `generate` | `false` | Also create chunks the file does not have, like `request_chunk`, within `bones3.lock-chunks` and `bones3.max-world-size`. Without it, only chunks in the chunk index load. |
| `position` | `AnchorPosition::Transform` | `Transform` follows the entity's `GlobalTransform`, measured in the world's space. `Block(pos)` stays at a block (`ChunkLoadAnchor::at`). |
| `bias` | `Vec3::ZERO` | A direction to load first, in the world's space (`with_bias`). Its length is the strength. See below. |

Without a bias, chunks load nearest first. With one, a chunk `d` chunks away
and `a` chunks along the bias direction loads in the order of
`d - a * strength`. With a strength of 1, a chunk straight ahead loads before
every chunk behind the anchor. Pass the direction the player moves or looks
in, for example. The bias orders the chunks when the anchor enters a new
chunk, rounded to a quarter of a chunk, so changing it while the anchor stays
in one chunk takes effect when it moves on.

| `ChunkUnloadAnchor` field | Default | Meaning |
| ------------------------- | ------- | ------- |
| `world` | | The `BWorld` entity. |
| `radius` | | `UnloadRadius::Margin(r)`: the load anchor's radius on the same entity grown by `r` (`with_margin`). `UnloadRadius::Exact(r)`: this radius (`new`). |
| `grace_period` | `None` | Only with `ChunkUnloading`. How long a chunk stays loaded after it leaves the radius. It unloads only if no anchor covers it again by then. Use it for fast anchors that move back and forth. |
| `position` | `AnchorPosition::Transform` | As for load anchors. |

Keep each unload area at least as large as the load areas around it, or the
two anchors fight over the chunks in between.

Streaming favours frame time over load speed. Chunks are read on the SQLite
worker thread and generated on the async compute task pool. The check for
chunks to unload runs on the async compute task pool too, every
`unload_interval`. Each load anchor walks its area nearest chunk first, and
anchors of one world take turns. `ChunkStreaming` on the world limits the
work per frame:

| `ChunkStreaming` field | Default | Meaning |
| ---------------------- | ------- | ------- |
| `max_in_flight` | 8 | Streamed loads queued or in flight at once. |
| `max_loads_per_frame` | 4 | Loads started per frame. |
| `max_unloads_per_frame` | 4 | Unloads started per frame. |
| `max_scan_per_frame` | 4096 | Chunk positions checked per frame while looking for chunks to load. |
| `unload_interval` | 250 ms | How often the unload check runs, with `ChunkUnloading`. |
| `rescan_interval` | 1 s | How often an anchor that has not moved looks again for missing chunks, such as chunks something else unloaded. |
| `max_remesh_backlog` | 32 | `render` only. No loads or unloads start in a frame where `RemeshStats::queued` is above this. Each loaded or unloaded chunk also remeshes its neighbours. |

`ChunkStreaming::is_busy()` is `true` while streamed loads or unloads are
queued or in flight. Streamed requests are not reported by `poll`; failures
are logged as warnings. `SqliteWorld::is_unload_pending(pos)` is `true`
while an unload of the chunk is queued or waits for its save. Remove
`ChunkStreaming` from the world to stop streaming it. Areas are clamped to 64
chunks along each axis.

Streaming runs in `PostUpdate`, after transform propagation, and the file
starts its requests in `Last` of the same frame.

### Deleting chunks and actors

Deletion is always explicit. Insert
`bones_cubed::world::deletion::MarkedForDeletion` on a chunk or actor of the
open world, then despawn it:

```rust
use bevy::prelude::*;
use bones_cubed::world::deletion::MarkedForDeletion;

fn delete(mut commands: Commands, entity: Entity) {
    commands.entity(entity).insert(MarkedForDeletion).despawn();
}
```

A marked actor's row is deleted. A marked chunk's row is deleted with the
rows of the actors saved in that chunk and of the actors despawned with it,
including fixed actors whose footprint touches the chunk. Rows of actors that
are still live elsewhere, such as a free actor parented to the world, are
kept. Deletions are written in their own transaction. Loading a chunk waits
for a pending deletion of that chunk, and then fails with
`WorldFileError::MissingChunk`.

### Chunk index and closing

`SqliteWorld` reads every saved chunk position when the world opens and keeps
them in memory. `contains_chunk(pos)` and `chunk_positions()` read this index.
Saves add chunks to it and deletions remove them. Chunks that have never been
saved are not in it.

`SqliteWorld::close()` closes the world safely. It waits for every earlier
request and any save, load or deletion in flight. With auto-save enabled it
then saves every unsaved chunk and actor; without it, it discards them with a
warning. It despawns the world's chunks and actors, which unloads them, and
stops the worker threads. `WorldFileEvent::Closed` reports when the file is
no longer open. Remove the component after that event. Requests made after
`close()` fail with `WorldFileError::NotOpen`. The `BWorld` entity is not
despawned. `is_open()` is `true` only between a successful open and
`close()`.

Save, load, unload and close methods return a request ID. Poll
`SqliteWorld::poll()` to receive the open, save, load, unload and close
results and any fixed actor placement errors. Opening the
database and committing transactions run on the SQLite writer thread. A
separate reader can load unrelated chunks during a write. A forced load
that needs to delete missing actor rows completes through the writer. The
ECS plugin takes save snapshots and applies loaded chunks in `Last`.

SQLite opens a filesystem path. Use `bones_cubed::sqlite::copy_world` before
opening a bundled world to copy its committed contents to a writable path.

Use `SqliteWorld::open_existing` when opening a file must never create or
initialize it. Opening a world from versions 1 through 6 migrates it to
version 7. Worlds from versions 1 through 3 load blocks with state `0`.
Fixed actors in versions 1 through 4 load with zero footprint quarter
turns. Chunks from versions 1 through 5 have no compositions. Dynamic actors
from versions 1 through 6 load with the logical position of the block that
contains their saved transform.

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
Opening waits for the world's packs that are still loading from
`<name>/<name>.pack` on the default asset source. `with_pack_source(source)`
also looks at `<source>://<name>/<name>.pack`, and `with_pack(handle)` waits
for a pack requested under any other path. Keep the pack handles alive for
the open world.

`manifest_packs()` lists the packs in the world file's manifest. A save adds
the packs of the content it writes, so compare this list with the loaded
packs to warn before a save adds packs to a world.

Force mode logs a warning for an incompatible or missing pack and for each
missing block or actor ID. As chunks load, missing blocks use the world's
air block: `<block:bones3:air>` unless `with_air` chose another. Loading
deletes missing actor rows from the file and logs each deletion.
