use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use bevy::asset::{LoadState, UntypedAssetId};
use bevy::ecs::archetype::ArchetypeId;
use bevy::ecs::lifecycle::Despawn;
use bevy::ecs::world::EntityWorldMut;
use bevy::prelude::*;
use bevy::tasks::AsyncComputeTaskPool;
use bevy::tasks::futures::check_ready;

use super::storage::{ActorRow, ChunkRow, LoadBatch, Manifest, ManifestPack, SaveBatch, Settings};
use super::{
    AutoSave,
    ChunkData,
    Job,
    OpenState,
    OpenedFile,
    PackLoadMode,
    ReadJob,
    Reply,
    Request,
    RequestId,
    Result,
    SaveSelection,
    SqliteWorld,
    Unsaved,
    WorldFileError,
    WorldFileEvent,
    chunk_key,
    keys,
    parse_bounds,
    parse_lock,
    setting_error,
};
use crate::actor::asset::Actor;
use crate::actor::scene::ActorInstance;
use crate::actor::{ActorStateRegistry, ActorUuid, ActorVarieties, PreparedActorState};
use crate::block::asset::Block;
use crate::common::{ContentId, ContentKind};
use crate::world::builtin::BuiltinContent;
use crate::world::chunk::BChunk;
use crate::world::deletion::MarkedForDeletion;
use crate::world::fixed_actor::{FixedActor, FixedActorRotation, FixedActorTypes};
use crate::world::generator::WorldGenerators;
use crate::world::logical_pos::LogicalPos;
use crate::world::pack::{ContentRegistry, Pack, version_is_compatible};
use crate::world::param::BChunkWriter;
use crate::world::pos::{BlockPos, ChunkPos, LocalPos};
#[cfg(feature = "render")]
use crate::world::remesh::RenderedChunk;
use crate::world::world::BWorld;

pub(super) struct LiveActor {
    uuid: ActorUuid,
    archetype: ArchetypeId,
}

impl LiveActor {
    fn new(entity: &EntityRef<'_>, uuid: ActorUuid) -> Self {
        Self {
            uuid,
            archetype: entity.archetype().id(),
        }
    }
}

pub(super) struct PendingFixed {
    request: RequestId,
    row: ActorRow,
    anchor: BlockPos,
    actor: Handle<Actor>,
    replacement: Handle<Block>,
    size: UVec3,
    reported_error: bool,
}

pub(super) struct InFlightSave {
    flags: Vec<(Entity, Unsaved)>,
    deletes: HashSet<ActorUuid>,
    pub(super) deleted_chunks: Vec<ChunkPos>,
    saved_chunks: Vec<ChunkPos>,
    fixed_rows: Vec<ActorRow>,
    pub(super) purpose: SavePurpose,
    chunks: HashSet<ChunkPos>,
    actor_chunks: HashMap<ActorUuid, ChunkPos>,
    /// Settings written by this save, restored as unsaved if it fails.
    settings: Settings,
    /// Packs this save adds to the manifest.
    manifest_packs: Vec<String>,
}

impl InFlightSave {
    fn affects_unload(&self, pos: ChunkPos, plan: &UnloadPlan) -> bool {
        self.chunks.contains(&pos)
            || plan.actors.iter().any(|(_, uuid)| {
                self.actor_chunks.contains_key(uuid) || self.deletes.contains(uuid)
            })
    }
}

#[derive(Clone, Copy)]
pub(super) enum SavePurpose {
    Report,
    Delete,
    Unload(ChunkPos),
    Close,
}

fn save_completed(file: &mut SqliteWorld, purpose: SavePurpose, id: RequestId, result: Result<()>) {
    match purpose {
        SavePurpose::Close => match result {
            Ok(()) => file.requests.push_front((id, Request::Close)),
            Err(error) => file
                .events
                .push_back(WorldFileEvent::Closed(id, Err(error))),
        },
        SavePurpose::Unload(pos) => match result {
            Ok(()) => file.requests.push_front((id, Request::Unload(pos))),
            Err(error) => file
                .events
                .push_back(WorldFileEvent::Unloaded(id, Err(error))),
        },
        SavePurpose::Report => file.events.push_back(WorldFileEvent::Saved(id, result)),
        SavePurpose::Delete if result.is_err() => {
            file.events.push_back(WorldFileEvent::Saved(id, result));
        }
        SavePurpose::Delete => {}
    }
}

/// Records chunks and actors of the open world that are despawned with
/// [`MarkedForDeletion`]. Anything despawned without it is only unloaded.
pub(super) fn record_deletion(
    trigger: On<Despawn<MarkedForDeletion>>,
    mut files: Query<&mut SqliteWorld>,
    chunks: Query<(&BChunk, &ChildOf, Option<&Children>)>,
    actors: Query<(&ActorUuid, &ChildOf), With<ActorInstance>>,
) {
    // The world that owns the despawned chunk or actor. Its file is missing
    // while the SQLite runtime itself unloads chunks.
    let world = if let Ok((_, parent, _)) = chunks.get(trigger.entity) {
        parent.parent()
    } else if let Ok((_, parent)) = actors.get(trigger.entity) {
        chunks
            .get(parent.parent())
            .map_or(parent.parent(), |(_, chunk_parent, _)| {
                chunk_parent.parent()
            })
    } else {
        return;
    };
    let Ok(mut file) = files.get_mut(world) else {
        return;
    };
    if matches!(file.open_state, OpenState::Closing(_) | OpenState::Closed) {
        return;
    }
    if let Ok((chunk, _, children)) = chunks.get(trigger.entity) {
        file.pending_chunk_deletes.insert(chunk.pos());
        // Actors despawned with the chunk are deleted with it, including
        // fixed actors anchored in a neighbouring chunk.
        let removed: HashSet<_> = chunk
            .blocks()
            .filter_map(|(pos, _)| chunk.get_fixed_actor(pos))
            .chain(children.into_iter().flat_map(|children| children.iter()))
            .filter_map(|entity| actors.get(entity).ok())
            .map(|(&uuid, _)| uuid)
            .collect();
        file.pending_deletes.extend(removed);
    } else if let Ok((&uuid, _)) = actors.get(trigger.entity) {
        file.pending_deletes.insert(uuid);
    }
}

pub(super) fn update(ecs: &mut World) {
    let mut files = ecs.query_filtered::<Entity, With<SqliteWorld>>();
    let worlds: Vec<_> = files.iter(ecs).collect();
    for world in worlds {
        // Take the file out of its world while it runs, so it can borrow the
        // rest of the ECS world. Despawns during this time are unloads.
        let Some(mut file) = ecs.entity_mut(world).take::<SqliteWorld>() else {
            continue;
        };
        file.world = world;
        update_file(ecs, &mut file);
        if let Ok(mut entity) = ecs.get_entity_mut(world) {
            entity.insert(file);
        }
    }
}

fn update_file(ecs: &mut World, mut file: &mut SqliteWorld) {
    if file.air.is_none() {
        file.air = Some(ecs.resource::<BuiltinContent>().air().clone());
    }
    if !matches!(file.open_state, OpenState::Closing(_) | OpenState::Closed) {
        track_changes(ecs, &mut file);
    }
    let mut deletion_failed = false;
    while let Ok(reply) = file.replies.try_recv() {
        match reply {
            Reply::Opened(Ok(OpenedFile {
                manifest,
                chunks,
                settings,
            })) => {
                file.chunk_index = chunks.into_iter().collect();
                file.settings = settings;
                file.manifest_packs = manifest.keys().cloned().collect();
                file.open_state = OpenState::Validating(manifest);
            }
            Reply::Closed => {
                file.worker_stopped = true;
                if let OpenState::Closing(id) = file.open_state {
                    file.open_state = OpenState::Closed;
                    file.events.push_back(WorldFileEvent::Closed(id, Ok(())));
                }
            }
            Reply::Opened(Err(error)) => {
                file.open_state = OpenState::Failed;
                file.events.push_back(WorldFileEvent::Opened(Err(error)));
            }
            Reply::Saved(id, result) => {
                if let Some(save) = file.saves.remove(&id) {
                    if let Err(error) = &result {
                        error!("SQLite save {id:?} failed: {error}");
                        deletion_failed |=
                            !save.deletes.is_empty() || !save.deleted_chunks.is_empty();
                        restore_flags(ecs, save.flags);
                        // Settings changed since this save stay newer.
                        for (key, value) in save.settings {
                            file.unsaved_settings.entry(key).or_insert(value);
                        }
                        let live: HashSet<_> =
                            file.live_actors.values().map(|actor| actor.uuid).collect();
                        file.pending_deletes
                            .extend(save.deletes.into_iter().filter(|uuid| !live.contains(uuid)));
                        file.pending_chunk_deletes.extend(
                            save.deleted_chunks
                                .into_iter()
                                .filter(|pos| loaded_chunk(ecs, file.world, *pos).is_none()),
                        );
                    } else {
                        for pos in &save.deleted_chunks {
                            file.chunk_index.remove(pos);
                        }
                        file.chunk_index.extend(save.saved_chunks);
                        file.manifest_packs.extend(save.manifest_packs);
                        for uuid in save.deletes {
                            file.fixed_rows.remove(&uuid);
                            file.saved_actor_chunks.remove(&uuid);
                        }
                        file.saved_actor_chunks.extend(save.actor_chunks);
                        for row in save.fixed_rows {
                            file.fixed_rows.insert(saved_uuid(&row), row);
                        }
                    }
                    save_completed(&mut file, save.purpose, id, result);
                }
            }
            #[cfg(feature = "sqlite-raw")]
            Reply::Raw(id, result) => {
                file.events.push_back(WorldFileEvent::Raw(id, result));
            }
            Reply::Loaded(id, Err(error)) => {
                file.loading.remove(&id);
                file.events
                    .push_back(WorldFileEvent::Loaded(id, Err(error)));
            }
            Reply::Loaded(id, Ok(batch)) => {
                for (uuid, content) in &batch.deleted_actors {
                    warn!(
                        "Deleted missing actor {content} ({}) from chunk {}",
                        uuid::Uuid::from_bytes(*uuid),
                        batch.chunk.pos
                    );
                }
                file.awaiting_assets.push((id, batch));
            }
        }
    }

    if let OpenState::Validating(manifest) = &file.open_state {
        if packs_loading(ecs, manifest, &file) {
            return;
        }
        let result = validate_manifest(ecs.resource::<ContentRegistry>(), manifest, &file)
            .and_then(|missing| apply_settings(ecs, &mut file).map(|()| missing));
        match result {
            Ok(missing) => {
                file.open_state = OpenState::Ready(Arc::new(missing));
                file.events.push_back(WorldFileEvent::Opened(Ok(())));
            }
            Err(error) => {
                file.open_state = OpenState::Failed;
                file.events.push_back(WorldFileEvent::Opened(Err(error)));
            }
        }
    }
    if file.unsaved_settings.is_empty() {
        file.settings_changed_at = None;
    } else if file.settings_changed_at.is_none() {
        file.settings_changed_at = Some(ecs.resource::<Time>().elapsed());
    }
    let force_missing = match &file.open_state {
        OpenState::Ready(missing) => Arc::clone(missing),
        OpenState::Failed | OpenState::Closed => {
            fail_requests(&mut file);
            return;
        }
        _ => return,
    };

    let world = file.world;
    finish_generating(ecs, file);
    for (id, batch) in std::mem::take(&mut file.awaiting_assets) {
        match prepare_chunk(ecs, &file, id, &batch) {
            Ok(Some((chunk, actors, fixed))) => {
                file.loading.remove(&id);
                for row in &batch.actors {
                    file.saved_actor_chunks
                        .entry(saved_uuid(row))
                        .or_insert(row.chunk);
                }
                let chunk = (
                    ChildOf(world),
                    chunk,
                    ChunkData::from_map(batch.chunk.data.clone()),
                );
                #[cfg(feature = "render")]
                let chunk = (chunk, RenderedChunk::default());
                let entity = ecs.spawn(chunk).id();
                for (row, actor, state) in actors {
                    let mut entity = ecs.spawn((
                        ChildOf(world),
                        ActorInstance(actor),
                        saved_uuid(&row),
                        saved_logical_pos(&row),
                    ));
                    insert_state(&mut entity, &row, state);
                    file.live_actors.insert(
                        entity.id(),
                        LiveActor::new(&entity.as_readonly(), saved_uuid(&row)),
                    );
                }
                file.awaiting_footprint.extend(fixed);
                file.events
                    .push_back(WorldFileEvent::Loaded(id, Ok(entity)));
            }
            Ok(None) => file.awaiting_assets.push((id, batch)),
            Err(error) => {
                file.loading.remove(&id);
                file.events
                    .push_back(WorldFileEvent::Loaded(id, Err(error)));
            }
        }
    }

    for mut fixed in std::mem::take(&mut file.awaiting_footprint) {
        match restore_fixed(ecs, world, &fixed) {
            Ok(Some(entity)) => {
                let uuid = saved_uuid(&fixed.row);
                file.live_actors
                    .insert(entity, LiveActor::new(&ecs.entity(entity), uuid));
                file.fixed_rows.insert(uuid, fixed.row);
            }
            Ok(None) => file.awaiting_footprint.push(fixed),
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

    if !deletion_failed
        && (!file.pending_deletes.is_empty() || !file.pending_chunk_deletes.is_empty())
    {
        let id = file.next_request_id();
        start_save(
            ecs,
            &mut file,
            id,
            &SaveSelection::Chunks(Vec::new()),
            SavePurpose::Delete,
        );
    }

    // Keep blocked requests queued, and prevent later requests for the
    // same chunk from overtaking them.
    let mut deferred = HashSet::new();
    // Requests after a close that is waiting stay queued behind it.
    let mut closing = false;
    let total = file.requests.len();
    for index in 0 .. total {
        let (id, request) = file.requests.pop_front().unwrap();
        if closing {
            file.requests.push_back((id, request));
            continue;
        }
        match request {
            Request::Close => {
                // Requests pushed back so far in this pass are still
                // waiting.
                let waiting = file.requests.len() - (total - index - 1);
                closing = true;
                if waiting > 0 || !close_ready(&file) {
                    file.requests.push_back((id, Request::Close));
                    continue;
                }
                match close_selection(ecs, &file) {
                    Some(selection) if file.auto_save.is_some() => {
                        start_save(ecs, &mut file, id, &selection, SavePurpose::Close);
                    }
                    unsaved => {
                        if unsaved.is_some() {
                            warn!("Discarding unsaved changes while closing the SQLite world");
                        }
                        close(ecs, &mut file, id);
                    }
                }
            }
            Request::Load(pos) => {
                if load_blocked(&file, &deferred, pos) {
                    deferred.insert(pos);
                    file.requests.push_back((id, Request::Load(pos)));
                    continue;
                }
                let already_loaded = loaded_chunk(ecs, world, pos).is_some();
                let result = if already_loaded {
                    Err(WorldFileError::AlreadyLoaded(pos))
                } else {
                    read_chunk(&mut file, id, pos, &force_missing)
                };
                if let Err(error) = result {
                    file.events
                        .push_back(WorldFileEvent::Loaded(id, Err(error)));
                }
            }
            Request::Chunk(pos) => {
                // Wait for earlier requests for this chunk, and for loads.
                if deferred.contains(&pos) || is_loading(&file, pos) {
                    deferred.insert(pos);
                    file.requests.push_back((id, Request::Chunk(pos)));
                    continue;
                }
                if let Some(entity) = loaded_chunk(ecs, world, pos) {
                    file.events
                        .push_back(WorldFileEvent::Loaded(id, Ok(entity)));
                    continue;
                }
                // A save or deletion in flight can still change whether the
                // file has this chunk.
                if load_blocked(&file, &deferred, pos) {
                    deferred.insert(pos);
                    file.requests.push_back((id, Request::Chunk(pos)));
                    continue;
                }
                let result = if file.chunk_index.contains(&pos) {
                    read_chunk(&mut file, id, pos, &force_missing).map(|()| None)
                } else {
                    create_chunk(ecs, &mut file, id, pos)
                };
                match result {
                    Ok(None) => {}
                    Ok(Some(entity)) => file
                        .events
                        .push_back(WorldFileEvent::Loaded(id, Ok(entity))),
                    Err(error) => file
                        .events
                        .push_back(WorldFileEvent::Loaded(id, Err(error))),
                }
            }
            Request::Unload(pos) => {
                if deferred.contains(&pos) || is_loading(&file, pos) {
                    deferred.insert(pos);
                    file.requests.push_back((id, Request::Unload(pos)));
                    continue;
                }
                match plan_unload(ecs, &file, pos) {
                    Ok(plan)
                        if file
                            .saves
                            .values()
                            .any(|save| save.affects_unload(pos, &plan)) =>
                    {
                        deferred.insert(pos);
                        file.requests.push_back((id, Request::Unload(pos)));
                    }
                    Ok(plan) => {
                        if let Some(selection) =
                            plan.unsaved(ecs, pos).filter(|_| file.auto_save.is_some())
                        {
                            start_save(ecs, &mut file, id, &selection, SavePurpose::Unload(pos));
                        } else {
                            let result = unload(ecs, &mut file, id, pos, plan);
                            file.events.push_back(WorldFileEvent::Unloaded(id, result));
                        }
                    }
                    Err(error) => file
                        .events
                        .push_back(WorldFileEvent::Unloaded(id, Err(error))),
                }
            }
            #[cfg(feature = "sqlite-raw")]
            Request::Raw(job) => {
                if file.jobs.send(Job::Raw(id, job)).is_err() {
                    file.events
                        .push_back(WorldFileEvent::Raw(id, Err(WorldFileError::Disconnected)));
                }
            }
            Request::Save(selection) => {
                let (chunks, actors) = select_save(ecs, &file, &selection);
                if chunks
                    .iter()
                    .any(|pos| save_blocked(&file, &deferred, *pos))
                {
                    deferred.extend(chunks);
                    file.requests.push_back((id, Request::Save(selection)));
                    continue;
                }
                match prepare_save(ecs, &file, chunks, actors, &selection, SavePurpose::Report) {
                    Ok(save)
                        if save
                            .chunks
                            .iter()
                            .any(|pos| save_blocked(&file, &deferred, *pos)) =>
                    {
                        deferred.extend(save.chunks);
                        file.requests.push_back((id, Request::Save(selection)));
                    }
                    save => submit_save(ecs, &mut file, id, save, SavePurpose::Report),
                }
            }
        }
    }

    if let Some(settings) = file.auto_save
        && file.is_open()
        && let Some(selection) = auto_save_selection(ecs, &file, settings, &deferred)
    {
        let id = file.next_request_id();
        start_save(ecs, &mut file, id, &selection, SavePurpose::Report);
    }
    file.drain_streamed();
}

/// Fails queued requests of a world that did not open or has closed. A close
/// request on a world that failed to open stops its worker threads.
fn fail_requests(file: &mut SqliteWorld) {
    while let Some((id, request)) = file.requests.pop_front() {
        let error = WorldFileError::NotOpen;
        let event = match request {
            Request::Close if matches!(file.open_state, OpenState::Failed) => {
                stop_worker(file);
                if file.worker_stopped {
                    file.open_state = OpenState::Closed;
                    WorldFileEvent::Closed(id, Ok(()))
                } else {
                    file.open_state = OpenState::Closing(id);
                    return;
                }
            }
            Request::Close => WorldFileEvent::Closed(id, Err(error)),
            Request::Load(_) | Request::Chunk(_) => WorldFileEvent::Loaded(id, Err(error)),
            Request::Unload(_) => WorldFileEvent::Unloaded(id, Err(error)),
            Request::Save(_) => WorldFileEvent::Saved(id, Err(error)),
            #[cfg(feature = "sqlite-raw")]
            Request::Raw(_) => WorldFileEvent::Raw(id, Err(error)),
        };
        file.events.push_back(event);
    }
}

/// Validates the world's `bones3.` settings and builds its generator.
fn apply_settings(ecs: &World, file: &mut SqliteWorld) -> Result<()> {
    let lock = file
        .settings
        .get(keys::LOCK_CHUNKS)
        .map(|value| parse_lock(value))
        .transpose()?;
    let bounds = file
        .settings
        .get(keys::MAX_WORLD_SIZE)
        .map(|value| parse_bounds(value))
        .transpose()?;
    let parameters: BTreeMap<_, _> = file
        .settings
        .iter()
        .filter_map(|(key, value)| {
            let name = key.strip_prefix(keys::GENERATOR_PARAMETER)?;
            Some((name.to_owned(), value.clone()))
        })
        .collect();
    let generator = match file.settings.get(keys::GENERATOR) {
        Some(kind) => Some(
            ecs.resource::<WorldGenerators>()
                .build(kind, &parameters, ecs.resource::<ContentRegistry>())
                .map_err(|error| setting_error(keys::GENERATOR, error.to_string()))?,
        ),
        None if !parameters.is_empty() => {
            return Err(setting_error(
                keys::GENERATOR,
                "generator parameters are set without a generator",
            ));
        }
        None => None,
    };
    for key in file.settings.keys() {
        let known = [keys::LOCK_CHUNKS, keys::MAX_WORLD_SIZE, keys::GENERATOR]
            .contains(&key.as_str())
            || key.starts_with(keys::GENERATOR_PARAMETER);
        if key.starts_with("bones3.") && !known {
            warn!("Ignoring unknown world setting {key:?}");
        }
    }
    file.lock_chunks = lock.unwrap_or(false);
    file.bounds = bounds.flatten();
    file.generator = generator;
    Ok(())
}

pub(super) fn loaded_chunk(ecs: &World, world: Entity, pos: ChunkPos) -> Option<Entity> {
    ecs.get::<BWorld>(world)?.get_chunk(pos)
}

/// Whether loading this chunk must wait for earlier work on it.
fn load_blocked(file: &SqliteWorld, deferred: &HashSet<ChunkPos>, pos: ChunkPos) -> bool {
    deferred.contains(&pos)
        || is_loading(file, pos)
        || file.pending_chunk_deletes.contains(&pos)
        || file.saves.values().any(|save| save.chunks.contains(&pos))
        || file
            .pending_deletes
            .iter()
            .any(|uuid| file.saved_actor_chunks.get(uuid) == Some(&pos))
}

fn read_chunk(
    file: &mut SqliteWorld,
    id: RequestId,
    pos: ChunkPos,
    force_missing: &Arc<HashSet<ContentId>>,
) -> Result<()> {
    file.reads
        .send(ReadJob(id, pos, Arc::clone(force_missing)))
        .map_err(|_| WorldFileError::Disconnected)?;
    file.loading.insert(id, pos);
    Ok(())
}

/// Creates a chunk the file does not have. Without a generator, the chunk
/// is air and spawns at once. Otherwise the generator fills it on the async
/// compute task pool, and [`finish_generating`] spawns it.
fn create_chunk(
    ecs: &mut World,
    file: &mut SqliteWorld,
    id: RequestId,
    pos: ChunkPos,
) -> Result<Option<Entity>> {
    check_creatable(file, pos)?;
    let mut chunk = BChunk::new(pos, file.air().clone());
    let Some(generator) = file.generator.clone() else {
        return Ok(Some(spawn_unsaved_chunk(ecs, file.world, chunk)));
    };
    let task = AsyncComputeTaskPool::get().spawn(async move {
        generator.generate(&mut chunk);
        chunk
    });
    file.generating.insert(id, (pos, task));
    Ok(None)
}

/// Spawns the chunks whose generators have finished.
fn finish_generating(ecs: &mut World, file: &mut SqliteWorld) {
    let mut done = Vec::new();
    for (&id, (_, task)) in &mut file.generating {
        if let Some(chunk) = check_ready(task) {
            done.push((id, chunk));
        }
    }
    for (id, chunk) in done {
        file.generating.remove(&id);
        // Loads and creations of this chunk wait for the generator, but an
        // app can still spawn a chunk here directly.
        let entity = loaded_chunk(ecs, file.world, chunk.pos())
            .unwrap_or_else(|| spawn_unsaved_chunk(ecs, file.world, chunk));
        file.events
            .push_back(WorldFileEvent::Loaded(id, Ok(entity)));
    }
}

fn check_creatable(file: &SqliteWorld, pos: ChunkPos) -> Result<()> {
    if file.lock_chunks {
        return Err(WorldFileError::ChunksLocked(pos));
    }
    if file.bounds.is_some_and(|bounds| !bounds.contains(pos)) || chunk_key(pos).is_none() {
        return Err(WorldFileError::OutOfBounds(pos));
    }
    Ok(())
}

pub(super) fn generated_chunk(file: &SqliteWorld, pos: ChunkPos) -> Result<BChunk> {
    check_creatable(file, pos)?;
    let mut chunk = BChunk::new(pos, file.air().clone());
    if let Some(generator) = &file.generator {
        generator.generate(&mut chunk);
    }
    Ok(chunk)
}

pub(super) fn spawn_unsaved_chunk(ecs: &mut World, world: Entity, chunk: BChunk) -> Entity {
    let time = ecs.resource::<Time>().elapsed();
    let chunk = (
        ChildOf(world),
        chunk,
        ChunkData::default(),
        Unsaved {
            first_modified: time,
            last_modified: time,
        },
    );
    #[cfg(feature = "render")]
    let chunk = (chunk, RenderedChunk::default());
    ecs.spawn(chunk).id()
}

/// Whether nothing is in flight that closing would cut short.
fn close_ready(file: &SqliteWorld) -> bool {
    file.saves.is_empty()
        && file.loading.is_empty()
        && file.generating.is_empty()
        && file.awaiting_assets.is_empty()
        && file.pending_deletes.is_empty()
        && file.pending_chunk_deletes.is_empty()
}

/// Every unsaved chunk and actor of the world, if there are any.
fn close_selection(ecs: &mut World, file: &SqliteWorld) -> Option<SaveSelection> {
    let mut query = ecs.query_filtered::<(&BChunk, &ChildOf), With<Unsaved>>();
    let chunks: Vec<_> = query
        .iter(ecs)
        .filter(|(_, parent)| parent.parent() == file.world)
        .map(|(chunk, _)| chunk.pos())
        .collect();
    let actors: Vec<_> = file
        .live_actors
        .keys()
        .copied()
        .filter(|&entity| ecs.get::<Unsaved>(entity).is_some())
        .collect();
    (!chunks.is_empty() || !actors.is_empty() || !file.unsaved_settings.is_empty())
        .then_some(SaveSelection::Entities { chunks, actors })
}

/// Unloads every chunk and actor of the world and stops the worker threads.
/// The close completes when the worker reports that its connections closed.
fn close(ecs: &mut World, file: &mut SqliteWorld, id: RequestId) {
    let actors: Vec<_> = file.live_actors.drain().map(|(entity, _)| entity).collect();
    for entity in actors {
        if let Ok(entity) = ecs.get_entity_mut(entity) {
            entity.despawn();
        }
    }
    let mut query = ecs.query::<(Entity, &ChildOf, Has<BChunk>)>();
    let chunks: Vec<_> = query
        .iter(ecs)
        .filter(|(_, parent, is_chunk)| *is_chunk && parent.parent() == file.world)
        .map(|(entity, ..)| entity)
        .collect();
    for chunk in chunks {
        if let Ok(chunk) = ecs.get_entity_mut(chunk) {
            chunk.despawn();
        }
    }
    file.awaiting_footprint.clear();
    file.fixed_rows.clear();
    file.saved_actor_chunks.clear();
    stop_worker(file);
    file.open_state = OpenState::Closing(id);
}

/// Drops the job senders. The reader stops first, then the writer, which
/// replies with [`Reply::Closed`] once both connections have closed.
fn stop_worker(file: &mut SqliteWorld) {
    file.jobs = crossbeam_channel::unbounded().0;
    file.reads = crossbeam_channel::unbounded().0;
}

fn packs_loading(ecs: &World, manifest: &Manifest, file: &SqliteWorld) -> bool {
    let server = ecs.resource::<AssetServer>();
    let loading = |id: UntypedAssetId| {
        server.load_state(id).is_loading()
            || (server.is_loaded(id) && server.recursive_dependency_load_state(id).is_loading())
    };
    let builtin = ecs.resource::<BuiltinContent>().pack().id().untyped();
    if loading(builtin)
        || file
            .pack_options
            .wait_for
            .iter()
            .any(|handle| loading(handle.id().untyped()))
    {
        return true;
    }
    let assets = ecs.resource::<Assets<Pack>>();
    // Generator parameters can name content from packs no saved chunk uses.
    let generator_packs: Vec<String> = file
        .settings
        .iter()
        .filter(|(key, _)| key.starts_with(keys::GENERATOR_PARAMETER))
        .filter_map(|(_, value)| value.parse::<ContentId>().ok())
        .map(|id| id.pack().to_owned())
        .collect();
    manifest.keys().chain(&generator_packs).any(|name| {
        let path = format!("{name}/{name}.pack");
        std::iter::once(path.clone())
            .chain(
                file.pack_options
                    .sources
                    .iter()
                    .map(|source| format!("{source}://{path}")),
            )
            .flat_map(|path| server.get_path_ids(path))
            .any(|id| id.type_id() == std::any::TypeId::of::<Pack>() && loading(id))
            || assets
                .iter()
                .any(|(id, pack)| pack.name() == name && loading(id.untyped()))
    })
}

fn validate_manifest(
    registry: &ContentRegistry,
    manifest: &Manifest,
    file: &SqliteWorld,
) -> Result<HashSet<ContentId>> {
    let mut problems = Vec::new();
    let mut missing = HashSet::new();
    for (name, pack) in manifest {
        let mut report = |message: String| match file.pack_options.mode(name) {
            PackLoadMode::Safe => problems.push(message),
            PackLoadMode::Force => warn!("{message}"),
        };
        match (registry.pack_version(name), &pack.version) {
            (None, Some(required)) => report(format!(
                "missing pack {name:?}, required version {required}"
            )),
            (None, None) => report(format!("missing pack {name:?}")),
            (Some(available), Some(required)) if !version_is_compatible(available, required) => {
                report(format!(
                    "pack {name:?} has incompatible version {available}, required {required}"
                ));
            }
            _ => {}
        }
        for id in &pack.content {
            if registry.handle(id).is_none() {
                report(format!("missing {} {id}", id.kind()));
                if file.pack_options.mode(name) == PackLoadMode::Force {
                    missing.insert(id.clone());
                }
            }
        }
    }
    if problems.is_empty() {
        Ok(missing)
    } else {
        Err(WorldFileError::Manifest(problems.join("\n")))
    }
}

struct UnloadPlan {
    chunk: Entity,
    actors: Vec<(Entity, ActorUuid)>,
    reparent: Vec<(Entity, Transform)>,
}

impl UnloadPlan {
    fn unsaved(&self, ecs: &World, pos: ChunkPos) -> Option<SaveSelection> {
        let chunks: Vec<_> = (ecs.get::<Unsaved>(self.chunk).is_some())
            .then_some(pos)
            .into_iter()
            .collect();
        let actors: Vec<_> = self
            .actors
            .iter()
            .map(|(entity, _)| *entity)
            .filter(|entity| ecs.get::<Unsaved>(*entity).is_some())
            .collect();
        (!chunks.is_empty() || !actors.is_empty())
            .then_some(SaveSelection::Entities { chunks, actors })
    }
}

fn plan_unload(ecs: &World, file: &SqliteWorld, pos: ChunkPos) -> Result<UnloadPlan> {
    let chunk = ecs
        .get::<BWorld>(file.world)
        .ok_or(WorldFileError::MissingWorld(file.world))?
        .get_chunk(pos)
        .ok_or(WorldFileError::MissingChunk(pos))?;
    let mut actors = Vec::new();
    let mut reparent = Vec::new();
    for (&entity, live) in &file.live_actors {
        let actor = ecs.entity(entity);
        let (actor_chunk, transform, fixed) = actor_position(ecs, &actor)?;
        let unload_actor = match fixed {
            Some((anchor, fixed)) => {
                footprint_chunks(anchor, fixed.size())?.any(|part| part == pos)
            }
            None => actor_chunk == pos,
        };
        if unload_actor {
            actors.push((entity, live.uuid));
        } else if actor.get::<ChildOf>().unwrap().parent() == chunk {
            reparent.push((entity, transform));
        }
    }

    Ok(UnloadPlan {
        chunk,
        actors,
        reparent,
    })
}

fn unload(
    ecs: &mut World,
    file: &mut SqliteWorld,
    request: RequestId,
    pos: ChunkPos,
    UnloadPlan {
        chunk,
        actors,
        reparent,
    }: UnloadPlan,
) -> Result<()> {
    let mut pending = Vec::new();
    let registry = ecs.resource::<ContentRegistry>();
    for &(entity, uuid) in &actors {
        if let Some(row) = file.fixed_rows.get(&uuid).filter(|row| row.chunk != pos) {
            let instance = ecs.get::<ActorInstance>(entity).unwrap();
            let definition = ecs
                .resource::<Assets<Actor>>()
                .get(&instance.0)
                .ok_or_else(|| WorldFileError::MissingContent(row.id.clone()))?;
            pending.push(prepare_fixed(
                registry,
                file,
                request,
                row,
                instance.0.clone(),
                definition,
            )?);
        }
    }

    if ecs.get::<Unsaved>(chunk).is_some() {
        warn!("Discarding unsaved changes while unloading chunk {pos}");
    }
    for (entity, transform) in reparent {
        ecs.entity_mut(entity)
            .insert((ChildOf(file.world), transform));
    }
    for (entity, uuid) in actors {
        if ecs.get::<Unsaved>(entity).is_some() {
            warn!(
                "Discarding unsaved changes while unloading actor {} in chunk {pos}",
                uuid.0
            );
        }
        file.live_actors.remove(&entity);
        file.fixed_rows.remove(&uuid);
        file.saved_actor_chunks.remove(&uuid);
        ecs.despawn(entity);
    }
    file.awaiting_footprint.retain(|fixed| {
        if fixed.anchor.chunk_pos() == pos {
            file.saved_actor_chunks.remove(&saved_uuid(&fixed.row));
            false
        } else {
            true
        }
    });
    for fixed in pending {
        file.saved_actor_chunks
            .insert(saved_uuid(&fixed.row), fixed.row.chunk);
        file.awaiting_footprint.push(fixed);
    }
    ecs.despawn(chunk);
    Ok(())
}

fn track_changes(ecs: &mut World, file: &mut SqliteWorld) {
    let last = ecs.last_change_tick();
    let now = ecs.read_change_tick();
    let time = ecs.resource::<Time>().elapsed();
    let mut chunks = ecs.query::<(Entity, Ref<BChunk>, Option<Ref<ChunkData>>, &ChildOf)>();
    let mut dirty: Vec<_> = chunks
        .iter(ecs)
        .filter(|(_, chunk, data, child)| {
            child.parent() == file.world
                && (!file.tracked_changes
                    || chunk.is_changed()
                    || data.as_ref().is_some_and(|data| data.is_changed()))
        })
        .map(|(entity, _, _, _)| entity)
        .collect();

    let mut actors = ecs.query_filtered::<(Entity, &ActorUuid, &ChildOf), With<ActorInstance>>();
    let states = ecs.resource::<ActorStateRegistry>();
    let live: HashMap<_, _> = actors
        .iter(ecs)
        .filter(|(_, _, child)| belongs_to_world(ecs, child.parent(), file.world))
        .map(|(entity, &uuid, _)| {
            let actor = ecs.entity(entity);
            let changed = file.live_actors.get(&entity).is_none_or(|prior| {
                prior.uuid != uuid
                    || states.has_removed_state(&actor, &ecs.archetypes()[prior.archetype])
            }) || actor
                .get_change_ticks::<Transform>()
                .is_some_and(|ticks| ticks.is_changed(last, now))
                || actor
                    .get_change_ticks::<LogicalPos>()
                    .is_some_and(|ticks| ticks.is_changed(last, now))
                || actor
                    .get_change_ticks::<ChildOf>()
                    .is_some_and(|ticks| ticks.is_changed(last, now))
                || states.changed_since(&actor, last, now);
            if changed {
                dirty.push(entity);
            }
            (entity, LiveActor::new(&actor, uuid))
        })
        .collect();
    let live_uuids: HashSet<_> = live.values().map(|actor| actor.uuid).collect();
    file.pending_deletes
        .retain(|uuid| !live_uuids.contains(uuid));
    // An actor that disappeared without `MarkedForDeletion` was unloaded.
    // Its saved row stays, and it returns when its anchor chunk loads again.
    let unloaded: Vec<_> = file
        .live_actors
        .values()
        .map(|actor| actor.uuid)
        .filter(|uuid| !live_uuids.contains(uuid) && !file.pending_deletes.contains(uuid))
        .collect();
    for uuid in unloaded {
        file.fixed_rows.remove(&uuid);
        file.saved_actor_chunks.remove(&uuid);
    }
    file.live_actors = live;
    file.tracked_changes = true;

    for entity in dirty {
        if let Some(mut flag) = ecs.get_mut::<Unsaved>(entity) {
            flag.last_modified = time;
        } else {
            ecs.entity_mut(entity).insert(Unsaved {
                first_modified: time,
                last_modified: time,
            });
        }
    }
}

pub(super) fn belongs_to_world(ecs: &World, parent: Entity, world: Entity) -> bool {
    parent == world
        || (ecs.get::<BChunk>(parent).is_some()
            && ecs
                .get::<ChildOf>(parent)
                .is_some_and(|child| child.parent() == world))
}

fn is_loading(file: &SqliteWorld, pos: ChunkPos) -> bool {
    file.loading.values().any(|&loading| loading == pos)
        || file
            .generating
            .values()
            .any(|(generating, _)| *generating == pos)
}

fn save_blocked(file: &SqliteWorld, deferred: &HashSet<ChunkPos>, pos: ChunkPos) -> bool {
    deferred.contains(&pos)
        || is_loading(file, pos)
        || file.saves.values().any(|save| {
            matches!(save.purpose, SavePurpose::Unload(_)) && save.chunks.contains(&pos)
        })
}

#[derive(Clone, Copy)]
enum DirtyItem {
    Chunk(ChunkPos),
    Actor(Entity),
}

fn auto_save_selection(
    ecs: &mut World,
    file: &SqliteWorld,
    settings: AutoSave,
    deferred: &HashSet<ChunkPos>,
) -> Option<SaveSelection> {
    let time = ecs.resource::<Time>().elapsed();
    let is_due = |flag: &Unsaved| {
        time.saturating_sub(flag.last_modified) >= settings.delay
            || time.saturating_sub(flag.first_modified) >= settings.max_delay
    };
    let mut query = ecs.query::<(&BChunk, &ChildOf, &Unsaved)>();
    let chunks = query
        .iter(ecs)
        .filter(|(chunk, parent, flag)| {
            parent.parent() == file.world
                && is_due(flag)
                && !save_blocked(file, deferred, chunk.pos())
        })
        .map(|(chunk, _, flag)| (flag.first_modified, DirtyItem::Chunk(chunk.pos())));
    let actors = file.live_actors.iter().filter_map(|(&entity, actor)| {
        let flag = ecs.get::<Unsaved>(entity).filter(|flag| is_due(flag))?;
        let blocked = actor_position(ecs, &ecs.entity(entity))
            .is_ok_and(|(pos, _, _)| save_blocked(file, deferred, pos))
            || saved_positions(file, actor.uuid).any(|pos| save_blocked(file, deferred, pos));
        (!blocked).then_some((flag.first_modified, DirtyItem::Actor(entity)))
    });
    let mut due: Vec<(Duration, DirtyItem)> = chunks.chain(actors).collect();
    if due.is_empty() {
        // Changed settings are saved on their own once they are due.
        let settings_due = file
            .settings_changed_at
            .is_some_and(|changed| time.saturating_sub(changed) >= settings.delay);
        return settings_due.then(|| SaveSelection::Entities {
            chunks: Vec::new(),
            actors: Vec::new(),
        });
    }
    due.sort_by_key(|(first, _)| *first);
    let mut chunks = Vec::new();
    let mut actors = Vec::new();
    for (_, item) in due.into_iter().take(settings.max_batch_size.get()) {
        match item {
            DirtyItem::Chunk(pos) => chunks.push(pos),
            DirtyItem::Actor(actor) => actors.push(actor),
        }
    }
    Some(SaveSelection::Entities { chunks, actors })
}

fn select_save(
    ecs: &mut World,
    file: &SqliteWorld,
    selection: &SaveSelection,
) -> (Vec<ChunkPos>, Vec<Entity>) {
    match selection {
        SaveSelection::World => {
            let mut chunks = ecs.query_filtered::<(&BChunk, &ChildOf), With<Unsaved>>();
            let positions = chunks
                .iter(ecs)
                .filter(|(_, parent)| parent.parent() == file.world)
                .map(|(chunk, _)| chunk.pos())
                .collect();
            (positions, Vec::new())
        }
        SaveSelection::Chunks(positions) => (positions.clone(), Vec::new()),
        SaveSelection::Actors => {
            let actors = file
                .live_actors
                .keys()
                .copied()
                .filter(|entity| ecs.get::<Unsaved>(*entity).is_some())
                .collect();
            (Vec::new(), actors)
        }
        SaveSelection::Entities { chunks, actors } => (chunks.clone(), actors.clone()),
    }
}

struct PreparedSave {
    batch: SaveBatch,
    entities: Vec<Entity>,
    chunks: HashSet<ChunkPos>,
    actor_chunks: HashMap<ActorUuid, ChunkPos>,
}

fn saved_positions(
    file: &SqliteWorld,
    uuid: ActorUuid,
) -> impl Iterator<Item = ChunkPos> + Clone + '_ {
    file.saved_actor_chunks
        .get(&uuid)
        .copied()
        .into_iter()
        .chain(
            file.saves
                .values()
                .filter_map(move |save| save.actor_chunks.get(&uuid).copied()),
        )
}

fn prepare_save(
    ecs: &World,
    file: &SqliteWorld,
    chunks: Vec<ChunkPos>,
    actors: Vec<Entity>,
    selection: &SaveSelection,
    purpose: SavePurpose,
) -> Result<PreparedSave> {
    let expand_footprints = !matches!(selection, SaveSelection::Entities { .. });
    let (mut batch, entities) = snapshot(ecs, file, chunks, actors, expand_footprints)?;
    let actor_chunks: HashMap<_, _> = batch
        .actors
        .iter()
        .map(|row| (saved_uuid(row), row.chunk))
        .collect();
    let mut chunks: HashSet<_> = batch.chunks.iter().map(|row| row.pos).collect();
    // A moved actor affects both its old and new chunk's load results.
    for (&uuid, &pos) in &actor_chunks {
        chunks.insert(pos);
        chunks.extend(saved_positions(file, uuid));
    }
    if let SavePurpose::Unload(pos) = purpose {
        chunks.insert(pos);
    }
    if matches!(purpose, SavePurpose::Delete) {
        for &uuid in &file.pending_deletes {
            let positions = saved_positions(file, uuid);
            if !positions.clone().any(|pos| is_loading(file, pos)) {
                chunks.extend(positions);
                batch.deleted_actors.push(*uuid.0.as_bytes());
            }
        }
        for &pos in &file.pending_chunk_deletes {
            if !is_loading(file, pos) {
                chunks.insert(pos);
                batch.deleted_chunks.push(pos);
            }
        }
        // Rows of live actors survive a chunk deletion, wherever they are
        // saved, unless the actor is also being deleted.
        if !batch.deleted_chunks.is_empty() {
            let deleted: HashSet<_> = batch.deleted_actors.iter().copied().collect();
            batch.kept_actors = file
                .live_actors
                .values()
                .map(|actor| *actor.uuid.0.as_bytes())
                .filter(|uuid| !deleted.contains(uuid))
                .collect();
        }
    }
    Ok(PreparedSave {
        batch,
        entities,
        chunks,
        actor_chunks,
    })
}

fn start_save(
    ecs: &mut World,
    file: &mut SqliteWorld,
    id: RequestId,
    selection: &SaveSelection,
    purpose: SavePurpose,
) {
    let (chunks, actors) = select_save(ecs, file, selection);
    let save = prepare_save(ecs, file, chunks, actors, selection, purpose);
    submit_save(ecs, file, id, save, purpose);
}

fn submit_save(
    ecs: &mut World,
    file: &mut SqliteWorld,
    id: RequestId,
    save: Result<PreparedSave>,
    purpose: SavePurpose,
) {
    let result = save.and_then(
        |PreparedSave {
             batch,
             entities,
             chunks,
             actor_chunks,
         }| {
            if matches!(purpose, SavePurpose::Delete)
                && batch.deleted_actors.is_empty()
                && batch.deleted_chunks.is_empty()
            {
                return Ok(());
            }
            let mut batch = batch;
            batch.settings = std::mem::take(&mut file.unsaved_settings);
            let settings = batch.settings.clone();
            let manifest_packs = batch.manifest.keys().cloned().collect();
            let deleted_chunks = batch.deleted_chunks.clone();
            let saved_chunks = batch.chunks.iter().map(|row| row.pos).collect();
            let fixed_rows = batch
                .actors
                .iter()
                .filter(|row| row.anchor.is_some())
                .cloned()
                .collect();
            let deletes: HashSet<_> = batch
                .deleted_actors
                .iter()
                .map(|bytes| ActorUuid(uuid::Uuid::from_bytes(*bytes)))
                .collect();
            if let Err(error) = file.jobs.send(Job::Save(id, batch)) {
                let Job::Save(_, batch) = error.0 else {
                    unreachable!()
                };
                file.unsaved_settings = batch.settings;
                return Err(WorldFileError::Disconnected);
            }
            let flags = entities
                .into_iter()
                .filter_map(|entity| {
                    ecs.entity_mut(entity)
                        .take::<Unsaved>()
                        .map(|flag| (entity, flag))
                })
                .collect();
            file.pending_deletes.retain(|uuid| !deletes.contains(uuid));
            file.pending_chunk_deletes
                .retain(|pos| !deleted_chunks.contains(pos));
            file.saves.insert(
                id,
                InFlightSave {
                    flags,
                    deletes,
                    deleted_chunks,
                    saved_chunks,
                    fixed_rows,
                    purpose,
                    chunks,
                    actor_chunks,
                    settings,
                    manifest_packs,
                },
            );
            Ok(())
        },
    );
    if let Err(error) = result {
        error!("SQLite save {id:?} failed: {error}");
        save_completed(file, purpose, id, Err(error));
    }
}

fn restore_flags(ecs: &mut World, flags: Vec<(Entity, Unsaved)>) {
    for (entity, old) in flags {
        if let Ok(mut entity) = ecs.get_entity_mut(entity) {
            if let Some(mut flag) = entity.get_mut::<Unsaved>() {
                flag.first_modified = flag.first_modified.min(old.first_modified);
            } else {
                entity.insert(old);
            }
        }
    }
}

pub(super) fn snapshot(
    ecs: &World,
    file: &SqliteWorld,
    positions: Vec<ChunkPos>,
    actors: Vec<Entity>,
    expand_footprints: bool,
) -> Result<(SaveBatch, Vec<Entity>)> {
    let world = file.world;
    let air = file.air();
    let parent = ecs
        .get::<BWorld>(world)
        .ok_or(WorldFileError::MissingWorld(world))?;
    let registry = ecs.resource::<ContentRegistry>();
    let types = ecs.resource::<FixedActorTypes>();
    let states = ecs.resource::<ActorStateRegistry>();
    let mut selected = HashSet::new();
    let mut queue = positions;
    let mut chunks = Vec::new();
    let mut entities = Vec::new();
    while let Some(pos) = queue.pop() {
        if !selected.insert(pos) {
            continue;
        }
        let entity = parent
            .get_chunk(pos)
            .ok_or(WorldFileError::MissingChunk(pos))?;
        let chunk = ecs
            .get::<BChunk>(entity)
            .ok_or(WorldFileError::MissingChunk(pos))?;
        entities.push(entity);
        let mut fixed_actors = HashSet::new();
        let mut palette = Vec::new();
        let mut keys = HashMap::new();
        let mut cells = Vec::with_capacity(4096);
        for (local, block, state) in chunk.blocks_with_states() {
            let (block, state) = if types.actor(block).is_some() {
                let entity = chunk.get_fixed_actor(local).ok_or(WorldFileError::Invalid(
                    "fixed actor backing block has no live actor before save",
                ))?;
                let (anchor, actor) = fixed_anchor(ecs, entity)?;
                if expand_footprints && fixed_actors.insert(entity) {
                    queue.extend(
                        footprint_chunks(anchor, actor.size())?.filter(|p| !selected.contains(p)),
                    );
                }
                (actor.replacement_block().unwrap_or(air), 0)
            } else {
                (block, state)
            };
            cells.push(palette_key(
                registry,
                &mut palette,
                &mut keys,
                block,
                state,
            )?);
        }
        // Saved whole and in order, so composite states stay valid.
        let mut compositions = Vec::with_capacity(chunk.compositions().len());
        for parts in chunk.compositions() {
            compositions.push(
                parts
                    .iter()
                    .map(|(block, state)| {
                        palette_key(registry, &mut palette, &mut keys, block, *state)
                    })
                    .collect::<Result<_>>()?,
            );
        }
        let data = ecs
            .get::<ChunkData>(entity)
            .map(ChunkData::to_map)
            .unwrap_or_default();
        chunks.push(ChunkRow {
            pos,
            palette,
            cells,
            compositions,
            data,
        });
    }

    let mut rows = Vec::with_capacity(actors.len());
    let mut uuids = HashSet::new();
    for entity in actors {
        let uuid = *ecs
            .get::<ActorUuid>(entity)
            .ok_or(WorldFileError::Invalid("actor has no UUID"))?;
        if !uuids.insert(uuid) {
            return Err(WorldFileError::Invalid("multiple live actors share a UUID"));
        }
        rows.push(snapshot_actor(ecs, entity, uuid, air, registry, states)?);
        entities.push(entity);
    }
    let manifest = snapshot_manifest(registry, &chunks, &rows)?;
    Ok((
        SaveBatch {
            chunks,
            actors: rows,
            deleted_actors: Vec::new(),
            deleted_chunks: Vec::new(),
            kept_actors: HashSet::new(),
            manifest,
            settings: Settings::new(),
        },
        entities,
    ))
}

/// The palette index of a block and state, adding them if they are new.
fn palette_key(
    registry: &ContentRegistry,
    palette: &mut Vec<(ContentId, u16)>,
    keys: &mut HashMap<(AssetId<Block>, u16), u16>,
    block: &Handle<Block>,
    state: u16,
) -> Result<u16> {
    let entry = (block.id(), state);
    if let Some(&key) = keys.get(&entry) {
        return Ok(key);
    }
    if palette.len() >= usize::from(u16::MAX) + 1 {
        return Err(WorldFileError::Invalid("chunk palette is full"));
    }
    let key = palette.len() as u16;
    palette.push((content_id(registry, block)?, state));
    keys.insert(entry, key);
    Ok(key)
}

fn snapshot_manifest(
    registry: &ContentRegistry,
    chunks: &[ChunkRow],
    actors: &[ActorRow],
) -> Result<Manifest> {
    let ids = chunks
        .iter()
        .flat_map(|chunk| chunk.palette.iter().map(|(id, _)| id))
        .chain(actors.iter().flat_map(|actor| {
            std::iter::once(&actor.id).chain(actor.anchor.iter().map(|(_, air)| air))
        }));
    let names: HashSet<_> = ids.map(ContentId::pack).collect();
    names
        .into_iter()
        .map(|name| {
            let version = registry
                .pack_version(name)
                .cloned()
                .ok_or(WorldFileError::Invalid(
                    "saved content pack is no longer registered",
                ))?;
            let content = registry
                .pack_content(name)
                .filter(|id| matches!(id.kind(), ContentKind::Block | ContentKind::Actor))
                .cloned()
                .collect();
            Ok((
                name.to_owned(),
                ManifestPack {
                    version: Some(version),
                    content,
                },
            ))
        })
        .collect()
}

fn snapshot_actor(
    ecs: &World,
    entity: Entity,
    uuid: ActorUuid,
    air: &Handle<Block>,
    registry: &ContentRegistry,
    states: &ActorStateRegistry,
) -> Result<ActorRow> {
    let actor = ecs.entity(entity);
    let (chunk, transform, fixed) = actor_position(ecs, &actor)?;
    let anchor = fixed
        .map(|(pos, fixed)| {
            content_id(registry, fixed.replacement_block().unwrap_or(air)).map(|id| (pos, id))
        })
        .transpose()?;
    Ok(ActorRow {
        uuid: *uuid.0.as_bytes(),
        chunk,
        pose: pose(transform)?,
        anchor,
        logical: fixed
            .is_none()
            .then(|| dynamic_logical_pos(&actor, &transform)),
        fixed_rotation: fixed.map_or(FixedActorRotation::None, |(_, actor)| actor.rotation()),
        id: content_id(registry, &actor.get::<ActorInstance>().unwrap().0)?,
        state: states.encode(&actor)?,
    })
}

pub(super) fn actor_position<'a>(
    ecs: &'a World,
    actor: &EntityRef<'_>,
) -> Result<(ChunkPos, Transform, Option<(BlockPos, &'a FixedActor)>)> {
    let mut transform = *actor.get::<Transform>().unwrap();
    if actor.contains::<FixedActor>() {
        let (anchor, fixed) = fixed_anchor(ecs, actor.id())?;
        return Ok((anchor.chunk_pos(), transform, Some((anchor, fixed))));
    }
    if let Some(parent) = ecs.get::<BChunk>(actor.get::<ChildOf>().unwrap().parent()) {
        transform.translation += parent.pos().as_vec3() * 16.0;
    }
    let chunk = dynamic_logical_pos(actor, &transform).chunk_pos();
    Ok((chunk, transform, None))
}

/// A dynamic actor's logical position, or the block containing its
/// world-space transform if it has none.
fn dynamic_logical_pos(actor: &EntityRef<'_>, world_transform: &Transform) -> BlockPos {
    actor
        .get::<LogicalPos>()
        .copied()
        .unwrap_or_else(|| LogicalPos::containing(world_transform.translation))
        .0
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

pub(super) fn footprint_chunks(
    anchor: BlockPos,
    size: UVec3,
) -> Result<impl Iterator<Item = ChunkPos>> {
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

pub(super) fn prepare_chunk(
    ecs: &World,
    file: &SqliteWorld,
    request: RequestId,
    batch: &LoadBatch,
) -> Result<Option<PreparedChunk>> {
    let world = file.world;
    let chunk = &batch.chunk;
    let parent = ecs
        .get::<BWorld>(world)
        .ok_or(WorldFileError::MissingWorld(world))?;
    if parent.get_chunk(chunk.pos).is_some() {
        return Err(WorldFileError::AlreadyLoaded(chunk.pos));
    }
    let registry = ecs.resource::<ContentRegistry>();
    let mut palette = chunk
        .palette
        .iter()
        .map(|(id, state)| Ok((block_handle(registry, file, id)?, *state)))
        .collect::<Result<Vec<_>>>()?;
    for ((id, _), (block, _)) in chunk.palette.iter().zip(&palette) {
        if !asset_ready(ecs, id, block)? {
            return Ok(None);
        }
    }
    let mut free = Vec::new();
    let mut fixed = Vec::new();
    let states = ecs.resource::<ActorStateRegistry>();
    let existing: HashSet<_> = file
        .live_actors
        .values()
        .map(|actor| actor.uuid)
        .chain(
            file.awaiting_footprint
                .iter()
                .map(|fixed| saved_uuid(&fixed.row)),
        )
        .collect();
    for row in &batch.actors {
        if existing.contains(&saved_uuid(row)) {
            continue;
        }
        let actor = handle::<Actor>(registry, &row.id)?;
        if !asset_ready(ecs, &row.id, &actor)? {
            return Ok(None);
        }
        let definition = ecs.resource::<Assets<Actor>>().get(&actor).unwrap();
        if let Some((_, air)) = &row.anchor {
            let pending = prepare_fixed(registry, file, request, row, actor, definition)?;
            if !asset_ready(ecs, air, &pending.replacement)? {
                return Ok(None);
            }
            fixed.push(pending);
        } else {
            let variety = ecs.resource::<ActorVarieties>().prepare(&actor, definition);
            free.push((
                row.clone(),
                actor,
                states.decode(row.state.clone(), variety)?,
            ));
        }
    }
    let OpenState::Ready(force_missing) = &file.open_state else {
        unreachable!()
    };
    for ((id, _), (_, state)) in chunk.palette.iter().zip(&mut palette) {
        if force_missing.contains(id) {
            warn!(
                "Replaced missing block {id} with air in chunk {}",
                chunk.pos
            );
            *state = 0;
        }
    }
    let mut loaded = BChunk::new(chunk.pos, palette[0].0.clone());
    for (index, &key) in chunk.cells.iter().enumerate() {
        let index = index as i32;
        let local = LocalPos::new(index % 16, index / 16 % 16, index / 256);
        let (block, state) = &palette[usize::from(key)];
        loaded.set_block_with_state_unchecked(local, block, *state);
    }
    loaded.set_compositions_unchecked(
        chunk
            .compositions
            .iter()
            .map(|parts| {
                parts
                    .iter()
                    .map(|&part| palette[usize::from(part)].clone())
                    .collect()
            })
            .collect(),
    );
    Ok(Some((loaded, free, fixed)))
}

fn prepare_fixed(
    registry: &ContentRegistry,
    file: &SqliteWorld,
    request: RequestId,
    row: &ActorRow,
    actor: Handle<Actor>,
    definition: &Actor,
) -> Result<PendingFixed> {
    if !definition.is_fixed() {
        return Err(WorldFileError::Invalid(
            "saved fixed actor definition is no longer fixed",
        ));
    }
    let (anchor, air) = row.anchor.as_ref().unwrap();
    Ok(PendingFixed {
        request,
        row: row.clone(),
        anchor: *anchor,
        actor,
        replacement: block_handle(registry, file, air)?,
        size: definition.size(),
        reported_error: false,
    })
}

fn block_handle(
    registry: &ContentRegistry,
    file: &SqliteWorld,
    id: &ContentId,
) -> Result<Handle<Block>> {
    if let OpenState::Ready(missing) = &file.open_state
        && missing.contains(id)
    {
        return Ok(file.air().clone());
    }
    handle(registry, id)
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

pub(super) fn restore_fixed(
    ecs: &mut World,
    world: Entity,
    fixed: &PendingFixed,
) -> Result<Option<Entity>> {
    let parent = ecs
        .get::<BWorld>(world)
        .ok_or(WorldFileError::MissingWorld(world))?;
    let size = fixed.row.fixed_rotation.size(fixed.size);
    if !footprint_chunks(fixed.anchor, size)?.all(|pos| parent.get_chunk(pos).is_some()) {
        return Ok(None);
    }
    let definitions = ecs.resource::<Assets<Actor>>();
    let definition = definitions
        .get(&fixed.actor)
        .ok_or_else(|| WorldFileError::MissingContent(fixed.row.id.clone()))?;
    let name = definition.name().to_owned();
    let variety = ecs
        .resource::<ActorVarieties>()
        .prepare(&fixed.actor, definition);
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
                fixed.row.fixed_rotation,
            ),
        )
        .map_err(|_| WorldFileError::MissingWorld(world))?;
    let entity = spawned.ok_or(WorldFileError::Footprint(fixed.anchor))?;
    insert_state(&mut ecs.entity_mut(entity), &fixed.row, state);
    Ok(Some(entity))
}

fn place_fixed(
    In((world, anchor, marker, replacement, uuid, rotation)): In<(
        Entity,
        BlockPos,
        Handle<Block>,
        Handle<Block>,
        ActorUuid,
        FixedActorRotation,
    )>,
    worlds: Query<&BWorld>,
    mut chunks: BChunkWriter,
) -> Option<Entity> {
    chunks.try_place_rotated_fixed_actor(
        worlds.get(world).ok()?,
        anchor,
        &marker,
        &replacement,
        uuid,
        rotation,
    )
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

pub(super) fn saved_uuid(row: &ActorRow) -> ActorUuid {
    ActorUuid(uuid::Uuid::from_bytes(row.uuid))
}

/// The logical position of a saved dynamic actor.
pub(super) fn saved_logical_pos(row: &ActorRow) -> LogicalPos {
    row.logical.map_or_else(
        || LogicalPos::containing(saved_transform(row).translation),
        LogicalPos,
    )
}

fn saved_transform(row: &ActorRow) -> Transform {
    let [x, y, z, qx, qy, qz, qw, sx, sy, sz] = row.pose;
    Transform {
        translation: Vec3::new(x, y, z),
        rotation: Quat::from_xyzw(qx, qy, qz, qw),
        scale: Vec3::new(sx, sy, sz),
    }
}

pub(super) fn insert_state(
    entity: &mut EntityWorldMut<'_>,
    row: &ActorRow,
    state: PreparedActorState,
) {
    state.insert(entity);
    entity.insert(saved_transform(row));
}
