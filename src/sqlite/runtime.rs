use std::collections::{HashMap, HashSet};

use bevy::asset::LoadState;
use bevy::ecs::world::EntityWorldMut;
use bevy::prelude::*;

use super::storage::{ActorCandidate, ActorRow, ChunkRow, LoadBatch, SaveBatch};
use super::{Job, Reply, Request, RequestId, Result, SqliteWorld, WorldFileError, WorldFileEvent};
use crate::actor::asset::Actor;
use crate::actor::scene::ActorInstance;
use crate::actor::{ActorStateRegistry, ActorUuid, ActorVarieties, PreparedActorState};
use crate::block::asset::Block;
use crate::common::ContentId;
use crate::world::chunk::BChunk;
use crate::world::fixed_actor::{FixedActor, FixedActorTypes};
use crate::world::pack::ContentRegistry;
use crate::world::param::BChunkWriter;
use crate::world::pos::{BlockPos, ChunkPos, LocalPos};
#[cfg(feature = "render")]
use crate::world::remesh::RenderedChunk;
use crate::world::world::BWorld;

pub(super) struct PendingFixed {
    request: RequestId,
    row: ActorRow,
    anchor: BlockPos,
    actor: Handle<Actor>,
    replacement: Handle<Block>,
    size: UVec3,
    reported_error: bool,
}

pub(super) fn update(ecs: &mut World) {
    if !ecs.contains_resource::<SqliteWorld>() {
        return;
    }
    ecs.resource_scope(|ecs, mut file: Mut<SqliteWorld>| {
        while let Ok(reply) = file.replies.try_recv() {
            match reply {
                Reply::Opened(result) => file.events.push_back(WorldFileEvent::Opened(result)),
                Reply::Saved(id, result) => {
                    file.events.push_back(WorldFileEvent::Saved(id, result))
                }
                Reply::Loaded(id, Err(error)) => {
                    file.events
                        .push_back(WorldFileEvent::Loaded(id, Err(error)));
                }
                Reply::Loaded(id, Ok(batch)) => file.awaiting_assets.push((id, batch)),
            }
        }

        let world = file.world;
        for (id, batch) in std::mem::take(&mut file.awaiting_assets) {
            match prepare_chunk(ecs, world, id, &batch) {
                Ok(Some((chunk, actors, fixed))) => {
                    let chunk = (ChildOf(world), chunk);
                    #[cfg(feature = "render")]
                    let chunk = (chunk, RenderedChunk::default());
                    let entity = ecs.spawn(chunk).id();
                    for (row, actor, state) in actors {
                        let mut entity = ecs.spawn((
                            ChildOf(world),
                            ActorInstance(actor),
                            saved_uuid(&row),
                        ));
                        insert_state(&mut entity, &row, state);
                    }
                    file.awaiting_footprint.extend(fixed);
                    file.events
                        .push_back(WorldFileEvent::Loaded(id, Ok(entity)));
                }
                Ok(None) => file.awaiting_assets.push((id, batch)),
                Err(error) => file
                    .events
                    .push_back(WorldFileEvent::Loaded(id, Err(error))),
            }
        }

        for mut fixed in std::mem::take(&mut file.awaiting_footprint) {
            match restore_fixed(ecs, world, &fixed) {
                Ok(true) => {}
                Ok(false) => file.awaiting_footprint.push(fixed),
                Err(error) => {
                    if !fixed.reported_error {
                        file.events
                            .push_back(WorldFileEvent::FixedActorFailed(fixed.request, error));
                        fixed.reported_error = true;
                    }
                    file.awaiting_footprint.push(fixed);
                }
            }
        }

        while let Some((id, request)) = file.requests.pop_front() {
            match request {
                Request::Load(pos) => {
                    if file.jobs.send(Job::Load(id, pos)).is_err() {
                        file.events.push_back(WorldFileEvent::Loaded(
                            id,
                            Err(WorldFileError::Disconnected),
                        ));
                    }
                }
                Request::Save(positions) => {
                    let batch =
                        snapshot(ecs, world, &file.air, positions, &file.awaiting_footprint);
                    let result = batch.and_then(|batch| {
                        file.jobs
                            .send(Job::Save(id, batch))
                            .map_err(|_| WorldFileError::Disconnected)
                    });
                    if let Err(error) = result {
                        file.events.push_back(WorldFileEvent::Saved(id, Err(error)));
                    }
                }
            }
        }
    });
}

fn snapshot(
    ecs: &mut World,
    world: Entity,
    air: &Handle<Block>,
    positions: Vec<ChunkPos>,
    pending: &[PendingFixed],
) -> Result<SaveBatch> {
    let mut query = ecs.query::<(
        Entity,
        &ActorUuid,
        &ActorInstance,
        &Transform,
        &ChildOf,
        Option<&FixedActor>,
    )>();
    let parent = ecs
        .get::<BWorld>(world)
        .ok_or(WorldFileError::MissingWorld(world))?;
    let registry = ecs.resource::<ContentRegistry>();
    let types = ecs.resource::<FixedActorTypes>();
    let states = ecs.resource::<ActorStateRegistry>();
    let mut selected = HashSet::new();
    let mut queue = positions;
    let mut chunks = Vec::new();
    while let Some(pos) = queue.pop() {
        if !selected.insert(pos) {
            continue;
        }
        for fixed in pending {
            if footprint_chunks(fixed.anchor, fixed.size)?.any(|p| p == pos) {
                return Err(WorldFileError::PendingFootprint(pos));
            }
        }
        let entity = parent
            .get_chunk(pos)
            .ok_or(WorldFileError::MissingChunk(pos))?;
        let chunk = ecs
            .get::<BChunk>(entity)
            .ok_or(WorldFileError::MissingChunk(pos))?;
        let mut fixed_actors = HashSet::new();
        let mut palette = Vec::new();
        let mut keys = HashMap::new();
        let mut cells = Vec::with_capacity(4096);
        for (local, block) in chunk.blocks() {
            let block = if types.actor(block).is_some() {
                let entity = chunk.get_fixed_actor(local).ok_or(WorldFileError::Invalid(
                    "fixed actor backing block has no live actor before save",
                ))?;
                let (anchor, actor) = fixed_anchor(ecs, entity)?;
                if fixed_actors.insert(entity) {
                    queue.extend(
                        footprint_chunks(anchor, actor.size())?.filter(|p| !selected.contains(p)),
                    );
                }
                actor.replacement_block().unwrap_or(air)
            } else {
                block
            };
            let key = match keys.get(&block.id()) {
                Some(&key) => key,
                None => {
                    let key = palette.len() as u16;
                    palette.push(content_id(registry, block)?);
                    keys.insert(block.id(), key);
                    key
                }
            };
            cells.push(key);
        }
        chunks.push(ChunkRow {
            pos,
            palette,
            cells,
        });
    }

    let mut actors = HashMap::new();
    for (entity, uuid, actor, transform, child, fixed) in query.iter(ecs) {
        let parent = child.parent();
        let parent_chunk = ecs.get::<BChunk>(parent).filter(|_| {
            ecs.get::<ChildOf>(parent)
                .is_some_and(|p| p.parent() == world)
        });
        if parent != world && parent_chunk.is_none() {
            continue;
        }
        let fixed_data = fixed
            .map(|fixed| {
                let (anchor, _) = fixed_anchor(ecs, entity)?;
                Ok::<_, WorldFileError>((anchor, fixed.replacement_block().unwrap_or(air)))
            })
            .transpose()?;
        let mut transform = *transform;
        let chunk = if let Some((anchor, _)) = fixed_data {
            anchor.chunk_pos()
        } else {
            if let Some(parent) = parent_chunk {
                transform.translation += parent.pos().as_vec3() * 16.0;
            }
            BlockPos::from(transform.translation.floor().as_ivec3()).chunk_pos()
        };
        let uuid = *uuid.0.as_bytes();
        let row = (|| {
            let pose = pose(transform)?;
            let anchor = fixed_data
                .map(|(pos, air)| Ok::<_, WorldFileError>((pos, content_id(registry, air)?)))
                .transpose()?;
            Ok(ActorRow {
                uuid,
                chunk,
                pose,
                anchor,
                id: content_id(registry, &actor.0)?,
                state: states.encode(&ecs.entity(entity))?,
            })
        })();
        if actors.insert(uuid, ActorCandidate { chunk, row }).is_some() {
            return Err(WorldFileError::Invalid("multiple live actors share a UUID"));
        }
    }
    Ok(SaveBatch { chunks, actors })
}

fn content_id<A: Asset>(registry: &ContentRegistry, handle: &Handle<A>) -> Result<ContentId> {
    registry
        .id(handle.id())
        .cloned()
        .ok_or_else(|| WorldFileError::UnlistedAsset(handle.id().untyped()))
}

fn fixed_anchor(ecs: &World, entity: Entity) -> Result<(BlockPos, &FixedActor)> {
    let fixed = ecs
        .get::<FixedActor>(entity)
        .ok_or(WorldFileError::Invalid("missing fixed actor"))?;
    let pos = ecs
        .get::<ChildOf>(entity)
        .and_then(|parent| ecs.get::<BChunk>(parent.parent()))
        .ok_or(WorldFileError::Invalid("fixed actor has no anchor chunk"))?
        .pos()
        .0;
    let local = IVec3::from(fixed.pos());
    let anchor = |axis: i32, offset: i32| axis.checked_mul(16).and_then(|x| x.checked_add(offset));
    let (Some(x), Some(y), Some(z)) = (
        anchor(pos.x, local.x),
        anchor(pos.y, local.y),
        anchor(pos.z, local.z),
    ) else {
        return Err(WorldFileError::Invalid(
            "fixed actor anchor exceeds block coordinate range",
        ));
    };
    Ok((BlockPos::new(x, y, z), fixed))
}

fn footprint_chunks(anchor: BlockPos, size: UVec3) -> Result<impl Iterator<Item = ChunkPos>> {
    let end =
        |start: i32, length: u32| i32::try_from(i64::from(start) + i64::from(length) - 1).ok();
    let (Some(x), Some(y), Some(z)) = (
        end(anchor.x, size.x),
        end(anchor.y, size.y),
        end(anchor.z, size.z),
    ) else {
        return Err(WorldFileError::Invalid(
            "fixed actor footprint exceeds block coordinate range",
        ));
    };
    let first = anchor.chunk_pos();
    let last = BlockPos::new(x, y, z).chunk_pos();
    Ok((first.z ..= last.z).flat_map(move |z| {
        (first.y ..= last.y)
            .flat_map(move |y| (first.x ..= last.x).map(move |x| ChunkPos::new(x, y, z)))
    }))
}

type PreparedChunk = (
    BChunk,
    Vec<(ActorRow, Handle<Actor>, PreparedActorState)>,
    Vec<PendingFixed>,
);

fn prepare_chunk(
    ecs: &World,
    world: Entity,
    request: RequestId,
    batch: &LoadBatch,
) -> Result<Option<PreparedChunk>> {
    let chunk = &batch.chunk;
    let parent = ecs
        .get::<BWorld>(world)
        .ok_or(WorldFileError::MissingWorld(world))?;
    if parent.get_chunk(chunk.pos).is_some() {
        return Err(WorldFileError::AlreadyLoaded(chunk.pos));
    }
    let registry = ecs.resource::<ContentRegistry>();
    for name in &batch.catalog.packs {
        if !registry.contains_pack(name) {
            return Err(WorldFileError::MissingPack(name.clone()));
        }
    }
    for id in batch.catalog.blocks() {
        handle::<Block>(registry, id)?;
    }
    let palette = chunk
        .palette
        .iter()
        .map(|id| handle::<Block>(registry, id))
        .collect::<Result<Vec<_>>>()?;
    for (id, block) in chunk.palette.iter().zip(&palette) {
        if !asset_ready(ecs, id, block)? {
            return Ok(None);
        }
    }
    let mut free = Vec::new();
    let mut fixed = Vec::new();
    let states = ecs.resource::<ActorStateRegistry>();
    for row in &batch.actors {
        let actor = handle::<Actor>(registry, &row.id)?;
        if !asset_ready(ecs, &row.id, &actor)? {
            return Ok(None);
        }
        let definition = ecs.resource::<Assets<Actor>>().get(&actor).unwrap();
        if let Some((anchor, air)) = &row.anchor {
            if !definition.is_fixed() {
                return Err(WorldFileError::Invalid(
                    "saved fixed actor definition is no longer fixed",
                ));
            }
            let replacement = handle::<Block>(registry, air)?;
            if !asset_ready(ecs, air, &replacement)? {
                return Ok(None);
            }
            fixed.push(PendingFixed {
                request,
                row: row.clone(),
                anchor: *anchor,
                actor,
                replacement,
                size: definition.size(),
                reported_error: false,
            });
        } else {
            let variety = ecs.resource::<ActorVarieties>().prepare(&actor, definition);
            free.push((row.clone(), actor, states.decode(row.state.clone(), variety)?));
        }
    }
    let mut loaded = BChunk::new(chunk.pos, palette[0].clone());
    for (index, &key) in chunk.cells.iter().enumerate() {
        let index = index as i32;
        let local = LocalPos::new(index % 16, index / 16 % 16, index / 256);
        loaded.set_block_unchecked(local, &palette[usize::from(key)]);
    }
    Ok(Some((loaded, free, fixed)))
}

fn handle<A: Asset>(registry: &ContentRegistry, id: &ContentId) -> Result<Handle<A>> {
    registry
        .handle(id)
        .and_then(|handle| handle.clone().try_typed().ok())
        .ok_or_else(|| WorldFileError::MissingContent(id.clone()))
}

fn asset_ready<A: Asset>(ecs: &World, id: &ContentId, handle: &Handle<A>) -> Result<bool> {
    if ecs.resource::<Assets<A>>().contains(handle) {
        return Ok(true);
    }
    if let LoadState::Failed(error) = ecs.resource::<AssetServer>().load_state(handle.id()) {
        return Err(WorldFileError::AssetFailed(id.clone(), error.to_string()));
    }
    Ok(false)
}

fn restore_fixed(ecs: &mut World, world: Entity, fixed: &PendingFixed) -> Result<bool> {
    let parent = ecs
        .get::<BWorld>(world)
        .ok_or(WorldFileError::MissingWorld(world))?;
    if !footprint_chunks(fixed.anchor, fixed.size)?.all(|pos| parent.get_chunk(pos).is_some()) {
        return Ok(false);
    }
    let definitions = ecs.resource::<Assets<Actor>>();
    let definition = definitions
        .get(&fixed.actor)
        .ok_or_else(|| WorldFileError::MissingContent(fixed.row.id.clone()))?;
    let name = definition.name().to_owned();
    let variety = ecs.resource::<ActorVarieties>().prepare(&fixed.actor, definition);
    let state = ecs
        .resource::<ActorStateRegistry>()
        .decode(fixed.row.state.clone(), variety)?;
    let marker = ecs.resource_scope(|ecs, mut types: Mut<FixedActorTypes>| {
        types.register_sized(
            &mut ecs.resource_mut::<Assets<Block>>(),
            fixed.actor.clone(),
            name,
            fixed.size,
        )
    });
    let spawned = ecs
        .run_system_cached_with(
            place_fixed,
            (
                world,
                fixed.anchor,
                marker,
                fixed.replacement.clone(),
                saved_uuid(&fixed.row),
            ),
        )
        .map_err(|_| WorldFileError::MissingWorld(world))?;
    let entity = spawned.ok_or(WorldFileError::Footprint(fixed.anchor))?;
    insert_state(&mut ecs.entity_mut(entity), &fixed.row, state);
    Ok(true)
}

fn place_fixed(
    In((world, anchor, marker, replacement, uuid)): In<(
        Entity,
        BlockPos,
        Handle<Block>,
        Handle<Block>,
        ActorUuid,
    )>,
    worlds: Query<&BWorld>,
    mut chunks: BChunkWriter,
) -> Option<Entity> {
    chunks.try_place_fixed_actor(worlds.get(world).ok()?, anchor, &marker, &replacement, uuid)
}

fn pose(transform: Transform) -> Result<[f32; 10]> {
    let [x, y, z] = transform.translation.to_array();
    let [qx, qy, qz, qw] = transform.rotation.to_array();
    let [sx, sy, sz] = transform.scale.to_array();
    let pose = [x, y, z, qx, qy, qz, qw, sx, sy, sz];
    if pose.iter().all(|n| n.is_finite()) {
        Ok(pose)
    } else {
        Err(WorldFileError::Invalid(
            "actor transform contains a non-finite value",
        ))
    }
}

fn saved_uuid(row: &ActorRow) -> ActorUuid {
    ActorUuid(uuid::Uuid::from_bytes(row.uuid))
}

fn saved_transform(row: &ActorRow) -> Transform {
    let [x, y, z, qx, qy, qz, qw, sx, sy, sz] = row.pose;
    Transform {
        translation: Vec3::new(x, y, z),
        rotation: Quat::from_xyzw(qx, qy, qz, qw),
        scale: Vec3::new(sx, sy, sz),
    }
}

fn insert_state(entity: &mut EntityWorldMut<'_>, row: &ActorRow, state: PreparedActorState) {
    state.insert(entity);
    entity.insert(saved_transform(row));
}
