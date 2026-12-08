//! The quarter-turn orientations available to block instances.

use bevy::math::IVec3;
use serde::Deserialize;

use crate::shape::{rotation_bits, with_rotation_bits};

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
    /// hold the orientation. These methods keep the other bits.
    pub(crate) fn next(self, state: u16) -> u16 {
        let count = match self {
            Self::Fixed => return state,
            Self::Axis => 3,
            Self::Y => 4,
            Self::Full => 24,
        };
        let rotation = rotation_bits(state);
        with_rotation_bits(
            state,
            if rotation < count - 1 {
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
            Self::Axis => with_rotation_bits(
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
                with_rotation_bits(state, rotation)
            }
        }
    }

    /// The chunk directions of the local X, Y and Z axes: right, up and
    /// front.
    pub(crate) fn basis(self, state: u16) -> [IVec3; 3] {
        let state = rotation_bits(state);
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
        [up.cross(front), up, front]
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
