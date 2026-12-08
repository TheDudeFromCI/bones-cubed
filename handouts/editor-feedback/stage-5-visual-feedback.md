# Stage 5: visual feedback and gizmos

Branch: `codex/editor-feedback-5-visuals`. Run after stage 4 merges.

## 5.1 Mode volumes and thicker wireframes

The previews are `ShapePreview` gizmos (`crates/edit/src/gizmos.rs`), drawn
with the default gizmo group and colours from `editor/src/tools.rs`
(`SELECT_COLOR`, `ERASE_COLOR`, ~line 49).

- **Select mode** and the active selection: draw a very faint transparent
  **blue** filled box over the selected volume (alpha around 0.08–0.12,
  unlit, no shadows, no depth write so blocks inside stay visible, not
  pickable).
- **Erase mode** brush preview: the same, in faint **red**, over the cells
  that will be erased.
- Make the selection and erase wireframes thicker. Use a dedicated gizmo
  config group for editor previews (`GizmoConfigGroup` with a larger
  `line.width`) instead of changing the default group, so other gizmos keep
  their width. If `ShapePreview` needs a way to choose the group, add it in
  the edit crate and document it in `docs/editing.md`.
- For non-box brushes (sphere, cylinder) the filled volume may be the brush
  shape's cells merged into one mesh, or just the bounding box; pick the
  cheaper one that reads clearly, and explain.

## 5.2 Better sphere wireframe

`draw_sphere` (`crates/edit/src/gizmos.rs` ~line 79) draws a few ellipses,
which is too vague to judge size. Replace it with a wireframe that shows the
size in blocks:

- one horizontal ring per block layer (Y level) the sphere covers, each ring
  sized to that layer's cross-section, plus
- the bounding box corners or the three axis-aligned great circles.

The user said the cylinder is fine, but suggested rings per Y level there
too; apply the per-layer rings to the cylinder only if they make it clearer.
Keep ring segment counts modest so a large sphere does not tank frame rate
(cap the number of rings, for example draw every Nth layer past 32 layers).

## 5.3 Cursor shows a transparent model of what will be placed

In Place mode, show a semi-transparent copy of the selected palette entry
(block or fixed actor) at the target cell, with the rotation/state it will
be placed with (the eyedropper state from stage 3, the actor rotation for
fixed actors, the shape settings for shape blocks).

- Build the mesh the way `editor/src/block_icons.rs` builds icon meshes
  (`block_icon_mesh`, `actor_icon_mesh`), so it matches the world mesh.
- Use an alpha-blended copy of the material, unlit or lit as looks best,
  not pickable, no shadows. Make it a reusable "ghost" component/system in
  its own module (for example `editor/src/ghost.rs`): stage 6 reuses it for
  copied selections.
- For a dragged brush, show the ghost only at the cursor cell (not the whole
  volume), unless filling the volume is cheap.
- Hide it in other modes, while pasting, and when the pointer is over UI.

## 5.4 Remove the broken angle text

Between the two actor rotate buttons the toolbar shows `$actor-angle`
(`editor/assets/toolbar.neko_ui` ~line 732, set in `tools.rs` `Tools::show`
as `format!("{}°", ...)`). The `°` glyph does not render in the UI font, so
it shows as a broken icon. Now the ghost shows the rotation, remove the text
element and the `actor-angle` var entirely.

## 5.5 World axis gizmo

Add an orientation gizmo in a screen corner (bottom-left) showing +X (east,
red), +Y (up, green), +Z (north, blue) from the current camera, with letter
labels. It rotates with the camera and is not pickable. A second camera on
its own render layer drawing three short gizmo lines (like
`block_icons.rs` uses its own layer) is a reasonable approach. Directions
must follow AGENTS.md: +Y up, +Z north, +X east.

## Docs

Update `docs/editor.md` (previews, ghost, axis gizmo) and `docs/editing.md`
if `ShapePreview` or the gizmo functions change.
