//! Actor definitions load from `.actor` files with a Blockbench model content ID.
//! Spawn an [ActorInstance](scene::ActorInstance) to render the model, and use
//! [ActorAppearance](scene::ActorAppearance) to customize an individual actor.

extern crate self as bones_cubed_actor;

use bevy::prelude::*;

pub use bones_cubed_actor_derive::ActorState;
pub use state::{
    ActorState, ActorStateRegistry, ActorUuid, PreparedActorState, RegisterActorStateExt,
};

pub use bones_cubed_blockbench as blockbench;

pub mod anim;
pub mod asset;
mod filelayout;
pub mod scene;
mod state;

/// Loads actor definitions and drives their Blockbench rigs at runtime.
pub struct ActorPlugin;
impl Plugin for ActorPlugin {
    fn build(&self, app: &mut App) {
        if !app.is_plugin_added::<blockbench::BlockbenchPlugin>() {
            app.add_plugins(blockbench::BlockbenchPlugin);
        }
        app.init_resource::<ActorStateRegistry>()
            .init_asset::<asset::Actor>()
            .init_asset_loader::<asset::ActorAssetLoader>()
            .register_type::<scene::ActorInstance>()
            .register_type::<scene::ActorAppearance>()
            .register_type::<anim::ActorAnimation>()
            .add_systems(
                Update,
                (
                    (scene::remove_actor_models, scene::build_actor_models)
                        .in_set(ActorSystemSets::BuildActorModel),
                    anim::play_animation.in_set(ActorSystemSets::PlayAnimation),
                ),
            )
            .configure_sets(
                Update,
                (
                    ActorSystemSets::BuildActorModel,
                    ActorSystemSets::PrepareAnimPlayers,
                    ActorSystemSets::PlayAnimation,
                )
                    .chain(),
            );
    }
}

/// Order actor model assembly and playback in the `Update` schedule.
#[derive(Debug, SystemSet, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ActorSystemSets {
    BuildActorModel,
    /// Ordering point for systems that need a built rig before playback.
    PrepareAnimPlayers,
    PlayAnimation,
}
