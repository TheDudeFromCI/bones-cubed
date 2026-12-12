//! Shape settings (slab, ramp, edge, corner and stairs) that the Edit block
//! inspector shows and changes, and the block states they make.

use bevy::math::IVec3;
use bones_cubed::block::asset::Block;
use bones_cubed::block::shape::{
    Corner,
    Edge,
    Ramp,
    RampProfile,
    ShapeKind,
    ShapeProperties,
    Slab,
    Stairs,
};
use neko_maid::prelude::*;

/// The step counts the stairs controls offer, by [`Stairs::steps`].
const STAIR_STEPS: [&str; 4] = ["2", "3", "4", "6"];

/// The ramp profiles the ramp controls offer: which of the ramp's thickness or
/// width is set, while the other fills the block.
const RAMP_PROFILES: [&str; 2] = ["Thickness", "Width"];

/// Properties for each shape.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) struct ShapeSettings {
    pub slab: Slab,
    pub ramp: Ramp,
    pub edge: Edge,
    pub corner: Corner,
    pub stairs: Stairs,
}

impl ShapeSettings {
    /// The properties for `kind`.
    pub fn properties(&self, kind: ShapeKind) -> ShapeProperties {
        match kind {
            ShapeKind::Slab => ShapeProperties::Slab(self.slab),
            ShapeKind::Ramp => ShapeProperties::Ramp(self.ramp),
            ShapeKind::Edge => ShapeProperties::Edge(self.edge),
            ShapeKind::Corner => ShapeProperties::Corner(self.corner),
            ShapeKind::Stairs => ShapeProperties::Stairs(self.stairs),
        }
    }

    /// Makes `properties` the settings for their shape.
    pub fn set(&mut self, properties: ShapeProperties) {
        match properties {
            ShapeProperties::Slab(slab) => self.slab = slab,
            ShapeProperties::Ramp(ramp) => self.ramp = ramp,
            ShapeProperties::Edge(edge) => self.edge = edge,
            ShapeProperties::Corner(corner) => self.corner = corner,
            ShapeProperties::Stairs(stairs) => self.stairs = stairs,
        }
    }

    /// Applies a `{ name, value }` event from the shape panel. Returns
    /// whether it was one of the shape settings. Sizes are shown from 1:
    /// eighths for slabs and ramp profiles, sixteenths for edges and
    /// corners. Ramp heights are shown as stored, in eighths: the start from
    /// 0 to 7, the end from 1 to 8.
    pub fn apply(&mut self, name: &str, value: &Value) -> bool {
        let size = |max: u8| {
            value
                .as_f64()
                .map(|n| (n.round() as i64 - 1).clamp(0, i64::from(max)) as u8)
        };
        let height = |old: u8, min: u8, max: u8| {
            value.as_f64().map_or(old, |n| {
                (n.round() as i64).clamp(i64::from(min), i64::from(max)) as u8
            })
        };
        let ramp_size = self.ramp.profile.size();
        let on = |old: bool| value.as_bool().unwrap_or(old);
        match name {
            "slab-height" => self.slab.height = size(Slab::MAX_HEIGHT).unwrap_or(self.slab.height),
            "slab-centered" => self.slab.centered = on(self.slab.centered),
            "ramp-start" => self.ramp.start = height(self.ramp.start, 0, Ramp::MAX_START),
            "ramp-end" => self.ramp.end = height(self.ramp.end, 1, Ramp::MAX_HEIGHT),
            "ramp-profile" => match value.as_str() {
                Some("Thickness") => self.ramp.profile = RampProfile::Thickness(ramp_size),
                Some("Width") => self.ramp.profile = RampProfile::Width(ramp_size),
                _ => {}
            },
            "ramp-size" => {
                let size = height(ramp_size, 1, Ramp::MAX_HEIGHT);
                self.ramp.profile = match self.ramp.profile {
                    RampProfile::Thickness(_) => RampProfile::Thickness(size),
                    RampProfile::Width(_) => RampProfile::Width(size),
                };
            }
            "edge-thickness" => {
                self.edge.thickness = size(Edge::MAX_THICKNESS).unwrap_or(self.edge.thickness)
            }
            "edge-face" => self.edge.face = on(self.edge.face),
            "edge-center" => self.edge.center = on(self.edge.center),
            "corner-thickness" => {
                self.corner.thickness = size(Corner::MAX_THICKNESS).unwrap_or(self.corner.thickness)
            }
            "corner-edge" => self.corner.edge = on(self.corner.edge),
            "corner-face" => self.corner.face = on(self.corner.face),
            "corner-center" => self.corner.center = on(self.corner.center),
            "stairs-steps" => {
                if let Some(steps) = value
                    .as_str()
                    .and_then(|steps| STAIR_STEPS.iter().position(|s| *s == steps))
                {
                    self.stairs.steps = steps as u8;
                }
            }
            "stairs-inner" => self.stairs.inner = on(self.stairs.inner),
            "stairs-outer" => self.stairs.outer = on(self.stairs.outer),
            _ => return false,
        }
        true
    }

    /// The controls' display values, shared by placement and the inspector.
    pub fn values(&self) -> Value {
        let size = |value: u8| u32::from(value) + 1;
        Value::dict([
            ("slab-height", Value::from(size(self.slab.height))),
            ("slab-centered", Value::from(self.slab.centered)),
            ("ramp-start", Value::from(u32::from(self.ramp.start))),
            ("ramp-end", Value::from(u32::from(self.ramp.end))),
            (
                "ramp-profile",
                Value::from(match self.ramp.profile {
                    RampProfile::Thickness(_) => RAMP_PROFILES[0],
                    RampProfile::Width(_) => RAMP_PROFILES[1],
                }),
            ),
            (
                "ramp-size",
                Value::from(u32::from(self.ramp.profile.size())),
            ),
            ("edge-thickness", Value::from(size(self.edge.thickness))),
            ("edge-face", Value::from(self.edge.face)),
            ("edge-center", Value::from(self.edge.center)),
            ("corner-thickness", Value::from(size(self.corner.thickness))),
            ("corner-edge", Value::from(self.corner.edge)),
            ("corner-face", Value::from(self.corner.face)),
            ("corner-center", Value::from(self.corner.center)),
            (
                "stairs-steps",
                Value::from(STAIR_STEPS[usize::from(self.stairs.steps & 0b11)]),
            ),
            ("stairs-inner", Value::from(self.stairs.inner)),
            ("stairs-outer", Value::from(self.stairs.outer)),
        ])
    }

    /// The state to place `block` with, against a face pointing along
    /// `normal`: the block's local up points away from the face, and a shape
    /// gets these settings. Blocks that cannot turn that way keep their
    /// default orientation.
    pub fn placement_state(&self, block: &Block, normal: IVec3) -> u16 {
        let state = match block.shape_kind() {
            Some(kind) => self.properties(kind).apply(0),
            None => 0,
        };
        block.facing(state, normal)
    }
}

#[cfg(test)]
mod tests {
    use bones_cubed::block::models::BlockModel;
    use bones_cubed::block::rotation::BlockRotation;

    use super::*;

    #[test]
    fn panel_events_change_the_settings() {
        let mut settings = ShapeSettings::default();
        assert!(settings.apply("slab-height", &Value::from(4.0)));
        assert!(settings.apply("slab-centered", &Value::from(true)));
        assert!(settings.apply("edge-thickness", &Value::from(40.0)));
        assert!(settings.apply("corner-face", &Value::from(true)));
        assert!(settings.apply("stairs-steps", &Value::from("6")));
        assert!(settings.apply("ramp-start", &Value::from(-3.0)));
        assert!(settings.apply("ramp-end", &Value::from(0.0)));
        assert!(settings.apply("ramp-size", &Value::from(3.0)));
        assert!(settings.apply("ramp-profile", &Value::from("Width")));
        assert!(!settings.apply("tool", &Value::from("slab")));
        assert_eq!(
            settings.slab,
            Slab {
                height: 3,
                centered: true,
            }
        );
        assert_eq!(settings.edge.thickness, Edge::MAX_THICKNESS);
        assert!(settings.corner.face);
        assert_eq!(settings.stairs.step_count(), 6);
        // Heights are kept to the range a ramp can store, and switching the
        // profile keeps its size.
        assert_eq!(
            settings.ramp,
            Ramp {
                start: 0,
                end: 1,
                profile: RampProfile::Width(3),
            }
        );
        assert!(settings.apply("ramp-start", &Value::from(9.0)));
        assert_eq!(settings.ramp.start, Ramp::MAX_START);
    }

    #[test]
    fn placed_shapes_stand_on_the_clicked_face() {
        let settings = ShapeSettings {
            slab: Slab {
                height: 2,
                centered: false,
            },
            ..default()
        };
        let slab = Block::new("Slab", BlockModel::Empty).with_rotation(BlockRotation::Full);
        let state = settings.placement_state(&slab, IVec3::NEG_X);
        assert_eq!(slab.basis(state)[1], IVec3::NEG_X);
        // The model is empty here, so there is no shape to apply.
        assert_eq!(slab.shape(state), None);
        let fixed = Block::new("Cube", BlockModel::Empty);
        assert_eq!(settings.placement_state(&fixed, IVec3::X), 0);
    }

    fn default<T: Default>() -> T {
        T::default()
    }
}
