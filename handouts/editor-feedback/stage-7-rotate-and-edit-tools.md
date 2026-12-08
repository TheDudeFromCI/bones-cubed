# Stage 7: Rotate block and Edit block tools

Branch: `codex/editor-feedback-7-rotate-edit`. Run after stage 4 merges
(after 5 if you want the ghost for previews).

Both are one-shot tools outside the mode group (like the eyedropper).

## 7.1 Rotate block tool

Click a placed block to turn it in place.

- Use `BChunkWriter`/the writer's `rotate(pos, axis)`
  (`crates/edit/src/writer.rs` ~line 169), which already respects each
  block's rotation mode and turns every part of a composite. Wrap it in an
  undoable edit through the `EditQueue`, like other tools.
- Axis: left click turns around Y; pick sensible controls for the other
  axes (for example Shift = around the clicked face's normal, or
  `X`/`Y`/`Z` keys select the axis shown in the toolbar). Right click or
  Alt turns the other way. Document what you pick.
- If the block cannot turn (rotation mode `none`, or the axis is not
  allowed), show a status message and change nothing.

## 7.2 Rotate works on fixed actors

Fixed actors (`crates/world/src/fixed_actor.rs`, `FixedActorRotation`) only
turn around Y, in quarter turns, and occupy a footprint `size`.

When the Rotate tool clicks a fixed actor:

- If the footprint is the same size along X and Z (for example 1×2×1, or
  2×3×2), a quarter turn keeps the footprint: change the actor's rotation
  directly (the transform turns; the occupied cells do not change).
- Otherwise a quarter turn would change the footprint. A half turn keeps it,
  so: if the user asked for a quarter turn, try to re-plan the actor at the
  new footprint (same anchor or same centre, whichever is defined; see
  `FixedActor::plan`) and only do it if the new cells are free; otherwise
  fall back to a status message "Not enough room to rotate". A half turn
  always works in place.
- One undoable edit either way. Check `PlaceFixedActor::with_rotation` and
  the existing removal edits for what to reuse.

Tests: rotate a 1×1×1 and a 1×2×1 actor a quarter turn in place; rotate a
2×1×1 actor a half turn; a blocked quarter turn of a 2×1×1 actor changes
nothing.

## 7.3 Edit block tool

Assumed behaviour (maintainer to confirm; if the README's open question 1 has
an answer, follow that instead):

Click a placed block to open a small panel showing:

- the block's name and pack;
- its rotation state as something readable (facing / up, from
  `Block::basis`), with buttons to change it;
- for shape blocks, the shape properties (`ShapeProperties`: slab height,
  ramp steps, etc.), editable with the same controls the shape tools use
  (`editor/src/shape_tools.rs`);
- for composite cells, the list of parts, each with the above, and a
  "remove part" button;
- for fixed actors, the actor and its rotation.

Every change is applied immediately as an undoable edit. The panel closes on
Escape, on clicking empty space, or on switching tools. Follow the existing
panel style in `editor/src/world_panels.rs` and the toolbar.

Keep it small: no custom-property editing (block `properties` are per type,
not per instance).

## Docs

Add both tools to `docs/editor.md` with their controls.
