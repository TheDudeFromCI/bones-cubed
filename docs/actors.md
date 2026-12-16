# Actors

Actors are animated characters and props authored in
[Blockbench](https://www.blockbench.net/). Many actor instances can share one
model asset. Each instance can still have its own textures, attachments and
animation state.

## Defining an actor

Create a `.actor` file in the pack’s `actors/` folder (see
[Asset Formats](assets.md#actors-actor)):

```ron
Actor(
    name: "Proto",
    model: "<model:placement:proto>",
    fixed: false,
    default_animation: "idle",
)
```

Set `fixed: true` for actors such as doors that should occupy voxel cells
when placed through a [pack](assets.md#packs-pack).
Omitting `fixed` gives the actor dynamic placement. Read this setting with
`Actor::is_fixed()`.

Use `size: [x, y, z]` to declare the actor's dimensions in world voxels.
`Actor::size()` returns those dimensions, which default to `[1, 1, 1]`.
A fixed door with `size: [1, 2, 1]` occupies two cells vertically. Dynamic
actors expose their size for gameplay systems to use.

## Spawning

`ActorInstance` is available with or without `render`. Model assembly,
appearance overrides, animation and the actor system sets require `render`.
Actor properties, UUIDs, fixed footprints and [gameplay state](#persisting-gameplay-components)
are available on headless servers.

```rust
use bones_cubed::actor::scene::ActorInstance;

commands.spawn((
    ActorInstance(asset_server.load("placement/actors/proto.actor")),
    Transform::from_xyz(0.0, 0.0, 0.0),
));
```

`ActorInstance` adds `Transform`, `Visibility` and `ActorAnimation`
automatically. When the actor and its model have loaded, a child entity is
created with one skinned mesh, one joint entity per bone, and an alpha-cutout
`DefaultTilesetMaterial` (`bones_cubed::tileset::material`) that samples the
model's texture atlas. Actors share the tileset shader with terrain, so they
get the same lighting, SSAO and face shading as the blocks around them (see
[Custom materials](custom-materials.md)). Face shading follows the posed
world normal of each face, so a face that turns down during an animation
darkens like a bottom face. Set its strength with the `.actor` file's
`face_shading` field (see [Actors](assets.md#actors-actor)). Actors respond to
Bevy lights, including point lights, and cast and receive shadows from lights
with `shadow_maps_enabled`. Rendering actors needs the `TilesetPlugin`, which
`BonesCubedPlugin` adds.

To inspect a loaded model, use `Actor::model()` to get the
`Handle<BlockbenchModel>`. The model provides:

- `clips()` / `clip(name)`: the named animations,
- `groups()`: `(name, uuid)` pairs in hierarchy order,
- `joints()`, `mesh()`, `atlas()`, `inverse_bindposes()`: the prepared base
  render data.

## Logical and visual positions

An actor has two positions:

- Its **logical position**, `bones_cubed::world::logical_pos::LogicalPos`, is
  the block it is meant to occupy. It is always a whole block position, in
  the coordinates of its `BWorld`, even when the actor is a child of a chunk.
- Its **visual position** is its `Transform`, where it is drawn.

The two are usually aligned, but they can differ. An actor in the same cell
as a half slab is logically inside the slab, while its transform is raised by
half a block so it appears to stand on top. A walking actor can move its
logical position to the next block at once while its transform moves there
over several frames. Bones³ never changes one when the other moves, so your
game decides how the transform follows the logical position.

With the `WorldPlugin` (part of `BonesCubedPlugin`), every `ActorInstance`
gets a `LogicalPos`:

- A [fixed actor](worlds-and-chunks.md#fixed-actors) gets its anchor, the
  minimum corner of its footprint. Changing it does not move the actor or
  its footprint.
- A dynamic actor spawned without one gets the block that contains its
  transform's translation, offset by its parent chunk if it has one.

Spawn a dynamic actor with a `LogicalPos` to choose its block yourself.
`LogicalPos::bottom_center()` returns the world-space point where a one-block
actor stands when it is aligned with its cell.

```rust
use bones_cubed::actor::scene::ActorInstance;
use bones_cubed::world::logical_pos::LogicalPos;

// Stands in the cell of a half slab at (4, 0, 2), drawn on top of the slab.
let cell = LogicalPos::new(4, 0, 2);
commands.spawn((
    ActorInstance(asset_server.load("placement/actors/proto.actor")),
    cell,
    Transform::from_translation(cell.bottom_center() + Vec3::Y * 0.5),
));
```

An open [SQLite world](worlds-and-chunks.md#saving-and-loading-sqlite-worlds)
saves a dynamic actor in the chunk of its logical position, not of its
transform, and restores both.

## Moving actors

Write a `bones_cubed::world::movement::MoveActorTo` message to move an actor
to a new transform, logical position, or both:

| Constructor | Target |
| ----------- | ------ |
| `MoveActorTo::transform(actor, transform)` | The transform. The logical position becomes the block that contains the target translation. |
| `MoveActorTo::logical(actor, pos)` | The logical position. The transform keeps its rotation and scale and moves to `pos.bottom_center()`. |
| `MoveActorTo::both(actor, transform, pos)` | Both, separately. Use this for an actor that stands off the centre of its block. |

The transform targets are relative to the actor's parent, like `Transform`
itself. The logical position changes as soon as the message is read. The
transform moves from where it is to the target, interpolating translation,
rotation and scale.

| Builder method | Effect |
| -------------- | ------ |
| `.over(duration)` | Moves the transform over `duration`. Zero is instant. |
| `.with_fixed_rotation()` | Keeps the actor from turning to face its movement. Its rotation moves to the target transform's rotation, or stays as it is when the target is only a logical position. |
| `.with_pitch_rotation()` | Faces the full direction of the move, pitching the actor up or down when it moves vertically. A move straight up or down keeps its current turn around +Y. No effect with `.with_fixed_rotation()`. |
| `.with_turn_time(duration)` | Turns the actor to face its movement over `duration`, the shortest way, instead of at once. The turn starts with the move and can outlast it: the actor arrives when it has both moved and turned. An instant move reaches its target at once and keeps turning. No effect with `.with_fixed_rotation()`. |
| `.with_turn_easing(easing)` | Shapes a gradual turn from `.with_turn_time` with a Bevy `EaseFunction`. The default is `EaseFunction::Linear`. |
| `.with_easing(easing)` | Shapes the move with a Bevy `EaseFunction`, such as `EaseFunction::QuadraticInOut`. The default is `EaseFunction::Linear`. |
| `.with_animation(name)` | Loops `name` while the actor moves. Without `.over`, the move lasts one play of the animation. Without `.then_animation`, it keeps playing after the actor arrives. Requires `render`. |
| `.then_animation(name)` | Loops `name` once the actor arrives. Requires `render`. |
| `.transition_time(duration)` | Crossfades into the movement and arrival animations over `duration`, for example from `idle` into `walk`. The default is zero, an immediate switch. Requires `render`. |

By default the actor turns to face the direction it moves in, at once as the
move starts. An actor faces +Z at `Quat::IDENTITY`, so its rotation becomes
a turn around +Y that takes +Z onto the horizontal direction of the move.
The turn stays in the XZ plane unless you call `.with_pitch_rotation()`.
It replaces the rotation of a target transform. A move straight up or down
keeps the current rotation, unless pitch rotation is on.

A fixed actor turns only if its footprint is as wide along X as along Z, for
example `1x2x1`. Otherwise it
keeps its rotation and a warning is logged. Turning a fixed actor changes
only its transform, not `FixedActor::rotation` or its footprint.

Without a duration or a movement animation, the move is instant. Unless it
has a turn time, an instant move starts its arrival animation, or else its
movement animation, at once.

When an actor arrives, a `bones_cubed::world::movement::ActorArrived`
message is written with the actor's entity in `actor`. Instant moves without
a turn time write it in the frame they are read.

```rust
use std::time::Duration;

use bevy::prelude::*;
use bones_cubed::world::logical_pos::LogicalPos;
use bones_cubed::world::movement::MoveActorTo;
use bones_cubed::world::pos::BlockFace;

fn step_east(
    actors: Query<(Entity, &LogicalPos)>,
    mut moves: MessageWriter<MoveActorTo>,
) {
    for (actor, pos) in &actors {
        let next = LogicalPos(pos.0.shift(BlockFace::East));
        moves.write(
            MoveActorTo::logical(actor, next)
                .with_animation("walk")
                .then_animation("idle")
                .transition_time(Duration::from_millis(150)),
        );
    }
}
```

While an actor moves, it carries a `bones_cubed::world::movement::ActorMovement`
component. `ActorMovement::target()` returns the target transform and
`ActorMovement::progress()` the fraction of its duration that has passed,
from 0 to 1, before easing. The component is removed when the actor arrives.
A new move for the same actor replaces the one in progress and starts from
the current transform. The replaced move never arrives, so it writes no
`ActorArrived` and does not start its arrival animation. If both moves play
the same animation, it keeps playing without restarting.

When the length comes from the animation, the move waits for the actor's
model to load before it starts. If the model has no animation with that
name, a warning is logged and the actor arrives on the next frame. A fixed
actor keeps its logical position: a move only changes its transform, and a
message that names a logical position for it logs a warning.

## Animation

`ActorAnimation` controls playback. By default the actor loops its
`default_animation`. To start on a different clip, insert
`ActorAnimation::new("walk")` yourself.

```rust
use std::time::Duration;
use bones_cubed::actor::anim::ActorAnimation;

fn on_jump(mut actors: Query<&mut ActorAnimation>) {
    for mut anim in &mut actors {
        anim.play("jump")                       // plays once by default
            .transition_time(Duration::from_millis(150));
    }
}
```

`play(name)` returns an `AnimationInstruction` with these builder methods:

| Method                  | Effect |
| ----------------------- | ------ |
| `.repeat()`             | Loop until another animation is played. |
| `.repeat_times(n)`      | Play `n` times in total. |
| `.use_model_loop()`     | Use the clip's own Blockbench loop mode (`once`, `loop` or `hold`). |
| `.transition_time(d)`   | Crossfade from the current pose over `d`. You can interrupt a crossfade; the next one starts from the pose currently shown. |

`playing()` returns the name of the target clip, including during a crossfade.
If you call `play` before the model loads, the request is applied once the
model is ready.

## Per-instance appearance

Add `ActorAppearance` to customise a single actor. To change it at runtime,
replace or remove the component. The actor keeps animating while its model is
rebuilt.

```rust
use bones_cubed::actor::scene::{
    ActorAppearance, ActorBoneEdit, ActorTextureOverlay, BoneEditMode,
};

ActorAppearance {
    overlays: vec![ActorTextureOverlay {
        texture_slot: 0,
        image: asset_server.load("placement/textures/proto-tattoo.png"),
    }],
    bone_edits: vec![ActorBoneEdit {
        target: "head".into(),
        model: asset_server.load("placement/models/proto-parts.bbmodel"),
        source_group: "hat".into(),
        mode: BoneEditMode::Extend,
        offset: Transform::IDENTITY,
    }],
}
```

### Texture overlays

Overlays are drawn over a base texture slot, in order. An overlay image must
have the **same pixel dimensions and UV layout** as the base texture it covers.
Overlays change only the texture. They do not rebuild the shared mesh.

### Bone edits

A bone edit takes the geometry of `source_group` in another `.bbmodel` and
attaches it to `target` in the actor's model. You can select either group by
its **unique name** or its **UUID**. The source pivot is aligned to the target
pivot, then `offset` (in world units) is applied.

| Mode      | Effect |
| --------- | ------ |
| `Extend`  | Add the source geometry to the target group, for example a hat on a head. |
| `Replace` | Hide all base geometry under the target and use the source instead. The target keeps its animation. Child groups in the source whose names match base groups follow those groups' animations, so a replacement arm still bends at the elbow. |

The edited actor is still a single skinned mesh with a single texture atlas.

## Example

`cargo run --example actors` shows two instances of Proto. One has a hat and a
tattoo overlay, the other has a replacement robot arm. Press **Space** to
crossfade between `idle` and `walk`.

## System sets

Variety components are installed in `PreUpdate` after Bevy's
`AssetTrackingSystems` and in `PostUpdate` for actors spawned during
`Update`. SQLite restores apply variety components as part of restoring
the actor.

`WorldSystemSets::MoveActors` runs in `Update` before
`ActorSystemSets::PlayAnimation`, so an animation a move starts plays in the
same frame.

`ActorSystemSets` runs in `Update` in this order: `BuildActorModel` →
`PrepareAnimPlayers` → `PlayAnimation`. `PrepareAnimPlayers` has no systems of
its own. Use it to order your systems after the rig is built and before
playback.

## Using Blockbench models without actors

`bones_cubed_blockbench` can be used on its own. Add `BlockbenchPlugin` and
load `.bbmodel` files as `BlockbenchModel` assets. `BlockbenchModel::joints()`
and `AnimationClip::sample_animation` give you the rig and its poses, so you
can drive them however you like.

For static geometry, `bones_cubed_blockbench::read_static_faces` reads
rest-pose faces directly from project bytes. It returns positions in Bevy
units, normals, normalized UVs, and the source texture slot for each face.
See [Custom shapes](assets.md#custom-shapes) for how block assets use these
faces with tileset textures.

## Actor varieties

Register varieties during game setup with
`bones_cubed::actor::RegisterActorVarietyExt`. An actor definition selects
one with its optional `variety` field. The field is a plain name such as
`"npc"`. The game defines the corresponding Rust components.

```rust
use bevy::prelude::*;
use bones_cubed::actor::{ActorVariety, RegisterActorVarietyExt};

#[derive(Clone, Component)]
struct Wander {
    radius: f32,
}

fn register(app: &mut App) {
    app.register_actor_variety(ActorVariety::new("living"))
        .register_actor_variety(
            ActorVariety::new("npc")
                .extends("living")
                .with(Wander { radius: 8.0 }),
        );
}
```

The variety determines which components fixed and free actors spawn with.
`with` clones a component per actor, and `with_factory` calls a factory per
actor. Ancestors are installed first, so a child can replace a component
provided by a parent.
A definition with no variety spawns without variety components. An unknown
variety, unknown parent, or inheritance cycle also spawns without variety
components and logs an error once per actor definition.

## Persisting gameplay components

Every `ActorInstance` has an `ActorUuid` component. Spawn an actor with an
explicit UUID to reuse an existing identity. Otherwise Bones³ generates one.

The [SQLite world format](worlds-and-chunks.md#saving-and-loading-sqlite-worlds)
persists registered gameplay components on actors. Derive `ActorState`
and give the component a stable name. Import the registration trait and
call `app.register_actor_state::<Health>()` during setup.

```rust
use bevy::prelude::*;
use bones_cubed::actor::{ActorState, RegisterActorStateExt};
use serde::{Deserialize, Serialize};

#[derive(Component, Default, Serialize, Deserialize, ActorState)]
#[actor_state(name = "health")]
struct Health {
    current: u32,
}

fn register(app: &mut App) {
    app.register_actor_state::<Health>();
}
```

The name is required. Registering different types with the same name
panics and identifies both types. Every registered state component present
on the actor contributes one JSON field, including components added during
play. On load, the variety provides the initial components, then every
saved field with a registered name is restored as a component. Variety
components without a saved value keep their defaults. Removing a registered
component drops its field on the next save. Fields with unregistered names
survive load and save.

In a SQLite world, an actor's first actor save inserts its row. Later actor
saves write changes to its transform or registered state. Despawning an actor
deletes its row. Chunk unloading keeps the rows for unloaded actors.
An actor restored from the file starts clean.
