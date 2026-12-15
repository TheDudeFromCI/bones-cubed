<div align="center">
    <h1>Bones³</h1>
    <img align="right" src="docs/images/logo.png" alt="Bones³ logo" />
    <p><em><strong>Bones³</strong> (Bones Cubed) is a 3D voxel framework for Bevy, allowing for the creation of dynamic, interactive, grid-aligned maps, including the rendering and handling of both cubic and non-cubic block models, tiles, and actors.</em></p>
</div>
<br clear="right" />

---

## Installation
Bones³ is still in early alpha and *not* currently available on [Crates.io](https://crates.io). However, the framework can still be installed via git for experimentation by adding the following to your `Cargo.toml` file.

```toml
[dependencies]
bones-cubed = { git = "https://github.com/TheDudeFromCI/bones-cubed.git" }
```

### Version Support
| Bevy   | Bones³ |
| ------ | ------ |
| 0.20.x | 0.1    |

## Features

- **Chunked voxel worlds**: 16³ chunks stored as ECS components, meshed in
  parallel, with hidden faces culled.
- **Data-driven assets**: blocks (`.block`), tilesets (`.tiles`) and actors
  (`.actor`) use RON and load through Bevy's `AssetServer`. A
  [pack manifest](docs/assets.md#packs-pack) lists the assets a mod provides.
- **Tilesets as texture arrays**: one material and one draw call per tileset
  per chunk, with support for [custom shaders](docs/custom-materials.md).
- **Save/load**: save editable worlds, including actor state, to SQLite
  with the `sqlite` feature, and stream chunks in and out around anchors.
- **Block picking**: find the block and face under the cursor, ready for
  placing and breaking blocks.
- **Ray casts**: cast rays against the block grid, with or without block
  shapes, actors and a camera. See
  [Ray casts](docs/worlds-and-chunks.md#ray-casts).
- **Blockbench actors**: load `.bbmodel` rigs and animations directly. Swap
  body parts, add attachments and texture overlays per instance, and crossfade
  between clips.
- **Fixed actors** occupy one or more voxel cells and can be placed, removed, and
  interacted with. See [Fixed actors](docs/worlds-and-chunks.md#fixed-actors).
- **Undoable edits**: queue shape fills, filters and fixed actor edits, with
  undo and redo. Edits wait for their chunks to load. See
  [Editing](docs/editing.md).
- **Schematics**: copy boxes of a world, save them as `.b3schem` files, and
  paste them back with markers that keep the world's blocks. See
  [Schematics](docs/schematics.md).
- **Headless servers**: turn off the default `render` feature to load, edit
  and save worlds without rendering.
- **Debug gizmos**: chunk borders, orphaned chunks and the hovered block
  (`gizmos` feature).

## Roadmap

The goal of Bones³ is a Bevy library for quickly building voxel worlds of any
size, static or interactive, from data-driven blocks, tilesets and actors. It
should be possible to add new content without changing game code, save and load
worlds at runtime, and build worlds in an editor.

### Done

- [x] 16³ chunks as ECS components, meshed in parallel, with hidden faces
      culled within and across chunk borders.
- [x] Blocks (`.block`), tilesets (`.tiles`) and actors (`.actor`, `.bbmodel`)
      loaded as RON assets. New blocks and actors need no code changes.
- [x] Pack manifests (`.pack`) that list the blocks, actors, tilesets and other
      assets a mod provides, and build a placement palette from them.
- [x] Tilesets as texture arrays, with custom materials and shaders.
- [x] Custom string properties and a `solid` flag on blocks.
- [x] Custom block shapes: a `.block` file can point at a `.bbmodel`, whose
      geometry is baked into the chunk mesh.
- [x] Built-in [shapes](docs/assets.md#shapes): slabs, ramps, edges, corners
      and stairs, sized by the block state, and composite blocks that put
      several blocks in one cell.
- [x] Reading and editing blocks by `BlockPos` across the whole world with
      `BChunkReader` and `BChunkWriter`, and preloading blocks with
      `BlockList`.
- [x] Picking the block, face and fixed actor under the cursor.
- [x] Ray casts against the block grid (`BRayCast`) that need no camera or
      meshes: grid or exact-shape tests, fixed and dynamic actor filters,
      a maximum distance and hit count, and camera helpers.
- [x] Blockbench actors: skinned meshes, animations with crossfades, and
      per-instance appearance (part swaps, attachments, texture overlays).
- [x] Fixed actors declared in the `.actor` file (`fixed`, `size`), with
      footprints of one or more cells that can cross chunk borders.
- [x] Asset packs: one folder per pack under `assets/`, with a required name
      and semver version, dependencies on other packs, and one subfolder per
      asset type.
- [x] Content IDs (`ContentId`) of the form `<type:pack:path>`, such as
      `<block:terrain:dirt>`, that stay the same between runs. Asset files
      refer to each other only by content ID.
- [x] SQLite world files (`sqlite` feature): chunks stored in Z-order of
      their position with a compressed block palette, actors with a unique
      UUID and an index on their chunk, per-chunk custom data (`ChunkData`),
      and raw SQL access (`sqlite-raw` feature).
- [x] Saving and loading at runtime: change tracking, `save_world()` and
      `save_actors()`, opt-in auto-save, and loading and unloading single
      chunks with their actors.
- [x] Actor state saved as JSON from `#[derive(ActorState)]` components, and
      actor varieties: game-defined component sets that `.actor` files name.
- [x] A world manifest of pack versions and content, checked when a world
      opens, with Safe and Force load modes per pack.
- [x] Headless servers: a default `render` feature that can be turned off.
- [x] Debug gizmos (`gizmos` feature).
- [x] Queued, undoable edits (`bones_cubed::edit`): shapes, filters, fixed
      actors, undo history.
- [x] Schematics (`bones_cubed::schematic`): copy, save and paste boxes of
      blocks with paste markers and fixed actors.
- [x] Workspace split into crates, on Bevy 0.20.
- [x] A standalone world editor (`editor/`) for making and viewing finite
      worlds that fit in memory, using the same file format that games load
      at runtime. It places blocks and fixed actors.
- [x] Chunk streaming: load anchors load the chunks around a point or an
      entity, optionally generating missing ones, with an optional
      directional bias; in worlds that opt in to unloading, unload anchors
      keep chunks loaded, with an optional grace period. Loads, generation and unload
      checks run off the main thread, within per-frame limits that also
      watch the chunk mesher.

### Left to do

Each item is tagged with its priority: **High**, **Mid** or **Low**.

**Worlds of any size**

- [ ] **Mid:** Chunk LOD: draw distant chunks with simpler meshes, so large
      worlds stay cheap to render at long view distances.
- [ ] **Low:** Greedy meshing, to cut the quad count of large worlds. Custom
      shapes and composite blocks limit the gain in full-detail chunks, so
      it pays off most in LOD meshes of distant chunks.
- [ ] **Mid:** Smart composite caching: keep the composite recipes that are
      used most often, not the latest or the most complex. A chunk of complex
      composite blocks that remeshes every ten minutes matters less than a
      chunk with a few that remeshes every few seconds, so the busy chunk's
      recipes should stay cached. See
      [Composite cache](docs/worlds-and-chunks.md#composite-cache).

**Content without code changes**

- [ ] **Low:** Arch block shapes.
- [ ] **Low:** Bevel block shapes.
- [ ] **Mid:** Tall grass block shapes.
- [ ] **Mid:** Partial culling for non-cube shapes. Custom geometry is never
      culled, and faces only hide faces they cover fully, so two slabs side
      by side still draw their shared faces.
- [ ] **Low:** A `"random"` texture rotation for block faces, picked from the
      block's position, so terrain such as grass looks natural and hides the
      grid.

**Interactive worlds**

- [ ] **Mid:** Solid fixed actors: a `solid` field in `.actor` files for the
      cells a fixed actor occupies. Today those cells are never solid, so
      collision and pathfinding would pass through closed doors.

**Saving and loading**

- [ ] **Mid:** World conversion: a slower, offline pass over a whole world
      file that rewrites every chunk and actor. It allows moving to a new
      major version of a pack, removing missing blocks and actors from every
      chunk, and removing whole packs from a world.
- [ ] **Low:** Baked world files that load as read-only Bevy assets (for
      example embedded in the executable), grouping regions of chunks with
      compression and splitting large worlds over several files. Actors in a
      baked world need their changed state saved separately during play.

**Release**

- [ ] **Low:** Publish to crates.io.

**Out of scope**

Bones³ is a world library. These belong in a game engine or separate
libraries built on top of it, using the ray casts and solidity data above:

- Collision between free-moving actors and blocks.
- Pathfinding for actors across the block grid.
- Actor-to-actor interactions, such as a pair of synchronised animations
  for an NPC opening a door.

## Quick Start

```rust
use bevy::prelude::*;
use bones_cubed::BonesCubedPlugin;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::pos::ChunkPos;
use bones_cubed::world::remesh::RenderedChunk;
use bones_cubed::world::world::BWorld;

fn main() {
    App::new()
        .add_plugins((DefaultPlugins, BonesCubedPlugin))
        .add_systems(Startup, setup)
        .run();
}

fn setup(asset_server: Res<AssetServer>, mut commands: Commands) {
    let world = commands.spawn((BWorld::default(), Visibility::default())).id();
    let dirt = asset_server.load("terrain/blocks/dirt.block");
    commands.spawn((ChildOf(world), BChunk::new(ChunkPos::new(0, 0, 0), dirt), RenderedChunk::default()));
    // ...plus a camera and a light
}
```

Run the bundled examples with `cargo run --example <name>`: `block`, `chunk`,
`chunk_updates`, `block_placing`, `block_rotation`, `house`,
`rainbow_shader`, `actors`, `fixed_actors`. `composite_stress` is a
benchmark; run it with `--release`.

Use `cargo run --features sqlite --example save_load` for the SQLite demo with auto-save on new files
or `cargo run --no-default-features --features sqlite --example headless_server`
to edit and save a world headlessly.

## Documentation

| Guide | Contents |
| ----- | -------- |
| [Getting Started](docs/getting-started.md) | Installation, the plugin, your first chunk. |
| [Asset Formats](docs/assets.md) | Reference for `.tiles`, `.block`, `.actor`, `.pack` and `.bbmodel` files. |
| [Worlds & Chunks](docs/worlds-and-chunks.md) | Coordinates, editing blocks, remeshing, picking, gizmos. |
| [Editing](docs/editing.md) | Queued, undoable edits: shapes, filters, fixed actors, undo and redo. |
| [Schematics](docs/schematics.md) | Copying, saving and pasting boxes of blocks, markers, the `.b3schem` format. |
| [Actors](docs/actors.md) | Blockbench characters, animation, per-instance appearance. |
| [Custom Materials](docs/custom-materials.md) | Writing a `TilesetMaterial` and its shader. |
| [World Editor](docs/editor.md) | Running the editor: options, tools, shortcuts, schematics. |
| [Architecture](docs/architecture.md) | Crate layout, plugins, system sets, data flow. |
| [Contributing](docs/contributing.md) | Building, examples, tests, formatting. |

API docs: `cargo doc --open`.

## License

Bones³ is licensed under the [MIT License](LICENSE).
