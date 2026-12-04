# Asset Formats

Bones³ provides these asset loaders for Bevy's `AssetServer`.

| Extension  | Asset type        | Format                     | Crate                   |
| ---------- | ----------------- | -------------------------- | ----------------------- |
| `.tiles`   | `Tileset`         | [RON](https://github.com/ron-rs/ron) | `bones-cubed-tileset`   |
| `.block`   | `Block`           | RON                        | `bones-cubed-block`     |
| `.pack`    | `Pack`            | RON                        | `bones-cubed-world`     |
| `.actor`   | `Actor`           | RON                        | `bones-cubed-actor`     |
| `.bbmodel` | `BlockbenchModel` | Blockbench project JSON    | `bones-cubed-blockbench`|

Paths inside these files are resolved **relative to the file that contains
them**, not to the `assets/` root.

The RON loaders accept optional values without a `Some(...)` wrapper. The
block and tileset loaders also enable `unwrap_newtypes` and
`unwrap_variant_newtypes`.

---

## Tilesets (`.tiles`)

A tileset is a set of equally sized square textures. At load time they are
packed into one 2D texture array (one layer per tile) with mipmaps and nearest
filtering, and a material is created for it.

```ron
Tileset(
    name: "Overworld",
    size: 16,
    alpha_mode: Opaque,      // optional
    material: "default",     // optional
    tiles: [
        (name: "grass", texture: "textures/grass.png"),
        (name: "dirt",  texture: "textures/dirt.png"),
    ]
)
```

| Field        | Required | Description |
| ------------ | -------- | ----------- |
| `name`       | yes      | Display name. |
| `size`       | yes      | Width and height of every tile in pixels. Must be a power of two, at most 1024. |
| `alpha_mode` | no       | `Opaque` (default), `Mask` (alpha cutoff at 0.5) or `Blend`. |
| `material`   | no       | Name of a registered [tileset material](custom-materials.md). Defaults to `"default"`. |
| `tiles`      | yes      | 1–65,536 tiles. Each has a unique `name` and a `texture` path. Every texture must be square and `size` × `size`. |

Tile indices follow the order of the `tiles` list and do not change after
loading. `Tileset::tile_index(name)` is a linear search, so cache the result if
you call it often.

Each block can use one tileset only. Each tileset in a chunk produces its own
sub-mesh. A few large tilesets mean fewer draw calls but can waste texture
memory. Many small tilesets do the opposite.

### Loader settings

`TilesetLoaderSettings { names_only: true }` loads only the tile names, with no
textures and no material. Use it for validation and tooling.

---

## Blocks (`.block`)

A block defines a voxel type, including its display name, model, solidity,
and custom properties.

```ron
Block(
    name: "Grass",
    properties: { "surface": "grass" },
    model: Cube(
        tileset: "../tilesets/overworld/overworld.tiles",
        top:    (tile: "grass"),
        bottom: (tile: "dirt"),
        north:  (tile: "grass_side", rotation: "90"),
        east:   (tile: "grass_side", mirror_x: true),
        south:  (tile: "grass_side"),
        west:   (tile: "grass_side"),
    ),
)
```

| Field | Required | Description |
| ----- | -------- | ----------- |
| `name` | yes | Display name. |
| `model` | yes | Model used for rendering and face culling. |
| `solid` | no | Boolean solidity override. Defaults to `true` for `Cube` and `Custom` and `false` for `Empty`. |
| `properties` | no | Map of custom string keys to string values. Defaults to an empty map. |

Read solidity with `Block::is_solid()` and custom metadata with
`Block::get_property(key)` or `Block::properties()`. To mark an `Empty` block
solid, set `solid: true` at the top level of its definition. Solidity is
asset metadata for future collision, pathfinding, and grid ray casts.
Rendering and face culling follow the model.

### Models

| Model    | Description |
| -------- | ----------- |
| `Empty`  | No geometry. Use it for air. Never culls neighbouring faces. |
| `Cube(...)` | A full unit cube with one tile per face. Fully occludes neighbouring faces. |
| `Custom(...)` | A static Blockbench shape baked into its tileset's chunk mesh. Its faces remain visible to the mesher regardless of neighboring blocks, and it leaves neighboring faces intact. |

### Cube faces

Each of `top`, `bottom`, `north`, `south`, `east` and `west` takes:

| Field      | Default | Description |
| ---------- | ------- | ----------- |
| `tile`     | —       | Tile name in the cube's `tileset`. An unknown name is a load error. |
| `rotation` | `"0"`   | Clockwise texture rotation: `"0"`, `"90"`, `"180"` or `"270"` (strings). |
| `mirror_x` | `false` | Mirror the texture horizontally. |
| `mirror_y` | `false` | Mirror the texture vertically. |

Directions: **north = +Z**, **south = −Z**, **east = +X**, **west = −X**,
**top = +Y**, **bottom = −Y**.

### Custom shapes

```ron
Block(
    name: "Glazed Vase",
    model: Custom(
        model: "../models/vase.bbmodel",
        tileset: "../tilesets/overworld/overworld.tiles",
        tiles: ["vase"],
    ),
)
```

| Field | Description |
| ----- | ----------- |
| `model` | Path to a Blockbench project, relative to the `.block` file. |
| `tileset` | Path to the tileset, relative to the `.block` file. |
| `tiles` | Tile names in Blockbench texture-slot order. Entry 0 supplies the image for slot 0. Every rendered face must reference a mapped slot. |

Exported cubes and meshes with triangle or quad faces are baked in their rest
pose, including group transforms. The model origin goes at the block's minimum
corner. Use coordinates from 0 to 16 along each axis to fit a single cell.
Face UVs use the model's texture dimensions and are clamped to the tile.
The tileset provides the rendered images, so embedded images and external
texture paths in the Blockbench file are only needed for the editor.

Open `assets/models/vase.bbmodel` in Blockbench, or run
`cargo run --example chunk` to see it in terrain. The sample uses the
`vase` tile in the same Overworld tileset as grass and dirt.

---

## Packs (`.pack`)

A `.pack` is a manifest for assets supplied together, such as a mod. Keep it
alongside the content and list paths relative to the manifest. Loading a pack
through Bevy's `AssetServer` also loads the assets it references.

```ron
Pack(
    name: "Placement Example",
    version: "1.0.0",
    description: "Sample blocks, tilesets, and Blockbench actors",
    blocks: ["blocks/debug.block"],
    actors: ["actors/door.actor", "actors/sign.actor", "actors/proto.actor"],
    tilesets: ["tilesets/debug/debug.tiles"],
    assets: ["actors/proto-tattoo.png"],
)
```

All fields are optional. Omitted lists are empty.

| Field | Description |
| ----- | ----------- |
| `name` | Display name for the pack. |
| `version` | Version string supplied by the author. |
| `description` | Summary of the pack's contents. |
| `blocks` | Paths to `.block` assets. |
| `actors` | Paths to `.actor` assets. |
| `tilesets` | Paths to `.tiles` assets supplied by the pack. Blocks still load the tilesets they reference directly. |
| `assets` | Paths to additional assets, such as textures or `.bbmodel` files. Bevy selects a registered loader and exposes each entry through `LoadedUntypedAsset`. |

The `fixed_actors` example loads `assets/placement.pack` at startup. Its
palette lists blocks first, then actors, following the order in each list.
Set `fixed` in an actor's definition to choose how the example places it.
To migrate an old `.blocklist`, change its extension to `.pack` and write
its `blocks` and `actors` fields inside `Pack(...)`.

---

## Actors (`.actor`)

An `.actor` file is a RON definition with a relative Blockbench model path.

```ron
Actor(
    name: "Proto",
    model: "proto.bbmodel",
    fixed: false,
    default_animation: "idle",
)
```

| Field               | Description |
| ------------------- | ----------- |
| `name`              | Display name. Defaults to `<Unnamed Actor Asset>`. |
| `model`             | Path to a `.bbmodel`, relative to the `.actor` file. Required. |
| `fixed`             | `true` anchors the actor to the voxel grid when placed from a pack. `false` (the default) places an independent entity. |
| `size`              | Three positive integers `[x, y, z]` in world voxels. Defaults to `[1, 1, 1]`. A fixed actor reserves this volume. |
| `default_animation` | Clip that loops when the actor spawns. Optional. |
| `properties`        | Optional map of custom string keys to string values. Use top-level fields for `name`, `model`, `fixed`, `size`, and `default_animation`. |

Read custom keys with `Actor::get_property(key)` or `Actor::properties()`.
For example, Door uses `properties: { "interaction": "door" }` in the
`fixed_actors` example. When migrating a line-based actor file, quote text
values, keep `fixed` as a boolean, and move game-specific keys into
`properties`.

---

## Blockbench models (`.bbmodel`)

Blockbench projects load directly as `BlockbenchModel` assets. The loader
supports:

- cubes and polygon meshes (triangles and quads),
- embedded or external PNG/JPEG textures,
- named bone animations with step, linear, Catmull–Rom and Bézier keyframes,
- time-based Molang math using `query.anim_time` or the bare `time` alias (for
  example `math.sin(time * 360) * 15`).

Editor-only effect tracks and game-specific Molang state are not supported.
16 Blockbench units equal one Bevy world unit (`UNITS_PER_BLOCK`).

See [Actors](actors.md) for how to use these models at runtime.
