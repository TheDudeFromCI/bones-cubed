//! A cache of meshed composite cells, so that remeshing a chunk does not
//! slice the same parts against each other again.

use std::sync::atomic::{AtomicU64, Ordering};

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bones_cubed_block::asset::Block;
use bones_cubed_block::models::culling::Culling;
use bones_cubed_common::mesh::TerrainMesh;

/// How many meshed composite cells the chunk mesher keeps for reuse, and
/// which it keeps when it has more.
///
/// Meshing a composite cell slices every part against the parts after it,
/// which costs far more than meshing a plain block. The mesher keeps the
/// result for each recipe it meshes: the cell's parts, as block asset IDs and
/// states, and the cell's culling. A later cell with the same recipe, in any
/// chunk, reuses it. The cache forgets everything when a block asset changes
/// or is removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Resource, Reflect)]
#[reflect(Resource)]
#[type_path = "bones_cubed::world::remesh"]
pub struct CompositeCacheSettings {
    /// The most recipes to keep. `0` turns the cache off.
    pub capacity: usize,

    /// Which recipes to keep when there are more than `capacity`.
    pub keep: CacheKeep,
}

impl Default for CompositeCacheSettings {
    fn default() -> Self {
        Self {
            capacity: 1024,
            keep: CacheKeep::Latest,
        }
    }
}

/// Which recipes the [composite cache](CompositeCacheSettings) keeps when it
/// is full.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Reflect)]
#[type_path = "bones_cubed::world::remesh"]
pub enum CacheKeep {
    /// The recipes used most recently.
    #[default]
    Latest,

    /// The recipes whose meshes have the most triangles, which are the most
    /// work to slice. Ties go to the most recently used.
    MostComplex,
}

/// What a composite cell's mesh depends on: its parts and its culling.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(crate) struct Recipe {
    parts: Box<[(AssetId<Block>, u16)]>,
    culling: Culling,
}

impl Recipe {
    pub fn new(parts: &[(Handle<Block>, u16)], culling: Culling) -> Self {
        Self {
            parts: parts
                .iter()
                .map(|(block, state)| (block.id(), *state))
                .collect(),
            culling,
        }
    }
}

/// The meshes of a composite cell's parts, by their index in the
/// composition, built at the origin.
pub(crate) type Compiled = Vec<(usize, TerrainMesh)>;

struct Entry {
    meshes: Compiled,
    triangles: usize,
    last_used: AtomicU64,
    /// When the entry was added, so that among entries used in the same run
    /// the ones that were already cached stay.
    added: u64,
}

/// The cached meshes of composite cells.
#[derive(Default)]
pub(crate) struct CompositeCache {
    entries: HashMap<Recipe, Entry>,
    /// Counts the mesher's runs, to tell which entries were used last.
    clock: u64,
}

impl CompositeCache {
    /// Starts a run of the mesher. Forgets everything if `forget` is set,
    /// for example because a block asset changed.
    pub fn begin(&mut self, settings: CompositeCacheSettings, forget: bool) {
        self.clock += 1;
        if forget || settings.capacity == 0 {
            self.entries.clear();
        }
    }

    /// The cached meshes for a recipe, marking them as used.
    pub fn get(&self, recipe: &Recipe) -> Option<&Compiled> {
        let entry = self.entries.get(recipe)?;
        entry.last_used.store(self.clock, Ordering::Relaxed);
        Some(&entry.meshes)
    }

    /// Adds the recipes meshed in this run, then trims the cache to its
    /// capacity.
    pub fn insert(
        &mut self,
        settings: CompositeCacheSettings,
        new: impl IntoIterator<Item = (Recipe, Compiled)>,
    ) {
        if settings.capacity == 0 {
            return;
        }
        for (recipe, meshes) in new {
            let triangles = meshes.iter().map(|(_, mesh)| mesh.tri_count()).sum();
            self.entries.insert(
                recipe,
                Entry {
                    meshes,
                    triangles,
                    last_used: AtomicU64::new(self.clock),
                    added: self.clock,
                },
            );
        }
        if self.entries.len() <= settings.capacity {
            return;
        }

        // Rank every entry, best first, and drop those past the capacity.
        // Ties go to the entries cached longest, so that when more recipes
        // are in use than fit, the same ones stay cached from run to run
        // instead of all of them taking turns.
        type Rank<'a> = (u64, usize, u64, &'a Recipe);
        let mut ranked: Vec<Rank> = self
            .entries
            .iter()
            .map(|(recipe, entry)| {
                let used = entry.last_used.load(Ordering::Relaxed);
                (used, entry.triangles, entry.added, recipe)
            })
            .collect();
        let better = |a: &Rank, b: &Rank| match settings.keep {
            CacheKeep::Latest => b.0.cmp(&a.0).then(a.2.cmp(&b.2)),
            CacheKeep::MostComplex => b.1.cmp(&a.1).then(b.0.cmp(&a.0)).then(a.2.cmp(&b.2)),
        };
        ranked.select_nth_unstable_by(settings.capacity, better);
        let dropped: Vec<Recipe> = ranked[settings.capacity ..]
            .iter()
            .map(|(.., recipe)| (*recipe).clone())
            .collect();
        for recipe in dropped {
            self.entries.remove(&recipe);
        }
    }

    #[cfg(test)]
    pub fn len(&self) -> usize {
        self.entries.len()
    }
}

#[cfg(test)]
mod tests {
    use bevy::asset::uuid::Uuid;

    use super::*;

    fn recipe(n: u128) -> Recipe {
        let block = Handle::<Block>::Uuid(Uuid::from_u128(n), default());
        Recipe::new(&[(block, 0)], Culling::empty())
    }

    /// Compiled meshes with `triangles` triangles.
    fn meshes(triangles: usize) -> Compiled {
        use bones_cubed_common::mesh::{TerrainTriangle, TerrainVertex};
        let vertex = |x: f32| TerrainVertex {
            position: Vec3::new(x, 0.0, 0.0),
            normal: Vec3::Y,
            uv: Vec2::ZERO,
            layer: 0,
            color: Color::WHITE,
        };
        let mut mesh = TerrainMesh::default();
        for _ in 0 .. triangles {
            mesh.add_triangle(TerrainTriangle(vertex(0.0), vertex(1.0), vertex(2.0)));
        }
        vec![(0, mesh)]
    }

    #[test]
    fn keeps_the_latest_or_the_most_complex() {
        let latest = CompositeCacheSettings {
            capacity: 2,
            keep: CacheKeep::Latest,
        };
        let mut cache = CompositeCache::default();
        cache.begin(latest, false);
        cache.insert(latest, [(recipe(1), meshes(9)), (recipe(2), meshes(1))]);
        cache.begin(latest, false);
        assert!(cache.get(&recipe(1)).is_some());
        cache.insert(latest, [(recipe(3), meshes(1))]);
        // Recipe 2 was used longest ago.
        assert!(cache.get(&recipe(2)).is_none());
        assert!(cache.get(&recipe(1)).is_some() && cache.get(&recipe(3)).is_some());

        let complex = CompositeCacheSettings {
            capacity: 2,
            keep: CacheKeep::MostComplex,
        };
        let mut cache = CompositeCache::default();
        cache.begin(complex, false);
        cache.insert(complex, [(recipe(1), meshes(9)), (recipe(2), meshes(5))]);
        cache.begin(complex, false);
        cache.insert(complex, [(recipe(3), meshes(1))]);
        // The newest recipe has the fewest triangles, so it goes.
        assert!(cache.get(&recipe(3)).is_none());
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn keeps_the_same_recipes_when_more_are_used_than_fit() {
        let latest = CompositeCacheSettings {
            capacity: 2,
            keep: CacheKeep::Latest,
        };
        let mut cache = CompositeCache::default();
        cache.begin(latest, false);
        cache.insert(latest, [(recipe(1), meshes(1)), (recipe(2), meshes(1))]);
        // Next run, all four are used: 1 and 2 from the cache, 3 and 4 new.
        cache.begin(latest, false);
        assert!(cache.get(&recipe(1)).is_some() && cache.get(&recipe(2)).is_some());
        cache.insert(latest, [(recipe(3), meshes(1)), (recipe(4), meshes(1))]);
        assert!(cache.get(&recipe(1)).is_some() && cache.get(&recipe(2)).is_some());
        assert_eq!(cache.len(), 2);
    }

    #[test]
    fn forgets_everything_when_told_or_turned_off() {
        let settings = CompositeCacheSettings::default();
        let mut cache = CompositeCache::default();
        cache.begin(settings, false);
        cache.insert(settings, [(recipe(1), meshes(1))]);
        cache.begin(settings, true);
        assert_eq!(cache.len(), 0);
        let off = CompositeCacheSettings {
            capacity: 0,
            ..settings
        };
        cache.insert(off, [(recipe(1), meshes(1))]);
        assert_eq!(cache.len(), 0);
    }
}
