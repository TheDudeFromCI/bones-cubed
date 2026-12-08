# Stage 4: tool modes (refactor) and paint mode

Branch: `codex/editor-feedback-4-tool-modes`. Run after stage 3 merges. Do
not run other stages that touch `editor/src/tools.rs` or
`editor/assets/toolbar.neko_ui` at the same time.

This is the largest stage. Read `editor/src/tools.rs` end to end, plus
`shape_tools.rs`, `actions.rs`, `chunk_tool.rs`, `clipboard.rs` and the tool
parts of `toolbar.neko_ui`, before writing code. Write a short design note
at the top of the PR description first (enums, what moved where).

## The problem

`Tool` (`tools.rs` ~line 57) is one flat enum mixing two different things:

- **Actions / modes**: what happens to the cells: `Place`, `Erase`,
  `Select`, and (new) `Paint`.
- **Shapes**: which cells: `Cube`, `Sphere`, `Cylinder`, `Cone`, `Line`,
  plus single-cell.

…and some tools that are neither (`Pick`, `Flood`, `Chunk`, `Composite`, the
block-shape tools `Slab`/`Ramp`/`Edge`/`Corner`/`Stairs`). Erase is also
reachable as Shift + another tool.

## Target model

```rust
enum ToolMode { Place, Erase, Paint, Select }   // grouped in the toolbar
enum Brush { Cuboid, Sphere, Cylinder, Cone, Line /* ... */ }
```

- A **mode** always works through a **brush** (shape). There is no
  "single block place" tool any more: a single click with `Cuboid` + `Place`
  places one block (a 1×1×1 cuboid). Dragging the cuboid fills a box.
  `ShapeMode` (fill/hollow/walls) stays a brush setting.
- **Place**: puts the selected palette entry in the brush's cells (today's
  behaviour of Place and the shape tools).
- **Erase**: sets the brush's cells to air (today's Erase and Shift-erase).
  Keep Shift as a temporary switch to Erase if it exists today.
- **Paint** (new): replaces only cells that are *not air* with the selected
  block, keeping each cell's rotation state where the new block's rotation
  mode allows it. Air stays air. Fixed actors are left alone (say so in the
  docs). Use the edit crate's filters (`crates/edit/src/filter.rs`) if they
  fit, rather than a bespoke loop.
- **Select**: the brush's bounding box becomes the selection (today's
  Select). If only `Cuboid` makes sense for selection, restrict Select to
  Cuboid and grey out the other brushes while Select is active.
- The remaining tools stay separate one-shot tools outside the mode group:
  `Pick` (eyedropper), `Flood`, `Chunk`, `Composite`, and the block-shape
  tools. Decide whether the block-shape tools (Slab, Ramp, …) become
  *what is placed* (a palette/shape setting used by Place and Paint) rather
  than tools; if that is a clean fit, do it and explain in the PR; if not,
  leave them as tools.
- Flood fill: keep it as its own tool, but if it is cheap, let it honour the
  mode (flood place vs. flood paint). Optional.

## Toolbar

- Group the four modes together as one segmented control ("Mode"), and the
  brushes as another ("Shape"). Use the existing icons (`place.png`,
  `erase.png`, `box-select.png`, `cube.png`, `sphere.png`, …); add a
  `paint.png` in the same 16-pixel style as the others in
  `editor/assets/icons/`.
- Update tooltips.
- Keyboard shortcuts: keep any that exist; if there are none for modes, add
  `B` place, `E` erase, `P` paint, `M` select (check nothing else uses them)
  and document them in `docs/editor.md`.

## Everything that depends on `Tool`

Grep for `Tool::` across `editor/src`. In particular: `tool_shape`,
`Tool::draws`, `Tool::is_shape`, the erase/editing checks (~lines 774–775),
preview colours (~line 1049), the actor-rotation bracket keys (~line 736;
now: Place mode with a fixed actor selected), the chunk tool, the clipboard,
the layer slice edit check, and stage 3's last-line clearing. Tests in
`tools.rs` (~line 1281 onwards) and `document.rs` parse tool names: update
them, and add tests for:

- click with Cuboid + Place places one block;
- drag with Sphere + Erase clears a sphere;
- Paint over a mix of air and stone changes only the stone, keeps rotation;
- Select with a brush sets the selection;
- switching mode keeps the brush and vice versa.

## Docs

Rewrite the tool sections of `docs/editor.md` around modes and shapes. Do not
touch other guides.
