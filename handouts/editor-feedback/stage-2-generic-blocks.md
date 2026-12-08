# Stage 2: generic blocks

Branch: `codex/editor-feedback-2-generic-blocks`. Can run in parallel with
stage 1 (stage 1 fixes shaped-block UVs in `crates/block/src/models/shape.rs`;
if it merges first, rebase).

## Goal

A block author writes one file that names a texture (for example brick) and
gets a block for every shape when it loads:

| Generated block | Model |
| --------------- | ----- |
| Brick | `Cube` |
| Brick Ramp | `Ramp` |
| Brick Slab | `Slab` |
| Brick Edge | `Edge` |
| Brick Corner | `Corner` |
| Brick Stairs | `Stairs` |

Today that takes six near-identical `.block` files (compare
`assets/terrain/blocks/dirt_*.block` and `assets/house/blocks/*`).

## Design (assumed; maintainer may adjust)

Add a `Generic` variant to `BlockModelLayout` in
`crates/block/src/filelayout.rs`, taking the same `CubePropertiesLayout` the
shape variants take (so per-face tiles still work, and a single tile can be
given for all faces if `CubePropertiesLayout` supports that; if it does not,
add an `all:` shorthand in this stage):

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

Loading (`crates/block/src/asset.rs`, `BlockAssetLoader`):

- The cube block is the file's main asset, named `name`.
- Each shape is a labeled sub-asset (`LoadContext::add_labeled_asset`), label
  the lowercase shape name (`ramp`, `slab`, `edge`, `corner`, `stairs`),
  named `"<name> <Shape>"`.
- `allow_rotation`, `solid` and `properties` apply to all generated blocks.
  Check what rotation the cube variant needs vs. the shapes; if shapes need
  `full` but the cube should be `none`, document the rule you pick.

Then make sure everything that enumerates blocks sees the sub-assets:

- How packs list blocks (`crates/world/src/pack.rs`, the `.pack` files) and
  how `ContentId`s like `<block:pack:path>` address a labeled sub-asset.
  Pick a syntax (Bevy's `path#label` is the natural one) and document it.
- The editor palette (`editor/src/palette.rs`) and its icons
  (`editor/src/block_icons.rs`) must list all six blocks.
- Saving/loading worlds (`bones_cubed::sqlite`) and schematics store block
  ids; check a generated block round-trips.

## Deliverables

- The loader, with unit tests that load a `Generic` file and get six blocks
  with the right shape kinds, names and textures.
- Convert at least one sample to it: add `assets/house/blocks/brick.block`
  as `Generic` (replace `brick_wall.block` only if nothing else references
  it; grep first) and list it in `assets/house/house.pack`.
- `docs/assets.md`: document the variant, the generated names and labels,
  and how to reference a generated block from a pack, a schematic or code.
- An integration test in `tests/` that loads the house pack and finds the six
  brick blocks.

Manual check: the editor palette shows Brick, Brick Ramp, Brick Slab, Brick
Edge, Brick Corner, Brick Stairs with correct icons; placing each, saving,
and reopening the world keeps them.
