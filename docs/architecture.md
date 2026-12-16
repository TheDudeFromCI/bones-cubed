# Architecture

Bones³ is a Cargo workspace. The top-level `bones-cubed` crate re-exports each
sub-crate and provides `BonesCubedPlugin`, which installs all of them.

```text
bones-cubed  (src/lib.rs: BonesCubedPlugin, re-exports)
├── actor       ─┬─ blockbench
│                ├─ tileset (render only)
│                └─ common
├── world       ─┬─ block ─┬─ tileset ── common
│                │         ├─ blockbench
│                │         └─ common
│                ├─ actor
│                ├─ tileset
│                └─ common
├── edit        ─┬─ world
│                ├─ block
│                └─ actor
├── schematic   ─┬─ edit
│                ├─ world
│                ├─ block
│                ├─ actor
│                └─ common
└── (gizmos: part of world and edit, behind the `gizmos` feature)
```

| Crate                    | Re-exported as          | Responsibility |
| ------------------------ | ----------------------- | -------------- |
| `bones-cubed-common`     | `bones_cubed::common`   | `TerrainMesh` vertex buffer and `ATTRIBUTE_UV_LAYER`; properties-file parser; content IDs and their asset-path resolution. |
| `bones-cubed-tileset`    | `bones_cubed::tileset`  | `.tiles` loader, texture array building, `TilesetMaterial` trait and registration, `UseTileset` component. |
| `bones-cubed-block`      | `bones_cubed::block`    | `.block` loader, cube and custom block meshing, face culling, `BlockList`, `RenderedBlock`. |
| `bones-cubed-world`      | `bones_cubed::world`    | `.pack` loader, `BWorld`, `BChunk`, positions, chunk read/write system params, remeshing, picking, ray casts, fixed actors, gizmos. |
| `bones-cubed-blockbench` | `bones_cubed::actor::blockbench` | `.bbmodel` parsing, Molang evaluation, animation sampling, skinned mesh and atlas assembly. |
| `bones-cubed-actor`      | `bones_cubed::actor`    | `.actor` loader, `ActorInstance`, `ActorAppearance`, `ActorAnimation`. Actors render with the tileset crate's `DefaultTilesetMaterial`. |
| `bones-cubed-edit`       | `bones_cubed::edit`     | Queued, undoable edits: shapes, filters, fixed actor edits, chunk sources, shape outline gizmos. |
| `bones-cubed-schematic`  | `bones_cubed::schematic` | `Schematic` asset and `.b3schem` loader, the binary file format, schematic markers, the `PasteSchematic` edit, `SchematicCapture`. |

The default `render` feature enables Bevy's default features at the
top level and forwards rendering to the sub-crates. A headless build uses
Bevy's app, ECS, asset and transform APIs. In that build, blocks retain their
model kind and occlusion shape, actors retain their model handle and voxel
dimensions, and Blockbench models retain their project name. The tileset
loader keeps tile names. Pack textures and shaders have lightweight
untyped handles for content registry lookups.

The actor crate re-exports the `ActorState` macro from
`bones-cubed-actor-derive`. The optional top-level SQLite module depends on
the registry, block and actor data, and world core APIs.

## Plugins

| Plugin            | Registers |
| ----------------- | --------- |
| `TilesetPlugin`   | `Tileset` asset and loader. With `render`, the first material registration embeds the default shaders, and the plugin registers the pack shader material and updates its time uniform. |
| `BlockPlugin`     | `Block` asset and loader, `BlockList` resource and, with `render`, `RenderedBlock` systems. |
| `WorldPlugin`     | `Pack` and its loader, the content registry, `WorldGenerators` (with `flat`), the embedded `bones3` pack and `BuiltinContent` (loaded in `PreStartup`), `FixedActorTypes`, chunk observers, fixed actor synchronization, the observer that gives actors a `LogicalPos`, and the `MoveActorTo` and `ActorArrived` messages with their systems. With `render`, adds `MeshPickingPlugin`, the `CompositeCacheSettings` and `RemeshStats` resources, remeshing and hover systems. |
| `ActorPlugin`     | `BlockbenchPlugin` (if not already added), `Actor` asset and loader, `ActorVarieties`, actor variety systems, `ActorStateRegistry` and, with `render`, actor model build and animation systems. |
| `EditPlugin`      | Edit queue systems and, with `gizmos`, `ShapePreview` drawing and the wide outline group. |
| `SchematicPlugin` | `Schematic` asset and its `.b3schem` loader. |
| `B3GizmosPlugin`  | Debug wireframes (`gizmos` feature only). |

## System sets

All run in `Update` unless noted otherwise. `CheckBlockListLoading`,
`EditSystems`, `SyncFixedActors` and `MoveActors` also run in headless builds. The other
sets below require `render`. The content registry refreshes in `PreUpdate`
after Bevy's
`AssetTrackingSystems`. Registration waits for Bevy asset dependencies and
validates version requirements across the loaded packs. A pack waits for
loading pack dependencies before it registers. Actor varieties are applied
in `PreUpdate` after `AssetTrackingSystems` and again in `PostUpdate` for actors
spawned during `Update`.

| Set | Order |
| --- | ----- |
| `BlockSystemSet::{CheckBlockListLoading, UpdateRenderedBlocks}` | No ordering between them. |
| `WorldSystemSets::FindDirtyChunks` → `RemeshChunks` → `UpdateHover` | Chained. `RemeshChunks` runs before `TilesetSystemSet::UpdateMaterialReference`. |
| `EditSystems::Start` → `RequestChunks` → `Apply` | Chained, before `WorldSystemSets::SyncFixedActors`. |
| `WorldSystemSets::SyncFixedActors` | Applies fixed actor removals and spawns one-cell markers before `FindDirtyChunks`, `UpdateHover`, and `ActorSystemSets::BuildActorModel`. |
| `WorldSystemSets::MoveActors` | Advances moves in progress, then starts moves from `MoveActorTo` messages. Runs before `ActorSystemSets::PlayAnimation`. |
| `TilesetSystemSet::UpdateMaterialReference` | Attaches, swaps or removes `MeshMaterial3d<M>` according to `UseTileset`. |
| `ActorSystemSets::BuildActorModel` → `PrepareAnimPlayers` → `PlayAnimation` | Chained. |
| `GizmosSystemSet::{DrawChunkBorders, DrawHoveredBlock}` | `PostUpdate`, after transform propagation. |

With the `sqlite` feature, `SqliteWorldPlugin` adds chunk streaming in
`PostUpdate`, after transform propagation, and the SQLite runtime in `Last`.

In the editor, Layer Slice synchronizes its visual chunks after
`SyncFixedActors` and before `FindDirtyChunks`. After `UpdateHover`, the
editor forwards hits on those chunks to the document world before the tools
and clipboard read them. Tooltip positions are constrained to the render
target after Bevy lays out the UI and before it computes clipping. Clipboard
previews reuse world remeshing and actor model building. The editor applies
translucent materials before tileset references are resolved. Rotate and
Edit Block handle viewport input after the clipboard resolves its placement
state. Keyboard flight translates the camera and its orbit focus in
`PostUpdate`, after mouse orbit and before transform propagation.

## Data flow: from a block edit to pixels

With `render` enabled, a block edit follows this path.

1. `BChunkWriterInner::set_block_with_state` stores the handle and state and
   recalculates culling for the block and its six neighbours. A neighbour's
   face hides the block only if its shape, at its state, covers the whole
   face; a composite covers it if any of its parts does. It looks up
   neighbours across chunk borders in the parent `BWorld` and marks affected
   rendered chunks dirty.
2. `find_dirty_chunks` waits until every block type in the chunk has loaded,
   including the parts of its compositions,
   then marks the chunk with `NeedsRemesh`.
3. `remesh_chunks` rebuilds marked chunks in parallel. Each block appends
   geometry at its state's orientation to the `TerrainMesh` of its tileset.
   Shapes build their boxes or ramp from the state's property bits. A
   composite cell meshes every part of its composition, each with its own
   state and the cell's culling, into a mesh of its own. Each later part
   then cuts the faces it covers in the same plane out of the earlier parts
   (`TerrainMesh::slice_under`). `TerrainMesh::close_seams` then welds
   nearby vertices and splits every triangle with another part's corner
   inside one of its edges, so the cuts leave no T-junction cracks. The
   parts are appended to their tilesets' meshes. The meshes of each
   composite recipe (its parts and culling) are kept in a cache local to
   `remesh_chunks` and reused by later cells and runs, up to
   `CompositeCacheSettings::capacity`; see
   [Composite blocks](worlds-and-chunks.md#composite-blocks).
   Each tileset's mesh goes on a `ChunkSubMesh` child entity with
   `UseTileset`. The mesher despawns sub-meshes for tilesets that have no
   geometry in the chunk.
4. The tileset systems give each sub-mesh its tileset's material.
5. The material's shader samples the tileset texture array, using the layer
   index stored on each vertex.

## Known limitations

- Custom block geometry is static and skips per-face culling.
- The composite cache only helps while the distinct composite recipes being
  remeshed fit in `CompositeCacheSettings::capacity`. Past it, the recipes
  that do not fit are sliced again on every remesh. Changing or removing any
  block asset clears the whole cache. See
  [Composite cache](worlds-and-chunks.md#composite-cache).
- A chunk's composition list only grows. Compositions no cell uses any more
  stay in it, and are saved with it, until the chunk is rebuilt. A chunk holds
  at most 65536 compositions.
- There is no greedy meshing. Each visible cube face contributes one quad.
- Each edit queue runs at most one edit, undo or redo per frame, so commands
  from fixed actor edits apply before the next one. Chunk edits use the same
  queue and apply through deferred ECS commands before fixed actors sync.
  Removing a SQLite chunk records its blocks and actors for undo, including
  fixed actors with a footprint in the chunk.
- Undo entries keep every changed cell in memory (6 bytes per cell, plus a
  palette per chunk) until they fall out of the history.
- Undoing a fixed actor removal restores its footprint, orientation and
  `ActorUuid`. Gameplay state is discarded with the removed instance.
- Chunk streaming unloads every chunk of a world with `ChunkUnloading` outside
  its unload anchors, including chunks that edit queues or the app loaded. Such
  a world whose unload anchors are all gone unloads all of its chunks.
- Changing a fixed actor's `LogicalPos` does not move the actor or its
  footprint, and is not saved. Bones³ never moves a `Transform` to follow a
  `LogicalPos`, or the other way round.
- In an open SQLite world, despawning a chunk directly discards its unsaved
  changes, and a fixed actor crossing into it stays unloaded until its anchor
  chunk loads again. `SqliteWorld::unload` avoids both.

## SQLite world files

The optional `bones_cubed::sqlite` module owns the SQLite schema and worker.
`SqliteWorld` is a component on the `BWorld` entity it serves, with its own
worker threads, so each world can have a file open. The ECS side tracks chunk
and actor changes, takes save snapshots, and applies worker results in
`Last`, taking each world's file out of its entity while it runs. The writer
finishes every write it was sent, even after the file is dropped.
Despawning never deletes rows by itself. An
observer on `Despawn<MarkedForDeletion>` records marked actors by UUID and
marked chunks by position, with the actors despawned with them. The next
update sends the deletions in their own transaction. A chunk deletion removes
the chunk row, its `chunk_data` rows (through a cascading foreign key) and
the actor rows saved in that chunk, except those of actors still live. Chunk saves leave existing actor rows in place. Chunk unloading
releases the live actor entities and preserves their saved rows. With
auto-save enabled, unload waits for a successful write of modified entities.
The worker reads every chunk position when the world opens. The ECS side
keeps them as the chunk index and updates it when saves and deletions
commit. Closing waits for everything in flight, unloads the world and drops
the job senders. The reader stops, then the writer, which reports that both
connections have closed.
A WAL writer commits one transaction per save request. A separate WAL reader
serves loads while a write for another chunk is pending. Loads that delete
missing actors in force mode complete on the writer. The ECS queue keeps
requests for each chunk in order and accounts for actor rows moved between
chunks and fixed actors shared by multiple chunks.
When opening a world, the ECS validates its saved manifest against registered
packs, then checks the `bones3.` settings and rebuilds the generator, before
it accepts chunk operations. Settings live in memory on `SqliteWorld`;
changed keys are written in the next save transaction and restored as
unsaved if that save fails. `request_chunk` loads a chunk that is in the
chunk index and otherwise creates it. The world generator fills it on the
async compute task pool, and the chunk spawns in the `Last` update that sees
the task finish.

Chunk streaming runs in `PostUpdate`, after transform propagation. For each
world with `ChunkStreaming` and an open file, it walks each load anchor's
precomputed offsets, nearest first or sorted by its bias (cached per radius
and rounded bias), from a cursor that restarts when the anchor changes chunk,
and queues `load` or `request_chunk` requests within
the per-frame limits. In a world with `ChunkUnloading`, an unload check on the async compute task pool takes a
snapshot of the loaded chunk positions and the unload areas, and finds the
chunks outside all of them. Before unloading one, the main thread checks it
against the anchors' current positions and grace periods. Streamed request
ids are kept on `SqliteWorld`, and their results are dropped from the event
queue at the end of each update.

| Table | Stored data |
| ----- | ----------- |
| `meta` | Single row with format version 8. The version also appears in `PRAGMA user_version`. Versions 1 through 7 migrate when they open. |
| `world_settings` | `key TEXT PRIMARY KEY, value TEXT`. Bones³ reads the `bones3.` keys; other keys belong to apps and are kept. Added in version 3. |
| `pack_manifest` | Pack names and the highest saved SemVer version of each pack. A migrated version 1 pack has an unknown version until a save records it. |
| `content_manifest` | Block and actor IDs recorded per pack. Entries are retained across saves and forced loads. |
| `block_types` | Integer key for each unique block content ID. The catalog retains keys across saves. |
| `chunks` | Rowid table whose `id INTEGER PRIMARY KEY` is the chunk key: each coordinate offset by 2^20 to 21 bits, interleaved into a Z-order (Morton) code (version 8; earlier versions used a `WITHOUT ROWID` table keyed by `(x, y, z)`). Nearby chunks share B-tree pages. The palette holds little-endian 64-bit block type keys. The `block_states` column holds corresponding little-endian 16-bit states, or is empty when all states are zero. The indices hold little-endian 16-bit run lengths and palette indices for 4096 cells, with X, then Y, then Z changing fastest. The `compositions` column (version 6) holds a little-endian 16-bit count, then per composition a 16-bit part count and one 16-bit palette index per part. Parts are added to the chunk palette. |
| `actors` | Rowid table (version 8) with a `UNIQUE` 16-byte UUID, actor content ID, chunk key (`chunk`), a transform of ten little-endian floats, optional anchor and replacement block ID, the fixed actor's quarter turns, a JSON object of registered gameplay state, and a dynamic actor's logical position (`logical_x`, `logical_y`, `logical_z`, added in version 7, `NULL` for fixed actors). A dynamic actor's chunk is the chunk of its logical position. `CHECK` constraints keep the anchor columns and the logical position columns all set or all `NULL`. |
| `chunk_data` | `ChunkData` rows (version 8): chunk key referencing `chunks(id)` with `ON DELETE CASCADE`, `key TEXT`, `value BLOB`, unique per chunk and key. |

The actor chunk index covers `chunk`, and the load query uses equality on
it. Saves rewrite only rows whose values changed: chunk, actor and chunk
data upserts skip identical rows, so unchanged pages are not dirtied in the
WAL. Fixed actor markers are rebuilt
from actor definitions, anchors and orientations as their footprint chunks
become available. Chunk palettes use content IDs through the catalog and contain
no runtime block indices. Each chunk load reads only the catalog entries for
that chunk's palette. It uses the missing content found during open to handle
forced substitutions and deletions.
