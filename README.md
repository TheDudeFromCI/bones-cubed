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
  with the `sqlite` feature.
- **Block picking**: find the block and face under the cursor, ready for
  placing and breaking blocks.
- **Blockbench actors**: load `.bbmodel` rigs and animations directly. Swap
  body parts, add attachments and texture overlays per instance, and crossfade
  between clips.
- **Fixed actors** occupy one or more voxel cells and can be placed, removed, and
  interacted with. See [Fixed actors](docs/worlds-and-chunks.md#fixed-actors).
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
- [x] Reading and editing blocks by `BlockPos` across the whole world with
      `BChunkReader` and `BChunkWriter`, and preloading blocks with
      `BlockList`.
- [x] Picking the block, face and fixed actor under the cursor.
- [x] Blockbench actors: skinned meshes, animations with crossfades, and
      per-instance appearance (part swaps, attachments, texture overlays).
- [x] Fixed actors declared in the `.actor` file (`fixed`, `size`), with
      footprints of one or more cells that can cross chunk borders.
- [x] Debug gizmos (`gizmos` feature).
- [x] Workspace split into crates, on Bevy 0.20.

### Left to do

Each item is tagged with its priority: **High**, **Mid** or **Low**.

**Worlds of any size**

- [ ] **Mid:** Load and unload chunks around a point, with a hook for chunk
      generation.
- [ ] **Low:** Greedy meshing, to cut the quad count of large worlds.

**Content without code changes**

- [ ] **Mid:** A built-in library of premade shapes (slab, stairs, ramp, arch,
      grass and more), so common shapes do not each need a `.bbmodel`. Many
      are procedural, with parameters set in the `.block` file: for example, a
      slab's thickness, orientation and offset. These are separate from fixed
      actors.
- [ ] **Mid:** Composite blocks: procedural block types that layer several
      shapes in a single cell, generated at runtime or during development.
- [ ] **Mid:** Culling for non-cube shapes. Custom geometry is never culled,
      and cube faces only occlude fully or not at all, so two slabs side by
      side would still draw their shared faces.

**Interactive worlds**

- [ ] **Mid:** Ray casts against the block grid that do not need a camera or
      rendered meshes.
- [ ] **Mid:** Collision between free-moving actors and blocks.
- [ ] **Mid:** Pathfinding for actors across the block grid.
- [ ] **Mid:** Actor-to-actor interactions, where two actors perform an
      action together, often a pair of synchronised animations. For example,
      an NPC opening a door.

**Packs and content IDs**

- [ ] **High:** One folder per asset pack under `assets/`, named after the
      pack and holding its `.pack` manifest with `blocks/`, `actors/`,
      `models/`, `tilesets/`, `textures/` and `shaders/` subfolders. The
      pack's name is required and matches its folder. Each asset must sit in
      the folder for its type. Every texture is a `.png` file and every
      shader a `.wesl` file.
- [ ] **High:** Content IDs (`ContentId`): string IDs that stay the same
      between runs, of the form `<type:pack:path>`, for every asset type in a
      pack: `block`, `actor`, `model`, `tileset`, `texture` and `shader`.
      `pack` is the pack's name and `path` is the file's path inside the
      folder for its type, without its extension. `pack1/blocks/dirt.block` is
      `<block:pack1:dirt>`, and `pack1/blocks/stone/granite.block` is
      `<block:pack1:stone/granite>`. Today `BlockID` is a runtime index.
- [ ] **High:** Asset files (`.pack`, `.block`, `.actor`, `.tiles`) refer to
      other assets by content ID only, never by relative file path.

**Saving and loading**

- [ ] **High:** SQLite world files as the standard, editable world format,
      used by the editor and by games with dynamic worlds. A chunk table keyed
      by chunk position holds each chunk's block palette and compressed block
      data. An actor table keyed by UUID holds each actor's state and the
      chunk it is in, indexed so that loading one chunk's actors does not scan
      every actor.
- [ ] **High:** Saving and loading worlds at runtime, including fixed actors
      and their footprints. Components marked with
      `#[derive(ActorState)]` are saved with `serde`, as one JSON object per
      actor keyed by each component's name.
- [ ] **Mid:** World conversion: a slower, offline pass over a whole world
      file that rewrites every chunk and actor. It allows moving to a new
      major version of a pack, removing missing blocks and actors from every
      chunk, and removing whole packs from a world.
- [ ] **Low:** Baked world files that load as read-only Bevy assets (for
      example embedded in the executable), grouping regions of chunks with
      compression and splitting large worlds over several files. Actors in a
      baked world need their changed state saved separately during play.

**Headless servers**

- [ ] **Mid:** A Cargo feature that gates rendering (meshing, materials,
      shaders, actor models and picking), so a headless server can run and
      edit a world.

**World editor**

- [ ] **High:** An editor for building world files during development, using
      the same file format that games load at runtime. This depends on the
      save format.

**Release**

- [ ] **Low:** Publish to crates.io.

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
`chunk_updates`, `block_placing`, `rainbow_shader`, `actors`, `fixed_actors`.

Use `cargo run --features sqlite --example save_load` for the SQLite demo with auto-save on new files
or `cargo run --no-default-features --features sqlite --example headless_server`
to edit and save a world headlessly.

## Documentation

| Guide | Contents |
| ----- | -------- |
| [Getting Started](docs/getting-started.md) | Installation, the plugin, your first chunk. |
| [Asset Formats](docs/assets.md) | Reference for `.tiles`, `.block`, `.actor`, `.pack` and `.bbmodel` files. |
| [Worlds & Chunks](docs/worlds-and-chunks.md) | Coordinates, editing blocks, remeshing, picking, gizmos. |
| [Actors](docs/actors.md) | Blockbench characters, animation, per-instance appearance. |
| [Custom Materials](docs/custom-materials.md) | Writing a `TilesetMaterial` and its shader. |
| [Architecture](docs/architecture.md) | Crate layout, plugins, system sets, data flow. |
| [Contributing](docs/contributing.md) | Building, examples, tests, formatting. |

API docs: `cargo doc --open`.

## License

Bones³ is licensed under the [MIT License](LICENSE).
