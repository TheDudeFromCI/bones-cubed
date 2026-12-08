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

**Intended behaviour (from the maintainer):** a shader shipped in a pack is
registered by the library automatically. A pack that brings its own shader
must work in any app using `BonesCubedPlugin`, including the editor, with no
Rust code in that app.

**Why it fails today:** `assets/rainbow/tilesets/rainbow/rainbow.tiles` says
`material: "rainbow"`. The tileset loader (`TilesetLoader::get` in
`crates/tileset/src/asset.rs`) resolves that name against materials
registered from Rust with `register_tileset_material::<M>()`
(`crates/tileset/src/lib.rs`). Only `examples/rainbow_shader.rs` registers a
`"rainbow"` material, so the editor has none. The pack does list
`<shader:rainbow:rainbow>` in its `assets` (`rainbow.pack`), but that only
loads the file. Nothing connects it to a material.

First reproduce the failure in the editor and capture the exact error, to
confirm this is the cause.

**Fix: a built-in material that renders with a shader from a pack.**

1. Let a tileset name a pack shader as its material, by content ID:
   `material: "<shader:rainbow:rainbow>"`. Plain names (`"default"`, or a
   Rust-registered name) keep working as now. Update `TilesetFileLayout`'s
   doc comment and `docs/assets.md`.
2. Add a built-in tileset material, for example `ShaderTilesetMaterial`,
   registered by `TilesetPlugin` next to `DefaultTilesetMaterial`. Its
   instances carry the shader handle the tileset names, which is resolved
   and loaded through `LoadContext` the same way tile textures resolve their
   `<texture:...>` IDs. Bevy's `Material::vertex_shader`/`fragment_shader`
   are static, so pick the shader per instance in `specialize`. Carry the
   shader's `AssetId` as the material's bind group data
   (`#[bind_group_data(...)]` and `MaterialPipelineKey::bind_group_data`),
   and set `descriptor.vertex.shader` / `descriptor.fragment.shader` from
   it. Check this against the Bevy 0.20 source (`bevy_pbr` material,
   `AsBindGroup` derive) before building on it. If 0.20 offers a better
   hook, use that and explain it in the PR.
3. Give pack shaders a fixed, documented binding contract, because they
   cannot declare their own Rust-side uniforms. Start from what
   `assets/rainbow/shaders/rainbow.wesl` already uses: `@binding(0)` tile
   texture array, `@binding(1)` sampler, `@binding(2)` `time: f32`, updated
   every frame by a library system (the job `update_time` does in the
   example). Same vertex layout and the default tileset prepass shaders as
   `DefaultTilesetMaterial`. Also pass alpha mode through, as other
   materials do.
4. Hot reload: if the shader asset changes, pipelines must re-specialize.
   Bevy does this for handles used in a pipeline descriptor. Confirm it,
   and don't claim hot reload in docs unless it works.
5. A missing or failing shader must not break the whole pack. Fall back to
   `DefaultTilesetMaterial` with one `warn!` naming the tileset and the
   shader. An unknown plain material name gets the same fallback and
   warning.
6. Headless builds: `crates/world/src/pack.rs` has a headless loader for
   `.wesl`. Make sure tilesets that name a shader still load headless,
   using the default/headless material path as other materials do.
7. Samples and docs:
   - Change `rainbow.tiles` to `material: "<shader:rainbow:rainbow>"`.
   - `examples/rainbow_shader.rs`: either simplify it to rely on the pack
     (no Rust material), or keep it as the "custom Rust material" example
     with its own tileset that still uses `material: "rainbow"`. Do not
     leave both paths fighting over the same tileset. Explain the choice.
   - `docs/custom-materials.md`: document both ways. Pack shaders (no Rust,
     fixed bindings) come first; Rust `TilesetMaterial` is for custom
     uniforms.
   - `docs/assets.md`: the `material` field and the binding contract.
   - Remove any limitation this fixes from `docs/architecture.md`.

Tests: a tileset loader test that resolves a `<shader:...>` material to the
new material type with the right shader handle; a test that an unknown
material name falls back with no error; an integration test in `tests/`
that loads the rainbow pack with only `BonesCubedPlugin` (headless is fine)
and finds its tileset.

Manual check: the editor loads all four sample packs, and rainbow blocks
animate with the pack's shader with no Rust code in the editor.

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
