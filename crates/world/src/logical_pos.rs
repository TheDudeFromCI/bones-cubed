//! The block an actor occupies, apart from where it is drawn.

use bevy::prelude::*;
use bones_cubed_actor::scene::ActorInstance;

use crate::chunk::BChunk;
use crate::pos::BlockPos;

/// The block an actor logically occupies, in the coordinates of its
/// [`BWorld`](crate::world::BWorld).
///
/// The actor's [`Transform`] is its visual position. The two are usually
/// aligned, but they are allowed to differ. An actor standing in a half slab's
/// cell is logically inside the slab, but its transform is raised by half a
/// block so it appears to stand on top. A walking actor can snap its logical
/// position to the next block while its transform moves there over several
/// frames.
///
/// The position is in world coordinates even when the actor is a child of a
/// chunk. Bones³ never moves the transform when this changes, and never
/// changes this when the transform moves.
///
/// Every [`ActorInstance`] gets one when the
/// [`WorldPlugin`](crate::WorldPlugin) is added:
///
/// - A [`FixedActor`](crate::fixed_actor::FixedActor) gets its anchor, the
///   minimum corner of its footprint. Changing it does not move the actor or
///   its footprint.
/// - A dynamic actor spawned without one gets the block that contains its
///   transform's translation, offset by its parent chunk if it has one. Spawn
///   it with a `LogicalPos` to choose a different block.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Component, Deref, DerefMut, Reflect)]
#[type_path = "bones_cubed::world::logical_pos"]
pub struct LogicalPos(pub BlockPos);

impl LogicalPos {
    /// Creates a logical position at the given block.
    #[must_use]
    pub fn new(x: i32, y: i32, z: i32) -> Self {
        Self(BlockPos::new(x, y, z))
    }

    /// The block that contains a world-space translation.
    #[must_use]
    pub fn containing(translation: Vec3) -> Self {
        Self(BlockPos(translation.floor().as_ivec3()))
    }

    /// The centre of the bottom face of the block, in world space. This is
    /// where a one-block actor stands when its visual and logical positions
    /// are aligned.
    #[must_use]
    pub fn bottom_center(self) -> Vec3 {
        self.0.as_vec3() + Vec3::new(0.5, 0.0, 0.5)
    }
}

impl From<BlockPos> for LogicalPos {
    fn from(pos: BlockPos) -> Self {
        Self(pos)
    }
}

impl From<LogicalPos> for BlockPos {
    fn from(pos: LogicalPos) -> Self {
        pos.0
    }
}

/// Gives a dynamic actor spawned without a logical position the block that
/// contains its transform.
pub(super) fn init_logical_pos(
    trigger: On<Add<ActorInstance>>,
    actors: Query<(&Transform, Option<&ChildOf>), Without<LogicalPos>>,
    chunks: Query<&BChunk>,
    mut commands: Commands,
) {
    let Ok((transform, parent)) = actors.get(trigger.entity) else {
        return;
    };
    let mut translation = transform.translation;
    if let Some(chunk) = parent.and_then(|parent| chunks.get(parent.parent()).ok()) {
        translation += chunk.pos().as_vec3() * 16.0;
    }
    commands
        .entity(trigger.entity)
        .try_insert_if_new(LogicalPos::containing(translation));
}

#[cfg(test)]
mod tests {
    use bones_cubed_block::asset::Block;

    use super::*;
    use crate::pos::ChunkPos;

    #[test]
    fn dynamic_actors_start_in_the_block_containing_their_transform() {
        let mut app = App::new();
        app.add_observer(init_logical_pos);
        let ecs = app.world_mut();
        let chunk = ecs
            .spawn(BChunk::new(
                ChunkPos::new(1, 0, -1),
                Handle::<Block>::default(),
            ))
            .id();
        let free = ecs
            .spawn((
                ActorInstance(Handle::default()),
                Transform::from_xyz(3.5, 0.5, -0.5),
            ))
            .id();
        let in_chunk = ecs
            .spawn((
                ChildOf(chunk),
                ActorInstance(Handle::default()),
                Transform::from_xyz(2.5, 1.0, 4.5),
            ))
            .id();
        // Standing on a slab: drawn half a block above its logical cell.
        let explicit = ecs
            .spawn((
                ActorInstance(Handle::default()),
                LogicalPos::new(7, 3, 7),
                Transform::from_xyz(7.5, 3.5, 7.5),
            ))
            .id();
        app.update();
        let ecs = app.world();
        assert_eq!(
            ecs.get::<LogicalPos>(free),
            Some(&LogicalPos::new(3, 0, -1))
        );
        assert_eq!(
            ecs.get::<LogicalPos>(in_chunk),
            Some(&LogicalPos::new(18, 1, -12))
        );
        assert_eq!(
            ecs.get::<LogicalPos>(explicit),
            Some(&LogicalPos::new(7, 3, 7))
        );
    }

    #[test]
    fn containing_floors_each_axis() {
        assert_eq!(
            LogicalPos::containing(Vec3::new(3.5, 0.5, -0.25)),
            LogicalPos::new(3, 0, -1)
        );
        assert_eq!(
            LogicalPos::new(3, 0, -1).bottom_center(),
            Vec3::new(3.5, 0.0, -0.5)
        );
    }
}
