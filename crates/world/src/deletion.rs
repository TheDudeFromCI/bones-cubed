//! Explicit deletion of saved chunks and actors.

use bevy::prelude::*;

/// Marks a chunk or actor whose saved data should be deleted when it is
/// despawned.
///
/// World files treat a chunk or actor despawned without this component as
/// unloaded: its saved data stays and it can be loaded again. Insert this
/// component before despawning to delete the saved data too. Despawning a
/// marked chunk also deletes the actors despawned with it, including fixed
/// actors whose footprint touches the chunk.
#[derive(Clone, Copy, Debug, Default, Component, Reflect)]
#[component(storage = "SparseSet")]
#[reflect(Component, Default)]
pub struct MarkedForDeletion;
