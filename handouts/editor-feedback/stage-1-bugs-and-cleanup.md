# Stage 1: bugs and cleanup

Branch: `codex/editor-feedback-1-bugs`. Can run in parallel with stage 2.

Fix each item below with a test where one is feasible. Keep each fix small.

## 1.1 Remove `EDITOR_GOALS.md`

It was a temporary working list (its own header says to delete it when the
editor branch merges). It merged.

- Delete `EDITOR_GOALS.md`.
- `grep -rn EDITOR_GOALS` over the repo (excluding `target/`) and remove any
  references to it.

## 1.2 `World entity <id> does not have a BWorld component` spam

The warning comes from the chunk observers in `crates/world/src/world.rs`
(`chunk_spawned` ~line 81 and `chunk_despawned` ~line 118). The entity id is
different every time, so something keeps creating chunks whose parent has no
`BWorld`, or keeps despawning a world whose chunks are removed after the
`BWorld` component is already gone.

Find the source before changing the warning. Likely suspects:

- `chunk_despawned`: when a whole world entity is despawned (closing a
  document, the clipboard preview, a schematic document), the `BWorld` may be
  removed before its children's `Remove<BChunk>` observers run. In that case
  the warning is noise: the map no longer exists, so return silently. Check
  how Bevy 0.20 orders despawn of a parent and its `Children`.
- Editor previews that spawn `BChunk`s under a non-`BWorld` parent:
  `editor/src/clipboard.rs` (`spawn_preview`), `editor/src/layer_slice.rs`
  (`SliceWorld`), `editor/src/block_icons.rs`, `editor/src/chunk_tool.rs`.
- `crates/world/src/chunk.rs` ~line 439 has a similar `worlds.get(..)` check.

Fix the root cause. If the despawn ordering is the cause, it is correct to
skip silently when the parent is being despawned, but keep the warning for a
chunk spawned under a parent that never had a `BWorld`. Add a test in
`crates/world` that despawns a world with chunks and asserts no warning path
is hit (for example, by making the observer's behaviour observable, or by
testing that despawning a populated world does not panic and leaves no
stale entries).

Manual check: open a world, close it, open another, paste and cancel a
schematic; the console should not show the warning.

## 1.3 Rainbow asset pack fails to load in the editor

`assets/rainbow/tilesets/rainbow/rainbow.tiles` uses `material: "rainbow"`.
That material is only registered by `examples/rainbow_shader.rs`
(`register_tileset_material::<RainbowMaterial>()`); the editor does not know
it.

1. Reproduce: run the editor with the default packs folder and capture the
   exact error.
2. Decide on the fix and document it in the PR:
   - An unknown material name must not make the whole pack fail. Fall back
     to `DefaultTilesetMaterial` with a single `warn!` naming the tileset
     and material. Look at how the tileset crate resolves `material` (see
     `crates/tileset/src/` and `docs/custom-materials.md`).
   - If the failure is something else (for example the `<shader:...>` asset
     in `rainbow.pack`'s `assets` list has no loader in the editor), fix that
     instead, the same way: warn and continue.
3. Update `docs/custom-materials.md` / `docs/assets.md` to describe the
   fallback, and remove any limitation it fixes from `docs/architecture.md`.

Manual check: the editor loads all four sample packs; rainbow blocks render
with the default material and one warning appears.

## 1.4 Lighting in the editor

PR #42 moved default terrain to Bevy PBR lighting. Every example spawns its
`DirectionalLight` with `shadow_maps_enabled: true` (see
`examples/block.rs` line ~28); the editor's light in `editor/src/main.rs`
`setup` does not. Compare the editor's camera and light setup with
`examples/house.rs` and make the editor match: shadows on, and whatever else
(ambient light, camera settings) the examples need for the lighting to look
right. Check `editor/src/block_icons.rs` uses its own light on its own render
layer and is unaffected.

Manual check: blocks in the editor show the same shading and shadows as
`cargo run --example house`.

## 1.5 Shaped block textures at certain rotations/states

Shape blocks (`Slab`, `Ramp`, `Edge`, `Corner`, `Stairs`; mesh code in
`crates/block/src/models/shape.rs`, rotation in
`crates/block/src/rotation.rs`, face UVs in `crates/block/src/models/face.rs`)
show wrong textures for some rotations and shape states.

1. Write a test that, for every `ShapeKind`, every allowed rotation state and
   a range of shape properties, builds the mesh and checks each face's UVs:
   every quad's UVs lie inside the tile (0..1), are not degenerate, and a
   face's UV orientation matches the cube face it is cut from (texture
   "up" on side faces points to world +Y after rotation, unless the face's
   `TextureRotationLayout` says otherwise). Use the cube model's UVs in
   `crates/block/src/models/cube.rs` as the reference.
2. Use the failing cases to find the bug (typical causes: UVs computed in
   model space but the face rotated afterwards, or the face → tile mapping
   picked before rotation instead of after).
3. Fix it, keep the test.

Manual check: place `Dirt Ramp`, `Dirt Edge`, `Dirt Corner` from the terrain
pack in every orientation; textures line up with neighbouring cubes.

## 1.6 Default world extension `.b3world`

In `editor/src/document.rs` (~lines 365–400) the file dialogs default to
`.sqlite`. Change:

- New-world default name `untitled.b3world`, and the extension added when the
  user types none.
- Open-dialog filter: `b3world` first; keep accepting `sqlite`, `sqlite3`,
  `db`, `world` so existing worlds still open.
- Put the extension in one `const` (like
  `bones_cubed::schematic::format::EXTENSION` for `.b3schem`). If the sqlite
  crate is the right owner of it, define it there and document it.
- Tests in `document.rs` that create `*.sqlite` files can keep doing so (they
  prove old extensions still work), but add one that uses the new default.
- Update `docs/editor.md` and any other doc that names the world extension.
