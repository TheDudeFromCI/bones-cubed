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
