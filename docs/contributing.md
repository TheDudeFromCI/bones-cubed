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
cargo run -p bones-cubed-editor
```

Use **Open World** to load a SQLite world and its saved chunks. Opening
another file replaces the current world after loading succeeds. Use **New
World** to pick a path and save an empty SQLite world. Choose an unused
filename. Drag with the right mouse button to pan, drag with the middle
button to orbit, and scroll to zoom.

The editor loads packs from `assets/<pack>/*.pack`. Set `BEVY_ASSET_ROOT` to
the directory containing your own `assets/` folder to open worlds that use
other packs. The editor's own assets are in `editor/assets/`. On Linux the
file chooser uses an XDG desktop portal or Zenity.
Packs that use custom materials need their material plugins registered in
the editor, just as they do in a game.

## Running the examples

| Example          | Command                                   | Shows |
| ---------------- | ----------------------------------------- | ----- |
| `block`          | `cargo run --example block`               | A single `RenderedBlock`. |
| `chunk`          | `cargo run --example chunk`               | A static terrain chunk with a Blockbench vase. |
| `chunk_updates`  | `cargo run --example chunk_updates`       | A chunk rewritten every frame with `BChunkWriter`. |
| `block_placing`  | `cargo run --example block_placing`       | Picking: **E** places a block, **Q** removes one. |
| `rainbow_shader` | `cargo run --example rainbow_shader`      | A custom `TilesetMaterial`. |
| `actors`         | `cargo run --example actors`              | Blockbench actors with appearance edits. **Space** switches animation. |
| `fixed_actors`   | `cargo run --example fixed_actors`        | Placement palette from `assets/placement/placement.pack`. **1–3** select the first three items, **Tab** cycles through all items, **F** places, **Q** removes a block or fixed actor, and **E** interacts. |
| `save_load` | `cargo run --features sqlite --example save_load` | **S** saves changes to SQLite and **L** reloads the chunk. Auto-save is enabled for new files. |
| `headless_server` | `cargo run --no-default-features --features sqlite --example headless_server` | Loads a pack, edits a chunk and saves it without a window. |

Add `--features gizmos-all` to a rendered example to see chunk borders and the hovered
block outline.

The examples use `bevy_panorbit_camera`: left-drag to orbit, right-drag to pan,
scroll to zoom.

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
