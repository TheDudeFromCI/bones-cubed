//! Move actors to a new visual and logical position over time.

use std::time::Duration;

use bevy::curve::{Curve, EaseFunction};
use bevy::prelude::*;
#[cfg(feature = "render")]
use bones_cubed_actor::anim::ActorAnimation;
#[cfg(feature = "render")]
use bones_cubed_actor::asset::Actor;
#[cfg(feature = "render")]
use bones_cubed_actor::blockbench::BlockbenchModel;
use bones_cubed_actor::scene::ActorInstance;

use crate::chunk::BChunk;
use crate::fixed_actor::FixedActor;
use crate::logical_pos::LogicalPos;

/// Moves an actor to a new [`Transform`], [`LogicalPos`], or both.
///
/// The actor's logical position changes as soon as the message is read. Its
/// transform moves from where it is to the target, interpolating
/// translation, rotation and scale, over the duration from
/// [`over`](Self::over). Without a duration or a movement animation, the
/// move is instant. An [`ActorArrived`] message is written when the actor
/// arrives.
///
/// With only a transform, the logical position becomes the block that
/// contains the target translation. With only a logical position, the
/// transform keeps its rotation and scale and moves to the bottom centre of
/// that block. Give both to place the actor off the centre of its block, for
/// example on top of a half slab.
///
/// By default the actor turns to face the direction it moves in: its
/// rotation becomes a turn around +Y that takes +Z, the way an actor faces at
/// [`Quat::IDENTITY`], onto the horizontal direction of the move. It turns at
/// once as the move starts, or over [`with_turn_time`](Self::with_turn_time).
/// Use [`with_pitch_rotation`](Self::with_pitch_rotation) to also pitch it up
/// or down along the move, or [`with_fixed_rotation`](Self::with_fixed_rotation)
/// to keep the rotation of the target transform instead.
///
/// A [`FixedActor`] keeps its logical position: a move only changes its
/// transform. It turns to face its movement only when its footprint is as
/// wide along X as along Z. Otherwise its rotation is kept and a warning is
/// logged. Turning it does not change [`FixedActor::rotation`].
///
/// While the actor moves it carries an [`ActorMovement`]. A new move for the
/// same actor replaces the one in progress, starting from the current
/// transform. The replaced move never arrives.
#[derive(Debug, Clone, Message)]
pub struct MoveActorTo {
    actor: Entity,
    transform: Option<Transform>,
    logical: Option<LogicalPos>,
    duration: Option<Duration>,
    easing: EaseFunction,
    face_movement: bool,
    pitch: bool,
    turn_time: Duration,
    turn_easing: EaseFunction,
    #[cfg(feature = "render")]
    animation: Option<String>,
    #[cfg(feature = "render")]
    arrival_animation: Option<String>,
    #[cfg(feature = "render")]
    transition: Duration,
}

impl MoveActorTo {
    /// Moves an actor's transform, and its logical position to the block
    /// that contains the target translation.
    pub fn transform(actor: Entity, transform: Transform) -> Self {
        Self::new(actor, Some(transform), None)
    }

    /// Moves an actor's logical position, and its transform to the bottom
    /// centre of that block.
    pub fn logical(actor: Entity, logical: LogicalPos) -> Self {
        Self::new(actor, None, Some(logical))
    }

    /// Moves an actor's transform and logical position to separate targets.
    pub fn both(actor: Entity, transform: Transform, logical: LogicalPos) -> Self {
        Self::new(actor, Some(transform), Some(logical))
    }

    fn new(actor: Entity, transform: Option<Transform>, logical: Option<LogicalPos>) -> Self {
        Self {
            actor,
            transform,
            logical,
            duration: None,
            easing: EaseFunction::Linear,
            face_movement: true,
            pitch: false,
            turn_time: Duration::ZERO,
            turn_easing: EaseFunction::Linear,
            #[cfg(feature = "render")]
            animation: None,
            #[cfg(feature = "render")]
            arrival_animation: None,
            #[cfg(feature = "render")]
            transition: Duration::ZERO,
        }
    }

    /// Moves the transform over `duration`. Zero is instant.
    #[must_use]
    pub fn over(mut self, duration: Duration) -> Self {
        self.duration = Some(duration);
        self
    }

    /// Shapes the move with an easing curve. The default is
    /// [`EaseFunction::Linear`].
    #[must_use]
    pub fn with_easing(mut self, easing: EaseFunction) -> Self {
        self.easing = easing;
        self
    }

    /// Keeps the actor from turning to face the direction it moves in. Its
    /// rotation moves to the target transform's rotation, or stays as it is
    /// when the target is only a logical position.
    #[must_use]
    pub fn with_fixed_rotation(mut self) -> Self {
        self.face_movement = false;
        self
    }

    /// Faces the full direction of the move, pitching the actor up or down
    /// when it moves vertically, instead of only turning it around +Y. A move
    /// straight up or down keeps the actor's current turn around +Y. Has no
    /// effect with [`with_fixed_rotation`](Self::with_fixed_rotation).
    #[must_use]
    pub fn with_pitch_rotation(mut self) -> Self {
        self.pitch = true;
        self
    }

    /// Turns the actor to face its movement over `duration` instead of at
    /// once, spinning the shortest way. The turn starts with the move and
    /// can outlast it: the actor arrives when it has both moved and turned.
    /// Zero, the default, turns at once. Has no effect with
    /// [`with_fixed_rotation`](Self::with_fixed_rotation).
    #[must_use]
    pub fn with_turn_time(mut self, duration: Duration) -> Self {
        self.turn_time = duration;
        self
    }

    /// Shapes a gradual turn from [`with_turn_time`](Self::with_turn_time)
    /// with an easing curve. The default is [`EaseFunction::Linear`].
    #[must_use]
    pub fn with_turn_easing(mut self, easing: EaseFunction) -> Self {
        self.turn_easing = easing;
        self
    }

    /// Loops the named animation while the actor moves. Without
    /// [`over`](Self::over), the move lasts one play of the animation.
    /// Without [`then_animation`](Self::then_animation), it keeps playing
    /// after the actor arrives.
    #[cfg(feature = "render")]
    #[must_use]
    pub fn with_animation(mut self, animation: impl Into<String>) -> Self {
        self.animation = Some(animation.into());
        self
    }

    /// Loops the named animation once the actor arrives.
    #[cfg(feature = "render")]
    #[must_use]
    pub fn then_animation(mut self, animation: impl Into<String>) -> Self {
        self.arrival_animation = Some(animation.into());
        self
    }

    /// Crossfades into the movement and arrival animations over `duration`,
    /// for example from `idle` into `walk`. The default is zero, an
    /// immediate switch.
    #[cfg(feature = "render")]
    #[must_use]
    pub fn transition_time(mut self, duration: Duration) -> Self {
        self.transition = duration;
        self
    }

    /// The actor to move.
    pub fn actor(&self) -> Entity {
        self.actor
    }
}

/// Written when an actor moved by [`MoveActorTo`] reaches its target,
/// including after an instant move.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Message)]
pub struct ActorArrived {
    /// The actor that arrived.
    pub actor: Entity,
}

/// A move in progress, added by [`MoveActorTo`] and removed when the actor
/// arrives.
#[derive(Debug, Component)]
pub struct ActorMovement {
    from: Transform,
    to: Transform,
    /// `None` until the length of the animation is known.
    duration: Option<f32>,
    elapsed: f32,
    easing: EaseFunction,
    /// How long a gradual turn to face the movement takes.
    turn: Option<f32>,
    turn_easing: EaseFunction,
    #[cfg(feature = "render")]
    animation: Option<String>,
    #[cfg(feature = "render")]
    arrival: Option<String>,
    #[cfg(feature = "render")]
    transition: Duration,
}

impl ActorMovement {
    /// The transform the actor arrives at.
    pub fn target(&self) -> &Transform {
        &self.to
    }

    /// The fraction of the move's duration that has passed, from 0 to 1,
    /// before easing. Zero while the duration waits for the animation to
    /// load.
    pub fn progress(&self) -> f32 {
        match self.duration {
            Some(duration) if duration > 0.0 => (self.elapsed / duration).min(1.0),
            Some(_) => 1.0,
            None => 0.0,
        }
    }

    /// The fraction of a gradual turn that has passed, from 0 to 1. One
    /// without a gradual turn.
    fn turn_progress(&self) -> f32 {
        match self.turn {
            Some(turn) if turn > 0.0 => (self.elapsed / turn).min(1.0),
            _ => 1.0,
        }
    }

    fn finished(&self) -> bool {
        self.progress() >= 1.0 && self.turn_progress() >= 1.0
    }

    fn sample(&self) -> Transform {
        let t = self.easing.sample_clamped(self.progress());
        let turn = if self.turn.is_some() {
            self.turn_easing.sample_clamped(self.turn_progress())
        } else {
            t
        };
        Transform {
            translation: self.from.translation.lerp(self.to.translation, t),
            rotation: self.from.rotation.slerp(self.to.rotation, turn),
            scale: self.from.scale.lerp(self.to.scale, t),
        }
    }
}

#[cfg(feature = "render")]
type Animation<'a> = Option<Mut<'a, ActorAnimation>>;
#[cfg(not(feature = "render"))]
type Animation<'a> = ();

type MovedActor<'a> = (
    &'a mut Transform,
    Option<&'a ChildOf>,
    Option<&'a mut LogicalPos>,
    Option<&'a FixedActor>,
    Animation<'a>,
);

/// The world-space offset of an actor's local translation: its parent
/// chunk's position, if it is a child of a chunk.
fn chunk_offset(parent: Option<&ChildOf>, chunks: &Query<&BChunk>) -> Vec3 {
    parent
        .and_then(|parent| chunks.get(parent.parent()).ok())
        .map_or(Vec3::ZERO, |chunk| chunk.pos().as_vec3() * 16.0)
}

/// The rotation that faces an actor along `step`. Without `pitch`, only the
/// horizontal part of the step counts. `None` if there is nothing to face.
fn facing(step: Vec3, current: Quat, pitch: bool) -> Option<Quat> {
    const EPSILON: f32 = 1e-8;
    let horizontal = step.xz().length_squared() > EPSILON;
    let yaw = if horizontal {
        step.x.atan2(step.z)
    } else if pitch && step.y.abs() > EPSILON.sqrt() {
        // Straight up or down: keep the current heading.
        current.to_euler(EulerRot::YXZ).0
    } else {
        return None;
    };
    // A positive turn around +X takes +Z down, so climbing is negative.
    let pitch = if pitch {
        -step.y.atan2(step.xz().length())
    } else {
        0.0
    };
    Some(Quat::from_euler(EulerRot::YXZ, yaw, pitch, 0.0))
}

/// Loops an animation, unless it is already the one playing.
#[cfg(feature = "render")]
fn loop_animation(animation: &mut ActorAnimation, name: &str, transition: Duration) {
    if animation.playing() != name {
        animation
            .play(name.to_owned())
            .repeat()
            .transition_time(transition);
    }
}

pub(super) fn start_actor_moves(
    mut messages: MessageReader<MoveActorTo>,
    mut actors: Query<MovedActor, With<ActorInstance>>,
    chunks: Query<&BChunk>,
    mut arrived: MessageWriter<ActorArrived>,
    mut commands: Commands,
) {
    for message in messages.read() {
        let Ok((mut transform, parent, logical, fixed, animation)) = actors.get_mut(message.actor)
        else {
            warn!("Cannot move {}: it is not an actor", message.actor);
            continue;
        };
        let offset = chunk_offset(parent, &chunks);
        let mut target = match (message.transform, message.logical) {
            (Some(target), _) => target,
            (None, Some(logical)) => Transform {
                translation: logical.bottom_center() - offset,
                ..*transform
            },
            (None, None) => *transform,
        };

        if fixed.is_some() {
            if message.logical.is_some() {
                warn!(
                    "Cannot change the logical position of fixed actor {}",
                    message.actor
                );
            }
        } else {
            let new_logical = message
                .logical
                .unwrap_or_else(|| LogicalPos::containing(target.translation + offset));
            match logical {
                Some(mut logical) => {
                    logical.set_if_neq(new_logical);
                }
                None => {
                    commands.entity(message.actor).insert(new_logical);
                }
            }
        }

        let mut turn = None;
        if message.face_movement
            && let Some(facing) = facing(
                target.translation - transform.translation,
                transform.rotation,
                message.pitch,
            )
        {
            if let Some(fixed) = fixed.filter(|fixed| fixed.size().x != fixed.size().z) {
                warn!(
                    "Fixed actor {} cannot turn to face its movement: its footprint is {}x{} along X and Z",
                    message.actor,
                    fixed.size().x,
                    fixed.size().z
                );
            } else if message.turn_time.is_zero() {
                target.rotation = facing;
                transform.rotation = facing;
            } else {
                target.rotation = facing;
                turn = Some(message.turn_time.as_secs_f32());
            }
        }

        #[cfg(feature = "render")]
        let mut animation = animation;
        #[cfg(not(feature = "render"))]
        let () = animation;

        #[cfg(feature = "render")]
        let duration = match (message.duration, &message.animation) {
            (Some(duration), _) => Some(Some(duration.as_secs_f32())),
            (None, Some(_)) => Some(None),
            (None, None) => None,
        };
        #[cfg(not(feature = "render"))]
        let duration = message
            .duration
            .map(|duration| Some(duration.as_secs_f32()));

        // An instant move still waits for a gradual turn.
        let duration = duration.or(turn.map(|_| Some(0.0)));
        let Some(duration) = duration.filter(|duration| *duration != Some(0.0) || turn.is_some())
        else {
            transform.set_if_neq(target);
            commands.entity(message.actor).remove::<ActorMovement>();
            #[cfg(feature = "render")]
            if let Some(animation) = &mut animation {
                if let Some(name) = message
                    .arrival_animation
                    .as_ref()
                    .or(message.animation.as_ref())
                {
                    loop_animation(animation, name, message.transition);
                }
            }
            arrived.write(ActorArrived {
                actor: message.actor,
            });
            continue;
        };

        #[cfg(feature = "render")]
        if let (Some(animation), Some(name)) = (&mut animation, &message.animation) {
            loop_animation(animation, name, message.transition);
        }

        let movement = ActorMovement {
            from: *transform,
            to: target,
            duration,
            elapsed: 0.0,
            easing: message.easing,
            turn,
            turn_easing: message.turn_easing,
            #[cfg(feature = "render")]
            animation: message.animation.clone(),
            #[cfg(feature = "render")]
            arrival: message.arrival_animation.clone(),
            #[cfg(feature = "render")]
            transition: message.transition,
        };
        // An instant move arrives now, but turns over time.
        if duration == Some(0.0) {
            transform.set_if_neq(movement.sample());
        }
        commands.entity(message.actor).insert(movement);
    }
}

#[cfg(feature = "render")]
type ArrivingActor<'a> = (
    Entity,
    &'a mut ActorMovement,
    &'a mut Transform,
    &'a ActorInstance,
    Option<&'a mut ActorAnimation>,
);
#[cfg(not(feature = "render"))]
type ArrivingActor<'a> = (Entity, &'a mut ActorMovement, &'a mut Transform);

pub(super) fn move_actors(
    // Apps without a clock, such as some tests, never advance moves.
    time: Option<Res<Time>>,
    mut actors: Query<ArrivingActor>,
    #[cfg(feature = "render")] definitions: Option<Res<Assets<Actor>>>,
    #[cfg(feature = "render")] models: Option<Res<Assets<BlockbenchModel>>>,
    mut arrived: MessageWriter<ActorArrived>,
    mut commands: Commands,
) {
    let Some(time) = time else {
        return;
    };
    #[cfg(feature = "render")]
    let length = |instance: &ActorInstance, name: &str| -> Option<f32> {
        let definition = definitions.as_ref()?.get(&instance.0)?;
        let model = models.as_ref()?.get(definition.model())?;
        Some(model.clip(name).map_or(0.0, |clip| clip.duration()))
    };

    for item in &mut actors {
        #[cfg(feature = "render")]
        let (entity, mut movement, mut transform, instance, animation) = item;
        #[cfg(not(feature = "render"))]
        let (entity, mut movement, mut transform) = item;

        #[cfg(feature = "render")]
        if movement.duration.is_none() {
            let name = movement.animation.as_deref().unwrap_or_default();
            // Wait until the model loads to learn the animation's length.
            let Some(length) = length(instance, name) else {
                continue;
            };
            movement.duration = Some(length);
        }

        movement.elapsed += time.delta_secs();
        transform.set_if_neq(movement.sample());
        if !movement.finished() {
            continue;
        }
        commands.entity(entity).remove::<ActorMovement>();
        #[cfg(feature = "render")]
        if let (Some(mut animation), Some(name)) = (animation, &movement.arrival) {
            loop_animation(&mut animation, name, movement.transition);
        }
        arrived.write(ActorArrived { actor: entity });
    }
}

#[cfg(test)]
mod tests {
    use bones_cubed_block::asset::Block;

    use super::*;
    use crate::pos::{ChunkPos, LocalPos};

    fn app() -> App {
        let mut app = App::new();
        app.init_resource::<Time>()
            .add_message::<MoveActorTo>()
            .add_message::<ActorArrived>()
            .add_systems(Update, (move_actors, start_actor_moves).chain());
        #[cfg(feature = "render")]
        app.init_resource::<Assets<Actor>>()
            .init_resource::<Assets<BlockbenchModel>>();
        app
    }

    fn step(app: &mut App, seconds: f32) {
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(Duration::from_secs_f32(seconds));
        app.update();
    }

    fn send(app: &mut App, message: MoveActorTo) {
        app.world_mut().write_message(message);
    }

    fn actor(app: &mut App, bundle: impl Bundle) -> Entity {
        app.world_mut()
            .spawn((
                ActorInstance(Handle::default()),
                LogicalPos::default(),
                bundle,
            ))
            .id()
    }

    fn arrivals(app: &mut App) -> Vec<Entity> {
        app.world_mut()
            .resource_mut::<Messages<ActorArrived>>()
            .drain()
            .map(|arrived| arrived.actor)
            .collect()
    }

    #[test]
    fn easing_shapes_the_move_and_arrival_is_reported() {
        let mut app = app();
        let actor = actor(&mut app, Transform::from_xyz(0.5, 0.0, 0.5));
        send(
            &mut app,
            MoveActorTo::logical(actor, LogicalPos::new(4, 0, 0))
                .over(Duration::from_secs(1))
                .with_easing(EaseFunction::QuadraticIn),
        );
        step(&mut app, 0.5);
        assert!(arrivals(&mut app).is_empty());
        step(&mut app, 0.5);
        // A quarter of the way, not half, at the midpoint.
        let x = app.world().get::<Transform>(actor).unwrap().translation.x;
        assert!((x - 1.5).abs() < 1e-5, "{x}");
        assert!(arrivals(&mut app).is_empty());
        step(&mut app, 0.5);
        assert_eq!(arrivals(&mut app), [actor]);
        assert!(app.world().get::<ActorMovement>(actor).is_none());

        send(
            &mut app,
            MoveActorTo::logical(actor, LogicalPos::new(0, 0, 0)),
        );
        step(&mut app, 0.1);
        assert_eq!(arrivals(&mut app), [actor]);
    }

    fn facing(app: &App, actor: Entity) -> Vec3 {
        app.world().get::<Transform>(actor).unwrap().rotation * Vec3::Z
    }

    #[test]
    fn actors_turn_to_face_their_movement() {
        let mut app = app();
        let actor = actor(&mut app, Transform::from_xyz(0.5, 0.0, 0.5));
        send(
            &mut app,
            MoveActorTo::logical(actor, LogicalPos::new(4, 0, 0)).over(Duration::from_secs(1)),
        );
        // The actor turns as the move starts.
        step(&mut app, 0.1);
        assert!(facing(&app, actor).abs_diff_eq(Vec3::X, 1e-5));
        step(&mut app, 1.0);
        assert!(facing(&app, actor).abs_diff_eq(Vec3::X, 1e-5));

        // A transform target's rotation is replaced by the facing.
        let target = Transform::from_xyz(4.5, 0.0, -2.5).with_rotation(Quat::from_rotation_x(1.0));
        send(&mut app, MoveActorTo::transform(actor, target));
        step(&mut app, 0.1);
        assert!(facing(&app, actor).abs_diff_eq(-Vec3::Z, 1e-5));

        // With pitch locked, moving straight up or down keeps the rotation.
        send(
            &mut app,
            MoveActorTo::logical(actor, LogicalPos::new(4, 5, -3)),
        );
        step(&mut app, 0.1);
        assert!(facing(&app, actor).abs_diff_eq(-Vec3::Z, 1e-5));

        // A fixed rotation keeps the current rotation for a logical target.
        send(
            &mut app,
            MoveActorTo::logical(actor, LogicalPos::new(9, 5, -3)).with_fixed_rotation(),
        );
        step(&mut app, 0.1);
        assert!(facing(&app, actor).abs_diff_eq(-Vec3::Z, 1e-5));
    }

    #[test]
    fn pitch_rotation_faces_vertical_movement() {
        let mut app = app();
        let actor = actor(&mut app, Transform::from_xyz(0.5, 0.0, 0.5));
        // Up and east at 45 degrees.
        send(
            &mut app,
            MoveActorTo::transform(actor, Transform::from_xyz(2.5, 2.0, 0.5)).with_pitch_rotation(),
        );
        step(&mut app, 0.1);
        let expected = Vec3::new(1.0, 1.0, 0.0).normalize();
        assert!(
            facing(&app, actor).abs_diff_eq(expected, 1e-5),
            "{}",
            facing(&app, actor)
        );
        // No roll: the actor's right side stays level.
        let rotation = app.world().get::<Transform>(actor).unwrap().rotation;
        assert!((rotation * Vec3::X).y.abs() < 1e-5);

        // Straight down keeps the heading east.
        send(
            &mut app,
            MoveActorTo::transform(actor, Transform::from_xyz(2.5, 0.0, 0.5)).with_pitch_rotation(),
        );
        step(&mut app, 0.1);
        let rotation = app.world().get::<Transform>(actor).unwrap().rotation;
        assert!((rotation * Vec3::Z).abs_diff_eq(-Vec3::Y, 1e-5));
        assert!((rotation * Vec3::Y).abs_diff_eq(Vec3::X, 1e-5));
    }

    #[test]
    fn moves_without_a_duration_are_instant() {
        let mut app = app();
        let actor = actor(&mut app, Transform::from_xyz(0.5, 0.0, 0.5));
        let target = Transform::from_xyz(3.5, 1.5, -0.5)
            .with_rotation(Quat::from_rotation_x(0.5))
            .with_scale(Vec3::splat(2.0));
        send(
            &mut app,
            MoveActorTo::transform(actor, target).with_fixed_rotation(),
        );
        step(&mut app, 0.1);
        let world = app.world();
        assert_eq!(world.get::<Transform>(actor), Some(&target));
        assert_eq!(
            world.get::<LogicalPos>(actor),
            Some(&LogicalPos::new(3, 1, -1))
        );
        assert!(world.get::<ActorMovement>(actor).is_none());
    }

    #[test]
    fn timed_moves_snap_the_logical_position_and_lerp_the_transform() {
        let mut app = app();
        let start = Transform::from_xyz(0.5, 0.0, 0.5);
        let actor = actor(&mut app, start);
        send(
            &mut app,
            MoveActorTo::logical(actor, LogicalPos::new(4, 0, 0)).over(Duration::from_secs(1)),
        );
        step(&mut app, 0.25);
        let world = app.world();
        assert_eq!(
            world.get::<LogicalPos>(actor),
            Some(&LogicalPos::new(4, 0, 0))
        );
        assert_eq!(
            world.get::<Transform>(actor).unwrap().translation,
            start.translation
        );
        assert_eq!(world.get::<ActorMovement>(actor).unwrap().progress(), 0.0);

        step(&mut app, 0.25);
        let x = |app: &App| app.world().get::<Transform>(actor).unwrap().translation.x;
        assert!((x(&app) - 1.5).abs() < 1e-5);
        step(&mut app, 0.5);
        assert!((x(&app) - 3.5).abs() < 1e-5);
        step(&mut app, 0.5);
        assert_eq!(
            app.world().get::<Transform>(actor).unwrap().translation,
            Vec3::new(4.5, 0.0, 0.5)
        );
        assert!(app.world().get::<ActorMovement>(actor).is_none());
    }

    #[test]
    fn both_targets_can_differ_and_chunk_children_move_in_world_blocks() {
        let mut app = app();
        let chunk = app
            .world_mut()
            .spawn(BChunk::new(
                ChunkPos::new(1, 0, 0),
                Handle::<Block>::default(),
            ))
            .id();
        let actor = actor(
            &mut app,
            (ChildOf(chunk), Transform::from_xyz(0.5, 0.0, 0.5)),
        );

        // Standing on a half slab in block (17, 0, 2).
        let on_slab = Transform::from_xyz(1.5, 0.5, 2.5);
        let cell = LogicalPos::new(17, 0, 2);
        send(
            &mut app,
            MoveActorTo::both(actor, on_slab, cell).with_fixed_rotation(),
        );
        step(&mut app, 0.1);
        assert_eq!(app.world().get::<Transform>(actor), Some(&on_slab));
        assert_eq!(app.world().get::<LogicalPos>(actor), Some(&cell));

        send(
            &mut app,
            MoveActorTo::logical(actor, LogicalPos::new(20, 3, 4)),
        );
        step(&mut app, 0.1);
        assert_eq!(
            app.world().get::<Transform>(actor).unwrap().translation,
            Vec3::new(4.5, 3.0, 4.5)
        );

        send(
            &mut app,
            MoveActorTo::transform(actor, Transform::from_xyz(2.5, 0.0, 0.5)),
        );
        step(&mut app, 0.1);
        assert_eq!(
            app.world().get::<LogicalPos>(actor),
            Some(&LogicalPos::new(18, 0, 0))
        );
    }

    #[test]
    fn a_new_move_replaces_the_one_in_progress() {
        let mut app = app();
        let actor = actor(&mut app, Transform::from_xyz(0.5, 0.0, 0.5));
        send(
            &mut app,
            MoveActorTo::logical(actor, LogicalPos::new(8, 0, 0)).over(Duration::from_secs(1)),
        );
        step(&mut app, 0.5);
        step(&mut app, 0.5);
        send(
            &mut app,
            MoveActorTo::logical(actor, LogicalPos::new(0, 0, 2)),
        );
        step(&mut app, 0.1);
        assert_eq!(
            app.world().get::<Transform>(actor).unwrap().translation,
            Vec3::new(0.5, 0.0, 2.5)
        );
        assert!(app.world().get::<ActorMovement>(actor).is_none());
        step(&mut app, 1.0);
        assert_eq!(
            app.world().get::<Transform>(actor).unwrap().translation,
            Vec3::new(0.5, 0.0, 2.5)
        );
    }

    fn fixed_actor(app: &mut App, size: UVec3) -> Entity {
        app.world_mut()
            .spawn((
                ActorInstance(Handle::default()),
                LogicalPos::new(1, 2, 3),
                FixedActor::new_for_test(LocalPos::new(1, 2, 3), size),
                Transform::from_xyz(1.5, 2.0, 3.5),
            ))
            .id()
    }

    #[test]
    fn fixed_actors_keep_their_logical_position() {
        let mut app = app();
        let actor = fixed_actor(&mut app, UVec3::ONE);
        let target = Transform::from_xyz(1.5, 2.25, 3.5);
        send(
            &mut app,
            MoveActorTo::both(actor, target, LogicalPos::new(9, 9, 9)),
        );
        step(&mut app, 0.1);
        assert_eq!(app.world().get::<Transform>(actor), Some(&target));
        assert_eq!(
            app.world().get::<LogicalPos>(actor),
            Some(&LogicalPos::new(1, 2, 3))
        );
    }

    #[test]
    fn fixed_actors_turn_only_with_a_square_footprint() {
        let mut app = app();
        let square = fixed_actor(&mut app, UVec3::new(1, 2, 1));
        let wide = fixed_actor(&mut app, UVec3::new(2, 1, 1));
        for actor in [square, wide] {
            send(
                &mut app,
                MoveActorTo::transform(actor, Transform::from_xyz(2.5, 2.0, 3.5)),
            );
        }
        step(&mut app, 0.1);
        assert!(facing(&app, square).abs_diff_eq(Vec3::X, 1e-5));
        assert!(facing(&app, wide).abs_diff_eq(Vec3::Z, 1e-5));
        assert_eq!(
            app.world().get::<Transform>(wide).unwrap().translation,
            Vec3::new(2.5, 2.0, 3.5)
        );
    }

    #[test]
    fn turn_easing_shapes_the_turn() {
        let mut app = app();
        let actor = actor(&mut app, Transform::from_xyz(0.5, 0.0, 0.5));
        send(
            &mut app,
            MoveActorTo::logical(actor, LogicalPos::new(4, 0, 0))
                .over(Duration::from_secs(1))
                .with_turn_time(Duration::from_secs(1))
                .with_turn_easing(EaseFunction::QuadraticIn),
        );
        step(&mut app, 0.5);
        step(&mut app, 0.5);
        // A quarter of the 90 degree turn at the midpoint.
        let angle = std::f32::consts::FRAC_PI_8;
        let expected = Vec3::new(angle.sin(), 0.0, angle.cos());
        assert!(
            facing(&app, actor).abs_diff_eq(expected, 1e-5),
            "{}",
            facing(&app, actor)
        );
        step(&mut app, 0.5);
        assert!(facing(&app, actor).abs_diff_eq(Vec3::X, 1e-5));
    }

    #[test]
    fn turns_can_take_time() {
        let mut app = app();
        let actor = actor(&mut app, Transform::from_xyz(0.5, 0.0, 0.5));
        send(
            &mut app,
            MoveActorTo::logical(actor, LogicalPos::new(4, 0, 0))
                .over(Duration::from_secs(1))
                .with_turn_time(Duration::from_millis(500)),
        );
        step(&mut app, 0.25);
        assert!(facing(&app, actor).abs_diff_eq(Vec3::Z, 1e-5));
        step(&mut app, 0.25);
        let halfway = Vec3::new(1.0, 0.0, 1.0).normalize();
        assert!(facing(&app, actor).abs_diff_eq(halfway, 1e-5));
        step(&mut app, 0.25);
        assert!(facing(&app, actor).abs_diff_eq(Vec3::X, 1e-5));
        step(&mut app, 0.5);
        assert_eq!(arrivals(&mut app), [actor]);

        // An instant move arrives at once but turns over time, and reports
        // its arrival when the turn ends.
        send(
            &mut app,
            MoveActorTo::logical(actor, LogicalPos::new(4, 0, -3))
                .with_turn_time(Duration::from_millis(500)),
        );
        step(&mut app, 0.1);
        let transform = *app.world().get::<Transform>(actor).unwrap();
        assert_eq!(transform.translation, Vec3::new(4.5, 0.0, -2.5));
        assert!(facing(&app, actor).abs_diff_eq(Vec3::X, 1e-5));
        assert!(arrivals(&mut app).is_empty());
        step(&mut app, 0.25);
        assert!(arrivals(&mut app).is_empty());
        step(&mut app, 0.25);
        assert!(facing(&app, actor).abs_diff_eq(-Vec3::Z, 1e-5));
        assert_eq!(arrivals(&mut app), [actor]);
    }
}
