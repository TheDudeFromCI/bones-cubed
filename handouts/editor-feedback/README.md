# Editor feedback: plan and Codex handouts

Source: hands-on test of the editor after PR #44. Each `stage-*.md` file is a
self-contained handout for one Codex task, and one pull request into `main`.

Delete this folder in the PR of whichever stage merges last, so it does not
linger the way `EDITOR_GOALS.md` did (stage 1 removes that file).

## Rules for every stage

Paste this block at the top of every Codex task, before the handout:

```text
Read AGENTS.md first and follow it. Work only on the items in this handout.
Read the code before changing it; the file and line hints in the handout are
starting points, not guarantees. If an item turns out to be already fixed,
or impossible as written, say so in the PR description instead of guessing.

Before you open the PR:
- cargo build --workspace
- cargo test --workspace            (all green; do not skip or #[ignore] tests)
- cargo +nightly fmt --all
- cargo doc --workspace --no-deps   (no new warnings)
- Update docs/editor.md (and any other doc AGENTS.md's sync table names)
  for every user-visible change.
- Add or extend tests in the module you touch. The editor has headless
  app tests in editor/src/document.rs (see `clicks_place_blocks_from_the_
  palette_and_undo_removes_them`) that drive keys and clicks; use that
  pattern for input behaviour.
- In the PR description, list each handout item as done / not done, and
  for each "manual check" line, what a tester should do in the running
  editor (cargo run -p bones-cubed-editor).
```

## Order and parallelism

```text
Stage 1  Bugs and cleanup ─────────────┐   (crates + small editor fixes)
Stage 2  Generic blocks ───────────────┤   (block crate; parallel with 1)
Stage 3  Small editor UX fixes ────────┤   (after 1 merges)
                                       ▼
Stage 4  Tool modes refactor  (big; everything below builds on it)
                                       │
            ┌──────────────┬───────────┴──────┬─────────────────┐
            ▼              ▼                  ▼                 ▼
Stage 5  Visual       Stage 6  Clipboard   Stage 7  Rotate &   Stage 8 WASD
feedback & gizmos     ghost & move         Edit block tools    fly camera
(5 before 6: 6 reuses the ghost model)                         (any time)
```

- Stages 1 and 2 can run at the same time: 1 touches `editor/` and
  `crates/world`, `crates/tileset`; 2 touches `crates/block` and `assets/`.
  Stage 1's shaped-texture fix is in `crates/block/src/models/shape.rs`, so
  merge whichever finishes first and rebase the other.
- Stage 3 edits `editor/src/tools.rs` heavily, so run it after stage 1.
- Stage 4 rewrites the tool enum and toolbar; do not run anything else that
  touches `tools.rs` or `toolbar.neko_ui` at the same time.
- Stage 8 (camera) only touches the camera setup and can run in parallel
  with 5–7 if you want to burn more usage at once.

## Item → stage map

| Feedback item | Stage |
| ------------- | ----- |
| `EDITOR_GOALS.md` is obsolete | 1 |
| `World entity … does not have a BWorld component` spam | 1 |
| Rainbow asset pack fails to load (pack shaders must register automatically) | 1 |
| Lighting doesn't work in editor | 1 |
| Shaped block textures broken at some rotations/states | 1 |
| Change default world extension to `.b3world` | 1 |
| Generic blocks (one texture → every shape) | 2 |
| Eyedropper does not copy block state | 3 |
| Ctrl+Z cancels an active paste | 3 |
| Escape / switching tool clears line tool's last point | 3 |
| Undo/redo buttons disabled when nothing to undo/redo | 3 |
| Spinner for Layer Slice | 3 |
| Rotate block models 180° for UI icons | 3 |
| Group place/erase/paint/select as tool modes; shapes required | 4 |
| Paint mode | 4 |
| Selection: faint blue cube, thicker wireframe | 5 |
| Eraser: faint red cube, thicker wireframe | 5 |
| Cursor shows transparent model of the block to place | 5 |
| Better sphere wireframe | 5 |
| World axis gizmo | 5 |
| Broken `°` icon between actor rotate buttons → remove text | 5 |
| Copy shows ghost at cursor, `Copied` toast, no paste without copy | 6 |
| Move selections with paste controls | 6 |
| Rotate block tool | 7 |
| Rotate works on fixed actors | 7 |
| Edit block tool | 7 |
| WASD first-person flight | 8 |

## Open questions for the maintainer

Answer these before handing out the stage that needs them; the handouts state
the assumption they use otherwise.

1. **Edit block tool (stage 7).** Assumed: click a placed block to open a
   panel that shows its block type and state (rotation, shape properties
   such as slab height) and lets you change them in place. Confirm, or
   describe what it should do.
2. **Generic block file format (stage 2).** Assumed: a new `Generic` model
   variant in a `.block` file. Alternatively a separate file extension. See
   the handout.
3. **Toasts (stage 6).** The editor has a status line but no toast widget.
   Assumed: add a small, reusable toast that fades out after ~1.5 s.
4. **Rotate on fixed actors (stage 7).** Assumed this is about the new
   Rotate block tool (and the paste rotate already handles actors through
   `Schematic::rotated`). If you meant something else, say which control.
