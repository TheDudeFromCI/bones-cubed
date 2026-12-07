//! The core plugin for Bones Cubed.

use bevy::prelude::*;
pub use bones_cubed_actor as actor;
pub use bones_cubed_block as block;
pub use bones_cubed_common as common;
pub use bones_cubed_edit as edit;
pub use bones_cubed_schematic as schematic;
pub use bones_cubed_tileset as tileset;
pub use bones_cubed_world as world;

#[cfg(feature = "sqlite")]
pub mod sqlite;
pub mod utils;

extern crate self as bones_cubed;

pub struct BonesCubedPlugin;
impl Plugin for BonesCubedPlugin {
    fn build(&self, app_: &mut App) {
        app_.add_plugins(actor::ActorPlugin)
            .add_plugins(tileset::TilesetPlugin)
            .add_plugins(block::BlockPlugin)
            .add_plugins(world::WorldPlugin)
            .add_plugins(edit::EditPlugin)
            .add_plugins(schematic::SchematicPlugin);

        #[cfg(feature = "gizmos")]
        app_.add_plugins(utils::gizmos::B3GizmosPlugin);
    }
}
