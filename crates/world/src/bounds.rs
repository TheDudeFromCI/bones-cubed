//! A finite cuboid of chunks that a world may grow into.

use bevy::prelude::*;

use crate::pos::ChunkPos;

/// An inclusive cuboid of chunk positions.
///
/// Used by the `bones3.max-world-size` world setting. New chunks cannot be
/// created outside it, but chunks that already exist outside it still load.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct WorldBounds {
    min: IVec3,
    max: IVec3,
}

/// Why a `bones3.max-world-size` value could not be parsed.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum WorldBoundsError {
    #[error("expected null, a radius, (x,y,z) half-extents or (x1,y1,z1,x2,y2,z2) corners")]
    Syntax,
    #[error("radius and half-extents cannot be negative")]
    Negative,
}

impl WorldBounds {
    /// The cuboid between two corners, both inclusive, in any order.
    #[must_use]
    pub fn from_corners(a: ChunkPos, b: ChunkPos) -> Self {
        Self {
            min: a.min(*b),
            max: a.max(*b),
        }
    }

    /// The cuboid centered on the origin chunk that extends `half_extents`
    /// chunks along each axis in both directions. `(1, 2, 1)` is 3×5×3
    /// chunks.
    ///
    /// # Panics
    ///
    /// Panics if a half-extent is larger than `i32::MAX`.
    #[must_use]
    pub fn from_half_extents(half_extents: UVec3) -> Self {
        let extents = IVec3::try_from(half_extents).expect("half-extents must fit in i32");
        Self {
            min: -extents,
            max: extents,
        }
    }

    /// The same half-extent on every axis. A radius of `3` is 7×7×7 chunks.
    ///
    /// # Panics
    ///
    /// Panics if the radius is larger than `i32::MAX`.
    #[must_use]
    pub fn from_radius(radius: u32) -> Self {
        Self::from_half_extents(UVec3::splat(radius))
    }

    /// The smallest chunk position inside the bounds.
    #[must_use]
    pub fn min(&self) -> ChunkPos {
        ChunkPos(self.min)
    }

    /// The largest chunk position inside the bounds.
    #[must_use]
    pub fn max(&self) -> ChunkPos {
        ChunkPos(self.max)
    }

    /// Whether the chunk position is inside the bounds.
    #[must_use]
    pub fn contains(&self, pos: ChunkPos) -> bool {
        pos.cmpge(self.min).all() && pos.cmple(self.max).all()
    }

    /// Every chunk position inside the bounds.
    pub fn chunks(&self) -> impl Iterator<Item = ChunkPos> + use<> {
        let (min, max) = (self.min, self.max);
        (min.x ..= max.x).flat_map(move |x| {
            (min.y ..= max.y)
                .flat_map(move |y| (min.z ..= max.z).map(move |z| ChunkPos::new(x, y, z)))
        })
    }

    /// Parses a `bones3.max-world-size` value: `null`, a radius such as `3`,
    /// half-extents such as `(1,2,1)`, or two corners such as
    /// `(1,2,3,4,5,6)`. Whitespace around numbers is ignored. `null` gives
    /// `None`, which means no limit.
    pub fn parse_setting(value: &str) -> Result<Option<Self>, WorldBoundsError> {
        let value = value.trim();
        if value == "null" {
            return Ok(None);
        }
        if let Some(list) = value.strip_prefix('(').and_then(|v| v.strip_suffix(')')) {
            let numbers = list
                .split(',')
                .map(|n| n.trim().parse::<i32>())
                .collect::<Result<Vec<_>, _>>()
                .map_err(|_| WorldBoundsError::Syntax)?;
            return match numbers[..] {
                [x, y, z] => {
                    let extents = IVec3::new(x, y, z);
                    if extents.cmplt(IVec3::ZERO).any() {
                        return Err(WorldBoundsError::Negative);
                    }
                    Ok(Some(Self::from_half_extents(extents.as_uvec3())))
                }
                [x1, y1, z1, x2, y2, z2] => Ok(Some(Self::from_corners(
                    ChunkPos::new(x1, y1, z1),
                    ChunkPos::new(x2, y2, z2),
                ))),
                _ => Err(WorldBoundsError::Syntax),
            };
        }
        let radius: i32 = value.parse().map_err(|_| WorldBoundsError::Syntax)?;
        if radius < 0 {
            return Err(WorldBoundsError::Negative);
        }
        Ok(Some(Self::from_radius(radius as u32)))
    }
}

/// Writes the two-corner form, `(x1,y1,z1,x2,y2,z2)`, which parses back to
/// the same bounds.
impl std::fmt::Display for WorldBounds {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let (a, b) = (self.min, self.max);
        write!(f, "({},{},{},{},{},{})", a.x, a.y, a.z, b.x, b.y, b.z)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(value: &str) -> Option<WorldBounds> {
        WorldBounds::parse_setting(value).unwrap()
    }

    fn size(bounds: WorldBounds) -> IVec3 {
        *bounds.max() - *bounds.min() + IVec3::ONE
    }

    #[test]
    fn null_is_no_limit() {
        assert_eq!(parse("null"), None);
        assert_eq!(parse("  null "), None);
    }

    #[test]
    fn radius_is_the_same_half_extent_on_every_axis() {
        let bounds = parse("3").unwrap();
        assert_eq!(size(bounds), IVec3::splat(7));
        assert_eq!(bounds.min(), ChunkPos::new(-3, -3, -3));
        assert_eq!(bounds.max(), ChunkPos::new(3, 3, 3));
        assert_eq!(size(parse("0").unwrap()), IVec3::ONE);
    }

    #[test]
    fn half_extents_do_not_count_the_origin() {
        let bounds = parse("(1, 2, 1)").unwrap();
        assert_eq!(size(bounds), IVec3::new(3, 5, 3));
        assert_eq!(bounds.min(), ChunkPos::new(-1, -2, -1));
        assert_eq!(bounds.chunks().count(), 45);
    }

    #[test]
    fn corners_are_inclusive_and_sorted() {
        let bounds = parse("(1,2,3,4,5,6)").unwrap();
        assert_eq!(bounds.min(), ChunkPos::new(1, 2, 3));
        assert_eq!(bounds.max(), ChunkPos::new(4, 5, 6));
        assert_eq!(parse("(4,2,6,1,5,3)"), Some(bounds));
        assert_eq!(parse("(-2,-2,-2,-1,-1,-1)").unwrap().chunks().count(), 8);
    }

    #[test]
    fn display_round_trips() {
        for value in ["3", "(1,2,1)", "(1,2,3,4,5,6)", "(-5,0,2,3,-1,9)"] {
            let bounds = parse(value).unwrap();
            assert_eq!(parse(&bounds.to_string()), Some(bounds));
        }
    }

    #[test]
    fn contains_the_boundary_but_not_past_it() {
        for value in ["3", "(1,2,1)", "(1,2,3,4,5,6)"] {
            let bounds = parse(value).unwrap();
            for corner in [bounds.min(), bounds.max()] {
                assert!(bounds.contains(corner), "{value} {corner}");
            }
            for axis in [IVec3::X, IVec3::Y, IVec3::Z] {
                assert!(!bounds.contains(ChunkPos(*bounds.min() - axis)), "{value}");
                assert!(!bounds.contains(ChunkPos(*bounds.max() + axis)), "{value}");
            }
        }
    }

    #[test]
    fn rejects_other_values() {
        for value in [
            "",
            "true",
            "1.5",
            "(1,2)",
            "(1,2,3,4)",
            "(1,2,3",
            "1,2,3",
            "(a,b,c)",
            "()",
            "NULL",
        ] {
            assert_eq!(
                WorldBounds::parse_setting(value),
                Err(WorldBoundsError::Syntax),
                "{value:?}"
            );
        }
        for value in ["-1", "(0,-1,0)"] {
            assert_eq!(
                WorldBounds::parse_setting(value),
                Err(WorldBoundsError::Negative),
                "{value:?}"
            );
        }
    }
}
