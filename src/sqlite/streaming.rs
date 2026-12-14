//! Chunk streaming: load chunks around load anchors, and unload chunks that
//! are outside every unload anchor.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use bevy::prelude::*;
use bevy::tasks::futures::check_ready;
use bevy::tasks::{AsyncComputeTaskPool, Task};

use super::runtime::SavePurpose;
use super::{Request, RequestId, SqliteWorld};
use crate::edit::queue::ChunkSource;
use crate::world::pos::{BlockPos, ChunkPos};
#[cfg(feature = "render")]
use crate::world::remesh::RemeshStats;
use crate::world::world::BWorld;

pub(super) fn build(app: &mut App) {
    app.add_observer(add_load_anchor)
        .add_observer(add_unload_anchor)
        .add_systems(PostUpdate, stream_chunks.after(TransformSystems::Propagate));
}

/// The size of an anchor's area, in chunks: a vertical cylinder around the
/// anchor's chunk. A chunk is inside when its horizontal distance from the
/// anchor's chunk is at most `horizontal` and its vertical distance at most
/// `vertical`. A radius of zero covers only the anchor's own chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Reflect)]
pub struct StreamRadius {
    /// Distance along X and Z, in chunks.
    pub horizontal: u32,
    /// Distance along Y, in chunks.
    pub vertical: u32,
}

impl StreamRadius {
    pub const fn new(horizontal: u32, vertical: u32) -> Self {
        Self {
            horizontal,
            vertical,
        }
    }

    /// Whether a chunk this far from the anchor's chunk is inside.
    pub fn contains(self, offset: IVec3) -> bool {
        let (x, y, z) = (
            i64::from(offset.x),
            i64::from(offset.y),
            i64::from(offset.z),
        );
        let horizontal = i64::from(self.horizontal);
        x * x + z * z <= horizontal * horizontal && y.unsigned_abs() <= u64::from(self.vertical)
    }

    /// Adds `other` to both distances.
    pub fn grow(self, other: StreamRadius) -> Self {
        Self {
            horizontal: self.horizontal.saturating_add(other.horizontal),
            vertical: self.vertical.saturating_add(other.vertical),
        }
    }

    /// Every offset inside this radius, nearest first, or with a bias,
    /// ordered by [`biased_distance`].
    fn offsets(self, bias: Vec3) -> Vec<IVec3> {
        // Radii are clamped so a cached list stays a sensible size.
        let horizontal = self.horizontal.min(MAX_RADIUS) as i32;
        let vertical = self.vertical.min(MAX_RADIUS) as i32;
        let mut offsets = Vec::new();
        for y in -vertical ..= vertical {
            for z in -horizontal ..= horizontal {
                for x in -horizontal ..= horizontal {
                    let offset = IVec3::new(x, y, z);
                    if self.contains(offset) {
                        offsets.push(offset);
                    }
                }
            }
        }
        offsets.sort_by_key(|offset| {
            // Ties go to the anchor's own layer first.
            (offset.length_squared(), offset.y.abs())
        });
        if bias != Vec3::ZERO {
            // A stable sort keeps the order above for ties.
            offsets.sort_by(|a, b| biased_distance(*a, bias).total_cmp(&biased_distance(*b, bias)));
        }
        offsets
    }
}

/// The largest radius a load anchor scans, in chunks, along each axis.
const MAX_RADIUS: u32 = 64;

/// How far away a chunk counts as for a load anchor with this bias: its
/// distance, minus its distance along the bias times the bias strength.
/// With a bias of length 1, a chunk straight ahead counts as distance 0 and
/// one straight behind as twice its distance.
fn biased_distance(offset: IVec3, bias: Vec3) -> f32 {
    let offset = offset.as_vec3();
    offset.length() - offset.dot(bias)
}

/// Biases are rounded to this fraction of a chunk, so anchors with nearly the
/// same bias share one sorted list of offsets.
const BIAS_STEPS: f32 = 4.0;

/// The most sorted offset lists kept before the cache starts over.
const MAX_CACHED_OFFSETS: usize = 32;

/// A cached list of offsets: a radius and a rounded bias.
type OffsetsKey = (StreamRadius, IVec3);

fn offsets_key(radius: StreamRadius, bias: Vec3) -> OffsetsKey {
    let bias = if bias.is_finite() { bias } else { Vec3::ZERO };
    // Float to int casts saturate.
    (radius, (bias * BIAS_STEPS).round().as_ivec3())
}

/// Where an anchor is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Reflect)]
pub enum AnchorPosition {
    /// Follows the anchor entity's [`GlobalTransform`], measured in the
    /// world's space. An anchor without a `GlobalTransform` does nothing.
    #[default]
    Transform,
    /// Stays at this block of the world.
    Block(BlockPos),
}

/// Loads the chunks within `radius` of the entity it is on. Chunks the world
/// file has are loaded with [`SqliteWorld::load`]. With
/// [`generate`](Self::generate), chunks the file does not have are created
/// too, as [`SqliteWorld::request_chunk`] does: filled by the world's
/// generator, within `bones3.lock-chunks` and `bones3.max-world-size`.
///
/// Nearer chunks load first, unless a [`bias`](Self::bias) favours one
/// direction. The world's [`ChunkStreaming`] settings limit how
/// many load at once. Adding a load anchor adds a [`ChunkUnloadAnchor`] to the
/// same entity, unless it has one, with a margin of
/// [`ChunkUnloadAnchor::DEFAULT_MARGIN`] around this radius. It also adds
/// [`ChunkStreaming`] to the world, unless it has one.
#[derive(Debug, Clone, Component, Reflect)]
pub struct ChunkLoadAnchor {
    /// The [`BWorld`] entity whose chunks this anchor loads. It needs a
    /// [`SqliteWorld`].
    pub world: Entity,
    /// The chunks to load around the anchor.
    pub radius: StreamRadius,
    /// Also create chunks the world file does not have. Default `false`.
    pub generate: bool,
    /// Where the anchor is. Default [`AnchorPosition::Transform`].
    pub position: AnchorPosition,
    /// The direction to load chunks in first, in the world's space. Its
    /// length is the strength of the bias: a chunk `d` chunks away and
    /// `a` chunks along the bias direction loads in the order of
    /// `d - a * strength`. So with a strength of 1, a chunk straight ahead
    /// loads before every chunk behind the anchor. Default [`Vec3::ZERO`],
    /// no bias: nearest first.
    ///
    /// The bias orders the chunks when the anchor enters a chunk, and is
    /// rounded to a quarter. Changing it while the anchor stays in its chunk
    /// takes effect when it moves to another chunk.
    pub bias: Vec3,
}

impl ChunkLoadAnchor {
    /// An anchor that follows its entity's transform and only loads saved
    /// chunks.
    pub fn new(world: Entity, radius: StreamRadius) -> Self {
        Self {
            world,
            radius,
            generate: false,
            position: AnchorPosition::Transform,
            bias: Vec3::ZERO,
        }
    }

    /// Sets the directional bias. See [`Self::bias`].
    pub fn with_bias(mut self, bias: Vec3) -> Self {
        self.bias = bias;
        self
    }

    /// Sets whether chunks the file does not have are created.
    pub fn with_generation(mut self, generate: bool) -> Self {
        self.generate = generate;
        self
    }

    /// Keeps the anchor at a block instead of following a transform.
    pub fn at(mut self, block: BlockPos) -> Self {
        self.position = AnchorPosition::Block(block);
        self
    }
}

/// The area an unload anchor keeps loaded.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Reflect)]
pub enum UnloadRadius {
    /// The radius of the [`ChunkLoadAnchor`] on the same entity, grown by
    /// this margin. Without a load anchor, the margin alone.
    Margin(StreamRadius),
    /// This radius, whatever any load anchor uses.
    Exact(StreamRadius),
}

/// Keeps the chunks within its radius loaded. A world with
/// [`ChunkUnloading`] unloads every chunk outside all of its unload anchors,
/// with [`SqliteWorld::unload`], whatever loaded the chunk. Without it, the
/// world unloads nothing, and unload anchors do nothing. Unloading saves a
/// changed chunk first when auto-save is on, and discards its changes with a
/// warning when it is off.
///
/// With a grace period, a chunk that leaves the radius stays loaded for that
/// long, and unloads only if no anchor covers it again by then. This avoids
/// unloading and reloading chunks when a fast anchor moves back and forth.
///
/// Make the radius at least as large as any load anchor's, or the two fight
/// over the chunks in between.
#[derive(Debug, Clone, Component, Reflect)]
pub struct ChunkUnloadAnchor {
    /// The [`BWorld`] entity whose chunks this anchor keeps.
    pub world: Entity,
    /// The chunks to keep around the anchor.
    pub radius: UnloadRadius,
    /// How long a chunk stays loaded after it leaves the radius. Default
    /// `None`.
    pub grace_period: Option<Duration>,
    /// Where the anchor is. Default [`AnchorPosition::Transform`].
    pub position: AnchorPosition,
}

impl ChunkUnloadAnchor {
    /// The margin of the unload anchor that a load anchor adds: two chunks
    /// horizontally and one vertically.
    pub const DEFAULT_MARGIN: StreamRadius = StreamRadius::new(2, 1);

    /// An anchor with an exact radius that follows its entity's transform.
    pub fn new(world: Entity, radius: StreamRadius) -> Self {
        Self {
            world,
            radius: UnloadRadius::Exact(radius),
            grace_period: None,
            position: AnchorPosition::Transform,
        }
    }

    /// An anchor that keeps the load anchor's radius plus a margin.
    pub fn with_margin(world: Entity, margin: StreamRadius) -> Self {
        Self {
            radius: UnloadRadius::Margin(margin),
            ..Self::new(world, StreamRadius::default())
        }
    }

    /// Sets the grace period.
    pub fn with_grace_period(mut self, grace_period: Duration) -> Self {
        self.grace_period = Some(grace_period);
        self
    }

    /// Keeps the anchor at a block instead of following a transform.
    pub fn at(mut self, block: BlockPos) -> Self {
        self.position = AnchorPosition::Block(block);
        self
    }
}

/// Streams the chunks of a world with a [`SqliteWorld`] around its anchors,
/// and limits how much work that does each frame. It is added to a world
/// when an anchor names it; insert it yourself to change the settings.
/// Remove it to stop streaming a world.
///
/// Unloading is opt-in: only a world that also has [`ChunkUnloading`]
/// unloads chunks outside its [`ChunkUnloadAnchor`]s. Without it, load
/// anchors only load, so a small world can stay loaded whole.
///
/// Chunk loads are read on the SQLite worker thread, generators run on the
/// async compute task pool, and the unload check runs there too. The frame
/// only spawns the chunks that are ready, at most as many as the limits below
/// allow.
#[derive(Component)]
pub struct ChunkStreaming {
    /// The most streamed loads queued or in flight at once. Default 8.
    pub max_in_flight: usize,
    /// The most loads started per frame. Default 4.
    pub max_loads_per_frame: usize,
    /// The most unloads started per frame. Default 4.
    pub max_unloads_per_frame: usize,
    /// The most candidate chunks checked per frame while looking for chunks
    /// to load. Default 4096.
    pub max_scan_per_frame: usize,
    /// How often the unload check runs. Default 250 ms.
    pub unload_interval: Duration,
    /// How often a load anchor that has not moved looks again for chunks it
    /// is missing, such as chunks that something else unloaded. Default 1 s.
    pub rescan_interval: Duration,
    /// Start no loads or unloads in a frame where the chunk mesher was given
    /// more than this many chunks ([`RemeshStats::queued`]). Each loaded or
    /// unloaded chunk also makes its neighbours remesh. Default 32.
    #[cfg(feature = "render")]
    pub max_remesh_backlog: usize,
    state: StreamState,
}

impl Default for ChunkStreaming {
    fn default() -> Self {
        Self {
            max_in_flight: 8,
            max_loads_per_frame: 4,
            max_unloads_per_frame: 4,
            max_scan_per_frame: 4096,
            unload_interval: Duration::from_millis(250),
            rescan_interval: Duration::from_secs(1),
            #[cfg(feature = "render")]
            max_remesh_backlog: 32,
            state: StreamState::default(),
        }
    }
}

impl ChunkStreaming {
    /// Whether streamed loads or unloads are queued or in flight.
    pub fn is_busy(&self) -> bool {
        !self.state.loading.is_empty()
            || !self.state.unloading.is_empty()
            || !self.state.to_unload.is_empty()
    }
}

/// Marks a world whose chunks outside all of its [`ChunkUnloadAnchor`]s are
/// unloaded. Without it, streaming never unloads chunks of the world. Adds
/// [`ChunkStreaming`] to the world, unless it has one.
///
/// While the world has no unload anchors, this unloads all of its chunks.
#[derive(Debug, Default, Clone, Copy, Component, Reflect)]
#[require(ChunkStreaming)]
pub struct ChunkUnloading;

#[derive(Default)]
struct StreamState {
    /// Chunks streaming asked the file to load.
    loading: HashSet<ChunkPos>,
    /// Chunks streaming asked the file to unload.
    unloading: HashSet<ChunkPos>,
    /// Chunks the last unload check found unprotected, nearest to unloading
    /// first.
    to_unload: VecDeque<ChunkPos>,
    /// When each chunk stops being protected by a grace period.
    protected_until: HashMap<ChunkPos, Duration>,
    scans: HashMap<Entity, Scan>,
    check: Option<(Duration, Task<Vec<(ChunkPos, Option<Duration>)>>)>,
    last_check: Option<Duration>,
    /// Which load anchor goes first next frame.
    next_anchor: usize,
}

/// A load anchor's walk through its offsets, nearest first.
struct Scan {
    center: ChunkPos,
    radius: StreamRadius,
    bias: OffsetsKey,
    offsets: Arc<[IVec3]>,
    cursor: usize,
    started: Duration,
}

/// A load anchor's place this frame.
struct LoadArea {
    entity: Entity,
    center: ChunkPos,
    radius: StreamRadius,
    generate: bool,
    bias: Vec3,
}

/// An unload anchor's place this frame.
#[derive(Clone, Copy)]
struct KeepArea {
    center: ChunkPos,
    radius: StreamRadius,
    grace: Duration,
}

impl KeepArea {
    fn contains(&self, pos: ChunkPos) -> bool {
        self.radius.contains(offset(self.center, pos))
    }
}

fn offset(center: ChunkPos, pos: ChunkPos) -> IVec3 {
    pos.0.saturating_sub(center.0)
}

/// Adds the default unload anchor and the world's streaming settings.
fn add_load_anchor(
    add: On<Add<ChunkLoadAnchor>>,
    anchors: Query<&ChunkLoadAnchor>,
    mut commands: Commands,
) {
    let Ok(anchor) = anchors.get(add.entity) else {
        return;
    };
    let mut unload =
        ChunkUnloadAnchor::with_margin(anchor.world, ChunkUnloadAnchor::DEFAULT_MARGIN);
    unload.position = anchor.position;
    commands.entity(add.entity).insert_if_new(unload);
    commands
        .entity(anchor.world)
        .try_insert_if_new(ChunkStreaming::default());
}

fn add_unload_anchor(
    add: On<Add<ChunkUnloadAnchor>>,
    anchors: Query<&ChunkUnloadAnchor>,
    mut commands: Commands,
) {
    if let Ok(anchor) = anchors.get(add.entity) {
        commands
            .entity(anchor.world)
            .try_insert_if_new(ChunkStreaming::default());
    }
}

/// The chunk an anchor is in, in its world's space.
fn anchor_chunk(
    position: AnchorPosition,
    transform: Option<&GlobalTransform>,
    world: &GlobalTransform,
) -> Option<ChunkPos> {
    let block = match position {
        AnchorPosition::Block(block) => block,
        AnchorPosition::Transform => {
            let local = world
                .affine()
                .inverse()
                .transform_point3(transform?.translation());
            if !local.is_finite() {
                return None;
            }
            // Float to int casts saturate.
            BlockPos(local.floor().as_ivec3())
        }
    };
    Some(block.chunk_pos())
}

type WorldQuery<'a> = (
    Entity,
    &'a mut ChunkStreaming,
    &'a mut SqliteWorld,
    &'a BWorld,
    Option<&'a GlobalTransform>,
    Has<ChunkUnloading>,
);

fn stream_chunks(
    mut worlds: Query<WorldQuery>,
    load_anchors: Query<(Entity, &ChunkLoadAnchor, Option<&GlobalTransform>)>,
    unload_anchors: Query<(
        &ChunkUnloadAnchor,
        Option<&ChunkLoadAnchor>,
        Option<&GlobalTransform>,
    )>,
    time: Res<Time>,
    #[cfg(feature = "render")] remesh: Option<Res<RemeshStats>>,
    mut offsets_cache: Local<HashMap<OffsetsKey, Arc<[IVec3]>>>,
) {
    let now = time.elapsed();
    for (world, mut streaming, mut file, chunks, world_transform, unloading) in &mut worlds {
        let streaming = &mut *streaming;
        let state = &mut streaming.state;
        if !file.is_open() {
            *state = StreamState::default();
            continue;
        }
        let world_transform = world_transform.copied().unwrap_or_default();

        state
            .loading
            .retain(|&pos| file.is_chunk_pending(pos) && chunks.get_chunk(pos).is_none());
        state
            .unloading
            .retain(|&pos| file.is_unload_pending(pos) && chunks.get_chunk(pos).is_some());

        let loads: Vec<LoadArea> = load_anchors
            .iter()
            .filter(|(_, anchor, _)| anchor.world == world)
            .filter_map(|(entity, anchor, transform)| {
                Some(LoadArea {
                    entity,
                    center: anchor_chunk(anchor.position, transform, &world_transform)?,
                    radius: anchor.radius,
                    generate: anchor.generate,
                    bias: anchor.bias,
                })
            })
            .collect();
        let keeps: Vec<KeepArea> = unload_anchors
            .iter()
            .filter(|(anchor, ..)| anchor.world == world)
            .filter_map(|(anchor, load, transform)| {
                let radius = match anchor.radius {
                    UnloadRadius::Exact(radius) => radius,
                    UnloadRadius::Margin(margin) => load
                        .filter(|load| load.world == world)
                        .map_or(margin, |load| load.radius.grow(margin)),
                };
                Some(KeepArea {
                    center: anchor_chunk(anchor.position, transform, &world_transform)?,
                    radius,
                    grace: anchor.grace_period.unwrap_or_default(),
                })
            })
            .collect();

        if unloading {
            update_unload_check(state, chunks, &keeps, now, streaming.unload_interval);
        } else {
            state.check = None;
            state.last_check = None;
            state.to_unload.clear();
            state.protected_until.clear();
        }

        #[cfg(feature = "render")]
        if remesh
            .as_ref()
            .is_some_and(|stats| stats.queued > streaming.max_remesh_backlog)
        {
            continue;
        }

        start_loads(
            streaming,
            &mut file,
            chunks,
            &loads,
            now,
            &mut offsets_cache,
        );
        start_unloads(streaming, &mut file, chunks, &keeps, now);
    }
}

/// Starts an unload check on the task pool when one is due, and queues the
/// chunks a finished check found unprotected.
fn update_unload_check(
    state: &mut StreamState,
    chunks: &BWorld,
    keeps: &[KeepArea],
    now: Duration,
    interval: Duration,
) {
    if let Some((started, task)) = &mut state.check
        && let Some(results) = check_ready(task)
    {
        let started = *started;
        state.check = None;
        let mut loaded = HashSet::with_capacity(results.len());
        let mut unprotected = Vec::new();
        for (pos, grace) in results {
            loaded.insert(pos);
            let until = state.protected_until.get(&pos).copied();
            match grace {
                Some(grace) => {
                    let new = started + grace;
                    state
                        .protected_until
                        .insert(pos, until.map_or(new, |until| until.max(new)));
                }
                None if until.is_none_or(|until| until <= now) => unprotected.push(pos),
                None => {}
            }
        }
        state.protected_until.retain(|pos, _| loaded.contains(pos));
        // Unload the farthest chunks first: they are the least likely to be
        // needed again soon.
        let distance = |pos: &ChunkPos| {
            keeps
                .iter()
                .map(|keep| offset(keep.center, *pos).as_i64vec3().length_squared())
                .min()
                .unwrap_or(i64::MAX)
        };
        unprotected.sort_by_key(|pos| std::cmp::Reverse(distance(pos)));
        state.to_unload = unprotected.into();
    }

    let due = state
        .last_check
        .is_none_or(|last| now.saturating_sub(last) >= interval);
    if state.check.is_none() && due {
        state.last_check = Some(now);
        let positions: Vec<ChunkPos> = chunks.chunks().map(|(pos, _)| pos).collect();
        let keeps = keeps.to_vec();
        let task = AsyncComputeTaskPool::get().spawn(async move {
            positions
                .into_iter()
                .map(|pos| {
                    let grace = keeps
                        .iter()
                        .filter(|keep| keep.contains(pos))
                        .map(|keep| keep.grace)
                        .max();
                    (pos, grace)
                })
                .collect()
        });
        state.check = Some((now, task));
    }
}

/// Starts loading the nearest missing chunks of each load anchor, taking
/// turns between anchors.
fn start_loads(
    streaming: &mut ChunkStreaming,
    file: &mut SqliteWorld,
    chunks: &BWorld,
    loads: &[LoadArea],
    now: Duration,
    offsets_cache: &mut HashMap<OffsetsKey, Arc<[IVec3]>>,
) {
    let state = &mut streaming.state;
    state
        .scans
        .retain(|entity, _| loads.iter().any(|load| load.entity == *entity));
    for load in loads {
        let scan = state.scans.get(&load.entity);
        let key = offsets_key(load.radius, load.bias);
        let stale = scan.is_none_or(|scan| {
            scan.center != load.center
                || scan.radius != load.radius
                || (scan.bias != key && scan.cursor >= scan.offsets.len())
                || (scan.cursor >= scan.offsets.len()
                    && now.saturating_sub(scan.started) >= streaming.rescan_interval)
        });
        if stale {
            if offsets_cache.len() >= MAX_CACHED_OFFSETS && !offsets_cache.contains_key(&key) {
                offsets_cache.clear();
            }
            let offsets = offsets_cache
                .entry(key)
                .or_insert_with(|| load.radius.offsets(key.1.as_vec3() / BIAS_STEPS).into())
                .clone();
            state.scans.insert(
                load.entity,
                Scan {
                    center: load.center,
                    radius: load.radius,
                    bias: key,
                    offsets,
                    cursor: 0,
                    started: now,
                },
            );
        }
    }
    if loads.is_empty() {
        return;
    }

    let mut started = 0;
    let mut scanned = 0;
    let first = state.next_anchor % loads.len();
    state.next_anchor = state.next_anchor.wrapping_add(1);
    loop {
        let mut progress = false;
        for load in loads[first ..].iter().chain(&loads[.. first]) {
            if started >= streaming.max_loads_per_frame
                || state.loading.len() >= streaming.max_in_flight
                || scanned >= streaming.max_scan_per_frame
            {
                return;
            }
            let scan = state.scans.get_mut(&load.entity).unwrap();
            // Find this anchor's nearest chunk that needs loading.
            while scanned < streaming.max_scan_per_frame
                && let Some(&offset) = scan.offsets.get(scan.cursor)
            {
                scan.cursor += 1;
                scanned += 1;
                progress = true;
                let pos = ChunkPos(load.center.0.saturating_add(offset));
                if chunks.get_chunk(pos).is_some()
                    || state.loading.contains(&pos)
                    || state.unloading.contains(&pos)
                {
                    continue;
                }
                let available = if load.generate {
                    file.can_provide(pos)
                } else {
                    file.contains_chunk(pos)
                };
                if available {
                    file.stream_load(pos, load.generate);
                    state.loading.insert(pos);
                    started += 1;
                    break;
                }
            }
        }
        if !progress {
            return;
        }
    }
}

/// Unloads queued chunks that are still loaded and still outside every
/// unload anchor.
fn start_unloads(
    streaming: &mut ChunkStreaming,
    file: &mut SqliteWorld,
    chunks: &BWorld,
    keeps: &[KeepArea],
    now: Duration,
) {
    let state = &mut streaming.state;
    let mut started = 0;
    while started < streaming.max_unloads_per_frame {
        let Some(pos) = state.to_unload.pop_front() else {
            break;
        };
        // Anchors may have moved since the check.
        if chunks.get_chunk(pos).is_none()
            || state.unloading.contains(&pos)
            || keeps.iter().any(|keep| keep.contains(pos))
            || state
                .protected_until
                .get(&pos)
                .is_some_and(|&until| until > now)
        {
            continue;
        }
        file.stream_unload(pos);
        state.unloading.insert(pos);
        started += 1;
    }
}

impl SqliteWorld {
    /// Loads a chunk for streaming, or with `generate` creates it if the
    /// file does not have it. The result is not reported by
    /// [`Self::poll`].
    fn stream_load(&mut self, pos: ChunkPos, generate: bool) -> RequestId {
        let id = if generate {
            self.request_chunk(pos)
        } else {
            self.load(pos)
        };
        self.streamed.insert(id);
        id
    }

    /// Unloads a chunk for streaming. The result is not reported by
    /// [`Self::poll`].
    fn stream_unload(&mut self, pos: ChunkPos) -> RequestId {
        let id = self.unload(pos);
        self.streamed.insert(id);
        id
    }

    /// Whether an unload of this chunk is queued, or waits for its save.
    pub fn is_unload_pending(&self, pos: ChunkPos) -> bool {
        self.requests
            .iter()
            .any(|(_, request)| matches!(request, Request::Unload(p) if *p == pos))
            || self
                .saves
                .values()
                .any(|save| matches!(save.purpose, SavePurpose::Unload(p) if p == pos))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn radius_is_a_cylinder() {
        let radius = StreamRadius::new(2, 1);
        assert!(radius.contains(IVec3::new(2, 1, 0)));
        assert!(radius.contains(IVec3::new(1, -1, 1)));
        assert!(!radius.contains(IVec3::new(2, 0, 1)));
        assert!(!radius.contains(IVec3::new(0, 2, 0)));
        assert!(StreamRadius::default().contains(IVec3::ZERO));
        assert!(!StreamRadius::default().contains(IVec3::X));
        assert!(!radius.contains(IVec3::MAX));
    }

    #[test]
    fn offsets_are_nearest_first() {
        let offsets = StreamRadius::new(3, 2).offsets(Vec3::ZERO);
        assert_eq!(offsets[0], IVec3::ZERO);
        assert!(
            offsets
                .windows(2)
                .all(|pair| pair[0].length_squared() <= pair[1].length_squared())
        );
        let expected = (-2 ..= 2)
            .flat_map(|y| {
                (-3 ..= 3).flat_map(move |z| (-3 ..= 3).map(move |x| IVec3::new(x, y, z)))
            })
            .filter(|offset| offset.x * offset.x + offset.z * offset.z <= 9)
            .count();
        assert_eq!(offsets.len(), expected);
    }

    #[test]
    fn bias_loads_one_direction_first() {
        let radius = StreamRadius::new(3, 0);
        let plain = radius.offsets(Vec3::ZERO);
        let biased = radius.offsets(Vec3::X);
        assert_eq!(biased.len(), plain.len());
        assert_eq!(biased[0], IVec3::ZERO);
        // Chunks straight ahead come before every chunk behind.
        let first_behind = biased.iter().position(|offset| offset.x < 0).unwrap();
        for x in 1 ..= 3 {
            let ahead = biased
                .iter()
                .position(|o| *o == IVec3::new(x, 0, 0))
                .unwrap();
            assert!(ahead < first_behind, "x = {x}");
        }
        // Without a bias, the far chunk ahead comes after the near one behind.
        let far = plain
            .iter()
            .position(|o| *o == IVec3::new(3, 0, 0))
            .unwrap();
        let behind = plain
            .iter()
            .position(|o| *o == IVec3::new(-1, 0, 0))
            .unwrap();
        assert!(far > behind);
        // A weak bias only reorders chunks at nearly the same distance.
        let weak = radius.offsets(Vec3::X * 0.25);
        assert!(
            weak.iter().position(|o| *o == IVec3::new(3, 0, 0)).unwrap()
                > weak
                    .iter()
                    .position(|o| *o == IVec3::new(-1, 0, 0))
                    .unwrap()
        );
        assert!(
            weak.iter().position(|o| *o == IVec3::new(1, 0, 0)).unwrap()
                < weak
                    .iter()
                    .position(|o| *o == IVec3::new(-1, 0, 0))
                    .unwrap()
        );
        assert_eq!(
            offsets_key(radius, Vec3::new(0.3, f32::NAN, 0.0)).1,
            IVec3::ZERO
        );
        assert_eq!(
            offsets_key(radius, Vec3::new(0.3, 0.0, -1.0)).1,
            IVec3::new(1, 0, -4)
        );
    }

    #[test]
    fn transform_anchors_are_measured_in_world_space() {
        let world = GlobalTransform::from_translation(Vec3::new(32.0, 0.0, 0.0));
        let anchor = GlobalTransform::from_translation(Vec3::new(31.5, -0.5, 16.0));
        assert_eq!(
            anchor_chunk(AnchorPosition::Transform, Some(&anchor), &world),
            Some(ChunkPos::new(-1, -1, 1))
        );
        assert_eq!(anchor_chunk(AnchorPosition::Transform, None, &world), None);
        assert_eq!(
            anchor_chunk(
                AnchorPosition::Block(BlockPos::new(17, 0, -1)),
                None,
                &world
            ),
            Some(ChunkPos::new(1, 0, -1))
        );
    }
}
