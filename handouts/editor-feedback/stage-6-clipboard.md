# Stage 6: clipboard ghost and moving selections

Branch: `codex/editor-feedback-6-clipboard`. Run after stage 5 merges (uses
its ghost model module).

Code: `editor/src/clipboard.rs` (`Clipboard`, `Paste`, `spawn_preview`,
`update_preview`), paste controls in `editor/assets/toolbar.neko_ui`
(~lines 1250–1270: rotate left/right, mirror X/Y/Z).

## 6.1 Copy shows a ghost at the cursor

- Only an explicit **Ctrl+C** on a selection puts blocks on the clipboard
  (check whether anything else fills it today, and stop it).
- After Ctrl+C, show a semi-transparent model of the copied blocks following
  the cursor, the same way the placement ghost does (stage 5), anchored like
  the paste preview lines up today ("in front of the hovered block").
- Show a **`Copied`** toast. The editor has a status line
  (`Editor::status`) but no toasts: add a small reusable toast (text, fades
  out after about 1.5 s, stacks if several fire) and use it here. Use it for
  `Picked …` from the eyedropper too only if it is a one-line change.
- With nothing copied, Ctrl+V does nothing (no paste, no preview, maybe a
  status message "Nothing copied"). Loading a schematic for pasting from the
  schematic panel keeps working as before.

Check how this interacts with the existing paste flow: if Ctrl+V currently
switches into a paste mode with controls, the ghost after Ctrl+C may simply
*be* that paste preview. Prefer one code path for "carry blocks at the
cursor" over two.

## 6.2 Move a selection

Let the user move the selected blocks with the same controls as the paste
schematic panel (move/nudge, rotate left/right, mirror X/Y/Z, confirm,
cancel):

- Start: a "Move" action on the selection (toolbar button and a shortcut,
  for example `G` or Ctrl+X-style; check conflicts) lifts the selected
  blocks into a floating preview.
- While moving, the original cells show as they will end up (air), or at
  least the preview makes clear they will be cleared.
- Confirm: **one** undoable edit that sets the source cells to air and
  writes the blocks at the destination, overwriting what is there
  (including air cells of the moved region, like paste does; see the
  "Pasting air clears the box, fixed actors included" comment ~line 383).
  Overlapping source and destination must work (do the clear and the write
  in one edit, in the right order).
- Cancel (Escape, and Ctrl+Z per stage 3): nothing changes.
- Fixed actors in the selection move with it, using
  `Schematic::rotated` / `mirrored` (`crates/schematic/src/schematic.rs`
  ~line 313) for the transforms, as paste does.
- The selection follows the moved blocks after confirm.

Tests: move without overlap, move with overlap, move with rotation, undo
after move restores both regions in one step, cancel changes nothing.

## Docs

Update `docs/editor.md` → *Copying and pasting*.
