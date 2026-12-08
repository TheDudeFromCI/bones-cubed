//! The quarter-turn orientations available to block instances, and their
//! mirror images.
//!
//! The orientation of a block state is a rotation index in bits 0–4 and a
//! mirror flag, [`MIRRORED`], in bit 5. A mirrored block is reflected across
//! its local X axis (east and west swap) and then rotated, so its geometry
//! and textures are a mirror image of the unmirrored block. Every mirror
//! image of a block, across any plane, is one of these: the 24 rotations
//! and the 24 mirrored rotations.

use bevy::math::IVec3;
use serde::Deserialize;

/// The flag of a block state that marks a mirrored orientation.
pub const MIRRORED: u16 = 1 << 5;

/// The bits of a block state that hold the rotation index.
const INDEX_MASK: u16 = MIRRORED - 1;

/// Whether a state's orientation is mirrored.
pub const fn is_mirrored(state: u16) -> bool {
    state & MIRRORED != 0
}

fn index(state: u16) -> u16 {
    state & INDEX_MASK
}

fn with_index(state: u16, index: u16) -> u16 {
    (state & !INDEX_MASK) | (index & INDEX_MASK)
}

/// The orientations a block asset allows.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BlockRotation {
    /// The block always uses its original orientation.
    #[default]
    #[serde(rename = "false")]
    Fixed,
    /// The block may align with any of the three axes.
    Axis,
    /// The block may rotate around the vertical axis.
    Y,
    /// The block may use any of the 24 cube orientations.
    Full,
}

impl BlockRotation {
    /// How many rotations the mode has, before mirroring.
    pub(crate) fn count(self) -> u16 {
        match self {
            Self::Fixed => 1,
            Self::Axis => 3,
            Self::Y => 4,
            Self::Full => 24,
        }
    }
}

/// An axis of the chunk used for a positive 90-degree turn.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RotationAxis {
    X,
    Y,
    Z,
}

impl RotationAxis {
    fn direction(self) -> IVec3 {
        match self {
            Self::X => IVec3::X,
            Self::Y => IVec3::Y,
            Self::Z => IVec3::Z,
        }
    }
}

// Each group of four full orientations starts with the given local +Y
// and +Z directions. The final group turns in reverse so that cycling
// through the table always takes a single quarter turn, including wraparound.
const FULL_BASES: [(IVec3, IVec3); 6] = [
    (IVec3::Y, IVec3::Z),
    (IVec3::Z, IVec3::NEG_X),
    (IVec3::NEG_Y, IVec3::Z),
    (IVec3::X, IVec3::Y),
    (IVec3::NEG_Z, IVec3::NEG_X),
    (IVec3::NEG_X, IVec3::NEG_Y),
];

impl BlockRotation {
    /// Only the low [`ROTATION_BITS`](crate::shape::ROTATION_BITS) of a state
    /// hold the orientation. These methods keep the other bits, and turning
    /// keeps the mirror flag.
    pub(crate) fn next(self, state: u16) -> u16 {
        if self == Self::Fixed {
            return state;
        }
        let rotation = index(state);
        with_index(
            state,
            if rotation < self.count() - 1 {
                rotation + 1
            } else {
                0
            },
        )
    }

    pub(crate) fn around(self, state: u16, axis: RotationAxis) -> u16 {
        let [_, up, front] = self.basis(state);
        let direction = axis.direction();
        let turn = |vector| direction.cross(vector) + direction * direction.dot(vector);
        let up = turn(up);
        match self {
            Self::Fixed => state,
            Self::Y if axis == RotationAxis::Y => self.next(state),
            Self::Y => state,
            Self::Axis => with_index(
                state,
                match up.abs() {
                    IVec3::Z => 1,
                    IVec3::X => 2,
                    _ => 0,
                },
            ),
            Self::Full => {
                let front = turn(front);
                let rotation = (0 .. 24)
                    .find(|&candidate| {
                        let [_, candidate_up, candidate_front] = self.basis(candidate);
                        candidate_up == up && candidate_front == front
                    })
                    .expect("a quarter turn produces one of the 24 cube orientations");
                with_index(state, rotation)
            }
        }
    }

    /// Reflects the orientation across the chunk plane that `normal` is
    /// perpendicular to, keeping the other bits. Returns `state` unchanged
    /// if the mode has no orientation for the mirror image: fixed blocks
    /// never mirror, and blocks that turn only around Y cannot be mirrored
    /// top to bottom.
    pub(crate) fn mirror(self, state: u16, normal: RotationAxis) -> u16 {
        if self == Self::Fixed {
            return state;
        }
        let normal = normal.direction();
        let reflect = |vector: IVec3| vector - 2 * normal * normal.dot(vector);
        let target = self.basis(state).map(reflect);
        let flipped = (state & !MIRRORED) | (!state & MIRRORED);
        (0 .. self.count())
            .map(|rotation| with_index(flipped, rotation))
            .find(|&candidate| self.basis(candidate) == target)
            .unwrap_or(state)
    }

    /// The chunk directions of the local X, Y and Z axes: right, up and
    /// front. A mirrored orientation's right points the other way, so the
    /// three no longer turn the same way as X, Y and Z.
    pub(crate) fn basis(self, state: u16) -> [IVec3; 3] {
        let mirrored = is_mirrored(state) && self != Self::Fixed;
        let state = index(state);
        let (up, front) = match (self, state) {
            (Self::Axis, 1) => (IVec3::Z, IVec3::NEG_Y),
            (Self::Axis, 2) => (IVec3::NEG_X, IVec3::Z),
            (Self::Y, 1 ..= 3) => (IVec3::Y, spin(IVec3::Y, IVec3::Z, state)),
            (Self::Full, 1 ..= 23) => {
                let group = usize::from(state / 4);
                let (up, front) = FULL_BASES[group];
                let spin_axis = if group == 5 { -up } else { up };
                (up, spin(spin_axis, front, state % 4))
            }
            _ => (IVec3::Y, IVec3::Z),
        };
        let right = up.cross(front);
        [if mirrored { -right } else { right }, up, front]
    }
}

fn spin(axis: IVec3, front: IVec3, turns: u16) -> IVec3 {
    match turns {
        1 => axis.cross(front),
        2 => -front,
        3 => front.cross(axis),
        _ => front,
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashSet;

    use super::*;

    #[test]
    fn full_rotation_cycles_through_all_orientations_in_quarter_turns() {
        let rotation = BlockRotation::Full;
        let axes = [RotationAxis::X, RotationAxis::Y, RotationAxis::Z];
        let orientations: HashSet<_> = (0 .. 24).map(|state| rotation.basis(state)).collect();
        assert_eq!(orientations.len(), 24);
        for state in 0 .. 24 {
            let next = rotation.next(state);
            assert!(axes.into_iter().any(|axis| {
                rotation.around(state, axis) == next || rotation.around(next, axis) == state
            }));
            for axis in axes {
                let result = (0 .. 4).fold(state, |state, _| rotation.around(state, axis));
                assert_eq!(result, state);
            }
        }
        assert_eq!(
            rotation.basis(rotation.around(0, RotationAxis::X))[1],
            IVec3::Z
        );
        assert_eq!(
            rotation.basis(rotation.around(0, RotationAxis::Y))[2],
            IVec3::X
        );
        assert_eq!(
            rotation.basis(rotation.around(0, RotationAxis::Z))[1],
            IVec3::NEG_X
        );
    }

    #[test]
    fn mirrored_orientations_are_the_other_24() {
        let rotation = BlockRotation::Full;
        let all: HashSet<_> = (0 .. 24)
            .flat_map(|index| [index, index | MIRRORED])
            .map(|state| rotation.basis(state))
            .collect();
        assert_eq!(all.len(), 48);
        // A mirrored basis turns the other way: right is not up × front.
        let [right, up, front] = rotation.basis(MIRRORED);
        assert_eq!(right, -up.cross(front));
    }

    #[test]
    fn mirroring_reflects_the_basis_and_undoes_itself() {
        let rotation = BlockRotation::Full;
        let axes = [RotationAxis::X, RotationAxis::Y, RotationAxis::Z];
        let shaped = 0b11 << crate::shape::ROTATION_BITS;
        for index in 0 .. 24 {
            for state in [shaped | index, shaped | index | MIRRORED] {
                for axis in axes {
                    let mirrored = rotation.mirror(state, axis);
                    assert_ne!(is_mirrored(mirrored), is_mirrored(state));
                    assert_eq!(mirrored & !crate::shape::ROTATION_MASK, shaped);
                    let normal = axis.direction();
                    let reflected = rotation
                        .basis(state)
                        .map(|vector| vector - 2 * normal * normal.dot(vector));
                    assert_eq!(rotation.basis(mirrored), reflected);
                    assert_eq!(rotation.mirror(mirrored, axis), state);
                }
                // Turning keeps the mirror flag.
                for axis in axes {
                    assert_eq!(
                        is_mirrored(rotation.around(state, axis)),
                        is_mirrored(state)
                    );
                }
            }
        }
    }

    #[test]
    fn limited_modes_mirror_where_they_can() {
        assert_eq!(BlockRotation::Fixed.mirror(0, RotationAxis::X), 0);
        let y = BlockRotation::Y;
        for state in 0 .. 4 {
            for axis in [RotationAxis::X, RotationAxis::Z] {
                let mirrored = y.mirror(state, axis);
                assert!(is_mirrored(mirrored));
                assert_eq!(y.basis(mirrored)[1], IVec3::Y);
                assert_eq!(y.mirror(mirrored, axis), state);
            }
            // Y blocks cannot turn upside down, so they cannot be mirrored
            // top to bottom either.
            assert_eq!(y.mirror(state, RotationAxis::Y), state);
            assert_eq!(y.next(state | MIRRORED), y.next(state) | MIRRORED);
        }
    }

    #[test]
    fn constrained_modes_cycle_and_keep_the_expected_axes() {
        assert_eq!(BlockRotation::Fixed.next(u16::MAX), u16::MAX);
        // Shape properties above the orientation survive rotation.
        let shaped = 0b101 << crate::shape::ROTATION_BITS;
        assert_eq!(BlockRotation::Y.next(shaped | 3), shaped);
        assert_eq!(
            BlockRotation::Full.around(shaped, RotationAxis::Y) & !crate::shape::ROTATION_MASK,
            shaped
        );
        let axis = BlockRotation::Axis;
        assert_eq!([axis.next(0), axis.next(1), axis.next(2)], [1, 2, 0]);
        assert_eq!(axis.basis(1), [IVec3::X, IVec3::Z, IVec3::NEG_Y]);
        assert_eq!(axis.basis(2), [IVec3::Y, IVec3::NEG_X, IVec3::Z]);
        let y = BlockRotation::Y;
        assert_eq!([y.next(0), y.next(1), y.next(2), y.next(3)], [1, 2, 3, 0]);
        for (state, direction) in [IVec3::Z, IVec3::X, IVec3::NEG_Z, IVec3::NEG_X]
            .into_iter()
            .enumerate()
        {
            let [_, up, front] = y.basis(state as u16);
            assert_eq!(up, IVec3::Y);
            assert_eq!(front, direction);
        }
    }
}
