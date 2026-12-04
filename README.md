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
      culled inside each chunk.
- [x] Blocks (`.block`), tilesets (`.tiles`) and actors (`.actor`, `.bbmodel`)
      loaded as assets. New blocks and actors need no code changes.
- [x] Tilesets as texture arrays, with custom materials and shaders.
- [x] Editing blocks with `BChunkWriter`, and preloading blocks with
      `BlockList`.
- [x] Picking the block, face and fixed actor under the cursor.
- [x] Blockbench actors: skinned meshes, animations with crossfades, and
      per-instance appearance (part swaps, attachments, texture overlays).
- [x] Fixed actors that occupy a block cell and belong to their chunk.
- [x] Debug gizmos (`gizmos` feature).
- [x] Workspace split into crates, on Bevy 0.20.

### Left to do

**Worlds of any size**

- [ ] Get and set blocks by `BlockPos` across the whole world, without looking
      up the chunk entity first.
- [ ] Load and unload chunks around a point, with a hook for chunk
      generation.
- [ ] Cull faces across chunk borders.
- [ ] Greedy meshing, to cut the quad count of large worlds.

**Content without code changes**

- [ ] A library of premade block shapes that are baked into the chunk mesh,
      like cubes, and chosen in the `.block` file: slab, stairs, ramp, arch,
      grass (crossed planes) and more. These are separate from fixed actors.
- [ ] Partial-face culling for these shapes, such as two slabs side by side.
      Faces now only occlude fully or not at all.
- [ ] `Custom` block models for shapes not in the premade list. Loading one
      currently panics with `todo!`.
- [ ] Custom properties on blocks (for example solid, hardness or a gameplay
      tag), like the free-form properties that actors already have.
- [ ] Declare fixed actors in asset files. Today each one is registered in
      code with `FixedActorTypes::register`.

**Interactive worlds**

- [ ] Ray casts against the block grid that do not need a camera or rendered
      meshes.
- [ ] Collision between free-moving actors and blocks.

**Saving and loading**

- [ ] Block IDs that stay the same between runs. `BlockID` is a runtime index.
- [ ] A world file format for chunks, and loading and saving it at runtime.
- [ ] Saving the state of fixed actors with their chunk.

**World editor**

- [ ] An editor for building world files during development, using the same
      file format that games load at runtime. This depends on the save format.

**Release**

- [ ] Publish to crates.io.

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
    let dirt = asset_server.load("blocks/dirt.block");
    commands.spawn((ChildOf(world), BChunk::new(ChunkPos::new(0, 0, 0), dirt), RenderedChunk::default()));
    // ...plus a camera and a light
}
```

Run the bundled examples with `cargo run --example <name>`: `block`, `chunk`,
`chunk_updates`, `block_placing`, `rainbow_shader`, `actors`, `fixed_actors`.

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
