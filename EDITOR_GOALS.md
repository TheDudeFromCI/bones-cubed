# Editor goals (temporary)

Working list for the `editor` branch. Update it in every PR that touches the
branch. When every section is empty, delete this file and merge `editor` into
`main`.

Status marks: `[ ]` open, `[~]` in progress, `[x]` done (remove done items
once their PR merges into `editor`).

## Scope

Bones³ is one of several standalone libraries behind Awgen, a game engine
built on Bevy. It must stay independent and self-contained, but still useful
enough that Awgen does not reimplement its features.

**Boundary rule:** Bones³ owns the world's data and every correct way to read,
change and store it. Game meaning, input and the full editing experience
belong to Awgen. Two tests for a feature:

1. Could another engine on Bevy use it unchanged? If not, it is Awgen's.
2. Would leaving it out make it easy to corrupt or lose world data? Then it
   belongs in Bones³, even if it is large.

**The Bones³ editor** is a small, standalone app to quickly make and view
worlds. It is not Awgen's editor and stays small:

- Finite worlds that fit in memory only. Every chunk is loaded. No streaming.
- Blocks and fixed actors only. No dynamic actors, no game markers, no
  editor-only content. Schematic markers are not game markers: they only
  decide how a schematic is pasted.
- The editor reads Bevy input directly and defines its own tools. Tools turn
  input (including drags) into library edits, for example "fill a cuboid
  from A to B with this block".

## Decisions already made

Recorded so they are not re-litigated. Move an item to *Needs discussion* only
if new information changes it.

- One world open at a time.
- Bones³ is unreleased: breaking changes are fine until 1.0.
- Everything targets Bevy 0.20. All dependencies (NekoMaid included) move
  together when Bevy updates.
- Library crates never handle input and never depend on NekoMaid, `rfd` or
  other editor UI. Only the editor binary does.
- The editor only uses public world APIs. Anything it needs that the library
  lacks becomes a public library API first.
- Packs load from `./packs` in the current working directory, configurable on
  the command line, registered as the `packs://` asset source. They are not
  stored next to the world.
- Worlds open in Safe mode only.
- Edit operations (shapes, history, queueing) live in a library crate,
  re-exported from the root crate, with no feature gate. Tools live in the
  editor.
- The library's core edit is a generic *region modify* action: a region
  primitive plus a filter that picks the block for each cell. Default
  primitives: cube, sphere, hollow, walls, cylinder, cone. Apps define their
  own filters (for example, fill a cuboid with 50% grass and 50% dirt) and
  their own actions. The editor adds tools such as flood fill this way.
- The library has several default gizmos. The editor can add its own for
  specific tools.
- Undo history keeps 256 entries by default, configurable on the editor's
  command line.
- One `Edit` is one undo entry, whatever its shape (single block, cuboid fill,
  procedural).
- Chunks are loaded before they are created, whenever the world file has them.
  Edits that need chunks that are still loading or generating wait in a queue.
- New worlds are finite: a flat plane of a chosen size (in chunks) of a chosen
  block. The library keeps a generator trait so infinite worlds can come
  later, outside the editor.
- `Ctrl+S` saves. Auto-save is a command line option, enabled by default.
- World settings live in the world file in a `world_settings` table with two
  string columns, `key` and `value`. They are read when the world opens and
  kept in memory.
- Deleting actors and chunks is explicit: the library defines a sparse-set
  `MarkedForDeletion` component. An actor or chunk despawned without it is
  treated as unloaded, never deleted.
- Air is defined in the library as an embedded asset, in a virtual pack named
  `bones3` (`<block:bones3:air>`).
- Library setting keys use the `bones3.` prefix. Other keys belong to apps.
- `bones3.lock-chunks` (default `false`): when `true`, no new chunks can be
  created, so the world cannot expand. Existing chunks still load and edit.
- `bones3.max-world-size` (default `null`): a cuboid. Chunks cannot be
  created outside it. `null` disables the limit. Values:
  - `3`: a radius, the same half-extent on every axis (7×7×7).
  - `(1,2,1)`: half-extents not counting the origin, centered on the origin
    (3×5×3).
  - `(1,2,3,4,5,6)`: two corners, A `(1,2,3)` to B `(4,5,6)`.
  - Values are in chunks, not blocks. Both corners are inclusive, may be
    given in any order and are sorted. Negative half-extents (and a negative
    radius) are invalid.
- Chunks already in the file outside `bones3.max-world-size` still load. The
  limit only stops new chunks being created.
- Edits are clipped to the chunks that exist or can be created. Cells in
  locked or out-of-bounds chunks are skipped, not an error.
- Hollow and walls are shape modifiers (`Hollow<S>`, `Walls<S>`) that apply
  to any shape, not primitives of their own.
- Each edit queue runs one edit, undo or redo per frame, so the commands of
  fixed actor edits apply before the next one.
- Asset packs move to their own generic library, which Bones³ depends on.
  It owns `.pack` files, versions, dependencies, content IDs and the content
  registry, with content kinds registered by each app. Bones³ registers its
  kinds and keeps the placement palette. Done as a follow-up branch after
  `editor` merges (see *Follow-up work*).
- Moved out of the Bones³ roadmap (to Awgen or separate libraries):
  collision between actors and blocks, pathfinding, actor-to-actor
  interactions. Bones³ keeps grid ray casts and solid fixed actors.

## Known bugs

- [x] **Despawning a chunk or world deletes saved actors.**
      `track_changes` (`src/sqlite/runtime.rs`) treats any actor that was live
      last frame and is gone now as deleted, so unload, despawn and delete look
      the same. Unloading a world must always be safe. The editor currently
      works around it by dropping the old `SqliteWorld` before despawning the
      old world (`editor/src/document.rs`, `poll_world`). Remove the
      workaround once fixed.
- [x] **The editor's air block cannot be saved.** `editor://air.block` is not
      listed in any pack, so it has no content ID. Saving a chunk that
      contains it should fail with `WorldFileError::UnlistedAsset`. Needs a
      test to confirm. Fixed by the embedded `bones3` pack below.
- [x] **New worlds render as a blank screen.** An empty world has no chunks,
      so there is nothing to look at and the camera cannot be checked. New
      worlds now get a placeholder 5×2×5 chunk world with one layer of
      `<block:terrain:grass>` (`editor/src/document.rs`), until the new world
      dialog replaces it. Not yet checked in the running editor.
- [x] **Writing over a fixed actor's cell unloads it instead of deleting
      it.** Fixed: `sync_fixed_actors` despawns an overwritten actor with
      `MarkedForDeletion`, and the rest of its footprint becomes air.
      Region edits still skip occupied cells; `RemoveFixedActor` removes
      actors as an undoable edit.
- [x] **Pack discovery reads `assets/`**, from `BEVY_ASSET_ROOT` or the repo,
      not `./packs`. Fixed: packs load from `--packs` (default `./packs`).
- [x] **File dialogs do nothing with Zenity 4 and no desktop portal.**
      Zenity 4.0.1 exits with "This option is not available" when a file
      filter's name has a non-ASCII character, and the editor's was
      "Bones³ world". Renamed to "World files".

## Library: missing or to change

### SQLite worlds

- [x] Keep a chunk index in memory. Read every chunk position once when the
      world opens (worker `Opened` reply), keep it as a set in `SqliteWorld`
      (about 12 bytes per chunk), and update it after saves and chunk
      creation. Public API: `contains_chunk(pos)` and `chunk_positions()`.
- [x] Remove `list_world_chunks` once the index replaces it, and update
      `docs/worlds-and-chunks.md`.
- [x] Add `MarkedForDeletion`, a sparse-set marker component defined in the
      library. Despawning an actor with it deletes its row. Despawning a
      chunk with it deletes the chunk row and the rows of the actors in it.
      Anything despawned without it (chunk, actor or the whole world) is an
      unload, and its rows stay.
- [x] Replace the "missing since last frame means deleted" check in
      `track_changes` with despawn tracking that reads `MarkedForDeletion`.
- [x] Keep the chunk index correct when a chunk is deleted.
- [x] Remove `warn_on_chunk_despawn` and the matching *Known limitations*
      entry in `docs/architecture.md` once despawning is safe.
- [x] `SqliteWorld::close()`: wait for in-flight saves, unload every chunk,
      then report a `WorldFileEvent::Closed`. Closing should not depend on
      dropping the resource at the right moment.
- [x] Several worlds open at once. `SqliteWorld` is a component on its
      `BWorld` entity instead of a resource, so each world has its own file
      and worker threads. Dropping it (removal or despawn) still commits
      every write already sent to the worker.
- [x] Public chunk creation: `SqliteWorld::request_chunk(pos)` loads the
      chunk if the index has it, otherwise creates it through the world's
      generator and marks it `Unsaved`. Both report the same event.
- [x] `WorldGenerator` trait. First implementation: `FlatGenerator` (floor
      block, floor height from `y = 0`). It has no size of its own: a finite
      world's size is `bones3.max-world-size`. Infinite generation comes
      later and is not part of the editor.
- [x] `world_settings` table (`key TEXT PRIMARY KEY, value TEXT`), format
      version 3, with a migration from version 2. Read when the world opens
      and kept in memory on `SqliteWorld`. Public API to get and set values;
      changed values are written with the next save.
- [x] Store the generator and its parameters as settings, so the world
      reopens with the same generator.
- [x] Document every `bones3.` key, its type, default and meaning.
- [x] `bones3.lock-chunks`: chunk creation (`request_chunk` and generators)
      fails with a clear error when `true`. Loading existing chunks still
      works.
- [x] `bones3.max-world-size`: parse the radius, half-extent and two-corner
      forms and `null` into one bounds type. Chunk creation fails outside
      it. Chunks already in the file outside it still load.
- [x] `EditQueue` clips edits to chunks that exist or can be created, and
      the history records only the cells that changed.
- [x] Invalid setting values (not a boolean, not a number or `null`) are an
      error when the world opens, not a silent default.
- [x] Embedded `bones3` pack (Bevy embedded assets) defining
      `<block:bones3:air>`, registered by the library. Use it as the default
      air for `SqliteWorld` and generators, and remove `editor/assets/air.block`.
- [x] Opening waits for packs at `<name>/<name>.pack` on the default asset
      source (`packs_loading` in `src/sqlite/runtime.rs`). Packs under
      `packs://` must be passed with `PackLoadOptions::with_pack`, or the
      lookup should learn about other sources. Done:
      `PackLoadOptions::with_pack_source("packs")`; opening also waits for
      packs named in generator parameters.
- [x] Opening a world whose manifest lacks some loaded packs: report it so
      the editor can warn and ask before the manifest is updated. Done:
      `SqliteWorld::manifest_packs()`; the editor compares it with its
      loaded packs.

### Edit crate (`bones-cubed-edit`, re-exported as `bones_cubed::edit`)

No input handling and no tools in this crate.

- [x] New crate in `crates/edit`, added to the workspace and re-exported from
      `src/lib.rs`. No feature gate.
- [x] `Edit` trait: `chunks()` returns every chunk the edit may change;
      `apply()` runs once each of them is loaded or known to be
      unavailable.
- [x] `EditWriter`: wraps `BChunkWriter` and records replaced blocks. Large
      edits store a palette and cells per chunk, like the SQLite encoding.
- [x] `EditQueue`: requests the chunks in an edit's region, applies edits in
      the order they were queued, and never lets a later edit run before an
      earlier one that is still waiting.
- [x] History: undo and redo as edits. Undoing a change in an unloaded chunk
      reloads it first. History limit in entries, 256 by default.
- [x] Region modify action: a region primitive and a filter. One action is
      one undo entry.
- [x] Default primitives: cube, sphere, hollow, walls, cylinder, cone.
      Hollow and walls are modifiers that apply to any shape.
- [x] Filter trait for choosing each cell's block. Filters can read the
      cell's current block, so "replace A with B" is a filter. Default
      filters: a single block, and a weighted random mix of blocks (seeded,
      so redo gives the same result).
- [x] Public extension points so apps can add their own primitives,
      filters and actions.
- [x] Fixed actor edits: place and remove a fixed actor as an undoable edit.
      Check that removing one fully restores its footprint cells.
- [x] Batch large edits by chunk so each chunk is marked dirty once. Measure
      a 64³ fill: about 60 ms in a release build, 33 ms to undo
      (`tests/edits.rs`).
- [x] Default gizmos (draw only, behind the `gizmos` feature): an outline
      for each default primitive, for selections and brush previews.

### Schematic crate (`bones-cubed-schematic`, re-exported as `bones_cubed::schematic`)

Decisions: a schematic is one box of cells (no chunks), up to 256³. Each cell
has a block and an optional marker (two layers): `any`, `any_solid`,
`any_non_solid`, `any_non_air`. No `any_air`: an air block without a marker
already does that. Fixed actors are stored as constructors (actor, anchor,
size), never as instances. Files are compact binary (`.b3schem`): magic bytes,
a `u16` format version, then zlib. Readers refuse newer versions. Rotation
does not turn fixed actors; turned constructors are re-centered or dropped.

- [x] `Schematic` asset, markers, rotate and mirror, palette compaction.
- [x] `SchematicFile` encode and decode with validation and limits; content
      IDs and a pack manifest; `.b3schem` asset loader.
- [x] `PasteSchematic` edit with marker rules, fixed actor removal and
      placement; `SchematicCapture` to copy a world box.
- [x] Undo and redo remove actors, then write blocks, then place actors, so
      edits that replace an actor undo cleanly.
- [x] `docs/schematics.md`, linked from the README.

### Docs to update with the library work

- [x] `docs/architecture.md`: new crate in the crate graph and tables, new
      plugins and system sets, removed limitation.
- [x] `docs/worlds-and-chunks.md`: chunk index, `request_chunk`, generators,
      `close()`, explicit actor deletion, world settings.
- [x] `docs/getting-started.md`: new Cargo features.
- [x] A guide for the edit crate, linked from the README docs table, if it
      does not fit an existing guide.

## Editor: missing or to change

- [x] Register the `packs://` asset source from `./packs`, with a
      `--packs <dir>` command line option. Discover `.pack` files there.
      Content references resolve within `packs://` (checked by the editor's
      new world test, which saves and reloads pack content).
- [x] Safe-mode open with a warning when the editor has packs the world's
      manifest lacks: saving their content adds them to the manifest.
      Confirm button to proceed. Missing packs or content is an error.
- [x] New world dialog: size in chunks, floor block and height, lock
      chunks. Finite only. Sets `bones3.max-world-size`, the flat generator
      and optionally `bones3.lock-chunks` (after the world's chunks are
      created).
- [x] Use `PackLoadOptions::with_pack_source("packs")` once packs load from
      `packs://`.
- [x] Settings panel to view and change `bones3.lock-chunks` and
      `bones3.max-world-size` for the open world.
- [x] Keep loading every chunk on open (current behaviour), switched to the
      chunk index once it exists.
- [x] Test and fix the camera once worlds have content. Checked with the
      sample worlds: pan, orbit and zoom work, and a world opens framed on
      its chunks that hold more than air, not on empty chunks above them.
- [x] Tool bar and palette panel (blocks and fixed actors) from
      `Pack::resolve_placement`, grouped by pack, with search.
- [x] Tools, defined in the editor: place, erase, eyedropper, and one tool
      per default primitive. Each turns input and drags into one library
      action, for example "fill a cuboid from A to B with this block".
- [x] Select tool; copy, cut and paste through a `Schematic` clipboard.
      A paste shows as a temporary second world, moved, rotated and
      mirrored with the paste panel's buttons or a click, and applied as
      one `PasteSchematic` edit.
- [x] Save the selection to a `.b3schem` file; load one to paste.
- [x] Paste preview follows markers: whenever the paste moves, turns or
      mirrors (or the world is undone under it), read the open world under
      it, work out which cells its markers keep
      (`PasteSchematic::kept_cells`), and edit the temporary world to match.
      Kept cells are left empty so the world shows through, instead of a
      second copy of the world's block.
- [x] Open a `.b3schem` file like a world, with a fixed size, to edit it.
      Marker blocks with see-through textures (editor assets, not a pack)
      on a second world, with a Blocks/Markers layer toggle. Edits are
      clipped to the box (`EditQueue::set_limit`). `Ctrl+S` saves back to
      the file.
- [x] Unsaved-changes indicator and prompt for schematic documents.
      Driven by `EditQueue::history_state`, so undoing back to the saved
      state clears it.
- [x] Icon UI: a top bar with file, undo/redo, clipboard and schematic
      buttons (and the layer toggle for schematics), a tool rail on the
      left, tooltips with shortcuts, and a status bar with the controls
      for the current tool.
- [x] Layer Slice hides blocks above the selected Y for inspection. Edits
      within the slice go to the open document. Tool outlines turn red for
      edits that reach above the slice. Fixed actors stay visible as long
      as at least one layer of their footprint is visible.
- [x] Editor-defined actions built on the library's extension points:
      flood fill (an `Edit` that reads the world as it fills), line (a
      `Shape`, with a thickness set by `[` and `]` and both ends'
      height set by the wheel; a click continues the latest
      line).
- [x] Tool-specific gizmos where the defaults are not enough: lines
      outline their surface cells, the line tool shows its thickness and the
      continuation segment on hover, pastes mark the cells their markers
      keep, and outlines turn red above the Layer Slice.
- [x] Place and remove fixed actors.
- [x] Selection and brush previews: outlines of the target cell, dragged
      shapes, selections, pastes and schematic boxes.
- [x] `Ctrl+Z` / `Ctrl+Shift+Z` for undo and redo (`Ctrl+Y` also redoes).
- [x] `Ctrl+S` saves (`save_world()` and `save_actors()`).
- [x] Save indicator at the bottom of the window: "Saving" with a spinner
      while anything is unsaved or being written (with auto-save) or while
      a `Ctrl+S` save runs (without), then "Saved", which fades. Uses
      `SqliteWorld::is_saving()` and `has_unsaved_changes()`.
- [x] Modified marker driven by `Unsaved`, and a confirmation on close or
      world switch with unsaved changes. With auto-save, a world is saved
      on close instead of asking. Closing the window now closes the world
      cleanly, so its last changes are saved.
- [x] Command line options: auto-save (enabled by default, with a way to
      turn it off), undo history size (default 256), packs folder:
      `--packs`, `--no-auto-save`, `--history`.
- [x] Recent worlds list (worlds and schematics, kept in the user's config
      folder).
- [x] Stats panel: chunk count, block counts, content manifest
      (`BChunk::block_counts`).
- [x] Use the closing API instead of the drop-then-despawn workaround.
- [x] Docs: editor usage in its own guide, `docs/editor.md`, linked from
      the README. The README example list is complete.
- [x] Block shapes: slab, ramp, edge, corner and stairs models whose sizes
      live in the 10 state bits above the rotation, and composite blocks
      whose parts are listed in the chunk (and schematic) header. Editor
      tools for each shape and for composites, with R / Shift+R / Ctrl+R to
      turn the block under the pointer.
- [x] Mirror block states when a schematic or paste is mirrored: a mirror
      flag beside the rotation index (6 bits in all) covers all 48
      orientations, and textures are mirrored with the geometry.

## Tests to add

- [x] Despawning a chunk keeps its actors' rows.
- [x] Despawning the world keeps its actors' rows.
- [x] Despawning an actor without `MarkedForDeletion` keeps its row; with it,
      the row is removed.
- [x] Despawning a chunk with `MarkedForDeletion` removes the chunk row and
      its actors' rows, and updates the chunk index.
- [x] Chunk index is correct after open, save, deletion and on an empty world.
- [x] Writes already sent commit after the file is dropped.
- [x] Multi-world (`tests/multi_world.rs`): a ground world and an airship
      world rotated 45° with a sub-block offset. Chunks, blocks and fixed
      actors at the same positions stay separate. Free actors follow their
      own world's pose. Each world saves to its own file in its own local
      coordinates. Airship actors unload and reload on their own. Closing or
      despawning the ground leaves the airship open. Deleting on the airship
      leaves the ground's rows alone.
- [x] Chunk index is correct after chunk creation (with `request_chunk`).
- [x] `close()` with a pending save waits for it and loses nothing.
- [x] `<block:bones3:air>` round-trips through save and load.
- [x] World settings round-trip, and keys from other apps are preserved.
- [x] `request_chunk` loads an existing chunk instead of generating it.
- [x] `request_chunk` generates a missing chunk with the world's generator.
- [x] Settings round-trip, and version 2 worlds migrate.
- [x] `bones3.lock-chunks` blocks creation but not loading.
- [x] `bones3.max-world-size` parses all three forms and `null`, and rejects
      other values. `3` gives 7×7×7, `(1,2,1)` gives 3×5×3.
- [x] Creation is allowed on the boundary chunks and refused one chunk past
      them, for each form. `null` removes the limit.
- [x] Chunks in the file outside the bounds still load.
- [x] An edit crossing a locked or out-of-bounds chunk is clipped: cells
      inside change, cells outside are untouched, and undo restores only the
      changed cells.
- [x] Edits wait for their chunks, then apply in queue order.
- [x] Undo and redo restore exact blocks for single, cuboid and
      multi-chunk edits, including across an unload and reload.
- [x] Undo and redo of fixed actor placement and removal.

## Needs discussion

Nothing open right now.

## Follow-up work

Planned for after `editor` merges, in their own branches.

- **Asset pack library.** Move `.pack` loading, versions, dependencies,
  content IDs and `ContentRegistry` out of `crates/world/src/pack.rs` and
  `crates/common/src/content.rs` into a generic library.
  - Replace the closed `ContentKind` enum with kinds that apps register
    (name, folder, extension).
  - Replace the fixed `blocks`, `actors`, `tilesets` and `assets` lists in
    `.pack` files with one content map keyed by kind. This breaks the pack
    format: update the sample packs in `assets/` and `docs/assets.md`.
  - Support embedded packs, and move the `bones3` pack over.
  - `Pack::resolve_placement` and `PlacementEntry` stay in Bones³.
  - Update `docs/architecture.md`, `docs/assets.md` and the README.

## Out of scope

Not planned for the Bones³ editor:

- Dynamic actors, markers, trigger volumes and other editor-only content.
- Editing actor gameplay state (`ActorState`).
- Chunk streaming and infinite worlds in the editor. Streaming stays on the
  library roadmap.
- Play-testing and project management. These belong in
  Awgen.
