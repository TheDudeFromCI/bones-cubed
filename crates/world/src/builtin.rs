//! Content built into Bones³, embedded in the binary as the `bones3` pack.

use std::path::{Path, PathBuf};

use bevy::asset::io::embedded::EmbeddedAssetRegistry;
use bevy::prelude::*;
use bones_cubed_block::asset::Block;

use crate::pack::Pack;

/// Name of the built-in pack.
pub const BUILTIN_PACK: &str = "bones3";

/// Asset path of the built-in pack file.
pub const BUILTIN_PACK_PATH: &str = "embedded://bones3/bones3.pack";

/// Asset path of `<block:bones3:air>`.
pub const AIR_PATH: &str = "embedded://bones3/blocks/air.block";

/// Asset path of `<block:bones3:composite>`.
pub const COMPOSITE_PATH: &str = "embedded://bones3/blocks/composite.block";

const FILES: [(&str, &[u8]); 3] = [
    (
        "bones3/bones3.pack",
        include_bytes!("../assets/bones3/bones3.pack"),
    ),
    (
        "bones3/blocks/air.block",
        include_bytes!("../assets/bones3/blocks/air.block"),
    ),
    (
        "bones3/blocks/composite.block",
        include_bytes!("../assets/bones3/blocks/composite.block"),
    ),
];

/// Handles to the built-in content. The world plugin loads the `bones3`
/// pack in `PreStartup` and keeps it alive, so its content is always
/// registered.
#[derive(Resource)]
pub struct BuiltinContent {
    pack: Handle<Pack>,
    air: Handle<Block>,
    composite: Handle<Block>,
}

impl BuiltinContent {
    /// The `bones3` pack.
    pub fn pack(&self) -> &Handle<Pack> {
        &self.pack
    }

    /// `<block:bones3:air>`, an empty block.
    pub fn air(&self) -> &Handle<Block> {
        &self.air
    }

    /// `<block:bones3:composite>`, the block for cells that hold several
    /// blocks. Its state is an index into its chunk's compositions; see
    /// [`BChunk::compositions`](crate::chunk::BChunk::compositions).
    pub fn composite(&self) -> &Handle<Block> {
        &self.composite
    }
}

pub(super) fn register(app: &mut App) {
    let registry = app.world().resource::<EmbeddedAssetRegistry>();
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("assets");
    for (path, bytes) in FILES {
        registry.insert_asset(root.join(path), &PathBuf::from(path), bytes);
    }
    // Loaded at startup, once every plugin has registered its asset types.
    app.add_systems(PreStartup, load_builtin_content);
}

fn load_builtin_content(server: Res<AssetServer>, mut commands: Commands) {
    commands.insert_resource(BuiltinContent {
        pack: server.load(BUILTIN_PACK_PATH),
        air: server.load(AIR_PATH),
        composite: server.load(COMPOSITE_PATH),
    });
}
