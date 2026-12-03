use std::time::Duration;

use bevy::animation::RepeatAnimation;
use bevy::prelude::*;
use bones_cubed_blockbench::{AnimationLoop, BlockbenchModel, BonePose};

use crate::scene::ActorModelState;

/// Controls the named animations on an actor instance.
#[derive(Debug, Component, Default, Reflect)]
#[reflect(Component)]
#[type_path = "bones_cubed::actor::anim"]
pub struct ActorAnimation {
    default_animation: Option<String>,
    playing: String,
    to_play: Option<AnimationInstruction>,
    #[reflect(ignore)]
    playback: Playback,
}

impl ActorAnimation {
    /// Starts the actor with a specific animation looping indefinitely.
    /// Without this override the actor uses its `.actor` default animation.
    pub fn new(default_animation: impl Into<String>) -> Self {
        let name = default_animation.into();
        Self {
            playing: name.clone(),
            default_animation: Some(name),
            ..default()
        }
    }

    /// The current destination clip, including during a crossfade.
    pub fn playing(&self) -> &str {
        &self.playing
    }

    /// Queues an animation from its start. It plays once by default.
    /// Requests made before the model loads are applied once it is ready.
    pub fn play(&mut self, anim: impl Into<String>) -> &mut AnimationInstruction {
        self.to_play.insert(AnimationInstruction {
            animation_name: anim.into(),
            ..default()
        })
    }
}

/// Playback settings for a queued animation.
#[derive(Debug, Default, Clone, PartialEq, Eq, Reflect)]
#[type_path = "bones_cubed::actor::anim"]
pub struct AnimationInstruction {
    animation_name: String,
    mode: PlaybackMode,
    transition: Duration,
}

impl AnimationInstruction {
    /// Loops the clip until another animation is played.
    pub fn repeat(&mut self) -> &mut Self {
        self.mode = PlaybackMode::Repeat(RepeatAnimation::Forever);
        self
    }

    /// Plays the clip a total of `times` times.
    pub fn repeat_times(&mut self, times: u32) -> &mut Self {
        self.mode = PlaybackMode::Repeat(RepeatAnimation::Count(times));
        self
    }

    /// Uses the clip's authored Blockbench once, hold, or loop mode.
    pub fn use_model_loop(&mut self) -> &mut Self {
        self.mode = PlaybackMode::Authored;
        self
    }

    /// Crossfades from the current pose to the queued clip over `duration`.
    /// Interrupting a fade starts the next fade from the displayed pose.
    pub fn transition_time(&mut self, duration: Duration) -> &mut Self {
        self.transition = duration;
        self
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Reflect)]
enum PlaybackMode {
    Repeat(RepeatAnimation),
    Authored,
}

impl Default for PlaybackMode {
    fn default() -> Self {
        Self::Repeat(RepeatAnimation::Never)
    }
}

#[derive(Debug, Default)]
struct Playback {
    model: Option<AssetId<BlockbenchModel>>,
    render_root: Option<Entity>,
    current: Option<ClipPlayer>,
    fade: Option<Fade>,
    pose: Vec<BonePose>,
    scratch: Vec<BonePose>,
}

#[derive(Debug)]
struct ClipPlayer {
    name: String,
    elapsed: f64,
    mode: PlaybackMode,
}

impl ClipPlayer {
    fn new(name: String, mode: PlaybackMode) -> Self {
        Self {
            name,
            elapsed: 0.0,
            mode,
        }
    }

    fn advance(&mut self, seconds: f64) {
        self.elapsed += seconds;
    }

    fn sample(&self, model: &BlockbenchModel, output: &mut Vec<BonePose>) {
        if let Some(clip) = model.clip(&self.name) {
            let duration = f64::from(clip.duration());
            let repeat = match self.mode {
                PlaybackMode::Repeat(repeat) => repeat,
                PlaybackMode::Authored if clip.loop_mode() == AnimationLoop::Loop => {
                    RepeatAnimation::Forever
                }
                PlaybackMode::Authored
                    if clip.loop_mode() == AnimationLoop::Once && self.elapsed > duration =>
                {
                    bind_pose(model, output);
                    return;
                }
                PlaybackMode::Authored => RepeatAnimation::Never,
            };
            let time = if duration == 0.0 {
                0.0
            } else {
                match repeat {
                    RepeatAnimation::Never => self.elapsed.min(duration),
                    RepeatAnimation::Forever => self.elapsed % duration,
                    RepeatAnimation::Count(times) => {
                        if self.elapsed < duration * f64::from(times.max(1)) {
                            self.elapsed % duration
                        } else {
                            duration
                        }
                    }
                }
            };
            model.sample_animation(&self.name, time as f32, output);
        } else {
            bind_pose(model, output);
        }
    }
}

#[derive(Debug)]
struct Fade {
    source: FadeSource,
    duration: f64,
    elapsed: f64,
}

#[derive(Debug)]
enum FadeSource {
    BindPose,
    Clip(ClipPlayer),
    Pose(Vec<BonePose>),
}

impl Playback {
    fn start(&mut self, instruction: AnimationInstruction) {
        self.fade = if instruction.transition.is_zero() {
            None
        } else {
            let source = if self.fade.is_some() {
                FadeSource::Pose(self.pose.clone())
            } else {
                self.current
                    .take()
                    .map_or(FadeSource::BindPose, FadeSource::Clip)
            };
            Some(Fade {
                source,
                duration: instruction.transition.as_secs_f64(),
                elapsed: 0.0,
            })
        };
        self.current = Some(ClipPlayer::new(
            instruction.animation_name,
            instruction.mode,
        ));
    }

    fn sample(&mut self, model: &BlockbenchModel, delta: f64) {
        if let Some(current) = &mut self.current {
            current.advance(delta);
            current.sample(model, &mut self.pose);
        } else {
            bind_pose(model, &mut self.pose);
        }
        let Some(fade) = &mut self.fade else { return };
        fade.elapsed += delta;
        if fade.elapsed >= fade.duration {
            self.fade = None;
            return;
        }
        let source = match &mut fade.source {
            FadeSource::Pose(pose) => pose,
            FadeSource::Clip(clip) => {
                clip.advance(delta);
                clip.sample(model, &mut self.scratch);
                &self.scratch
            }
            FadeSource::BindPose => {
                bind_pose(model, &mut self.scratch);
                &self.scratch
            }
        };
        let fraction = (fade.elapsed / fade.duration) as f32;
        for (index, target) in self.pose.iter_mut().enumerate() {
            *target = source
                .get(index)
                .copied()
                .unwrap_or(BonePose::IDENTITY)
                .interpolate(*target, fraction);
        }
    }
}

fn bind_pose(model: &BlockbenchModel, output: &mut Vec<BonePose>) {
    output.clear();
    output.resize(model.joints().len(), BonePose::IDENTITY);
}

pub(super) fn play_animation(
    models: Res<Assets<BlockbenchModel>>,
    time: Res<Time>,
    mut actors: Query<(Entity, &mut ActorAnimation, &ActorModelState)>,
    mut joints: Query<&mut Transform>,
) {
    for (entity, mut controller, state) in &mut actors {
        let Some(render) = &state.current else {
            continue;
        };
        let Some(model) = models.get(&render.model) else {
            continue;
        };
        let controller = controller.bypass_change_detection();
        let playback = &mut controller.playback;
        let mut delta = time.delta_secs_f64();
        if playback.model != Some(render.model.id()) {
            *playback = Playback {
                model: Some(render.model.id()),
                ..default()
            };
            controller.playing.clear();
            let requested = controller.default_animation.as_deref();
            if let Some(name) = requested
                && model.clip(name).is_none()
            {
                warn!("Actor {entity}: no Blockbench animation named {name:?}");
            }
            if let Some(name) = requested
                .filter(|name| model.clip(name).is_some())
                .or(render.default_animation.as_deref())
            {
                if model.clip(name).is_some() {
                    controller.playing = name.to_owned();
                    playback.current = Some(ClipPlayer::new(
                        name.to_owned(),
                        PlaybackMode::Repeat(RepeatAnimation::Forever),
                    ));
                } else {
                    warn!("Actor {entity}: no default Blockbench animation named {name:?}");
                }
            }
            delta = 0.0;
        }
        if let Some(instruction) = controller.to_play.take() {
            if model.clip(&instruction.animation_name).is_some() {
                controller.playing.clone_from(&instruction.animation_name);
                playback.start(instruction);
                delta = 0.0;
            } else {
                warn!(
                    "Actor {entity}: no Blockbench animation named {:?}",
                    instruction.animation_name
                );
            }
        }
        if playback.current.is_none() && playback.render_root == Some(render.root) {
            continue;
        }
        playback.render_root = Some(render.root);
        playback.sample(model, delta);
        for (&joint, definition) in render.entities.iter().zip(render.joints.iter()) {
            if let Some(index) = definition.animation_bone
                && let Ok(mut transform) = joints.get_mut(joint)
            {
                let pose = playback
                    .pose
                    .get(index)
                    .copied()
                    .unwrap_or(BonePose::IDENTITY);
                transform.set_if_neq(pose.apply(definition.rest));
            }
        }
    }
}
