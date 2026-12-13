use bevy::ecs::batching::BatchingStrategy;
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bevy::utils::Parallel;
use bones_cubed_block::asset::Block;
use bones_cubed_block::models::culling::Culling;
use bones_cubed_common::mesh::TerrainMesh;
use bones_cubed_tileset::material::{Tileset, UseTileset};

use crate::chunk::{BChunk, BChunkCulling};
use crate::picking::PickableChunk;
use crate::pos::BlockFace;
use crate::world::BWorld;

mod cache;
pub use cache::{CacheKeep, CompositeCacheSettings};
use cache::{CompositeCache, Recipe};

/// A simple component that indicates that a chunk should be rendered.
///
/// Chunks without this component will be ignored by the rendering system,
/// treating them a pure data containers.
#[derive(Debug, Component, Reflect)]
#[type_path = "bones_cubed::world::remesh"]
#[require(BChunkCulling, Transform, Visibility)]
pub struct RenderedChunk {
    /// Whether the chunk is dirty and needs to be remeshed. This is set to
    /// `true` by default, so that chunks will be remeshed on creation to
    /// render their fill block.
    pub is_dirty: bool,

    /// The child sub-meshes of this chunk, mapped by their entity ID. This is
    /// used to keep track of the sub-meshes that are generated for each tileset
    /// during the remeshing process.
    child_sub_meshes: HashMap<Handle<Tileset>, Entity>,

    // Remesh again when a block asset needed for border culling becomes
    // available.
    #[reflect(ignore)]
    missing_neighbour_blocks: HashSet<AssetId<Block>>,
}

impl RenderedChunk {
    /// Creates a new [`RenderedChunk`] marked as dirty.
    pub const fn dirty() -> Self {
        Self {
            is_dirty: true,
            child_sub_meshes: HashMap::new(),
            missing_neighbour_blocks: HashSet::new(),
        }
    }

    /// Creates a new [`RenderedChunk`] marked as not dirty.
    pub const fn not_dirty() -> Self {
        Self {
            is_dirty: false,
            child_sub_meshes: HashMap::new(),
            missing_neighbour_blocks: HashSet::new(),
        }
    }

    /// Gets a reference to the child sub-meshes of this chunk and their
    /// corresponding tileset, mapped by their entity ID.
    pub fn get_child_sub_meshes(&self) -> &HashMap<Handle<Tileset>, Entity> {
        &self.child_sub_meshes
    }
}

impl Default for RenderedChunk {
    fn default() -> Self {
        Self::dirty()
    }
}

/// Overrides one chunk boundary during meshing. A missing neighbour is air.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Component)]
pub struct ChunkRenderNeighbour {
    pub face: BlockFace,
    pub chunk: Option<Entity>,
}

/// A simple marker component that indicates that the entity is a sub-mesh of a
/// chunk.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Component, Reflect)]
#[type_path = "bones_cubed::world::remesh"]
pub struct ChunkSubMesh;

/// A simple temporary marker component that indicates that a chunk needs to be
/// remeshed.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Hash, Component, Reflect)]
#[type_path = "bones_cubed::world::remesh"]
#[component(storage = "SparseSet")]
pub(crate) struct NeedsRemesh;

/// How busy the chunk mesher was in the most recent frame. The world plugin
/// updates it each frame; chunk streaming reads it to hold back new chunks
/// while the mesher has a backlog.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Resource, Reflect)]
#[type_path = "bones_cubed::world::remesh"]
#[reflect(Resource)]
pub struct RemeshStats {
    /// Chunks marked for remeshing in the most recent frame, in every world.
    pub queued: usize,
    /// Dirty chunks that still wait for their block assets to load.
    pub waiting: usize,
}

/// System that finds all dirty chunks and marks them for remeshing.
pub(super) fn find_dirty_chunks(
    blocks: Res<Assets<Block>>,
    mut chunks: Query<(Entity, &BChunk, &mut RenderedChunk)>,
    stats: Option<ResMut<RemeshStats>>,
    mut commands: Commands,
) {
    let mut counts = RemeshStats::default();
    'chunk_loop: for (entity, chunk, mut rendered_chunk) in chunks.iter_mut() {
        if rendered_chunk.is_dirty
            || rendered_chunk
                .missing_neighbour_blocks
                .iter()
                .any(|&id| blocks.contains(id))
        {
            if chunk
                .referenced_block_types()
                .any(|block_type| blocks.get(block_type).is_none())
            {
                // Blocks are still loading. Wait until the next frame to check
                // again.
                counts.waiting += 1;
                continue 'chunk_loop;
            }

            rendered_chunk.is_dirty = false;
            commands.entity(entity).insert(NeedsRemesh);
            counts.queued += 1;
        }
    }
    if let Some(mut stats) = stats {
        stats.set_if_neq(counts);
    }
}

/// System that remeshes all chunks marked with [`NeedsRemesh`].
pub(super) fn remesh_chunks(
    blocks: Res<Assets<Block>>,
    // Optional so the mesher also runs in apps without the world plugin or
    // the asset plugin.
    cache_settings: Option<Res<CompositeCacheSettings>>,
    block_events: Option<MessageReader<AssetEvent<Block>>>,
    mut cache: Local<CompositeCache>,
    mut mesh_assets: ResMut<Assets<Mesh>>,
    mut chunks: Query<
        (
            Entity,
            &BChunk,
            &mut BChunkCulling,
            &mut RenderedChunk,
            Has<PickableChunk>,
            Option<&ChildOf>,
            Option<&ChunkRenderNeighbour>,
        ),
        With<NeedsRemesh>,
    >,
    world_chunks: Query<&BChunk>,
    worlds: Query<&BWorld>,
    par_commands: ParallelCommands,
    mut commands: Commands,
) {
    // A changed block asset may mesh differently under the same ID.
    let blocks_changed = block_events.is_some_and(|mut events| {
        // Read every event, so none is left for the next run.
        events.read().fold(false, |changed, event| {
            changed
                || matches!(
                    event,
                    AssetEvent::Modified { .. }
                        | AssetEvent::Removed { .. }
                        | AssetEvent::Unused { .. }
                )
        })
    });
    if chunks.is_empty() {
        if blocks_changed {
            *cache = CompositeCache::default();
        }
        return;
    }
    let cache_settings = cache_settings.as_deref().copied().unwrap_or_default();
    cache.begin(cache_settings, blocks_changed);
    let use_cache = cache_settings.capacity > 0;

    for (entity, ..) in chunks.iter() {
        commands.entity(entity).remove::<NeedsRemesh>();
    }

    let mut queue: Parallel<Vec<(Entity, Mesh)>> = Parallel::default();
    let mut compiled: Parallel<Vec<(Recipe, cache::Compiled)>> = Parallel::default();
    let cached = &*cache;

    chunks
        .par_iter_mut()
        .batching_strategy(BatchingStrategy::fixed(1))
        .for_each_init(
            || (queue.borrow_local_mut(), compiled.borrow_local_mut()),
            |(out, new_recipes), (entity, chunk, mut chunk_culling, mut rendered, is_pickable, parent, edge)| {
                let mut meshes = TilesetMeshesMap::default();
                // Composite recipes first meshed in this chunk, which go into
                // the cache after this run.
                let mut made_here: HashMap<Recipe, cache::Compiled> = HashMap::default();
                let world = parent.and_then(|parent| worlds.get(parent.parent()).ok());
                if let Some(edge) = edge {
                    // The block writer caches culling against the data world.
                    chunk_culling.invalidate_edge(edge.face);
                }
                let neighbours = BlockFace::ALL.map(|face| {
                    let entity = match edge {
                        Some(edge) if edge.face == face => edge.chunk?,
                        _ => world?.get_neighbour(chunk.pos(), face)?,
                    };
                    world_chunks.get(entity).ok()
                });
                rendered.missing_neighbour_blocks.clear();

                for z in 0 .. 16 {
                    for y in 0 .. 16 {
                        for x in 0 .. 16 {
                            let pos = IVec3::new(x, y, z).into();

                            let (block_handle, state) = chunk.get_block_with_state(pos);
                            let Some(block) = blocks.get(block_handle) else {
                                warn_once!(
                                    "Block {:?} not found while remeshing chunk {:?}",
                                    block_handle,
                                    entity
                                );
                                continue;
                            };

                            let mut culling = chunk_culling.get_culling(pos);
                            if culling.contains(Culling::UNKNOWN) {
                                chunk_culling.recalculate_with_neighbours(
                                    &blocks,
                                    chunk,
                                    pos,
                                    |face| neighbours[face as usize],
                                    |id| {
                                        rendered.missing_neighbour_blocks.insert(id);
                                    },
                                );
                                culling = chunk_culling.get_culling(pos);
                            }

                            if block.is_composite() {
                                let composition = chunk.composition(state).unwrap_or_default();
                                let parts: Vec<_> = composition
                                    .iter()
                                    .filter_map(|(part, state)| Some((blocks.get(part)?, *state)))
                                    .collect();
                                let at = Transform::from_translation(pos.as_vec3());
                                let mut append = |compiled: &cache::Compiled| {
                                    for (index, mesh) in compiled {
                                        if let Some(tileset) = parts[*index].0.model().tileset() {
                                            meshes.get(tileset).append(mesh, at);
                                        }
                                    }
                                };
                                // Only cache cells whose parts have all loaded.
                                if use_cache && parts.len() == composition.len() {
                                    let recipe = Recipe::new(composition, culling);
                                    if let Some(hit) = cached.get(&recipe) {
                                        append(hit);
                                    } else {
                                        let made = made_here
                                            .entry(recipe)
                                            .or_insert_with(|| mesh_composite(&parts, culling));
                                        append(made);
                                    }
                                } else {
                                    append(&mesh_composite(&parts, culling));
                                }
                                continue;
                            }

                            let Some(tileset) = block.model().tileset() else {
                                continue;
                            };

                            let mesh = meshes.get(tileset);
                            block.append_mesh(state, culling, pos.as_vec3(), mesh);
                        }
                    }
                }

                new_recipes.extend(made_here);
                meshes.map.retain(|_, mesh| !mesh.indices().is_empty());

                rendered
                    .child_sub_meshes
                    .extract_if(|tileset, _| !meshes.map.contains_key(tileset))
                    .for_each(|(_, id)| {
                        par_commands.command_scope(move |mut commands| {
                            commands.entity(id).despawn();
                        });
                    });

                for (tileset, mesh) in meshes.map.into_iter() {
                    if rendered.child_sub_meshes.contains_key(&tileset) {
                        let id = rendered.child_sub_meshes[&tileset];
                        out.push((id, mesh.into()));
                    } else {
                        let tileset_clone = tileset.clone();
                        let id = par_commands.command_scope(move |mut commands| {
                            let mut cmd = commands.spawn((
                                ChildOf(entity),
                                ChunkSubMesh,
                                UseTileset(tileset_clone),
                            ));

                            if is_pickable {
                                cmd.insert(PickableChunk);
                            }

                            cmd.id()
                        });

                        rendered.child_sub_meshes.insert(tileset, id);
                        out.push((id, mesh.into()));
                    }
                }
            },
        );

    cache.insert(cache_settings, compiled.drain());

    for (entity, mesh) in queue.drain() {
        commands
            .entity(entity)
            .insert(Mesh3d(mesh_assets.add(mesh)));
    }
}

/// A simple helper struct that tracks the meshes being generated for each
/// tileset during the remeshing process, allowing us to reuse the same mesh for
/// multiple blocks of the same tileset within a chunk.
#[derive(Default)]
struct TilesetMeshesMap {
    /// The map of tileset to mesh being generated for that tileset.
    map: HashMap<Handle<Tileset>, TerrainMesh>,
}

impl TilesetMeshesMap {
    /// Gets the mesh for the given tileset, creating a new one if it doesn't
    /// exist yet.
    fn get(&mut self, tileset: &Handle<Tileset>) -> &mut TerrainMesh {
        if !self.map.contains_key(tileset) {
            self.map.insert(tileset.clone(), TerrainMesh::new());
        }

        self.map
            .get_mut(tileset)
            .expect("tileset mesh must exist after insertion")
    }
}

/// Meshes the parts of a composite cell at the origin, each with the cell's
/// culling, and returns each part's mesh with its index. Parts listed later
/// are drawn over earlier ones: where a later part has a face in the same
/// plane as an earlier part's face, facing the same way, the earlier part's
/// face is cut away under it, so the two never fight over which is in front.
/// The parts then get vertices wherever another part's corner lies inside one
/// of their edges, so the cuts leave no cracks. Parts without a tileset are
/// left out.
fn mesh_composite(parts: &[(&Block, u16)], culling: Culling) -> cache::Compiled {
    let mut meshes: Vec<_> = parts
        .iter()
        .enumerate()
        .filter(|(_, (block, _))| block.model().tileset().is_some())
        .map(|(index, &(block, state))| {
            let mut mesh = TerrainMesh::default();
            block.append_mesh(state, culling, Vec3::ZERO, &mut mesh);
            (index, mesh)
        })
        .collect();
    for later in 1 .. meshes.len() {
        let (earlier, rest) = meshes.split_at_mut(later);
        let cover = &rest[0].1;
        for (_, mesh) in earlier {
            mesh.slice_under(cover);
        }
    }
    // The cuts end inside the edges of the triangles around them; give those
    // triangles vertices there too, so no cracks open along the cuts.
    let mut parts: Vec<&mut TerrainMesh> = meshes.iter_mut().map(|(_, mesh)| mesh).collect();
    TerrainMesh::close_seams(&mut parts);
    meshes
}

#[cfg(test)]
mod tests {
    use bevy::ecs::system::RunSystemOnce;
    use bones_cubed_block::models::BlockModel;
    use bones_cubed_block::models::cube::CubeProperties;
    use bones_cubed_block::models::face::FaceProperties;

    use super::*;
    use crate::param::BChunkWriter;
    use crate::pos::{ChunkPos, LocalPos};
    use crate::world::{chunk_despawned, chunk_spawned};

    fn cube_model() -> BlockModel {
        let face = FaceProperties {
            texture_layer: 0,
            rotation: default(),
        };
        BlockModel::Cube(CubeProperties {
            tileset: Handle::default(),
            top_face: face,
            bottom_face: face,
            north_face: face,
            south_face: face,
            east_face: face,
            west_face: face,
        })
    }

    fn setup() -> (App, Entity, Handle<Block>, Handle<Block>) {
        let mut app = App::new();
        let mut blocks = Assets::default();
        let air = blocks.add(Block::new("Air", BlockModel::Empty));
        let solid = blocks.add(Block::new("Solid", cube_model()));
        app.add_plugins(MinimalPlugins)
            .insert_resource(blocks)
            .init_resource::<Assets<Mesh>>()
            .init_resource::<Assets<Tileset>>()
            .add_observer(chunk_spawned)
            .add_observer(chunk_despawned)
            .add_systems(Update, (find_dirty_chunks, remesh_chunks).chain());
        let parent = app.world_mut().spawn(BWorld::default()).id();
        (app, parent, air, solid)
    }

    fn spawn_chunk(
        app: &mut App,
        parent: Entity,
        chunk_pos: ChunkPos,
        local: LocalPos,
        air: &Handle<Block>,
        block: &Handle<Block>,
    ) -> Entity {
        let mut chunk = BChunk::new(chunk_pos, air.clone());
        chunk.set_block_unchecked(local, block);
        app.world_mut()
            .spawn((chunk, RenderedChunk::default(), ChildOf(parent)))
            .id()
    }

    fn face_count(app: &App, chunk: Entity) -> usize {
        let world = app.world();
        let sub_meshes = world
            .get::<RenderedChunk>(chunk)
            .unwrap()
            .get_child_sub_meshes();
        let Some(&sub_mesh) = sub_meshes.values().next() else {
            return 0;
        };
        assert_eq!(sub_meshes.len(), 1);
        let mesh = &world.get::<Mesh3d>(sub_mesh).unwrap().0;
        world
            .resource::<Assets<Mesh>>()
            .get(mesh)
            .unwrap()
            .count_vertices()
            / 4
    }

    fn culling(app: &App, chunk: Entity, pos: LocalPos) -> Culling {
        app.world()
            .get::<BChunkCulling>(chunk)
            .unwrap()
            .get_culling(pos)
    }

    /// The area of a mesh's faces that point along `direction`.
    fn area_facing(mesh: &TerrainMesh, direction: Vec3) -> f32 {
        mesh.indices()
            .chunks_exact(3)
            .map(|t| [t[0], t[1], t[2]].map(|i| Vec3::from(mesh.positions()[i as usize])))
            .map(|[a, b, c]| (b - a).cross(c - a) / 2.0)
            .filter(|area| area.normalize_or_zero().dot(direction) > 0.999)
            .map(|area| area.length())
            .sum()
    }

    #[test]
    fn later_composite_parts_are_drawn_over_earlier_ones() {
        use bones_cubed_block::models::BlockModel;
        use bones_cubed_block::rotation::BlockRotation;
        use bones_cubed_block::shape::{ShapeKind, ShapeProperties, Slab};

        let BlockModel::Cube(cube) = cube_model() else {
            unreachable!()
        };
        let slab = Block::new("Slab", BlockModel::Shape(ShapeKind::Slab, cube))
            .with_rotation(BlockRotation::Full);
        let floor = ShapeProperties::Slab(Slab::default()).apply(0);
        // A wall a quarter thick, standing against the south face.
        let wall = ShapeProperties::Slab(Slab {
            height: 1,
            centered: false,
        })
        .apply(0);
        let wall = slab.facing(wall, IVec3::Z);
        let mesh = |parts: &[(&Block, u16)]| -> Vec<TerrainMesh> {
            mesh_composite(parts, Culling::empty())
                .into_iter()
                .map(|(_, mesh)| mesh)
                .collect()
        };
        let eps = 1e-4;

        // The wall goes over the floor: the floor's south edge, which lies in
        // the wall's outer face, is cut away, and so is the strip of the
        // floor's bottom under the wall's foot. The wall is whole.
        let [floor_mesh, wall_mesh] = &mesh(&[(&slab, floor), (&slab, wall)])[..] else {
            unreachable!()
        };
        assert!(area_facing(floor_mesh, Vec3::NEG_Z) < eps);
        assert!((area_facing(floor_mesh, Vec3::NEG_Y) - 0.75).abs() < eps);
        assert!((area_facing(wall_mesh, Vec3::NEG_Z) - 1.0).abs() < eps);
        assert!((area_facing(wall_mesh, Vec3::NEG_Y) - 0.25).abs() < eps);

        // The other way round, the floor goes over the wall: the wall's foot
        // is cut away, and its outer face loses the floor's edge.
        let [wall_mesh, floor_mesh] = &mesh(&[(&slab, wall), (&slab, floor)])[..] else {
            unreachable!()
        };
        assert!(area_facing(wall_mesh, Vec3::NEG_Y) < eps);
        assert!((area_facing(wall_mesh, Vec3::NEG_Z) - 0.875).abs() < eps);
        assert!((area_facing(floor_mesh, Vec3::NEG_Y) - 1.0).abs() < eps);
        assert!((area_facing(floor_mesh, Vec3::NEG_Z) - 0.125).abs() < eps);

        // Of two identical parts, only the last is drawn.
        let [first, second] = &mesh(&[(&slab, floor), (&slab, floor)])[..] else {
            unreachable!()
        };
        assert_eq!(first.tri_count(), 0);
        assert_eq!(second.tri_count(), 12);
    }

    #[test]
    fn shapes_cull_by_state_and_composites_mesh_every_part() {
        use bones_cubed_block::models::BlockModel;
        use bones_cubed_block::rotation::BlockRotation;
        use bones_cubed_block::shape::{ShapeKind, ShapeProperties, Slab};

        let (mut app, parent, air, solid) = setup();
        let BlockModel::Cube(cube) = cube_model() else {
            unreachable!()
        };
        let mut blocks = app.world_mut().resource_mut::<Assets<Block>>();
        let slab = blocks.add(
            Block::new("Slab", BlockModel::Shape(ShapeKind::Slab, cube))
                .with_rotation(BlockRotation::Full),
        );
        let composite = blocks.add(Block::new("Composite", BlockModel::Composite));
        let bottom = LocalPos::new(4, 4, 4);
        let middle = LocalPos::new(4, 5, 4);
        let chunk = spawn_chunk(&mut app, parent, ChunkPos::default(), bottom, &air, &solid);
        let thin = ShapeProperties::Slab(Slab::default()).apply(0);
        let set = |app: &mut App, pos, block: &Handle<Block>, state| {
            let block = block.clone();
            app.world_mut()
                .run_system_once(move |mut writer: BChunkWriter| {
                    writer
                        .chunk_mut(chunk)
                        .unwrap()
                        .set_block_with_state(pos, &block, state);
                })
                .unwrap();
            app.update();
        };
        set(&mut app, middle, &slab, thin);
        // The slab's bottom covers the cube's top, but its top is open.
        assert_eq!(culling(&app, chunk, bottom), Culling::POS_Y);
        assert_eq!(culling(&app, chunk, middle), Culling::NEG_Y);
        // 5 cube faces, and 5 slab faces.
        assert_eq!(face_count(&app, chunk), 10);

        // Turned upside down, the slab rests against the top of its cell.
        let blocks = app.world().resource::<Assets<Block>>();
        let flipped = blocks.get(&slab).unwrap().facing(thin, IVec3::NEG_Y);
        set(&mut app, middle, &slab, flipped);
        assert_eq!(culling(&app, chunk, bottom), Culling::empty());
        assert_eq!(face_count(&app, chunk), 12);

        // Both slabs in one composite cell: the bottom one covers the cube
        // again, and every part is meshed.
        let index = app
            .world_mut()
            .get_mut::<BChunk>(chunk)
            .unwrap()
            .add_composition(vec![(slab.clone(), thin), (slab.clone(), flipped)])
            .unwrap();
        set(&mut app, middle, &composite, index);
        assert_eq!(culling(&app, chunk, bottom), Culling::POS_Y);
        assert_eq!(face_count(&app, chunk), 5 + 5 + 6);
    }

    #[test]
    fn cached_composites_mesh_like_fresh_ones() {
        use bones_cubed_block::models::BlockModel;
        use bones_cubed_block::rotation::BlockRotation;
        use bones_cubed_block::shape::{ShapeKind, ShapeProperties, Slab};

        let positions = |capacity| {
            let (mut app, parent, air, solid) = setup();
            app.insert_resource(CompositeCacheSettings {
                capacity,
                keep: CacheKeep::Latest,
            });
            let BlockModel::Cube(cube) = cube_model() else {
                unreachable!()
            };
            let mut blocks = app.world_mut().resource_mut::<Assets<Block>>();
            let slab = blocks.add(
                Block::new("Slab", BlockModel::Shape(ShapeKind::Slab, cube))
                    .with_rotation(BlockRotation::Full),
            );
            let composite = blocks.add(Block::new("Composite", BlockModel::Composite));
            let floor = ShapeProperties::Slab(Slab::default()).apply(0);
            let wall = ShapeProperties::Slab(Slab {
                height: 1,
                centered: false,
            })
            .apply(0);
            let wall = app
                .world()
                .resource::<Assets<Block>>()
                .get(&slab)
                .unwrap()
                .facing(wall, IVec3::Z);
            let mut chunk = BChunk::new(ChunkPos::default(), air.clone());
            chunk.set_block_unchecked(LocalPos::new(0, 0, 0), &solid);
            let index = chunk
                .add_composition(vec![(slab.clone(), floor), (slab, wall)])
                .unwrap();
            // Three cells with the same parts and culling, so the second and
            // third come from the cache.
            for x in [3, 6, 9] {
                chunk.set_block_with_state_unchecked(LocalPos::new(x, 2, 2), &composite, index);
            }
            let entity = app
                .world_mut()
                .spawn((chunk, RenderedChunk::default(), ChildOf(parent)))
                .id();
            app.update();
            let world = app.world();
            let sub_meshes = world
                .get::<RenderedChunk>(entity)
                .unwrap()
                .get_child_sub_meshes();
            let mesh = &world
                .get::<Mesh3d>(*sub_meshes.values().next().unwrap())
                .unwrap()
                .0;
            let mesh = world.resource::<Assets<Mesh>>().get(mesh).unwrap();
            let Some(bevy::mesh::VertexAttributeValues::Float32x3(positions)) =
                mesh.attribute(Mesh::ATTRIBUTE_POSITION)
            else {
                unreachable!()
            };
            let mut positions: Vec<[i32; 3]> = positions
                .iter()
                .map(|p| p.map(|v| (v * 64.0).round() as i32))
                .collect();
            positions.sort();
            positions
        };
        let fresh = positions(0);
        assert!(!fresh.is_empty());
        assert_eq!(positions(16), fresh);
    }

    #[test]
    fn spawning_replacing_and_despawning_chunks_updates_shared_faces() {
        let (mut app, parent, air, solid) = setup();
        let left_pos = LocalPos::new(15, 7, 8);
        let left = spawn_chunk(
            &mut app,
            parent,
            ChunkPos::new(-1, 0, 0),
            left_pos,
            &air,
            &solid,
        );
        app.update();
        assert_eq!(face_count(&app, left), 6);
        assert_eq!(culling(&app, left, left_pos), Culling::empty());

        let right_pos = LocalPos::new(0, 7, 8);
        let right = spawn_chunk(
            &mut app,
            parent,
            ChunkPos::default(),
            right_pos,
            &air,
            &solid,
        );
        assert_eq!(culling(&app, left, left_pos), Culling::UNKNOWN);
        assert_eq!(culling(&app, left, LocalPos::new(14, 7, 8)), Culling::POS_X);
        app.update();
        assert_eq!(face_count(&app, left), 5);
        assert_eq!(face_count(&app, right), 5);

        let replacement = spawn_chunk(&mut app, parent, ChunkPos::default(), right_pos, &air, &air);
        app.update();
        assert!(app.world().get_entity(right).is_err());
        assert_eq!(face_count(&app, left), 6);

        let right = spawn_chunk(
            &mut app,
            parent,
            ChunkPos::default(),
            right_pos,
            &air,
            &solid,
        );
        app.update();
        assert!(app.world().get_entity(replacement).is_err());
        assert_eq!(face_count(&app, left), 5);
        app.world_mut().despawn(right);
        assert_eq!(culling(&app, left, left_pos), Culling::UNKNOWN);
        app.update();
        assert_eq!(face_count(&app, left), 6);
    }

    #[test]
    fn editing_corner_blocks_updates_each_touching_chunk() {
        let (mut app, parent, air, solid) = setup();
        let chunk_pos = ChunkPos::new(-2, 3, 4);
        let center = spawn_chunk(&mut app, parent, chunk_pos, LocalPos::default(), &air, &air);

        let neighbours = [
            (IVec3::Y, Culling::NEG_Y),
            (-IVec3::Y, Culling::POS_Y),
            (IVec3::Z, Culling::NEG_Z),
            (-IVec3::Z, Culling::POS_Z),
            (IVec3::X, Culling::NEG_X),
            (-IVec3::X, Culling::POS_X),
        ]
        .map(|(direction, flag)| {
            let corner: LocalPos = if direction.element_sum() > 0 {
                LocalPos::new(15, 15, 15)
            } else {
                LocalPos::default()
            };
            let local = (IVec3::from(corner) + direction).into();
            let chunk = spawn_chunk(
                &mut app,
                parent,
                ChunkPos(chunk_pos.0 + direction),
                local,
                &air,
                &solid,
            );
            (chunk, local, flag)
        });
        app.update();

        for (block, placed) in [(solid, true), (air, false)] {
            app.world_mut()
                .run_system_once(move |mut writer: BChunkWriter| {
                    let mut chunk = writer.chunk_mut(center).unwrap();
                    chunk.set_block(LocalPos::default(), &block);
                    chunk.set_block(LocalPos::new(15, 15, 15), &block);
                })
                .unwrap();

            for (chunk, local, flag) in neighbours {
                assert_eq!(
                    culling(&app, chunk, local),
                    if placed { flag } else { Culling::empty() }
                );
                assert!(app.world().get::<RenderedChunk>(chunk).unwrap().is_dirty);
            }
            app.update();
            assert_eq!(face_count(&app, center), if placed { 6 } else { 0 });
            for (chunk, _, _) in neighbours {
                assert_eq!(face_count(&app, chunk), if placed { 5 } else { 6 });
            }
        }
    }

    #[test]
    fn border_remeshes_when_an_unrendered_neighbours_block_loads() {
        let (mut app, parent, air, solid) = setup();
        let left_pos = LocalPos::new(15, 7, 8);
        let left = spawn_chunk(
            &mut app,
            parent,
            ChunkPos::default(),
            left_pos,
            &air,
            &solid,
        );
        let pending = app.world().resource::<Assets<Block>>().reserve_handle();
        let mut right = BChunk::new(ChunkPos::new(1, 0, 0), air);
        right.set_block_unchecked(LocalPos::new(0, 7, 8), &pending);
        app.world_mut().spawn((right, ChildOf(parent)));

        app.update();
        assert_eq!(face_count(&app, left), 6);
        assert_eq!(culling(&app, left, left_pos), Culling::UNKNOWN);

        app.world_mut()
            .resource_mut::<Assets<Block>>()
            .insert(pending.id(), Block::new("Loaded", cube_model()))
            .unwrap();
        app.update();
        assert_eq!(face_count(&app, left), 5);
        assert_eq!(culling(&app, left, left_pos), Culling::POS_X);
    }
}
