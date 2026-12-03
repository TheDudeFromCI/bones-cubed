<div align="center">
    <h1>Bones³</h1>
    <img align="right" src="docs/images/logo.png" alt="Bones³ logo" />
    <p><em><strong>Bones³</strong> (Bones Cubed) is a 3D voxel framework for Bevy, allowing for the creation of dynamic, interactive, grid-aligned maps, including the rendering and handling of both cubic and non-cubic block models, tiles, and actors.</em></p>
</div>
<br clear="right" />

---

## Installation
Bones³ is still in early alpha and *not* currently available on [Crates.io](https://crates.io). However, the framework can still be installed via git for experimentation by adding the following to your `Cargo.toml` file.

```toml
[dependencies]
bones-cubed = { git = "https://github.com/TheDudeFromCI/bones-cubed.git" }
```

### Version Support
| Bevy   | Bones³ |
| ------ | ------ |
| 0.20.x | 0.1    |

## Blockbench actors

Keep actor metadata in a `.actor` file and point `model` to a `.bbmodel`
relative to that file. For example:

```text
name: Proto
model: proto.bbmodel
default_animation: idle
```

Spawn an `ActorInstance` with a handle to the actor definition. Inspect the
loaded `BlockbenchModel` through `Actor::model()` to list clips and group UUIDs.
Use `ActorAnimation::play(name).repeat().transition_time(duration)` to crossfade
to a named clip, including during another crossfade.

Give each instance an `ActorAppearance` to customize it. Overlays composite in
order over a base texture slot and use the same pixel dimensions and UV layout
as that texture. Group edits select the base and source groups by unique name
or UUID, align their pivots, and accept an optional offset in world units.
`Extend` adds geometry to the target. `Replace` removes the original geometry
under that target and retains its motion. Matching descendant names carry
the corresponding animation to the replacement rig.

The Blockbench subcrate loads cubes and polygon meshes (triangles and quads),
PNG/JPEG textures, and named bone transform clips. It supports stepped, linear,
Catmull–Rom and Bézier keys and time-based Molang math such as Proto's
`math.sin` expressions. Editor effect tracks and game-specific Molang state
are outside the supported animation format. Actors render as one skinned
mesh with one alpha-cutout texture atlas per appearance.

Run `cargo run --example actors` to see two instances sharing Proto. The first
has a hat and a tattoo overlay. The second has a replacement robot arm.
Press Space to crossfade between `idle` and `walk`.

## Fixed actors

Register an actor definition with `FixedActorTypes::register` to get its
invisible backing block. Place that handle with `BChunkWriter` or use it when
building a chunk. `try_place_block` takes an air handle and only places a block
into a slot that contains that air type. `set_block` explicitly replaces the
slot, so changing a fixed actor's backing block despawns its actor.

Use `BChunk::get_fixed_actor` or the equivalent reader/writer method to find
the spawned entity and attach gameplay state as ECS components. Each actor
spawns at the bottom center of its anchor cell and is unloaded with its chunk.
In a pickable chunk, `PickableWorld::hovered` uses the full anchor cell for
placement and removal. `HoveredFixedActor` also picks animated model bounds
outside the cell for interaction, such as the upper half of a door.

Run `cargo run --example fixed_actors`. Select a block, door, or sign with
`1`, `2`, or `3`. Press `F` to place it next to the targeted cell, `Q` to
remove that cell's block or fixed actor, or `E` to operate a door or read a sign.
