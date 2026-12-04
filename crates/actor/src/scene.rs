use bevy::asset::AsAssetId;
use bevy::prelude::*;

use crate::ActorUuid;
#[cfg(feature = "render")]
use crate::anim::ActorAnimation;
use crate::asset::Actor;

#[cfg(feature = "render")]
mod rendering;
#[cfg(feature = "render")]
pub use rendering::{ActorAppearance, ActorBoneEdit, ActorTextureOverlay, BoneEditMode};
#[cfg(feature = "render")]
pub(crate) use rendering::{ActorModelState, build_actor_models, remove_actor_models};

/// The definition of an actor to spawn. Several actors can share this handle.
#[derive(Debug, Component, Reflect, Deref)]
#[require(Transform, ActorUuid)]
#[cfg_attr(
    feature = "render",
    require(Visibility, ActorAnimation, ActorModelState)
)]
#[type_path = "bones_cubed::actor::scene"]
pub struct ActorInstance(pub Handle<Actor>);

impl AsAssetId for ActorInstance {
    type Asset = Actor;

    fn as_asset_id(&self) -> AssetId<Self::Asset> {
        self.0.id()
    }
}
