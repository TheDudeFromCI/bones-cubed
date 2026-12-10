# Contributing

## Building

```sh
cargo build --workspace         # whole workspace
cargo build --features gizmos   # include the debug gizmos
```

Bones³ uses Rust **edition 2024** and **Bevy 0.20**.

The dev profile in `Cargo.toml` keeps line tables for the workspace crates
(file and line numbers in panics and backtraces) and drops debug info for
dependencies. This keeps `target/` small, since every test and example links
all of Bevy. To inspect variables in a debugger, turn full debug info back on
for one build:

```sh
cargo build --config 'profile.dev.debug=true'
```

## Running the world editor

```sh
cargo run -p bones-cubed-editor -- --packs assets
```

See [World editor](editor.md) for its options, tools and shortcuts.

## Running the examples

| Example          | Command                                   | Shows |
| ---------------- | ----------------------------------------- | ----- |
| `block`          | `cargo run --example block`               | A single `RenderedBlock`. |
| `block_rotation` | `cargo run --example block_rotation`      | Directional cubes and Blockbench vases rotated with per-cell states. |
| `house`          | `cargo run --example house`               | A small house of slab, ramp and edge blocks from `assets/house/house.pack`, with composite blocks at wall corners and windows, a roof of thin ramps over narrow, partly mirrored gable ramps, and the door fixed actor from `assets/placement/placement.pack`. **Left**/**Right** orbit, **Up**/**Down** raise the camera, **Space** toggles the roof. |
| `chunk`          | `cargo run --example chunk`               | A static terrain chunk with a Blockbench vase. |
| `composite_stress` | `cargo run --release --example composite_stress -- --cache latest-256` | A benchmark: 1024 seeded random composite blocks in one chunk, remeshed every frame and scattered again with the next seed every 10 seconds. After one minute it prints the average frame rate and mesher time, and exits. `--cache` is `none`, `latest-256`, `complex-256`, `latest-512`, `complex-512` or `all-1024`; `--seconds` changes the length. |
| `chunk_updates`  | `cargo run --example chunk_updates`       | A chunk rewritten every frame with `BChunkWriter`. |
| `block_placing`  | `cargo run --example block_placing`       | Picking: **E** places a block, **Q** removes one. |
| `rainbow_shader` | `cargo run --example rainbow_shader`      | An animated shader loaded from the rainbow pack. |
| `actors`         | `cargo run --example actors`              | Blockbench actors with appearance edits. **Space** switches animation. |
| `fixed_actors`   | `cargo run --example fixed_actors`        | Placement palette from `assets/placement/placement.pack`. **1–3** select the first three items, **Tab** cycles through all items, **F** places, **Q** removes a block or fixed actor, and **E** interacts. |
| `save_load` | `cargo run --features sqlite --example save_load` | **S** saves changes to SQLite and **L** reloads the chunk. Auto-save is enabled for new files. |
| `headless_server` | `cargo run --no-default-features --features sqlite --example headless_server` | Loads a pack, edits a chunk and saves it without a window. |

Add `--features gizmos-all` to a rendered example to see chunk borders and the hovered
block outline.

Most rendered examples use `bevy_panorbit_camera`. Left-drag to orbit,
right-drag to pan, and scroll to zoom.

## Tests

```sh
cargo test --workspace
```

`tests/actors.rs` loads the Proto assets headlessly and checks that instances
share assets and that animation blending works when instances are edited.

## Formatting

`rustfmt.toml` uses unstable options (import grouping, comment wrapping), so
format with nightly:

```sh
cargo +nightly fmt --all
```

## Repository layout

```text
assets/        Example assets: blocks, tilesets, actors, shaders
crates/        Workspace sub-crates (see architecture.md)
docs/          This documentation
editor/        Desktop world editor and its UI assets
examples/      Runnable examples
src/           Top-level `bones-cubed` crate (plugin + re-exports)
tests/         Integration tests
```
