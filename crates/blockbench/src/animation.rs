use std::collections::{BTreeMap, HashMap, HashSet};

use bevy::prelude::*;
use serde::Deserialize;

use crate::expression::{RawNumber, Scalar};
use crate::geometry::{Bone, rotation};
use crate::{BlockbenchError, BlockbenchModel, UNITS_PER_BLOCK, invalid};

/// The authored behavior when a clip reaches its end.
#[derive(Clone, Copy, Debug, Default, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum AnimationLoop {
    #[default]
    Once,
    Loop,
    Hold,
}

/// The animation's translation, rotation and scale relative to a joint's rest
/// pose.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct BonePose {
    pub translation: Vec3,
    pub rotation: Quat,
    pub scale: Vec3,
}

impl BonePose {
    pub const IDENTITY: Self = Self {
        translation: Vec3::ZERO,
        rotation: Quat::IDENTITY,
        scale: Vec3::ONE,
    };

    pub fn interpolate(self, other: Self, fraction: f32) -> Self {
        Self {
            translation: self.translation.lerp(other.translation, fraction),
            rotation: self.rotation.slerp(other.rotation, fraction),
            scale: self.scale.lerp(other.scale, fraction),
        }
    }

    pub fn apply(self, rest: Transform) -> Transform {
        Transform {
            translation: rest.translation + self.translation,
            rotation: rest.rotation * self.rotation,
            scale: rest.scale * self.scale,
        }
    }
}

#[derive(Debug)]
pub struct AnimationClip {
    name: String,
    duration: f32,
    loop_mode: AnimationLoop,
    tracks: Vec<BoneTrack>,
}

impl AnimationClip {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn duration(&self) -> f32 {
        self.duration
    }

    pub fn loop_mode(&self) -> AnimationLoop {
        self.loop_mode
    }
}

impl BlockbenchModel {
    /// Samples a named clip into one rest-relative pose per entry of
    /// `joints()`. Times outside the clip are clamped. The caller controls
    /// looping. An unknown clip leaves the output untouched and returns false.
    pub fn sample_animation(&self, name: &str, time: f32, output: &mut Vec<BonePose>) -> bool {
        let Some(clip) = self.clip(name) else {
            return false;
        };
        let time = time.clamp(0.0, clip.duration);
        output.clear();
        for (bone, track) in self.bones.iter().zip(&clip.tracks) {
            let mut pose = track.sample(bone, time, clip.loop_mode == AnimationLoop::Loop);
            if track.global_rotation {
                let mut model_rotation = Quat::IDENTITY;
                let mut parent = bone.parent;
                while let Some(index) = parent {
                    let ancestor = &self.bones[index];
                    model_rotation =
                        ancestor.rest.rotation * output[index].rotation * model_rotation;
                    parent = ancestor.parent;
                }
                let rest = bone.rest.rotation;
                pose.rotation = rest.inverse() * model_rotation.inverse() * rest * pose.rotation;
            }
            output.push(pose);
        }
        true
    }
}

#[derive(Default, Debug)]
struct BoneTrack {
    position: Curve,
    rotation: Curve,
    scale: Curve,
    quaternion: bool,
    global_rotation: bool,
}

impl BoneTrack {
    fn sample(&self, bone: &Bone, time: f32, looped: bool) -> BonePose {
        let translation = self.position.sample(time, Vec3::ZERO, looped) / UNITS_PER_BLOCK;
        let rest = bone.rest.rotation;
        let scale = self.scale.sample(time, Vec3::ONE, looped);
        let evaluate_rotation = |degrees| rotation(bone.rotation + degrees);
        let absolute_rotation = if self.quaternion {
            self.rotation
                .sample_quaternion(time, rest, |degrees| rest * rotation(degrees))
        } else {
            evaluate_rotation(self.rotation.sample(time, Vec3::ZERO, looped))
        };
        BonePose {
            translation,
            rotation: rest.inverse() * absolute_rotation,
            scale,
        }
    }
}

#[derive(Default, Debug)]
struct Curve(Vec<Keyframe>);

enum Segment<'a> {
    Empty,
    Point(&'a Keyframe, bool),
    Between(usize, f32),
}

impl Curve {
    fn segment(&self, time: f32) -> Segment<'_> {
        let keys = &self.0;
        let next = keys.partition_point(|key| key.time < time);
        match (
            next.checked_sub(1).and_then(|i| keys.get(i)),
            keys.get(next),
        ) {
            (None, None) => Segment::Empty,
            (None, Some(first)) => Segment::Point(first, false),
            (_, Some(key)) if key.time == time => Segment::Point(key, false),
            (Some(last), None) => Segment::Point(last, true),
            (Some(left), Some(_)) if left.interpolation == Interpolation::Step => {
                Segment::Point(left, true)
            }
            (Some(left), Some(right)) => {
                Segment::Between(next, (time - left.time) / (right.time - left.time))
            }
        }
    }

    fn sample(&self, time: f32, default: Vec3, looped: bool) -> Vec3 {
        let value = match self.segment(time) {
            Segment::Empty => return default,
            Segment::Point(key, after) => key.sample(time, after),
            Segment::Between(next, fraction) => {
                let left = &self.0[next - 1];
                let right = &self.0[next];
                let a = left.sample(time, true);
                let b = right.sample(time, false);
                if left.interpolation == Interpolation::CatmullRom
                    || right.interpolation == Interpolation::CatmullRom
                {
                    let looped = looped && self.0.len() >= 3;
                    let before = next
                        .checked_sub(2)
                        .and_then(|index| self.0.get(index))
                        .or_else(|| looped.then(|| &self.0[self.0.len() - 2]))
                        .filter(|_| left.after.is_none())
                        .map_or(a, |key| key.sample(time, true));
                    let after = self
                        .0
                        .get(next + 1)
                        .or_else(|| looped.then(|| &self.0[1]))
                        .filter(|_| right.after.is_none())
                        .map_or(b, |key| key.sample(time, false));
                    catmull_rom(before, a, b, after, fraction)
                } else if left.interpolation == Interpolation::Bezier
                    || right.interpolation == Interpolation::Bezier
                {
                    bezier(left, right, a, b, fraction)
                } else {
                    a.lerp(b, fraction)
                }
            }
        };
        if value.is_finite() { value } else { default }
    }

    fn sample_quaternion(
        &self,
        time: f32,
        default: Quat,
        to_rotation: impl Fn(Vec3) -> Quat,
    ) -> Quat {
        let rotate = |value: Vec3| {
            if value.is_finite() {
                to_rotation(value)
            } else {
                default
            }
        };
        match self.segment(time) {
            Segment::Empty => default,
            Segment::Point(key, after) => rotate(key.sample(time, after)),
            Segment::Between(next, fraction) => rotate(self.0[next - 1].sample(time, true))
                .slerp(rotate(self.0[next].sample(time, false)), fraction),
        }
    }
}

fn catmull_rom(p0: Vec3, p1: Vec3, p2: Vec3, p3: Vec3, t: f32) -> Vec3 {
    let m1 = (p2 - p0) * 0.5;
    let m2 = (p3 - p1) * 0.5;
    let t2 = t * t;
    let t3 = t2 * t;
    (2.0 * t3 - 3.0 * t2 + 1.0) * p1
        + (t3 - 2.0 * t2 + t) * m1
        + (-2.0 * t3 + 3.0 * t2) * p2
        + (t3 - t2) * m2
}

fn cubic(points: [f32; 4], t: f32) -> f32 {
    let u = 1.0 - t;
    u * u * u * points[0]
        + 3.0 * u * u * t * points[1]
        + 3.0 * u * t * t * points[2]
        + t * t * t * points[3]
}

fn bezier(left: &Keyframe, right: &Keyframe, a: Vec3, b: Vec3, fraction: f32) -> Vec3 {
    let duration = right.time - left.time;
    let mut result = Vec3::ZERO;
    for axis in 0 .. 3 {
        let times = [
            0.0,
            (left.outgoing.time[axis] / duration).clamp(0.0, 1.0),
            1.0 + (right.incoming.time[axis] / duration).clamp(-1.0, 0.0),
            1.0,
        ];
        let mut low = 0.0;
        let mut high = 1.0;
        for _ in 0 .. 16 {
            let mid = (low + high) * 0.5;
            if cubic(times, mid) < fraction {
                low = mid;
            } else {
                high = mid;
            }
        }
        let values = [
            a[axis],
            a[axis] + left.outgoing.value[axis],
            b[axis] + right.incoming.value[axis],
            b[axis],
        ];
        result[axis] = cubic(values, (low + high) * 0.5);
    }
    result
}

#[derive(Debug)]
struct Keyframe {
    time: f32,
    before: [Scalar; 3],
    after: Option<[Scalar; 3]>,
    interpolation: Interpolation,
    incoming: BezierHandle,
    outgoing: BezierHandle,
}

impl Keyframe {
    fn sample(&self, time: f32, after: bool) -> Vec3 {
        let mut point = &self.before;
        if after && let Some(next) = &self.after {
            point = next;
        }
        Vec3::new(
            point[0].sample(time),
            point[1].sample(time),
            point[2].sample(time),
        )
    }
}

#[derive(Default, Debug)]
struct BezierHandle {
    time: Vec3,
    value: Vec3,
}

#[derive(Default, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Interpolation {
    #[default]
    Linear,
    Step,
    CatmullRom,
    Bezier,
}

#[derive(Deserialize)]
pub(crate) struct RawAnimation {
    name: String,
    #[serde(rename = "loop", default)]
    loop_mode: AnimationLoop,
    #[serde(default)]
    length: f32,
    #[serde(default)]
    animators: BTreeMap<String, RawAnimator>,
}

#[derive(Deserialize)]
struct RawAnimator {
    #[serde(rename = "type", default)]
    kind: String,
    #[serde(default)]
    keyframes: Vec<RawKeyframe>,
    #[serde(default)]
    quaternion_interpolation: bool,
    #[serde(default)]
    rotation_global: bool,
}

#[derive(Deserialize)]
struct RawKeyframe {
    time: f32,
    channel: String,
    #[serde(default)]
    data_points: Vec<RawPoint>,
    #[serde(default)]
    interpolation: Interpolation,
    #[serde(default = "left_bezier_time")]
    bezier_left_time: Vec3,
    #[serde(default = "right_bezier_time")]
    bezier_right_time: Vec3,
    #[serde(default)]
    bezier_left_value: Vec3,
    #[serde(default)]
    bezier_right_value: Vec3,
}

fn left_bezier_time() -> Vec3 {
    Vec3::splat(-0.1)
}
fn right_bezier_time() -> Vec3 {
    Vec3::splat(0.1)
}

#[derive(Default, Deserialize)]
struct RawPoint {
    x: Option<RawNumber>,
    y: Option<RawNumber>,
    z: Option<RawNumber>,
}

impl RawPoint {
    fn compile(self, default: f32) -> Result<[Scalar; 3], BlockbenchError> {
        let compile =
            |value: Option<RawNumber>| value.unwrap_or(RawNumber::Number(default)).compile(default);
        Ok([compile(self.x)?, compile(self.y)?, compile(self.z)?])
    }
}

pub(crate) fn load_clips(
    animations: Vec<RawAnimation>,
    bones: &[Bone],
) -> Result<Vec<AnimationClip>, BlockbenchError> {
    let ids: HashMap<_, _> = bones
        .iter()
        .enumerate()
        .map(|(i, bone)| (bone.id.as_str(), i))
        .collect();
    let mut names = HashSet::new();
    let mut clips = Vec::with_capacity(animations.len());
    for animation in animations {
        let name = animation.name;
        if name.is_empty() || !names.insert(name.clone()) {
            return Err(invalid(format!(
                "empty or duplicate animation name {name:?}"
            )));
        }
        let mut duration = animation.length.max(0.0);
        let mut tracks = (0 .. bones.len())
            .map(|_| BoneTrack::default())
            .collect::<Vec<_>>();
        for (id, animator) in animation.animators {
            if animator.kind != "bone" && !animator.kind.is_empty() {
                continue;
            }
            let Some(&index) = ids.get(id.as_str()) else {
                continue;
            };
            let track = &mut tracks[index];
            track.quaternion = animator.quaternion_interpolation;
            track.global_rotation = animator.rotation_global;
            for raw in animator.keyframes {
                let (curve, default) = match raw.channel.as_str() {
                    "position" => (&mut track.position, 0.0),
                    "rotation" => (&mut track.rotation, 0.0),
                    "scale" => (&mut track.scale, 1.0),
                    _ => continue,
                };
                if raw.time < 0.0 || !raw.time.is_finite() {
                    return Err(invalid(format!("invalid keyframe time in clip {name:?}")));
                }
                duration = duration.max(raw.time);
                let compile = |point: RawPoint| {
                    point.compile(default).map_err(|err| {
                        invalid(format!(
                            "clip {name:?}, group {:?}, {} key at {}s: {err}",
                            bones[index].name, raw.channel, raw.time
                        ))
                    })
                };
                let mut points = raw.data_points.into_iter();
                let before = compile(points.next().unwrap_or_default())?;
                let after = points.next().map(compile).transpose()?;
                let mut incoming = BezierHandle::default();
                let mut outgoing = BezierHandle::default();
                if raw.interpolation == Interpolation::Bezier {
                    incoming = BezierHandle {
                        time: raw.bezier_left_time,
                        value: raw.bezier_left_value,
                    };
                    outgoing = BezierHandle {
                        time: raw.bezier_right_time,
                        value: raw.bezier_right_value,
                    };
                }
                curve.0.push(Keyframe {
                    time: raw.time,
                    before,
                    after,
                    interpolation: raw.interpolation,
                    incoming,
                    outgoing,
                });
            }
            for curve in [&mut track.position, &mut track.rotation, &mut track.scale] {
                curve.0.sort_by(|a, b| a.time.total_cmp(&b.time));
            }
        }
        clips.push(AnimationClip {
            name,
            duration,
            loop_mode: animation.loop_mode,
            tracks,
        });
    }
    Ok(clips)
}
