//! Parametric block shapes and the properties they keep in a block's state.
//!
//! A block state is 16 bits. The low [`ROTATION_BITS`] hold the block's
//! orientation (see [`BlockRotation`](crate::rotation::BlockRotation)): a
//! rotation in bits 0–4 and a mirror flag in bit 5. The remaining
//! [`PROPERTY_BITS`] hold the properties of the block's shape, so one shaped
//! block asset can be placed at many sizes.
//!
//! Shapes are described in the block's local space, before rotation: a
//! unit cell from `(0, 0, 0)` to `(1, 1, 1)`, with +Y up and +Z north.

use bevy::math::{IVec3, Vec3};

/// How many low bits of a block state hold its orientation, mirror flag
/// included.
pub const ROTATION_BITS: u32 = 6;

/// The bits of a block state that hold its orientation.
pub const ROTATION_MASK: u16 = (1 << ROTATION_BITS) - 1;

/// How many high bits of a block state hold its shape properties.
pub const PROPERTY_BITS: u32 = 16 - ROTATION_BITS;

/// The orientation part of a block state, mirror flag included.
pub const fn rotation_bits(state: u16) -> u16 {
    state & ROTATION_MASK
}

/// The shape property part of a block state, shifted down to start at bit 0.
pub const fn property_bits(state: u16) -> u16 {
    state >> ROTATION_BITS
}

/// Replaces the shape properties of a state, keeping its orientation.
pub const fn with_property_bits(state: u16, properties: u16) -> u16 {
    rotation_bits(state) | (properties << ROTATION_BITS)
}

/// Replaces the orientation of a state, mirror flag included, keeping its
/// shape properties.
pub const fn with_rotation_bits(state: u16, rotation: u16) -> u16 {
    (state & !ROTATION_MASK) | (rotation & ROTATION_MASK)
}

/// The parametric shapes a block model can have.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShapeKind {
    /// A horizontal layer. See [`Slab`].
    Slab,
    /// A slope from one height to another. See [`Ramp`].
    Ramp,
    /// A square bar along an edge. See [`Edge`].
    Edge,
    /// A small cube in a corner. See [`Corner`].
    Corner,
    /// A staircase. See [`Stairs`].
    Stairs,
}

impl ShapeKind {
    /// Every shape kind.
    pub const ALL: [Self; 5] = [
        Self::Slab,
        Self::Ramp,
        Self::Edge,
        Self::Corner,
        Self::Stairs,
    ];

    /// The lowercase name of the shape.
    pub fn name(self) -> &'static str {
        match self {
            Self::Slab => "slab",
            Self::Ramp => "ramp",
            Self::Edge => "edge",
            Self::Corner => "corner",
            Self::Stairs => "stairs",
        }
    }
}

fn bit(bits: u16, index: u32) -> bool {
    bits & (1 << index) != 0
}

fn flag(value: bool, index: u32) -> u16 {
    u16::from(value) << index
}

/// A horizontal layer on the bottom of the cell.
///
/// Bits: 0–2 height, 3 centered.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Slab {
    /// The height in eighths of a block, minus one: `0` is 1/8 thick, `7`
    /// fills the cell. Only the low 3 bits are used.
    pub height: u8,
    /// Centers the slab vertically in the cell instead of resting it on the
    /// bottom face.
    pub centered: bool,
}

impl Slab {
    /// The largest [`Self::height`].
    pub const MAX_HEIGHT: u8 = 7;

    /// The slab's thickness in blocks.
    pub fn thickness(self) -> f32 {
        eighths(self.height)
    }

    fn from_bits(bits: u16) -> Self {
        Self {
            height: (bits & 0b111) as u8,
            centered: bit(bits, 3),
        }
    }

    fn to_bits(self) -> u16 {
        u16::from(self.height & 0b111) | flag(self.centered, 3)
    }
}

/// A slope along local +Z, from [`Self::start`] at the south face to
/// [`Self::end`] at the north face. Heights are whole eighths of a block:
/// the start from `0` (the floor of the cell) to `7`, the end from `1` to `8`
/// (the top of the cell). A slope the other way is the same ramp turned
/// around, so ramps placed in a row continue each other's slope. An end
/// below the start still reads as a downhill slope.
///
/// [`Self::profile`] makes the ramp narrower or thinner. The default climbs
/// the whole cell and is solid down to the floor.
///
/// Bits: 0–2 start, 3–5 end minus one, 6 profile (thickness or width), 7–9
/// size minus one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Ramp {
    /// The height at the south (−Z) face, in eighths of a block, `0` to `7`.
    pub start: u8,
    /// The height at the north (+Z) face, in eighths of a block, `1` to `8`.
    pub end: u8,
    /// Which way the ramp is cut down, and by how much.
    pub profile: RampProfile,
}

/// How a [`Ramp`] is cut down from the full cell. Sizes are eighths of a
/// block, from `1` to `8`; `8` leaves the ramp whole.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum RampProfile {
    /// The full width of the cell, but only this deep below the slope,
    /// measured straight down: a sloped panel, such as a roof with space
    /// under it. The underside never goes below the floor of the cell.
    Thickness(u8),
    /// Solid down to the floor, but only this wide along local X, against
    /// the west (−X) face: a sloped wall, such as a gable. Mirror the block
    /// to put it against the east face.
    Width(u8),
}

impl RampProfile {
    /// The size in eighths of a block, `1` to `8`.
    pub fn size(self) -> u8 {
        match self {
            Self::Thickness(size) | Self::Width(size) => size.clamp(1, Ramp::MAX_HEIGHT),
        }
    }
}

impl Default for Ramp {
    fn default() -> Self {
        Self {
            start: 0,
            end: Self::MAX_HEIGHT,
            profile: RampProfile::Thickness(Self::MAX_HEIGHT),
        }
    }
}

impl Ramp {
    /// The largest start height.
    pub const MAX_START: u8 = 7;
    /// The largest end height and profile size: the full cell.
    pub const MAX_HEIGHT: u8 = 8;

    fn from_bits(bits: u16) -> Self {
        let size = ((bits >> 7) & 0b111) as u8 + 1;
        Self {
            start: (bits & 0b111) as u8,
            end: ((bits >> 3) & 0b111) as u8 + 1,
            profile: if bits & (1 << 6) == 0 {
                RampProfile::Thickness(size)
            } else {
                RampProfile::Width(size)
            },
        }
    }

    fn to_bits(self) -> u16 {
        let start = u16::from(self.start.min(Self::MAX_START));
        let end = u16::from(self.end.clamp(1, Self::MAX_HEIGHT) - 1);
        let size = u16::from(self.profile.size() - 1);
        let narrow = matches!(self.profile, RampProfile::Width(_));
        start | (end << 3) | flag(narrow, 6) | (size << 7)
    }
}

/// A square bar that runs along local X, the full width of the cell.
///
/// By default it follows the bottom south edge. [`Self::face`] moves it to
/// the middle of the bottom face (centered along Z), and [`Self::center`]
/// lifts it to the middle of the cell (centered along Y). With both, it runs
/// through the center of the cell.
///
/// Bits: 0–3 thickness, 4 face, 5 center.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Edge {
    /// The thickness in sixteenths of a block, minus one: `0` is 1/16 thick,
    /// `15` fills the cell. Only the low 4 bits are used.
    pub thickness: u8,
    /// Centers the bar along Z, on the middle of the face.
    pub face: bool,
    /// Centers the bar along Y, in the middle of the cell.
    pub center: bool,
}

impl Edge {
    /// The largest [`Self::thickness`].
    pub const MAX_THICKNESS: u8 = 15;

    fn from_bits(bits: u16) -> Self {
        Self {
            thickness: (bits & 0b1111) as u8,
            face: bit(bits, 4),
            center: bit(bits, 5),
        }
    }

    fn to_bits(self) -> u16 {
        u16::from(self.thickness & 0b1111) | flag(self.face, 4) | flag(self.center, 5)
    }
}

/// A cube that sits in the bottom south-west corner of the cell.
///
/// [`Self::edge`] centers it along X (the middle of an edge),
/// [`Self::face`] also along Z (the middle of the bottom face), and
/// [`Self::center`] along Y. With all three it sits in the center of the
/// cell.
///
/// Bits: 0–3 thickness, 4 edge, 5 face, 6 center.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Corner {
    /// The size in sixteenths of a block, minus one: `0` is 1/16 wide, `15`
    /// fills the cell. Only the low 4 bits are used.
    pub thickness: u8,
    /// Centers the cube along X.
    pub edge: bool,
    /// Centers the cube along Z.
    pub face: bool,
    /// Centers the cube along Y.
    pub center: bool,
}

impl Corner {
    /// The largest [`Self::thickness`].
    pub const MAX_THICKNESS: u8 = 15;

    fn from_bits(bits: u16) -> Self {
        Self {
            thickness: (bits & 0b1111) as u8,
            edge: bit(bits, 4),
            face: bit(bits, 5),
            center: bit(bits, 6),
        }
    }

    fn to_bits(self) -> u16 {
        u16::from(self.thickness & 0b1111)
            | flag(self.edge, 4)
            | flag(self.face, 5)
            | flag(self.center, 6)
    }
}

/// A staircase that climbs towards local north (+Z). The bottom step covers
/// the whole cell and the top step reaches the top face at the north side.
///
/// [`Self::inner`] adds a second flight that climbs towards east (+X), for
/// an inside corner. [`Self::outer`] keeps only the part shared by both
/// flights, for an outside corner. When both are set, `inner` wins.
///
/// Bits: 0–1 steps, 2 inner, 3 outer.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash)]
pub struct Stairs {
    /// Selects the number of steps: `0` is 2 steps, `1` is 3, `2` is 4 and
    /// `3` is 6. Only the low 2 bits are used.
    pub steps: u8,
    /// Makes an inside corner.
    pub inner: bool,
    /// Makes an outside corner.
    pub outer: bool,
}

impl Stairs {
    /// The largest [`Self::steps`].
    pub const MAX_STEPS: u8 = 3;

    /// How many steps the staircase has.
    pub fn step_count(self) -> u32 {
        [2, 3, 4, 6][usize::from(self.steps & 0b11)]
    }

    fn from_bits(bits: u16) -> Self {
        Self {
            steps: (bits & 0b11) as u8,
            inner: bit(bits, 2),
            outer: bit(bits, 3),
        }
    }

    fn to_bits(self) -> u16 {
        u16::from(self.steps & 0b11) | flag(self.inner, 2) | flag(self.outer, 3)
    }
}

/// The properties of one shape, as stored in a block state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ShapeProperties {
    Slab(Slab),
    Ramp(Ramp),
    Edge(Edge),
    Corner(Corner),
    Stairs(Stairs),
}

impl ShapeProperties {
    /// The default properties of a shape: all property bits clear.
    pub fn default_for(kind: ShapeKind) -> Self {
        Self::from_bits(kind, 0)
    }

    /// Reads the properties of a shape from the property bits of a state
    /// (see [`property_bits`]). Unused bits are ignored.
    pub fn from_bits(kind: ShapeKind, bits: u16) -> Self {
        match kind {
            ShapeKind::Slab => Self::Slab(Slab::from_bits(bits)),
            ShapeKind::Ramp => Self::Ramp(Ramp::from_bits(bits)),
            ShapeKind::Edge => Self::Edge(Edge::from_bits(bits)),
            ShapeKind::Corner => Self::Corner(Corner::from_bits(bits)),
            ShapeKind::Stairs => Self::Stairs(Stairs::from_bits(bits)),
        }
    }

    /// Reads the properties of a shape from a whole block state.
    pub fn from_state(kind: ShapeKind, state: u16) -> Self {
        Self::from_bits(kind, property_bits(state))
    }

    /// The property bits, starting at bit 0.
    pub fn to_bits(self) -> u16 {
        match self {
            Self::Slab(slab) => slab.to_bits(),
            Self::Ramp(ramp) => ramp.to_bits(),
            Self::Edge(edge) => edge.to_bits(),
            Self::Corner(corner) => corner.to_bits(),
            Self::Stairs(stairs) => stairs.to_bits(),
        }
    }

    /// Writes these properties into a state, keeping its orientation.
    pub fn apply(self, state: u16) -> u16 {
        with_property_bits(state, self.to_bits())
    }

    /// The kind of shape these properties are for.
    pub fn kind(self) -> ShapeKind {
        match self {
            Self::Slab(_) => ShapeKind::Slab,
            Self::Ramp(_) => ShapeKind::Ramp,
            Self::Edge(_) => ShapeKind::Edge,
            Self::Corner(_) => ShapeKind::Corner,
            Self::Stairs(_) => ShapeKind::Stairs,
        }
    }

    /// The solid this shape fills in local space.
    pub(crate) fn solid(self) -> Solid {
        match self {
            Self::Slab(slab) => {
                let height = slab.thickness();
                let min = if slab.centered {
                    0.5 - height / 2.0
                } else {
                    0.0
                };
                Solid::Boxes(vec![Cuboid::new(
                    Vec3::new(0.0, min, 0.0),
                    Vec3::new(1.0, min + height, 1.0),
                )])
            }
            Self::Ramp(ramp) => {
                let ramp = Ramp::from_bits(ramp.to_bits());
                let eighth = |value: u8| f32::from(value) / 8.0;
                let (start, end) = (eighth(ramp.start), eighth(ramp.end));
                let size = eighth(ramp.profile.size());
                let (width, thickness) = match ramp.profile {
                    RampProfile::Thickness(_) => (1.0, size),
                    RampProfile::Width(_) => (size, 1.0),
                };
                if start == end {
                    Solid::Boxes(vec![Cuboid::new(
                        Vec3::new(0.0, (start - thickness).max(0.0), 0.0),
                        Vec3::new(width, start, 1.0),
                    )])
                } else {
                    Solid::Ramp {
                        start,
                        end,
                        width,
                        thickness,
                    }
                }
            }
            Self::Edge(edge) => {
                let size = sixteenths(edge.thickness);
                let y = offset(edge.center, size);
                let z = offset(edge.face, size);
                Solid::Boxes(vec![Cuboid::new(
                    Vec3::new(0.0, y, z),
                    Vec3::new(1.0, y + size, z + size),
                )])
            }
            Self::Corner(corner) => {
                let size = sixteenths(corner.thickness);
                let min = Vec3::new(
                    offset(corner.edge, size),
                    offset(corner.center, size),
                    offset(corner.face, size),
                );
                Solid::Boxes(vec![Cuboid::new(min, min + Vec3::splat(size))])
            }
            Self::Stairs(stairs) => {
                let count = stairs.step_count();
                let step = |i: u32| i as f32 / count as f32;
                let mut boxes = Vec::new();
                for i in 0 .. count {
                    let (bottom, top, depth) = (step(i), step(i + 1), step(i));
                    if stairs.inner {
                        boxes.push(Cuboid::new(
                            Vec3::new(0.0, bottom, depth),
                            Vec3::new(1.0, top, 1.0),
                        ));
                        if depth > 0.0 {
                            boxes.push(Cuboid::new(
                                Vec3::new(depth, bottom, 0.0),
                                Vec3::new(1.0, top, depth),
                            ));
                        }
                    } else if stairs.outer {
                        boxes.push(Cuboid::new(
                            Vec3::new(depth, bottom, depth),
                            Vec3::new(1.0, top, 1.0),
                        ));
                    } else {
                        boxes.push(Cuboid::new(
                            Vec3::new(0.0, bottom, depth),
                            Vec3::new(1.0, top, 1.0),
                        ));
                    }
                }
                Solid::Boxes(boxes)
            }
        }
    }

    /// Whether the shape fully covers the cell face in a local direction,
    /// such as `IVec3::NEG_Y` for the bottom face.
    pub fn covers_face(self, direction: IVec3) -> bool {
        match self.solid() {
            Solid::Ramp {
                start,
                end,
                width,
                thickness,
            } => {
                // Only a whole ramp, solid down to the floor, fills faces.
                let solid = width >= 1.0 && thickness >= start.max(end);
                solid
                    && match direction {
                        IVec3::NEG_Y => true,
                        IVec3::NEG_Z => start >= 1.0,
                        IVec3::Z => end >= 1.0,
                        _ => false,
                    }
            }
            Solid::Boxes(boxes) => {
                let Some(face) = Face::from_direction(direction) else {
                    return false;
                };
                let plane = if face.positive { 1.0 } else { 0.0 };
                let mut uncovered = vec![Rect::UNIT];
                for cuboid in &boxes {
                    if let Some(rect) = cuboid.face_on_plane(face, plane) {
                        uncovered = subtract_all(uncovered, rect);
                    }
                }
                uncovered.is_empty()
            }
        }
    }
}

fn eighths(value: u8) -> f32 {
    f32::from((value & 0b111) + 1) / 8.0
}

fn sixteenths(value: u8) -> f32 {
    f32::from((value & 0b1111) + 1) / 16.0
}

/// Where a part of `size` starts along an axis: at 0, or centered.
fn offset(centered: bool, size: f32) -> f32 {
    if centered { 0.5 - size / 2.0 } else { 0.0 }
}

/// The volume a shape fills.
pub(crate) enum Solid {
    /// A union of boxes that only touch, never overlap.
    Boxes(Vec<Cuboid>),
    /// A ramp along +Z with different heights at each end, `width` wide
    /// from the west face and `thickness` deep below its slope, but never
    /// below the floor.
    Ramp {
        start: f32,
        end: f32,
        width: f32,
        thickness: f32,
    },
}

/// An axis-aligned box in local space.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Cuboid {
    pub min: Vec3,
    pub max: Vec3,
}

impl Cuboid {
    fn new(min: Vec3, max: Vec3) -> Self {
        Self { min, max }
    }

    /// The face of this box pointing along `face`, if it lies on `plane`.
    pub fn face_on_plane(&self, face: Face, plane: f32) -> Option<Rect> {
        let (min, max) = (self.min[face.axis], self.max[face.axis]);
        let coordinate = if face.positive { max } else { min };
        ((coordinate - plane).abs() < EPSILON).then(|| self.rect(face.axis))
    }

    /// Where the face pointing along `face` lies on its axis.
    #[cfg_attr(not(feature = "render"), allow(dead_code))]
    pub fn face_plane(&self, face: Face) -> f32 {
        if face.positive {
            self.max[face.axis]
        } else {
            self.min[face.axis]
        }
    }

    /// The box's extent on the two axes other than `axis`.
    pub fn rect(&self, axis: usize) -> Rect {
        let (u, v) = Face::plane_axes(axis);
        Rect {
            min: [self.min[u], self.min[v]],
            max: [self.max[u], self.max[v]],
        }
    }
}

const EPSILON: f32 = 1e-5;

/// One of the six directions a box face can point.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct Face {
    pub axis: usize,
    pub positive: bool,
}

impl Face {
    pub const ALL: [Self; 6] = [
        Self {
            axis: 0,
            positive: true,
        },
        Self {
            axis: 0,
            positive: false,
        },
        Self {
            axis: 1,
            positive: true,
        },
        Self {
            axis: 1,
            positive: false,
        },
        Self {
            axis: 2,
            positive: true,
        },
        Self {
            axis: 2,
            positive: false,
        },
    ];

    fn from_direction(direction: IVec3) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|face| face.direction() == direction)
    }

    pub fn direction(self) -> IVec3 {
        let mut direction = IVec3::ZERO;
        direction[self.axis] = if self.positive { 1 } else { -1 };
        direction
    }

    #[cfg_attr(not(feature = "render"), allow(dead_code))]
    pub fn opposite(self) -> Self {
        Self {
            axis: self.axis,
            positive: !self.positive,
        }
    }

    /// The two axes that span a plane perpendicular to `axis`.
    pub fn plane_axes(axis: usize) -> (usize, usize) {
        match axis {
            0 => (1, 2),
            1 => (0, 2),
            _ => (0, 1),
        }
    }
}

/// A rectangle on a plane, in the plane's two axes.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Rect {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

impl Rect {
    const UNIT: Self = Self {
        min: [0.0, 0.0],
        max: [1.0, 1.0],
    };

    fn is_empty(&self) -> bool {
        self.max[0] - self.min[0] < EPSILON || self.max[1] - self.min[1] < EPSILON
    }

    /// The parts of `self` outside `other`, as up to four rectangles.
    fn subtract(self, other: Rect) -> Vec<Rect> {
        let overlap = Rect {
            min: [self.min[0].max(other.min[0]), self.min[1].max(other.min[1])],
            max: [self.max[0].min(other.max[0]), self.max[1].min(other.max[1])],
        };
        if overlap.is_empty() {
            return vec![self];
        }
        let pieces = [
            // Below and above the overlap, the full width.
            Rect {
                min: self.min,
                max: [self.max[0], overlap.min[1]],
            },
            Rect {
                min: [self.min[0], overlap.max[1]],
                max: self.max,
            },
            // Left and right of the overlap, its height.
            Rect {
                min: [self.min[0], overlap.min[1]],
                max: [overlap.min[0], overlap.max[1]],
            },
            Rect {
                min: [overlap.max[0], overlap.min[1]],
                max: [self.max[0], overlap.max[1]],
            },
        ];
        pieces.into_iter().filter(|rect| !rect.is_empty()).collect()
    }
}

pub(crate) fn subtract_all(rects: Vec<Rect>, other: Rect) -> Vec<Rect> {
    rects
        .into_iter()
        .flat_map(|rect| rect.subtract(other))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn properties_round_trip_and_keep_the_orientation() {
        let samples = [
            ShapeProperties::Slab(Slab {
                height: 5,
                centered: true,
            }),
            ShapeProperties::Ramp(Ramp {
                start: 2,
                end: 7,
                profile: RampProfile::Width(3),
            }),
            ShapeProperties::Edge(Edge {
                thickness: 15,
                face: true,
                center: false,
            }),
            ShapeProperties::Corner(Corner {
                thickness: 9,
                edge: true,
                face: false,
                center: true,
            }),
            ShapeProperties::Stairs(Stairs {
                steps: 3,
                inner: false,
                outer: true,
            }),
        ];
        for properties in samples {
            let state = properties.apply(17);
            assert_eq!(rotation_bits(state), 17);
            assert_eq!(
                ShapeProperties::from_state(properties.kind(), state),
                properties
            );
            assert!(properties.to_bits() < 1 << PROPERTY_BITS);
        }
        assert_eq!(with_rotation_bits(0xFFFF, 3), 0xFFC3);
    }

    #[test]
    fn stairs_count_two_to_six_steps() {
        let counts: Vec<_> = (0 ..= Stairs::MAX_STEPS)
            .map(|steps| Stairs { steps, ..default() }.step_count())
            .collect();
        assert_eq!(counts, [2, 3, 4, 6]);
    }

    fn default<T: Default>() -> T {
        T::default()
    }

    #[test]
    fn shapes_cover_only_the_faces_they_fill() {
        let slab = |height, centered| ShapeProperties::Slab(Slab { height, centered });
        assert!(slab(0, false).covers_face(IVec3::NEG_Y));
        assert!(!slab(0, false).covers_face(IVec3::Y));
        assert!(!slab(6, false).covers_face(IVec3::Z));
        for face in Face::ALL {
            assert!(slab(7, false).covers_face(face.direction()));
        }
        assert!(!slab(3, true).covers_face(IVec3::NEG_Y));

        // Every 10-bit pattern is a ramp, and reads back the same.
        for bits in 0 .. 1 << 10 {
            assert_eq!(Ramp::from_bits(bits).to_bits(), bits);
        }
        // Out-of-range fields are clamped when stored.
        let wild = Ramp {
            start: 12,
            end: 0,
            profile: RampProfile::Width(20),
        };
        assert_eq!(
            Ramp::from_bits(wild.to_bits()),
            Ramp {
                start: 7,
                end: 1,
                profile: RampProfile::Width(8),
            }
        );
        // The default ramp is solid from the floor to the top of the cell.
        assert_eq!(Ramp::from_bits(Ramp::default().to_bits()), Ramp::default());
        let ramp = ShapeProperties::Ramp(Ramp {
            start: 2,
            ..Ramp::default()
        });
        assert!(ramp.covers_face(IVec3::NEG_Y));
        assert!(ramp.covers_face(IVec3::Z));
        assert!(!ramp.covers_face(IVec3::NEG_Z));
        assert!(!ramp.covers_face(IVec3::Y));

        let stairs = |inner, outer| {
            ShapeProperties::Stairs(Stairs {
                steps: 1,
                inner,
                outer,
            })
        };
        assert!(stairs(false, false).covers_face(IVec3::NEG_Y));
        assert!(stairs(false, false).covers_face(IVec3::Z));
        assert!(!stairs(false, false).covers_face(IVec3::X));
        assert!(stairs(true, false).covers_face(IVec3::X));
        assert!(!stairs(false, true).covers_face(IVec3::Z));

        let edge = ShapeProperties::Edge(Edge {
            thickness: 15,
            ..default()
        });
        assert!(edge.covers_face(IVec3::Y));
        let corner = ShapeProperties::Corner(Corner {
            thickness: 3,
            edge: true,
            face: true,
            center: true,
        });
        assert!(
            Face::ALL
                .into_iter()
                .all(|face| !corner.covers_face(face.direction()))
        );
    }

    #[test]
    fn centered_parts_sit_in_the_middle() {
        let Solid::Boxes(boxes) = ShapeProperties::Corner(Corner {
            thickness: 7,
            edge: true,
            face: true,
            center: true,
        })
        .solid() else {
            panic!("corners are boxes");
        };
        assert_eq!(boxes, [Cuboid::new(Vec3::splat(0.25), Vec3::splat(0.75))]);
    }

    #[test]
    fn subtracting_rectangles_leaves_the_rest() {
        let rest = Rect::UNIT.subtract(Rect {
            min: [0.25, 0.25],
            max: [0.75, 0.75],
        });
        let area: f32 = rest
            .iter()
            .map(|r| (r.max[0] - r.min[0]) * (r.max[1] - r.min[1]))
            .sum();
        assert!((area - 0.75).abs() < 1e-6);
        assert_eq!(rest.len(), 4);
    }
}
