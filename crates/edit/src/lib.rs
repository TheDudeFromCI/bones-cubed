//! Edits for Bones³ worlds: shapes, filters, a queue that waits for chunks,
//! and undo history. This crate never reads input; tools turn input into
//! edits.

use bevy::prelude::*;
use bones_cubed_world::WorldSystemSets;

pub mod change;
pub mod edit;
pub mod filter;
#[cfg(feature = "gizmos")]
pub mod gizmos;
pub mod queue;
pub mod shape;
pub mod writer;

/// Runs edit queues. Added by `BonesCubedPlugin`.
pub struct EditPlugin;

impl Plugin for EditPlugin {
    fn build(&self, app: &mut App) {
        app.add_systems(
            Update,
            (
                queue::start_edits.in_set(EditSystems::Start),
                queue::apply_edits.in_set(EditSystems::Apply),
            ),
        )
        .configure_sets(
            Update,
            (
                EditSystems::Start,
                EditSystems::RequestChunks,
                EditSystems::Apply,
            )
                .chain()
                .before(WorldSystemSets::SyncFixedActors),
        );

        #[cfg(feature = "gizmos")]
        {
            gizmos::configure(app);
            app.add_systems(
                PostUpdate,
                gizmos::draw_previews.after(TransformSystems::Propagate),
            );
        }
    }
}

/// System sets of the edit queue, in `Update`, in this order, before
/// [`WorldSystemSets::SyncFixedActors`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, SystemSet)]
pub enum EditSystems {
    /// Starts the next queued edit of each idle queue.
    Start,
    /// Chunk sources load and create the chunks running edits need.
    RequestChunks,
    /// Runs edits whose chunks are ready.
    Apply,
}
