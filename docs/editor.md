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
holds undo and redo, Move and Paste, saving or loading a schematic,
Layer Slice, stats and, for a world, its settings. The rail on
the left holds the tools. The status bar along the bottom shows the latest
message on the left and the mouse and key controls for the current tool on
the right.

The keyboard button at the right of the top bar, or **F1**, opens
**Shortcuts**, a list of every key and mouse control. **Close**, **F1** or
**Escape** closes it.

New worlds default to `untitled.b3world`. If you omit an extension, the
editor adds `.b3world`. **Open** also accepts existing `.sqlite`, `.sqlite3`,
`.db`, and `.world` files. It loads the world and every chunk it has. The
camera then frames the chunks that hold more than air. Opening another file
closes the current world first. If the editor has packs the
world's manifest does not list, it asks before opening, because saving
content from them adds them to the manifest. Packs or content the world
needs but the editor lacks are an error.

The world view uses one shadow-casting directional light and ambient light.
A shadow blocks about half of the light on a top face. Faces that point away
from the light get only the ambient light, so they are as dark as shadowed
faces. Screen space ambient occlusion (SSAO) darkens the ambient light in
creases and where blocks meet. The editor replaces Bevy's SSAO shader with a
stronger copy (`editor/src/ssao.wesl`) and uses a wider SSAO radius. The copy
also brightens convex edges and corners by pushing the occlusion value above
1. The SSAO result is one screen-space texture, so the stronger occlusion
applies to every material that reads it, pack materials included. Materials
that cap SSAO at 1, such as Bevy's `StandardMaterial`, get the occlusion but
not the edge brightening. Actors use the default tileset material, so they get
both, like blocks. The world camera uses
temporal anti-aliasing (TAA) with MSAA off, as SSAO requires. Palette icons
have their own lighting.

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
display name in a tooltip, or click it to select the entry. Rest the pointer
on an icon for 1.5 seconds to enter hover mode: the tooltip also shows the
icon enlarged, and other icons show enlarged as soon as you hover over them.
Hover mode ends once the pointer has been off the icons for 1 second. The
search box filters by name or pack. Empty blocks, such as air, and dynamic actors are
not listed.

The sample house pack lists Brick and five [shape variants](assets.md#generic-blocks).
Each variant has its own icon and can be selected and placed like other blocks.

### Bookmarks

**Ctrl+D**, or the bookmark button beside the palette's title, bookmarks the
selected entry with the state the tools place it with: a picked block's
orientation and shape, a fixed actor's turn, or a picked composite.
Bookmarks are listed first in the palette, under **Bookmarks**, with icons
that show their state. Click one to select its entry and state again. A
picked state switches to **Place**, as **Pick** does. While the selection
matches a bookmark, the button is highlighted, and **Ctrl+D** removes the
bookmark. Bookmarks are not shown in a schematic's markers layer.

Bookmarks are kept in `bones-cubed-editor/bookmarks.txt`, beside the recent
files list. Bookmarks of packs that are not loaded stay in the file.

### Modes and brushes

The rail has three groups: **Mode**, **Shape** and **Tool**. Choose an
action under **Mode** and a brush under **Shape**. Changing one keeps the
other. For example, drag a **Sphere** in **Place** to fill it, then switch
to **Erase** to clear a sphere with the same brush.

| Mode | Key | What it does |
| ---- | --- | ------------ |
| **Place** | **B** | Fills the brush with the selected palette entry, starting against the face under the pointer. |
| **Erase** | **E** | Clears the brush. A single click with a region brush can also remove a fixed actor. |
| **Paint** | **P** | Replaces occupied cells with the selected block, preserving each cell's orientation when the replacement supports it. Air and fixed actors stay as they are. |
| **Select** | **M** | Selects the box between the dragged endpoints. Select uses Cuboid and disables the other brushes. Your previous brush returns when you switch modes. |
| **Composite** | | Adds the selected block to the hovered cell. With a picked composite, adds all its parts after the cell's own. Parts that share a face plane draw in placement order, so add a glass pane before the frame that crosses it. Erasing a composite removes all its parts. |

**Cuboid** edits one cell with a click or a box with a drag. **Sphere**,
**Cylinder**, and **Cone** fit inside the dragged box. Cylinders and cones
stand upright, with the cone's tip at the top. Below a line under the
brushes, the fill options for these brushes are **Filled**, **Hollow** (a
one-block-thick surface), and **Walls only** (one-block-thick sides, open at
the top and bottom).

While dragging a region, scroll up to raise its top by one block per step.
Scrolling down lowers the top back to the dragged area, then lowers the
bottom. The camera zoom pauses during a drag, and the status bar shows the
region's size as it changes.

With **Line**, drag between two endpoints to draw. **[** and **]** change
the thickness from 1 to 16 blocks. Scroll to raise or lower the far end, or
hold **Ctrl** and scroll to move both ends. Thick lines are round across
and at their ends. Clicking continues the latest line from its endpoint
while it remains the latest edit. The outline previews the next segment.

To place a fixed actor, choose **Place** and click with a region brush.
Use the turn buttons or press **[** and **]** to turn the actor left or
right by 90°. The outline shows the footprint the actor will occupy.

### Viewport previews

Select shows a faint blue box with a thicker outline, and keeps it visible
around the active selection. Erase shows a faint red box with a thicker
outline. For curved erase brushes, the box shows the bounds and the
wireframe shows the brush's shape. Spheres have a horizontal ring at each
block layer, sampled at regular intervals for tall spheres.

Place and Composite show a translucent model at the cursor: Place in front
of the hovered face, and Composite inside the hovered cell, where the block
is added. It follows the orientation and state that the edit will use,
including eyedropper copies and fixed actor rotation.
During a brush drag, it follows the cursor cell. The ghost disappears
during a paste or when the pointer is over the toolbar or palette.

The bottom-left axis gizmo turns as you orbit the camera. Red **X** points
east, green **Y** points up, and blue **Z** points north.

### Tools

| Tool | Left click |
| ---- | ---------- |
| **Pick** | Copies the hovered block, including its orientation and shape. It also copies fixed actor orientation and every part of a composite. Picking switches to **Place**. Selecting a palette entry by hand clears the copied state. |
| **Edit block** | Click a placed block or fixed actor to inspect its state and edit it in place. |
| **Flood fill** | Replaces the clicked block and matching blocks connected by a face. A selection bounds the fill. Outside a selection, it reaches at most 32 blocks from the click along each axis. It stops at fixed actors and leaves unloaded chunks alone. |
| **Chunk** | Outlines the world’s chunks. Click a chunk face to add a neighbouring 16×16×16 chunk. Hold Shift to preview the hovered chunk in red and click to remove it. The preview is yellow when world settings block placement. Available for SQLite worlds. |

A **middle click** picks the hovered block like **Pick** without changing
the tool or mode. A middle drag still orbits the camera.

To place a shaped block, select its [shape variant](assets.md#shapes) in the
palette, place it, then reshape and turn it with **Edit block**.

**Edit block** shows the block's name, pack, facing and local up direction.
Shape blocks offer size and profile controls for their shape. Fixed actors
show their facing direction. Edits apply immediately as separate undo
entries. Press **Escape**, click empty space, or switch tools to close the
panel.

A composite lists `<ALL>` and then its parts in drawing order. Later parts
draw over earlier ones. `<ALL>` is selected when you inspect a composite:
the handles then turn and mirror the whole stack, and no shape controls are
shown. Select a part to edit only that part: the panel shows its facing and
shape controls, an orange outline marks its edges in the viewport, and the
handles turn and mirror only it. Beside each part, **Up** and **Down** move
it one place earlier or later in the drawing order, and **Remove** removes
it. The last remaining part becomes an ordinary block.

While a block is inspected, rings around it turn it a quarter turn around X
(red), Y (green) or Z (blue), and plates outside the rings mirror it along
that axis. The arrowheads on each ring show which way a click turns. Hold
**Alt** to turn the other way; the arrowheads flip while it is held. Only the
turns and mirrors its rotation mode allows are shown. With `<ALL>`
selected, a composite shows those of any of its parts, and each part turns
according to its own rotation mode. A fixed actor shows the Y ring only. Its
anchor stays at the same minimum corner, and a quarter turn that expands its
footprint needs free cells. Each turn or mirror is one undoable edit.

Composite orients a palette selection away from the clicked face when the
block's rotation mode allows it. Picked blocks keep their copied
orientation. A picked composite, from **Pick**, a middle click or a
bookmark, is added as a stack: its parts go after the cell's parts in one
undoable edit, and a part already in the cell with the same state is not
added again. With the placement tools, **R** turns the block under the pointer
a quarter turn around Y,
**Shift+R** around X and
**Ctrl+R** around Z. Blocks that cannot turn that way are left alone, and a
composite block turns all its parts.

Hold **Shift** when starting a Place or Paint gesture to use Erase with
the same brush. Shift also erases with Composite, and fills with air with
Flood fill. The outline shows what a click
or drag changes. White marks placement and painting, red marks erasure,
yellow marks picking, and blue marks selection. **Escape** cancels a drag.
Changing tools, modes, or brushes also ends line continuation.

**Undo** or **Ctrl+Z** undoes the latest edit, and **Redo**,
**Ctrl+Shift+Z** or **Ctrl+Y** redoes it. Each toolbar button is enabled when
its action is available in the current document layer. The status bar reports
undo and redo, and the blocks an edit skipped because they were outside the world or
in chunks that could not load. Keyboard shortcuts are ignored while the
search box has focus.

**Layer Slice** hides blocks above **Max Y**. Use the spinner or press **Up**
and **Down** while the slice is active to move it one block at a time. The
height is limited to the document bounds when those are set.

## Camera controls

Drag with the right mouse button to pan, drag with the middle button to
orbit, and scroll to zoom. **W/S** fly forward and backward along the
direction you are looking, including pitch. **A/D** strafe left and right.
**Space** rises and **Q** descends along the world's vertical axis.

Flight speed scales with the orbit distance. Hold **Alt** to fly three times
faster. Flight moves the orbit focus with the camera, so the next mouse
orbit starts from your new position. Keyboard flight pauses during brush
drags, while a text field has focus or a modal dialog is open, and when
there is no open document.

## Copying and pasting

The selection is outlined in blue. **Escape** clears it.

| Action | Key | Does |
| ------ | --- | ---- |
| **Copy selection** | **Ctrl+C** | Copies the selected blocks and any fixed actors whose whole footprint is inside the box. A translucent preview follows the pointer and a **Copied** toast appears. |
| **Paste** | **Ctrl+V** | Positions the copied blocks in front of the block under the pointer. With no copy, the editor reports **Nothing copied**. |
| **Move** | **G** | Lifts a selection into the same preview controls. The orange source outline marks the cells the move will clear. |
| **Save the selection as a schematic** | | Saves the selection as a `.b3schem` file. |
| **Load a schematic to paste** | | Opens a `.b3schem` file and starts positioning it. Its packs must be loaded with compatible versions. The clipboard keeps its previous copy. |

Click in the world or press **Ctrl+V** to position a carried copy. The panel
can nudge the preview along X, Y and Z, turn it a quarter turn around its
center, or mirror it along X, Y or Z. Click another block to position it in
front of that block.

### Transform handles

While a paste or move is positioned, and around the selection in Select
mode, handles surround the box, one block clear of it: an arrow out of each
face, a ring around each axis, and a mirror plate past each of the +X, +Y
and +Z arrows. The handles of an inspected block keep the same gap. They are
red for X, green for Y and blue for Z, draw over the blocks, and turn yellow
under the pointer. Each ring is drawn as three arcs whose arrowheads show
which way a click turns.

| Handle | Does |
| ------ | ---- |
| Arrow | Drag to move the box along its axis, a block at a time. |
| Ring | Click to turn the box a quarter turn around the ring's axis, the way its arrowheads point. Hold **Alt** to turn it the other way. A box with fixed actors only turns around Y. |
| Plate | Click to mirror the box along that axis. |

The selection's handles change the world at once: a ring or plate click
moves the selected blocks as one undoable edit, and an arrow drag moves them
as one edit when you let go, with a preview while dragging. The selection
follows the blocks. Nothing is copied. On a paste or a move started with
**G**, the handles only position the preview. While the pointer is on a
handle, the tools and clicks that position the paste ignore it.

**Paste Here**, **Move Here**, or **Enter** confirms the position as one
undoable edit. A move clears the source and overwrites the destination,
including the selection's air cells. Overlapping moves use the original
selection as the source, and the selection follows a confirmed move.
Select all of a fixed actor's footprint to move it.

**Cancel**, **Escape**, or **Ctrl+Z** dismisses the preview. The world stays
as it was before positioning. Redo shortcuts are inactive during placement,
and the toolbar history buttons act on the document.

Where a [schematic marker](schematics.md#markers) keeps the world's block,
the preview cell is empty, so the world shows through. Every other cell
shows the block the paste writes. The preview is worked out again each
time the paste moves, turns or mirrors, and after an undo or redo. Turning a
paste also turns its block models and fixed actors, including their
footprints. Fixed actors only turn around Y. Mirroring a paste mirrors its block models too, textures
included; fixed actors only move with their footprints. See [Schematics](schematics.md#rotating-and-mirroring).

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
