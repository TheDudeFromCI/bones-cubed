# Asset Formats

Bones³ provides these asset loaders for Bevy's `AssetServer`.

| Extension  | Asset type        | Format                     | Crate                   |
| ---------- | ----------------- | -------------------------- | ----------------------- |
| `.tiles`   | `Tileset`         | [RON](https://github.com/ron-rs/ron) | `bones-cubed-tileset`   |
| `.block`   | `Block`           | RON                        | `bones-cubed-block`     |
| `.pack`    | `Pack`            | RON                        | `bones-cubed-world`     |
| `.actor`   | `Actor`           | RON                        | `bones-cubed-actor`     |
| `.b3schem` | `Schematic`       | Binary                     | `bones-cubed-schematic` |
| `.bbmodel` | `BlockbenchModel` | Blockbench project JSON    | `bones-cubed-blockbench`|

## Pack layout and content IDs

Put each pack under `assets/<pack>/`. Its manifest lives directly in that
folder. Use the following folders and fixed extensions for the pack content.

| ID kind | Folder | Extension |
| ------- | ------ | --------- |
| `block` | `blocks/` | `.block` |
| `actor` | `actors/` | `.actor` |
| `model` | `models/` | `.bbmodel` |
| `tileset` | `tilesets/` | `.tiles` |
| `texture` | `textures/` | `.png` |
| `shader` | `shaders/` | `.wesl` |

References inside `.pack`, `.block`, `.actor` and `.tiles` files use
`<kind:pack:path>` strings. The path is relative to the kind's folder,
without the extension and with `/` between segments. For example,
`<block:terrain:dirt>` resolves to `terrain/blocks/dirt.block`.
Block IDs can include a sub-asset label. For example, `<block:house:brick#ramp>`
resolves to `house/blocks/brick.block#ramp`.
`ContentId` and `ContentKind` are in `bones_cubed::common`. For direct
`AssetServer` calls, pass the resolved asset path.

The RON loaders accept optional values without a `Some(...)` wrapper. The
block and tileset loaders also enable `unwrap_newtypes` and
`unwrap_variant_newtypes`.

---

Headless packs load block and actor definitions and expose the same listed
content IDs. Tilesets retain their tile names, Blockbench assets retain their
project names, and PNG and WESL files are represented by lightweight handles.

## Tilesets (`.tiles`)

A tileset is a set of equally sized square textures. At load time they are
packed into one 2D texture array (one layer per tile) with mipmaps and nearest
filtering, and a material is created for it.

```ron
Tileset(
    name: "Overworld",
    size: 16,
    alpha_mode: Opaque,      // optional
    face_shading: 1.0,       // optional
    material: "default",     // optional
    tiles: [
        (name: "grass", texture: "<texture:terrain:overworld/grass>"),
        (name: "dirt",  texture: "<texture:terrain:overworld/dirt>"),
    ]
)
```

| Field        | Required | Description |
| ------------ | -------- | ----------- |
| `name`       | yes      | Display name. |
| `size`       | yes      | Width and height of every tile in pixels. Must be a power of two, at most 1024. |
| `alpha_mode` | no       | `Opaque` (default), `Mask` (alpha cutoff at 0.5) or `Blend`. `Tileset::alpha_mode()` reads it back. |
| `face_shading` | no     | Strength of the default material's face shading, which dims faces by direction after lighting so neighbouring cube faces stay distinct. At `1.0` (default), top faces keep their colour, ±X faces are multiplied by 0.9, ±Z faces by 0.8 and bottom faces by 0.7. The dimming scales linearly: `0.5` gives 0.85 for bottom faces, `0.0` turns it off. Must be finite and not negative. Pack shaders ignore it. |
| `material`   | no       | A `<shader:pack:path>` content ID or the name of a registered [tileset material](custom-materials.md). Defaults to `"default"`. |
| `tiles`      | yes      | 1–65,536 tiles. Each has a unique `name` and a `texture` content ID. Every texture must be square and `size` × `size`. |

A pack shader uses the terrain vertex layout and the default tileset prepass.
Its material group provides the `texture_2d_array<f32>` at binding 0, the
sampler at binding 1, and elapsed seconds as an `f32` uniform at binding 2.
See [Pack shaders](custom-materials.md#pack-shaders) for the shader entry
points and alpha behavior. An unavailable shader or unknown material name
uses the default material and logs a warning. Headless apps load the tile
names without constructing rendering materials.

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
        tileset: "<tileset:terrain:overworld/overworld>",
        top:    (tile: "grass"),
        bottom: (tile: "dirt"),
        north:  (tile: "grass_side", rotation: r#90),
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
| `solid` | no | Boolean solidity override. Defaults to `false` for `Empty` and `true` for every other model. |
| `allow_rotation` | no | One of `false`, `axis`, `y`, or `full`. Defaults to `false`. |
| `properties` | no | Map of custom string keys to string values. Defaults to an empty map. |

Read solidity with `Block::is_solid()` and custom metadata with
`Block::get_property(key)` or `Block::properties()`. To mark an `Empty` block
solid, set `solid: true` at the top level of its definition. Solidity is
asset metadata for future collision, pathfinding, and grid ray casts.
Rendering and face culling follow the model.

### Block rotation

Set `allow_rotation` on the block asset to choose how each instance can turn
around the center of its cell. State `0` uses the model's original orientation.
The orientation uses the low 6 bits of the state
(`bones_cubed::block::shape::ROTATION_BITS`): a rotation index in bits 0–4
and the mirror flag (`bones_cubed::block::rotation::MIRRORED`) in bit 5.
Rotation keeps the mirror flag and the other 10 bits, which hold
[shape](#shapes) properties.

| Value | Orientations |
| ----- | ------------ |
| `false` | The original orientation. `Block::rotate(state)` returns the provided state. |
| `axis` | Three states. Default, 90° around X, and 90° around Z. |
| `y` | Four states at 0°, 90°, 180°, and 270° around Y. |
| `full` | All 24 orientations reachable by quarter turns around X, Y, and Z. |

`Block::rotate(state)` cycles through the asset's orientations.
`Block::rotate_around(state, axis)` makes a positive quarter turn around a
specific chunk axis within the asset's rotation mode. See
[Editing blocks](worlds-and-chunks.md#editing-blocks) to apply the state.

#### Mirroring

A mirrored state reflects the block across its local X axis, so east and
west swap, and then applies the rotation index. Its geometry and textures
are a mirror image of the unmirrored block. Together, the 24 rotations and
their 24 mirror images cover every way to reflect and turn a block.

`Block::mirror(state, normal)` reflects a state across the chunk plane that
the `RotationAxis` `normal` is perpendicular to: `RotationAxis::X` swaps east
and west. It keeps the shape properties. Mirroring twice across the same
plane gives the original state. The rotation mode limits which mirror images
a block has:

| `allow_rotation` | Mirroring |
| ---------------- | --------- |
| `false` | Never mirrors. `Block::mirror` returns the state unchanged. |
| `axis` | Mirrors only where one of its three orientations matches the reflected one. |
| `y` | Mirrors across X and Z, but not across Y, since it cannot turn upside down. |
| `full` | Mirrors across every axis. |

`Block::basis(state)` returns the chunk directions of the block's local X, Y
and Z axes. In a mirrored state, local X points the other way.

### Models

| Model    | Description |
| -------- | ----------- |
| `Empty`  | No geometry. Use it for air. Never culls neighbouring faces. |
| `Cube(...)` | A full unit cube with one tile per face. Fully occludes neighbouring faces. |
| `Generic(...)` | A `Cube` and five [shape variants](#generic-blocks) that share its tiles. |
| `Custom(...)` | A static Blockbench shape baked into its tileset's chunk mesh. Its faces remain visible to the mesher regardless of neighboring blocks, and it leaves neighboring faces intact. |
| `Slab(...)`, `Ramp(...)`, `Edge(...)`, `Corner(...)`, `Stairs(...)` | A [shape](#shapes) sized by each instance's state. Takes the same fields as `Cube`. Occludes a neighbouring face only where the shape covers that whole face. |
| `Composite` | Several blocks in one cell. Only the built-in `<block:bones3:composite>` needs it. See [Composite blocks](worlds-and-chunks.md#composite-blocks). |

### Cube faces

`Cube`, `Generic`, and the shape models take a `tileset` content ID and
textures for `top`, `bottom`, `north`, `south`, `east`, and `west`. Set `all`
to supply a texture for every unspecified face. A specific face replaces
the entire `all` entry for that face. Without `all`, provide all six faces.

Each face and `all` use the same texture fields.

| Field      | Default | Description |
| ---------- | ------- | ----------- |
| `tile`     | —       | Tile name in the cube's `tileset`. An unknown name is a load error. |
| `rotation` | `r#0`   | Clockwise texture rotation in degrees. Use `r#0`, `r#90`, `r#180`, or `r#270`. |
| `mirror_x` | `false` | Mirror the texture horizontally. |
| `mirror_y` | `false` | Mirror the texture vertically. |

Directions: **north = +Z**, **south = −Z**, **east = +X**, **west = −X**,
**top = +Y**, **bottom = −Y**.

### Generic blocks

The sample house pack defines a cube and five shapes in
`assets/house/blocks/brick.block`.

```ron
Block(
    name: "Brick",
    allow_rotation: full,
    model: Generic(
        tileset: "<tileset:house:interior/interior>",
        all: (tile: "brick"),
    ),
)
```

The cube is the main asset. Each shape is a labeled block asset. The cube
and all five shapes use the file's `allow_rotation`, `solid`, and `properties`.

| Display name | Model | Content ID |
| ------------ | ----- | ---------- |
| Brick | `Cube` | `<block:house:brick>` |
| Brick Ramp | `Ramp` | `<block:house:brick#ramp>` |
| Brick Slab | `Slab` | `<block:house:brick#slab>` |
| Brick Edge | `Edge` | `<block:house:brick#edge>` |
| Brick Corner | `Corner` | `<block:house:brick#corner>` |
| Brick Stairs | `Stairs` | `<block:house:brick#stairs>` |

List each ID you want to expose in the pack's `blocks` list. The editor adds
the listed blocks to the palette. Saved worlds and schematic palettes use the
same IDs, including the `#` and label for shapes.

Use the path with its label to load a shape directly from Rust.

```rust
use bevy::prelude::{AssetServer, Handle};
use bones_cubed::block::asset::Block;

fn load_ramp(assets: &AssetServer) -> Handle<Block> {
    assets.load("house/blocks/brick.block#ramp")
}
```

### Shapes

A shape model takes the same [texture fields](#cube-faces) as a cube. Each
face of the shape shows the part of the matching cube face's
tile that a full cube would show at the same spot. The shape's local face
selects the tile, and its placed orientation determines the UV axes, so
side textures face upright by default. A ramp's slope uses the `top` tile.

```ron
Block(
    name: "Dirt Slab",
    allow_rotation: full,
    model: Slab(
        tileset: "<tileset:terrain:overworld/overworld>",
        top: (tile: "dirt"),
        bottom: (tile: "dirt"),
        north: (tile: "dirt"),
        east: (tile: "dirt"),
        south: (tile: "dirt"),
        west: (tile: "dirt"),
    ),
)
```

The size of each placed shape comes from bits 6 to 15 of its block state.
Bit 0 below is the lowest property bit, bit 6 of the state. Build states
with the structs in `bones_cubed::block::shape` rather than by hand:
`ShapeProperties::Slab(Slab { height: 3, centered: false }).apply(state)`
writes the properties and keeps the orientation in `state`.
`Block::shape(state)` reads them back. In state `0` every property is `0`,
which is the smallest shape; for a ramp, that is a panel an eighth thick that
rises an eighth across the cell. `Ramp::default()` is a solid wedge that
climbs the whole cell instead.

Shapes are described in the block's local space, before rotation. Use
`allow_rotation: full` to let them face any way.

| Model | Property bits | Shape |
| ----- | ------------- | ----- |
| `Slab` | 0–2 `height`, 3 `centered` | A layer `(height + 1) / 8` thick on the bottom face. `centered` moves it to the middle of the cell. |
| `Ramp` | 0–2 `start`, 3–5 `end`, 6 profile, 7–9 size | A slope from `start / 8` high at the south face to `end / 8` high at the north face. `start` goes from `0` to `7` and `end` from `1` to `8` (stored as `end - 1`), so a row of ramps from `0` to `8` climbs one block per cell with no steps between them. The `profile` is a `RampProfile`: `Thickness(n)` is the full width of the cell and reaches `n / 8` below the slope, down to the bottom face; `Width(n)` reaches from the slope to the bottom face and is `n / 8` wide, against the west face. `n` goes from `1` to `8` (stored as `n - 1`). |
| `Edge` | 0–3 `thickness`, 4 `face`, 5 `center` | A square bar `(thickness + 1) / 16` thick along the bottom south edge, the full width of the cell along X. `face` centers it along Z, on the middle of the bottom face. `center` centers it along Y. With both, it runs through the middle of the cell. |
| `Corner` | 0–3 `thickness`, 4 `edge`, 5 `face`, 6 `center` | A cube `(thickness + 1) / 16` wide in the bottom south-west corner. `edge` centers it along X, `face` along Z and `center` along Y. With all three, it sits in the middle of the cell. |
| `Stairs` | 0–1 `steps`, 2 `inner`, 3 `outer` | Steps that climb towards the north face. `steps` `0`, `1`, `2` and `3` give 2, 3, 4 and 6 steps. `inner` adds a flight that climbs towards the east face, for an inside corner. `outer` keeps only the part both flights share, for an outside corner. If both are set, `inner` is used. |

A thin ramp makes a roof panel, and a narrow one fills the triangle of a
gable wall. A narrow ramp always stands against its local west face: to put
it against the east face, mirror it with `Block::mirror(state,
RotationAxis::X)`, as the `house` example does.

The terrain sample pack has `dirt_slab`, `dirt_ramp`, `dirt_edge`,
`dirt_corner` and `dirt_stairs`.

### Custom shapes

```ron
Block(
    name: "Glazed Vase",
    allow_rotation: axis,
    model: Custom(
        model: "<model:terrain:vase>",
        tileset: "<tileset:terrain:overworld/overworld>",
        tiles: ["vase"],
    ),
)
```

| Field | Description |
| ----- | ----------- |
| `model` | Model content ID. |
| `tileset` | Tileset content ID. |
| `tiles` | Tile names in Blockbench texture-slot order. Entry 0 supplies the image for slot 0. Every rendered face must reference a mapped slot. |

Exported cubes and meshes with triangle or quad faces are baked in their rest
pose, including group transforms. The model origin goes at the block's minimum
corner. Use coordinates from 0 to 16 along each axis to fit a single cell.
Face UVs use the model's texture dimensions and are clamped to the tile.
The tileset provides the rendered images, so embedded images and external
texture paths in the Blockbench file are only needed for the editor.

Open `assets/terrain/models/vase.bbmodel` in Blockbench, or run
`cargo run --example chunk` to see it in terrain. The sample uses the
`vase` tile in the same Overworld tileset as grass and dirt.

---

## Packs (`.pack`)

A `.pack` manifest lists content supplied by its pack. Loading it through
Bevy's `AssetServer` also loads the assets it references.

```ron
Pack(
    name: "placement",
    version: "1.0.0",
    description: "Sample blocks, tilesets, and Blockbench actors",
    blocks: ["<block:placement:debug>"],
    actors: ["<actor:placement:door>", "<actor:placement:proto>"],
    tilesets: ["<tileset:placement:debug/debug>"],
    assets: ["<texture:placement:proto-tattoo>"],
)
```

The name is required and must match the pack folder name. It cannot contain
`:`, `<` or `>`. Every listed ID must name this pack. Omitted lists are empty.

| Field | Description |
| ----- | ----------- |
| `name` | Pack name used in content IDs. |
| `version` | Required SemVer string, for example `"1.0.0"`. `Pack::version()` returns the parsed version. |
| `dependencies` | Optional map from pack names to required SemVer versions, for example `{ "terrain": "1.2.0" }`. |
| `description` | Optional summary of the pack's contents. |
| `blocks` | Block content IDs. |
| `actors` | Actor content IDs. |
| `tilesets` | Tileset content IDs. Blocks also load the tilesets they reference directly. |
| `assets` | Additional content IDs, such as models, textures and shaders. Bevy exposes loaded entries through `LoadedUntypedAsset`. A missing or unreadable shader does not prevent the pack from loading. |

Read `bones_cubed::world::pack::ContentRegistry` to look up handles by
content ID or IDs by Bevy asset ID. Only assets listed by a loaded manifest
appear in the registry. Load each dependency manifest through `AssetServer`.
A dependency is compatible when the available major matches and the available
minor is at least the required minor. For major version zero, the minors must
match. The patch has no effect on compatibility. A pack waits to register
while a required manifest or its assets are loading. A missing or incompatible
dependency, or a dependency cycle, keeps the affected packs out of the
registry and logs an error when the problem first appears or changes.

The `fixed_actors` example loads `assets/placement/placement.pack` at startup. Its
palette lists blocks first, then actors, following the order in each list.
Set `fixed` in an actor's definition to choose how the example places it.
To migrate an old `.blocklist`, change its extension to `.pack` and write
its `blocks` and `actors` fields as lists of content IDs inside `Pack(...)`.
Add the pack name and a SemVer version.

### Built-in pack

`WorldPlugin` embeds a pack named `bones3` in the binary and loads it at
startup from `embedded://bones3/bones3.pack`. It provides
`<block:bones3:air>`, an empty block. Read its handles from the
`bones_cubed::world::builtin::BuiltinContent` resource, available from the
first update: `pack()` and `air()`. SQLite worlds use this air block by
default. Do not name another pack `bones3`.

---

## Schematics (`.b3schem`)

Schematics are binary, not RON: a header with magic bytes and a format
version, then a zlib-compressed body of block content IDs, cells, markers and
actor constructors. See [Schematics](schematics.md#format) for the layout.
They are not listed in packs; load them by path.

---

## Actors (`.actor`)

An `.actor` file is a RON definition with a Blockbench model content ID.

```ron
Actor(
    name: "Proto",
    model: "<model:placement:proto>",
    fixed: false,
    default_animation: "idle",
)
```

| Field               | Description |
| ------------------- | ----------- |
| `name`              | Display name. Defaults to `<Unnamed Actor Asset>`. |
| `model`             | Model content ID. Required. |
| `fixed`             | `true` anchors the actor to the voxel grid when placed from a pack. `false` (the default) places an independent entity. |
| `size`              | Three positive integers `[x, y, z]` in world voxels. Defaults to `[1, 1, 1]`. A fixed actor reserves this volume. |
| `default_animation` | Clip that loops when the actor spawns. Optional. |
| `variety` | Optional name of a [game-defined actor variety](actors.md#actor-varieties), for example `"npc"`. |
| `face_shading`      | Strength of the face shading the actor gets from the default tileset material, as in a [tileset](#tilesets-tiles). Defaults to `1.0`, the same as a `.tiles` file. Must be finite and not negative. |
| `properties`        | Optional map of custom string keys to string values. Use top-level fields for `name`, `model`, `fixed`, `size`, `variety`, `default_animation`, and `face_shading`. |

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
