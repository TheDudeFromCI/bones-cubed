# Getting Started

This guide walks through adding Bones³ to a Bevy app and rendering your first
chunk of blocks.

## 1. Add the dependency

Bones³ is not yet published to crates.io. Add it from git:

```toml
[dependencies]
bevy = "0.20.1"
bones-cubed = { git = "https://github.com/TheDudeFromCI/bones-cubed.git" }
```

Optional features:

| Feature      | Effect                                                                                   |
| ------------ | ---------------------------------------------------------------------------------------- |
| `render` (default) | Terrain and actor rendering, animation, picking, and material support. |
| `sqlite` | Editable SQLite world files and asynchronous chunk and actor save/load. |
| `sqlite-raw` | Implies `sqlite`. Adds `bones_cubed::sqlite::raw` to run your own SQL on a world file. |
| `gizmos`     | Adds `B3GizmosPlugin` (debug wireframes) and edit shape outlines (`ShapePreview`). Every debug gizmo is off until enabled in `B3GizmosSettings`. |
| `gizmos-all` | Same as `gizmos`, with every gizmo on by default.                                        |

## 2. Add the plugin

`BonesCubedPlugin` registers every sub-plugin (actors, tilesets, blocks,
worlds, edits, and gizmos when enabled). Add it after Bevy's `DefaultPlugins`:

```rust
use bevy::prelude::*;
use bones_cubed::BonesCubedPlugin;

fn main() {
    App::new()
        .add_plugins(DefaultPlugins)
        .add_plugins(BonesCubedPlugin)
        .add_systems(Startup, setup)
        .run();
}
```

> If you use [custom tileset materials](custom-materials.md), call
> `register_tileset_material::<M>()` **before** adding `BonesCubedPlugin`.
> Registering afterwards panics.

### Headless servers

Disable the default features and enable `sqlite` to run a server that
loads packs, edits chunks and saves worlds.

```toml
[dependencies]
bevy = { version = "0.20", default-features = false, features = ["std", "bevy_asset"] }
bones-cubed = { git = "https://github.com/TheDudeFromCI/bones-cubed.git", default-features = false, features = ["sqlite"] }
```

Add Bevy's `MinimalPlugins` and `AssetPlugin`, then `BonesCubedPlugin` and
`SqliteWorldPlugin`. `BonesCubedPlugin` registers the headless loaders and
world systems automatically. Block properties, solidity, actor footprints,
fixed actor synchronization and content IDs are available on the server.

From this repository, run the headless save example.

```sh
cargo run --no-default-features --features sqlite --example headless_server
```

## 3. Create assets

Bones³ needs a tileset (textures) and some blocks (which reference tiles).
Put these assets in a pack folder under your app's `assets/` directory.
The sample uses the `terrain` pack. Its PNG files are under
`assets/terrain/textures/overworld/`.

`assets/terrain/tilesets/overworld/overworld.tiles`:

```ron
Tileset(
    name: "Overworld",
    size: 16,
    tiles: [
        (name: "grass",      texture: "<texture:terrain:overworld/grass>"),
        (name: "grass_side", texture: "<texture:terrain:overworld/grass_side>"),
        (name: "dirt",       texture: "<texture:terrain:overworld/dirt>"),
    ]
)
```

`assets/terrain/blocks/air.block`:

```ron
Block(name: "Air", model: Empty)
```

`assets/terrain/blocks/grass.block`:

```ron
Block(
    name: "Grass",
    model: Cube(
        tileset: "<tileset:terrain:overworld/overworld>",
        top:    (tile: "grass"),
        bottom: (tile: "dirt"),
        north:  (tile: "grass_side"),
        east:   (tile: "grass_side"),
        south:  (tile: "grass_side"),
        west:   (tile: "grass_side"),
    ),
)
```

See [Asset Formats](assets.md) for every option.

## 4. Spawn a world and a chunk

```rust
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::pos::{ChunkPos, LocalPos};
use bones_cubed::world::remesh::RenderedChunk;
use bones_cubed::world::world::BWorld;

fn setup(asset_server: Res<AssetServer>, mut commands: Commands) {
    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(20.0, 20.0, 20.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((DirectionalLight::default(), Transform::from_xyz(1.0, 2.0, 1.0).looking_at(Vec3::ZERO, Vec3::Y)));

    let air = asset_server.load("terrain/blocks/air.block");
    let grass = asset_server.load("terrain/blocks/grass.block");

    // A chunk is 16x16x16 blocks, created filled with one block type.
    let mut chunk = BChunk::new(ChunkPos::new(0, 0, 0), air);
    for x in 0 .. 16 {
        for z in 0 .. 16 {
            chunk.set_block_unchecked(LocalPos::new(x, 0, z), &grass);
        }
    }

    let world = commands.spawn((BWorld::default(), Visibility::default())).id();
    commands.spawn((ChildOf(world), chunk, RenderedChunk::default()));
}
```

`RenderedChunk` tells Bones³ to build a mesh for the chunk. The chunk is meshed
once all of its block assets have loaded. A chunk without `RenderedChunk` stores
data only.

## 5. Next steps

- [Worlds & Chunks](worlds-and-chunks.md): editing blocks at runtime, picking
  the block under the cursor, and debug gizmos.
- [Actors](actors.md): animated Blockbench characters.
- The [examples](../examples) folder: run any of them with
  `cargo run --example <name>`.
