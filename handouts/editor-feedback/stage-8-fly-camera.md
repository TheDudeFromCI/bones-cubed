# Stage 8: WASD fly camera

Branch: `codex/editor-feedback-8-fly-camera`. Independent of stages 5–7;
can run in parallel with them.

## Goal

WASD moves the camera with first-person flight controls, **in addition to**
the existing pan-orbit controls (`bevy_panorbit_camera`, set up in
`editor/src/main.rs` `setup` / `orbit_camera`, and per document in
`editor/src/document.rs`).

## Behaviour

- W/S: forward/back along the camera's look direction (including pitch).
- A/D: strafe left/right.
- Space / Shift (or E / Q): up/down along world +Y. Check the chosen keys do
  not clash with existing shortcuts: Shift is used for erase today and stage
  4 may add letter shortcuts (`B`, `E`, `P`, `M`); pick keys that do not
  conflict and document them.
- Speed: a fixed speed scaled by the orbit radius, with a modifier (for
  example Alt) for fast. Do not use Ctrl: Ctrl+S, Ctrl+Z etc. are taken.
- Movement is frame-rate independent.
- Moving with WASD **translates the orbit focus with the camera**, so when
  the user lets go and orbits with the mouse, it orbits around a point in
  front of where they now are instead of snapping back. Update
  `PanOrbitCamera`'s `focus` (and `target_focus`) together with the
  transform; do not fight the plugin by writing only the `Transform`.
- Look direction stays mouse-controlled through the existing orbit drag; this
  stage does not add mouse-look.
- Disabled while a text input has focus (follow the `focus.entity.is_none()`
  check in `tools.rs`), while a modal dialog is open, and when no document is
  open.

## Tests

A headless test that holds W for some frames and asserts the camera and its
orbit focus both moved forward by the same amount, and one that WASD is
ignored while a text field has focus.

## Docs

Add the controls to `docs/editor.md` (camera / shortcuts section).
