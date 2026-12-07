//! Schematics for Bones³: boxes of blocks to copy, save and paste.
//!
//! A [`Schematic`](schematic::Schematic) acts like one large chunk. Each
//! cell has a block and an optional [`SchematicMarker`](marker::SchematicMarker)
//! that decides whether pasting keeps the world's block. Fixed actors are
//! stored as [`ActorConstructor`](schematic::ActorConstructor)s, which say
//! where to create them. Files use the `.b3schem` format in [`format`](mod@format).

use bevy::prelude::*;

pub mod capture;
pub mod format;
pub mod loader;
pub mod marker;
pub mod paste;
pub mod schematic;

/// Registers the [`Schematic`](schematic::Schematic) asset and its `.b3schem`
/// loader. Added by `BonesCubedPlugin`.
pub struct SchematicPlugin;

impl Plugin for SchematicPlugin {
    fn build(&self, app: &mut App) {
        app.init_asset::<schematic::Schematic>()
            .register_asset_loader(loader::SchematicLoader);
    }
}
