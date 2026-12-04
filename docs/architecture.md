# Architecture

Bones³ is a Cargo workspace. The top-level `bones-cubed` crate re-exports each
sub-crate and provides `BonesCubedPlugin`, which installs all of them.

```text
bones-cubed  (src/lib.rs: BonesCubedPlugin, re-exports)
├── actor       ─┬─ blockbench
│                └─ common
├── world       ─┬─ block ─┬─ tileset ── common
│                │         ├─ blockbench
│                │         └─ common
│                ├─ actor
│                ├─ tileset
│                └─ common
└── (gizmos: part of world, behind the `gizmos` feature)
```

| Crate                    | Re-exported as          | Responsibility |
| ------------------------ | ----------------------- | -------------- |
| `bones-cubed-common`     | `bones_cubed::common`   | `TerrainMesh` vertex buffer and `ATTRIBUTE_UV_LAYER`; properties-file parser; content IDs and their asset-path resolution. |
| `bones-cubed-tileset`    | `bones_cubed::tileset`  | `.tiles` loader, texture array building, `TilesetMaterial` trait and registration, `UseTileset` component. |
| `bones-cubed-block`      | `bones_cubed::block`    | `.block` loader, cube and custom block meshing, face culling, `BlockList`, `RenderedBlock`. |
| `bones-cubed-world`      | `bones_cubed::world`    | `.pack` loader, `BWorld`, `BChunk`, positions, chunk read/write system params, remeshing, picking, fixed actors, gizmos. |
| `bones-cubed-blockbench` | `bones_cubed::actor::blockbench` | `.bbmodel` parsing, Molang evaluation, animation sampling, skinned mesh and atlas assembly. |
| `bones-cubed-actor`      | `bones_cubed::actor`    | `.actor` loader, `ActorInstance`, `ActorAppearance`, `ActorAnimation`. |

The sub-crates depend on `bevy` with `default-features = false` and enable only
the features they need. The top-level crate enables Bevy's defaults.

## Plugins

| Plugin            | Registers |
| ----------------- | --------- |
| `TilesetPlugin`   | Registers `DefaultTilesetMaterial` and the `Tileset` asset and loader. The first tileset material registration embeds the default shaders before Bevy loads them. |
| `BlockPlugin`     | `Block` asset and loader, `BlockList` resource, `RenderedBlock` systems. |
| `WorldPlugin`     | `MeshPickingPlugin`, `Pack`, its loader and the content registry, `FixedActorTypes`, chunk observers, fixed actor synchronization, remesh and hover systems. |
| `ActorPlugin`     | `BlockbenchPlugin` (if not already added), `Actor` asset and loader, actor build and animation systems. |
| `B3GizmosPlugin`  | Debug wireframes (`gizmos` feature only). |

## System sets

All run in `Update` unless noted otherwise.

| Set | Order |
| --- | ----- |
| `BlockSystemSet::{CheckBlockListLoading, UpdateRenderedBlocks}` | No ordering between them. |
| `WorldSystemSets::FindDirtyChunks` → `RemeshChunks` → `UpdateHover` | Chained. `RemeshChunks` runs before `TilesetSystemSet::UpdateMaterialReference`. |
| `WorldSystemSets::SyncFixedActors` | Applies fixed actor removals and spawns one-cell markers before `FindDirtyChunks`, `UpdateHover`, and `ActorSystemSets::BuildActorModel`. |
| `TilesetSystemSet::UpdateMaterialReference` | Attaches, swaps or removes `MeshMaterial3d<M>` according to `UseTileset`. |
| `ActorSystemSets::BuildActorModel` → `PrepareAnimPlayers` → `PlayAnimation` | Chained. |
| `GizmosSystemSet::{DrawChunkBorders, DrawHoveredBlock}` | `PostUpdate`, after transform propagation. |

## Data flow: from a block edit to pixels

1. `BChunkWriterInner::set_block` stores the new handle and recalculates culling
   for the block and its six neighbours. It uses the parent `BWorld` to find
   neighbours across chunk borders and marks affected rendered chunks dirty.
2. `find_dirty_chunks` waits until every block type in the chunk has loaded,
   then marks the chunk with `NeedsRemesh`.
3. `remesh_chunks` rebuilds marked chunks in parallel. Each block's model
   appends geometry to the `TerrainMesh` of its tileset. Each tileset's mesh goes
   on a `ChunkSubMesh` child entity with `UseTileset`. Sub-meshes for tilesets
   no longer in the chunk are despawned.
4. The tileset systems give each sub-mesh its tileset's material.
5. The material's shader samples the tileset texture array, using the layer
   index stored on each vertex.

## Known limitations

- Custom block geometry is static and skips per-face culling.
- There is no greedy meshing. Each visible cube face contributes one quad.
