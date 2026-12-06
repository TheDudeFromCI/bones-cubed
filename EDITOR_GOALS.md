# Editor goals (temporary)

Working list for the `editor` branch. Update it in every PR that touches the
branch. When every section is empty, delete this file and merge `editor` into
`main`.

Status marks: `[ ]` open, `[~]` in progress, `[x]` done (remove done items
once their PR merges into `editor`).

## Decisions already made

Recorded so they are not re-litigated. Move an item to *Needs discussion* only
if new information changes it.

- One world open at a time.
- Everything targets Bevy 0.20. All dependencies (NekoMaid included) move
  together when Bevy updates.
- The editor only uses public world APIs. Anything it needs that the library
  lacks becomes a public library API first.
- Packs load from `./packs` in the current working directory, configurable on
  the command line, registered as the `packs://` asset source. They are not
  stored next to the world.
- Worlds open in Safe mode only.
- Edit tools live in a library crate, re-exported from the root crate and
  feature gated: no tools, basic tools, extended tools.
- Editor gizmos live in the root library, feature gated.
- One `Edit` is one undo entry, whatever its shape (single block, cuboid fill,
  procedural). Mouse drags are handled by the tool, not by the history.
- Chunks are loaded before they are created, whenever the world file has them.
  Edits that need chunks that are still loading or generating wait in a queue.
- Chunks load within a configurable radius of the camera and unload after
  staying outside it for a while. Small finite worlds stay fully loaded.
- New worlds pick a generator: Finite (flat plane, size in chunks, chosen
  block) or Infinite (shown, disabled for now).
- `Ctrl+S` saves. Auto-save is a preference.

## Known bugs

- [ ] **Despawning a chunk or world deletes saved actors.**
      `track_changes` (`src/sqlite/runtime.rs`) treats any actor that was live
      last frame and is gone now as deleted, so unload, despawn and delete look
      the same. Unloading a world must always be safe. The editor currently
      works around it by dropping the old `SqliteWorld` before despawning the
      old world (`editor/src/document.rs`, `poll_world`). Remove the
      workaround once fixed.
- [ ] **The editor's air block cannot be saved.** `editor://air.block` is not
      listed in any pack, so it has no content ID. Saving a chunk that
      contains it should fail with `WorldFileError::UnlistedAsset`. Needs a
      test to confirm, then a fix (see *Needs discussion*: built-in air).
- [ ] **New worlds render as a blank screen.** An empty world has no chunks,
      so there is nothing to look at and the camera cannot be checked. Fixed
      by world generators below.
- [ ] **The editor loads every chunk on open** (`MAX_IN_FLIGHT` loop in
      `editor/src/document.rs`). Large worlds will not fit in memory. Replace
      with radius-based loading.
- [ ] **Pack discovery reads `assets/`**, from `BEVY_ASSET_ROOT` or the repo,
      not `./packs`. Replace as described under *Editor*.

## Library: missing or to change

### SQLite worlds

- [ ] Keep a chunk index in memory. Read every chunk position once when the
      world opens (worker `Opened` reply), keep it as a set in `SqliteWorld`
      (about 12 bytes per chunk), and update it after saves and chunk
      creation. Public API: `contains_chunk(pos)` and `chunk_positions()`.
- [ ] Remove `list_world_chunks` once the index replaces it, and update
      `docs/worlds-and-chunks.md`.
- [ ] Make actor deletion explicit, for example `SqliteWorld::delete_actor`
      or a `DeleteActor` marker. Despawning a chunk, an actor or the world is
      then always an unload.
- [ ] Remove `warn_on_chunk_despawn` and the matching *Known limitations*
      entry in `docs/architecture.md` once despawning is safe.
- [ ] `SqliteWorld::close()`: wait for in-flight saves, unload every chunk,
      then report a `WorldFileEvent::Closed`. Closing should not depend on
      dropping the resource at the right moment.
- [ ] Public chunk creation: `SqliteWorld::request_chunk(pos)` loads the
      chunk if the index has it, otherwise creates it through the world's
      generator and marks it `Unsaved`. Both report the same event.
- [ ] `WorldGenerator` trait. First implementation: `FlatGenerator` (size in
      chunks, floor block, floor height), returning air outside its bounds.
      Infinite generation comes later.
- [ ] Store world settings (generator and its parameters, maybe bounds) in
      the world file. Likely a `world_settings` table, format version 3, with
      a migration from version 2. See *Needs discussion*.
- [ ] Opening a world whose manifest lacks some loaded packs: report it so
      the editor can warn and ask before the manifest is updated.

### Edit crate (`bones-cubed-edit`, re-exported as `bones_cubed::edit`)

- [ ] New crate in `crates/edit`, added to the workspace and re-exported from
      `src/lib.rs`.
- [ ] Features: `edit` (core, headless), `edit-tools` (tool framework, needs
      `render`), `edit-tools-basic`, `edit-tools-extended`. Names to confirm.
- [ ] `Edit` trait: `region()` returns every block the edit may touch;
      `apply()` runs only once every chunk in the region is loaded.
- [ ] `EditWriter`: wraps `BChunkWriter` and records replaced blocks. Large
      edits store a palette and cells per chunk, like the SQLite encoding.
- [ ] `EditQueue`: requests the chunks in an edit's region, applies edits in
      the order they were queued, and never lets a later edit run before an
      earlier one that is still waiting.
- [ ] History: undo and redo as edits. Undoing a change in an unloaded chunk
      reloads it first. Configurable history limit (to discuss).
- [ ] `Tool` trait and active-tool resource. Tools own their input handling,
      including mouse drags, and produce `Edit`s.
- [ ] Tool preview gizmos (selection box, brush outline), behind the tool
      features.
- [ ] Basic tools: place, erase, eyedropper, box fill.
- [ ] Extended tools: replace (A to B in a selection), hollow and walls,
      sphere, cube and cylinder brushes with a radius, line, clipboard (copy,
      cut, paste, rotate and mirror before pasting).
- [ ] Batch large edits by chunk so each chunk is marked dirty once. Measure
      a 64³ fill.

### Docs to update with the library work

- [ ] `docs/architecture.md`: new crate in the crate graph and tables, new
      plugins and system sets, removed limitation.
- [ ] `docs/worlds-and-chunks.md`: chunk index, `request_chunk`, generators,
      `close()`, explicit actor deletion.
- [ ] `docs/getting-started.md`: new Cargo features.
- [ ] A guide for the edit crate, linked from the README docs table, if it
      does not fit an existing guide.
- [ ] README roadmap: update the *World editor* item.

## Editor: missing or to change

- [ ] Register the `packs://` asset source from `./packs`, with a
      `--packs <dir>` command line option. Discover `.pack` files there.
      Check that content references resolve within `packs://` (they should:
      `ContentId::resolve` keeps the loading file's source).
- [ ] Safe-mode open with a warning when the editor has packs the world's
      manifest lacks: opening will add them to the manifest. Confirm button
      to proceed. Missing packs or content is an error.
- [ ] New world dialog: generator choice (Finite with size and block,
      Infinite disabled).
- [ ] Radius-based chunk loading around the camera, with delayed unloading.
      Keep the whole world loaded below a configurable size.
- [ ] Test and fix the camera once worlds have content.
- [ ] Tool bar and block palette panel from `Pack::resolve_placement`,
      grouped by pack, with search.
- [ ] `Ctrl+Z` / `Ctrl+Shift+Z` for undo and redo.
- [ ] `Ctrl+S` saves (`save_world()` and `save_actors()`).
- [ ] Modified marker driven by `Unsaved`, and a confirmation on close or
      world switch with unsaved changes.
- [ ] Preferences: auto-save on or off and its delay, load radius, unload
      delay. Storage location to discuss.
- [ ] Recent worlds list.
- [ ] Stats panel: chunk count, block counts, content manifest.
- [ ] Use the closing API instead of the drop-then-despawn workaround.
- [ ] Docs: editor usage in `docs/contributing.md` or its own guide; check
      the README example list.

## Tests to add

- [ ] Despawning a chunk keeps its actors' rows.
- [ ] Despawning the world keeps its actors' rows.
- [ ] Explicit deletion removes the row.
- [ ] Chunk index is correct after open, save, create and on an empty world.
- [ ] `close()` with a pending save waits for it and loses nothing.
- [ ] Air round-trips through save and load.
- [ ] `request_chunk` loads an existing chunk instead of generating it.
- [ ] `request_chunk` generates a missing chunk with the world's generator.
- [ ] Settings round-trip, and version 2 worlds migrate.
- [ ] Edits wait for their chunks, then apply in queue order.
- [ ] Undo and redo restore exact blocks for single, cuboid and
      multi-chunk edits, including across an unload and reload.

## Needs discussion

- [ ] **World settings storage.** A `world_settings` table (format
      version 3)? Are finite worlds bounded, so edits outside are blocked,
      or is the size only how the world starts?
- [ ] **Explicit actor deletion outside the editor.** Despawn becomes unload
      for games too. Games that despawn an NPC and expect its row to go
      would need to call the delete API.
- [ ] **Preferences location.** OS config folder (via `dirs`) or
      `./editor.ron` next to `packs/`?
- [ ] **Built-in air.** `<block:core:air>` from a pack embedded in the
      library, or each game's pack provides air and the world names which?
- [ ] **Feature names** for the edit crate and tool tiers.
- [ ] **Undo history limit**, by entry count or memory.

## Postponed

Out of scope for this branch unless we decide otherwise.

- Actors in the editor: placing dynamic and fixed actors, selecting, moving,
  rotating, deleting, an inspector, `ActorState` editing, undo for actor
  edits. Scope needs discussing first, because actors carry game code.
- Editor-only content (spawn markers, trigger volumes, an `editor` pack).
  Depends on the actor scope.
- Y-slice / layer view.
- Play-testing on a copy of the world made with `copy_world`.
- Infinite world generation.
