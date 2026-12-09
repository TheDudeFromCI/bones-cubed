# World editor

The world editor (`editor/`, the `bones-cubed-editor` package) is a desktop
app for making and editing worlds and `.b3schem` schematics. `.b3world` files
use the same SQLite format games load at runtime (see
[Saving and loading SQLite worlds](worlds-and-chunks.md#saving-and-loading-sqlite-worlds)).
It places blocks and fixed actors only.

## Running the editor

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

New worlds default to `untitled.b3world`. If you omit an extension, the
editor adds `.b3world`. **Open** also accepts existing `.sqlite`, `.sqlite3`,
`.db`, and `.world` files. It loads the world and every chunk it has. The
camera then frames the chunks that hold more than air. Opening another file
closes the current world first. If the editor has packs the
world's manifest does not list, it asks before opening, because saving
content from them adds them to the manifest. Packs or content the world
needs but the editor lacks are an error.

The world view uses directional lighting and shadow maps for terrain. Shadows
block half of the directional light. Palette icons have their own lighting.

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
[World settings](worlds-and-chunks.md#world-settings)). The size's dropdown
picks its form, which opens in the form the world has:

| Form | Fields | Setting written |
| ---- | ------ | --------------- |
| No limit | None | `null` |
| Radius | One number, 0 or more | `3` |
| Cuboid | X, Y and Z half-extents, 0 or more | `(1,2,1)` |
| Region | Two corner chunks, X, Y and Z each, any whole numbers | `(-2,0,-2,2,1,2)` |

**Apply** sets them, or shows an error and changes nothing if a region
corner is not a whole number. Like other changes, they are written with the
next save.

**Stats** shows the open document's loaded chunks and the number of blocks
of each type (air is not counted, and the 12 most common types are listed).
For a world, it also shows the chunks in its file and the packs in its
manifest. The counts are taken when the panel opens.

## Editing

Once a world is open, the rail shows the tools and a palette panel appears
on the right. The palette lists the blocks and fixed actors of the
loaded packs, grouped by pack. Blocks and fixed actors appear as 3D icons
rendered from their models and textures, with their south side facing the
icon camera. Hover over an icon to see its
display name in a tooltip, or click it to select the entry. The search box
filters by name or pack. Empty blocks, such as air, and dynamic actors are
not listed.

The sample house pack lists Brick and five [shape variants](assets.md#generic-blocks).
Each variant has its own icon and can be selected and placed like other blocks.

| Tool | Left click or drag |
| ---- | ------------------ |
| **Place** | Places the selected block or fixed actor against the face under the pointer. |
| **Erase** | Replaces the block under the pointer with air, or removes the fixed actor there. |
| **Pick** | Copies the block under the pointer, including its orientation and shape settings. It also copies fixed actor orientation and every part of a composite. Picking switches to **Place** or the matching block shape tool. Selecting a palette entry by hand clears the copied state. |
| **Flood fill** | Replaces the clicked block, and every block like it joined to it by a face, with the selected block. Inside the selection, the fill stays in it. Otherwise it reaches at most 32 blocks from the click along each axis. It stops at fixed actors and does not create chunks. |
| **Chunk** | Outlines the world’s chunks. Click a chunk face to add a neighbouring 16×16×16 chunk. Hold Shift to preview the hovered chunk in red and click to remove it. The preview is yellow when world settings block placement. Available for SQLite worlds. |
| **Select** | Drag across blocks to select the box around them. Scroll while dragging to raise or lower it, like a shape. |
| **Line** | Drag from one block to another to draw a line between them with the selected block. **[** and **]** make lines thinner and thicker, from 1 to 16 blocks, before or during a drag. While dragging, scroll to raise or lower the far end, or hold **Ctrl** and scroll to raise or lower both ends. Thick lines are round across and at their ends. Once a line is drawn, clicking draws another segment from its end to the block clicked, at the current thickness, for as long as the latest edit is a line; the outline shows the segment first. |
| **Cube**, **Sphere**, **Cylinder**, **Cone** | Drag across an area to fill the shape inside it with the selected block. Cylinders and cones stand upright, with the cone's tip at the top. |
| **Slab**, **Ramp**, **Edge**, **Corner**, **Stairs** | Block shape tools. Places the selected block against the face under the pointer, with the sizes in the tool's panel. The block must be of the tool's shape (its `model` in the [block file](assets.md#shapes)). Ctrl+click a block of that shape to give it the panel's sizes instead. |
| **Composite** | Adds the selected block, with the current shape sizes, to the block under the pointer. The two become one composite block, and later clicks add more parts. Each new part is drawn over the parts before it where their faces meet in the same plane, so add a glass pane before the frame that crosses it. Erasing a composite block removes all its parts. |

Shape tools have three modes, shown under the shapes in the rail while one
is chosen: **Filled**, **Hollow** (a one block thick surface) and **Walls
only** (one block thick sides, open at the top and bottom).
While dragging, scroll up to raise the shape's top by one block per step.
Scrolling down lowers the top back to the dragged area, then lowers the
bottom, and scrolling up again raises the bottom first. The camera does not
zoom during a drag, and the status bar shows the shape's size. Shapes
cannot be filled with fixed actors.

With **Place** and a fixed actor selected, use the turn buttons in the tool
rail or press **[** to turn left and **]** to turn right. Each turn is 90°
and the outline shows the footprint the actor will occupy.

Each block shape tool shows a panel under the rail while chosen:

| Tool | Settings |
| ---- | -------- |
| **Slab** | Height in eighths of a block (1–8), and **Centered**, which centres the slab instead of resting it on the face. |
| **Ramp** | Start height (0–7) and end height (1–8) in eighths, at the south and north faces. **Profile** picks whether **Size** (1–8 eighths) sets the ramp's thickness under the slope or its width. |
| **Edge** | Thickness in sixteenths (1–16), **Face**, which moves it to the middle of a face, and **Center**, which moves it to the middle of the block. |
| **Corner** | Thickness in sixteenths (1–16), and **Edge**, **Face** and **Center**, which move it to the middle of an edge, a face or the block. |
| **Stairs** | Step count (2, 3, 4 or 6), and **Inner** or **Outer** for corner stairs. |

The block shape tools orient palette selections away from the clicked face
when the block's rotation mode allows it. Picked blocks keep their copied
orientation. **R** turns the block under the pointer a quarter turn around Y,
**Shift+R** around X and
**Ctrl+R** around Z. Blocks that cannot turn that way are left alone, and a
composite block turns all its parts.

Hold **Shift** to erase with **Place**, **Line** or a shape tool, or to flood
fill with air. An outline shows
what a click or drag changes: white to place, red to erase, yellow to pick.
**Escape** cancels a drag. Press **Escape** or switch tools to stop extending
the last line.

**Undo** or **Ctrl+Z** undoes the latest edit, and **Redo**,
**Ctrl+Shift+Z** or **Ctrl+Y** redoes it. Each toolbar button is enabled when
its action is available in the current document layer. The status bar reports
undo and redo, and the blocks an edit skipped because they were outside the world or
in chunks that could not load. Keyboard shortcuts are ignored while the
search box has focus.

**Layer Slice** hides blocks above **Max Y**. Use the spinner or press **Up**
and **Down** while the slice is active to move it one block at a time. The
height is limited to the document bounds when those are set.

## Copying and pasting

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
temporary world and pastes at that spot as one undoable edit. **Cancel**,
**Escape**, or **Ctrl+Z** removes the preview. Redo shortcuts are inactive
during a paste preview. The toolbar history buttons act on the document.

Where a [schematic marker](schematics.md#markers) keeps the world's block,
the preview cell is empty, so the world shows through. Every other cell
shows the block the paste writes. The preview is worked out again each
time the paste moves, turns or mirrors, and after an undo or redo. Turning a
paste also turns its block models and fixed actors, including their
footprints. Mirroring a paste mirrors its block models too, textures
included; fixed actors only move with their footprints. See [Schematics](schematics.md#rotating-and-mirroring).

Drag with the right mouse button to pan, drag with the middle button to
orbit, and scroll to zoom.

On Linux the file chooser uses an XDG desktop portal, or Zenity without
one.

Packs can supply [tileset shaders](custom-materials.md#pack-shaders) that
the editor loads automatically. The sample rainbow pack adds an animated
Rainbow block to the palette. Materials implemented in Rust require the
editor build to register their material plugins.

## Editing schematics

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
