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

The editor loads packs from a folder with one subfolder per pack, such as
`terrain/terrain.pack`, registered as the `packs://` asset source. It
defaults to `./packs` in the current working directory; `--packs assets`
uses this repository's sample packs. Its own UI assets are in
`editor/assets/`.

| Option | Effect |
| ------ | ------ |
| `--packs <dir>` | Folder to load packs from. Default `./packs`. |
| `--no-auto-save` | Turns auto-save off. By default, changes are saved 2 seconds after the latest one, and at least every 30 seconds. |
| `--history <n>` | Edits kept for undo. Default 256. |
| `-h`, `--help` | Prints the options. |

The editor's buttons are icons. Hover over one to see what it does and its
shortcut. The bar along the top holds the file buttons (open, new, recent
files, save) and the open document's name. Once a document is open, it also
holds undo and redo, copy, cut and paste, saving or loading a schematic,
Layer Slice, stats and, for a world, its settings. The rail on
the left holds the tools. The status bar along the bottom shows the latest
message on the left and the mouse and key controls for the current tool on
the right.

Use **Open** to load a SQLite world and every chunk it has. Opening
another file closes the current world first. If the editor has packs the
world's manifest does not list, it asks before opening, because saving
content from them adds them to the manifest. Packs or content the world
needs but the editor lacks are an error.

**Recent files** lists the last 10 worlds and schematics opened, newest
first. Click one to open it. Files that no longer exist are not listed. The
list is kept in `bones-cubed-editor/recent.txt` in the user's config folder:
`$XDG_CONFIG_HOME` or `~/.config` on Linux, `~/Library/Application Support`
on macOS and `%APPDATA%` on Windows. The open and save dialogs start in the
folder of the newest file.

**New** opens a dialog for a finite world: its size in chunks
(centered on the origin along X and Z, from `y = 0` up), a floor block and
floor height, and whether chunks are locked. **Create...** then asks for a
file name. Choosing an existing file, and confirming, replaces it and its
SQLite journal files. The world's size is saved as `bones3.max-world-size`, the
floor as a `flat` generator, and every chunk is created and saved right
away.

**Save** or **Ctrl+S** saves the open world. An indicator at the bottom of the window
shows a spinner with "Saving" while changes wait for a save or are being
written, then "Saved", which fades after a few seconds. With
`--no-auto-save` it only appears for saves started with **Ctrl+S**. A
failed save shows its error for a few seconds.

An amber dot after the file name in the top bar shows that the open world
has changes that are not saved yet. With auto-save, the editor saves a world
before it closes it. With `--no-auto-save`, opening another file, choosing a
file for **New**, or closing the window while the world has unsaved changes
asks first: **Save** saves it and goes on, **Don't Save** drops the changes
and goes on, and **Cancel** keeps the world open. **New** asks only after its
file has been chosen.

**World settings** shows the open world's `bones3.lock-chunks` and
`bones3.max-world-size` (see
[World settings](worlds-and-chunks.md#world-settings)). **Apply** sets them,
or shows the error for a size that does not parse and changes nothing. Like
other changes, they are written with the next save.

**Stats** shows the open document's loaded chunks and the number of blocks
of each type (air is not counted, and the 12 most common types are listed).
For a world, it also shows the chunks in its file and the packs in its
manifest. The counts are taken when the panel opens.

### Editing

Once a world is open, the rail shows the tools and a palette panel appears
on the right. The palette lists the blocks and fixed actors of the
loaded packs, grouped by pack. Blocks and fixed actors appear as 3D icons
rendered from their models and textures. Hover over an icon to see its
display name in a tooltip, or click it to select the entry. The search box
filters by name or pack. Empty blocks, such as air, and dynamic actors are
not listed.

| Tool | Left click or drag |
| ---- | ------------------ |
| **Place** | Places the selected block or fixed actor against the face under the pointer. |
| **Erase** | Replaces the block under the pointer with air, or removes the fixed actor there. |
| **Pick** | Selects the block or fixed actor under the pointer in the palette, then switches to **Place**. Blocks the palette does not list are reported instead. |
| **Flood fill** | Replaces the clicked block, and every block like it joined to it by a face, with the selected block. Inside the selection, the fill stays in it. Otherwise it reaches at most 32 blocks from the click along each axis. It stops at fixed actors and does not create chunks. |
| **Select** | Drag across blocks to select the box around them. Scroll while dragging to raise or lower it, like a shape. |
| **Line** | Drag from one block to another to draw a line between them with the selected block. **[** and **]** make lines thinner and thicker, from 1 to 16 blocks, before or during a drag. While dragging, scroll to raise or lower the far end, or hold **Ctrl** and scroll to raise or lower both ends. Thick lines are round across and at their ends. Once a line is drawn, clicking draws another segment from its end to the block clicked, at the current thickness, for as long as the latest edit is a line; the outline shows the segment first. |
| **Cube**, **Sphere**, **Cylinder**, **Cone** | Drag across an area to fill the shape inside it with the selected block. Cylinders and cones stand upright, with the cone's tip at the top. |

Shape tools have three modes, shown under the shapes in the rail while one
is chosen: **Filled**, **Hollow** (a one block thick surface) and **Walls
only** (one block thick sides, open at the top and bottom).
While dragging, scroll up to raise the shape's top by one block per step.
Scrolling down lowers the top back to the dragged area, then lowers the
bottom, and scrolling up again raises the bottom first. The camera does not
zoom during a drag, and the status bar shows the shape's size. Shapes
cannot be filled with fixed actors.

Hold **Shift** to erase with **Place**, **Line** or a shape tool, or to flood
fill with air. An outline shows
what a click or drag changes: white to place, red to erase, yellow to pick.
**Escape** cancels a drag.

**Undo** or **Ctrl+Z** undoes the latest edit, and **Redo**,
**Ctrl+Shift+Z** or **Ctrl+Y** redoes it. The status bar reports undo and
redo, and the blocks an edit skipped because they were outside the world or
in chunks that could not load. Keyboard shortcuts are ignored while the
search box has focus.

### Copying and pasting

The selection is outlined in blue. **Escape** clears it.

| Button | Key | Does |
| ------ | --- | ---- |
| **Copy** | **Ctrl+C** | Copies the selection, with the fixed actors whose whole footprint is inside it. |
| **Cut** | **Ctrl+X** | Copies the selection, then clears it to air, fixed actors included, as one undoable edit. |
| **Paste** | **Ctrl+V** | Starts lining up the copied blocks. |
| **Save the selection as a schematic** | | Saves the selection as a `.b3schem` file. |
| **Load a schematic to paste** | | Opens a `.b3schem` file, makes it the copied blocks, and starts lining it up. Its packs must be loaded with compatible versions. |

A paste first shows as a temporary second world, outlined in green, in front
of the block under the pointer (or at the selection, or where the blocks
were copied from). The paste panel moves it one block at a time along X, Y
and Z, rotates it a quarter turn left or right around its center, and
mirrors it along X, Y or Z. Clicking a block moves the paste in front of it;
the tools are off meanwhile. **Paste Here** or **Enter** removes the
temporary world and pastes at that spot as one undoable edit. **Cancel** or
**Escape** removes it without pasting.

Where a [schematic marker](schematics.md#markers) keeps the world's block,
the preview cell is empty, so the world shows through. Every other cell
shows the block the paste writes. The preview is worked out again each
time the paste moves, turns or mirrors, and after an undo or redo. Fixed actors do not rotate: a turned actor keeps its
size (see [Schematics](schematics.md#rotating-and-mirroring)).

Drag with the right mouse button to pan, drag with the middle button to
orbit, and scroll to zoom.

On Linux the file chooser uses an XDG desktop portal, or Zenity without
one. Packs that use custom materials
need their material plugins registered in the editor, just as they do in a
game.

### Editing schematics

**Open** also opens `.b3schem` files. A schematic opens as a world the
size of its box, from the origin, outlined in grey. Edits are clipped to the
box. Its packs must be loaded with compatible versions.

The layers button in the top bar switches between the blocks and markers
layers, and the name next to it shows which one is being edited. The blocks layer edits
the schematic's blocks with the usual tools. The markers layer shows each
[schematic marker](schematics.md#markers) as a see-through cube, and the
palette lists the four markers instead of blocks, each with a square in its
color:

| Marker | Color |
| ------ | ----- |
| Any | White |
| Any solid | Orange |
| Any non-solid | Blue |
| Any non-air | Magenta |

In the markers layer, clicking a block marks the block's own cell, and
clicking a marker marks the cell in front of it. Erasing removes a marker.
Shapes fill a box of cells with a marker.

**Copy**, **Cut** and saving the selection as a schematic take the blocks
layer only, without markers.

**Save** or **Ctrl+S** writes the blocks and markers back to the file. Every block must
come from a pack. Schematics are never saved automatically. The amber dot
shows unsaved edits, and opening another file or closing the window asks
whether to save them first, as for a world without auto-save. Undoing back
to the saved blocks clears the dot.

The marker blocks are editor assets, in `editor/assets/markers/`. They are
not part of any pack and never reach a world file.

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
