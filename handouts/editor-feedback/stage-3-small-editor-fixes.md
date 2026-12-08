# Stage 3: small editor UX fixes

Branch: `codex/editor-feedback-3-ux-fixes`. Run after stage 1 merges.

All in `editor/`. Each item gets a headless test in the style of
`editor/src/document.rs`'s existing input tests where feasible.

## 3.1 Eyedropper copies block state

`Tool::Pick` in `editor/src/tools.rs` (~line 939) reads `(block, state)` via
`block_at`, but only uses `state` for shape properties; the rotation is lost.
Placement then uses `RegionModify::single(pos, block)` in `place_edit`
(~line 322), which places state 0.

- Store the picked state (rotation and shape properties) in `Tools`, and make
  place / shape tools use it, so picking a rotated stair and clicking
  places an identical stair.
- Picking a fixed actor copies its `FixedActorRotation` into
  `tools.actor_rotation`.
- Picking a composite block: copy the composite (all parts and states) if the
  composite tool can place one; otherwise keep today's behaviour and say so
  in the PR.
- Selecting a block from the palette by hand resets the stored state.

## 3.2 Ctrl+Z cancels an active paste

`tools.rs` ~line 719 handles Ctrl+Z as undo unconditionally; the paste is in
`editor/src/clipboard.rs` (`Clipboard::is_pasting`, Escape handled ~line
339). When a paste is active, Ctrl+Z must cancel it exactly like Escape and
must not undo. Ctrl+Shift+Z / Ctrl+Y while pasting: do nothing. Make sure
the undo button (a click, not a key) still behaves the same way.

## 3.3 Line tool: clear the last point

`ToolState::last_line` (`tools.rs` ~line 485) lets a click continue the
previous line. Clear it when:

- Escape is pressed (alongside `state.drag = None`, ~line 731), and
- the selected tool changes to anything else (including via the toolbar,
  the eyedropper switching tools, or the chunk tool). Do this in one place,
  for example by remembering the previous tool in `ToolState` and comparing
  each frame, rather than at every call site.

## 3.4 Disable undo/redo buttons when there is nothing to do

The buttons are in `editor/assets/toolbar.neko_ui` and emit `"undo"` /
`"redo"` (handled in `tools.rs` ~line 703). The `EditQueue` has
`undo_len()` / `redo_len()`. Expose two UI vars (for example `can-undo`,
`can-redo`) set every frame from the active document's queue (false with no
document), and bind the buttons' existing `off` input (see the button
component's `input off = false;` ~line 197 of the toolbar) to them. Check
the disabled style looks disabled and the click is ignored.

## 3.5 Spinner for Layer Slice

The Layer Slice height is a number field. The toolbar already imports
`neko://number-spinner` (line 1). Replace the field with a number spinner
bound to the same value; keep the keyboard shortcuts in
`editor/src/layer_slice.rs` (`controls`) working and keep the spinner in sync
when they change the value. Clamp to the world's height range as the field
does now.

## 3.6 Rotate block icons 180° around Y

`editor/src/block_icons.rs` (~line 75–86) poses fixed-actor icons with a
180° Y turn but blocks with `Transform::IDENTITY`. Give blocks the same 180°
turn so their icons show the face the user sees when placing (south face
toward the camera). Check the framing (`center`, bounds) still uses the
posed bounds, and look at a few icons with directional textures (stairs,
ramps) to confirm. Attach before/after screenshots to the PR if you can run
it headlessly; otherwise describe the manual check.
