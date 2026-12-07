//! Schematic markers: rules that keep a world's block when pasting.

/// A rule on one cell of a schematic. When the schematic is pasted, the
/// world's block in that cell stays if it matches the rule. Otherwise the
/// schematic's own block for the cell is pasted.
///
/// Markers only decide how a schematic is pasted. They are not game content.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum SchematicMarker {
    /// Keeps whatever is in the cell.
    Any,
    /// Keeps a solid block.
    AnySolid,
    /// Keeps a block that is not solid, air included.
    AnyNonSolid,
    /// Keeps any block except air.
    AnyNonAir,
}

impl SchematicMarker {
    /// Every marker, in file code order.
    pub const ALL: [Self; 4] = [
        Self::Any,
        Self::AnySolid,
        Self::AnyNonSolid,
        Self::AnyNonAir,
    ];

    /// The marker's name, such as `any_solid`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Any => "any",
            Self::AnySolid => "any_solid",
            Self::AnyNonSolid => "any_non_solid",
            Self::AnyNonAir => "any_non_air",
        }
    }

    /// The code that stores the marker in a schematic file. `0` means no
    /// marker.
    pub fn code(self) -> u8 {
        match self {
            Self::Any => 1,
            Self::AnySolid => 2,
            Self::AnyNonSolid => 3,
            Self::AnyNonAir => 4,
        }
    }

    /// The marker stored as `code`, if this version knows it.
    pub fn from_code(code: u8) -> Option<Self> {
        Self::ALL.into_iter().find(|marker| marker.code() == code)
    }

    /// Whether the world's cell stays, given what is in it. A cell held by a
    /// fixed actor counts as neither solid nor air.
    pub fn keeps(self, solid: bool, air: bool) -> bool {
        match self {
            Self::Any => true,
            Self::AnySolid => solid,
            Self::AnyNonSolid => !solid,
            Self::AnyNonAir => !air,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn codes_round_trip() {
        for marker in SchematicMarker::ALL {
            assert_eq!(SchematicMarker::from_code(marker.code()), Some(marker));
        }
        assert_eq!(SchematicMarker::from_code(0), None);
        assert_eq!(SchematicMarker::from_code(5), None);
    }

    #[test]
    fn markers_keep_matching_cells() {
        // (solid, air): stone, air, a flower, a fixed actor.
        let cells = [(true, false), (false, true), (false, false), (false, false)];
        let kept = |marker: SchematicMarker| cells.map(|(solid, air)| marker.keeps(solid, air));
        assert_eq!(kept(SchematicMarker::Any), [true; 4]);
        assert_eq!(kept(SchematicMarker::AnySolid), [true, false, false, false]);
        assert_eq!(
            kept(SchematicMarker::AnyNonSolid),
            [false, true, true, true]
        );
        assert_eq!(kept(SchematicMarker::AnyNonAir), [true, false, true, true]);
    }
}
