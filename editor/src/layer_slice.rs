//! A visual view of the open document through an inclusive block Y coordinate.

use bevy::platform::collections::hash_map::Entry;
use bevy::platform::collections::{HashMap, HashSet};
use bevy::prelude::*;
use bones_cubed::block::asset::Block;
use bones_cubed::sqlite::SqliteWorld;
use bones_cubed::world::builtin::BuiltinContent;
use bones_cubed::world::chunk::{BChunk, BChunkCulling, RenderOnlyChunk};
use bones_cubed::world::fixed_actor::FixedActor;
use bones_cubed::world::picking::PickableWorld;
use bones_cubed::world::pos::{BlockFace, ChunkPos};
use bones_cubed::world::remesh::{ChunkRenderNeighbour, RenderedChunk};
use bones_cubed::world::world::BWorld;
use neko_maid::NekoFocus;
use neko_maid::prelude::*;

use crate::document::{Editor, despawn_world};
use crate::schematic_doc::Layer;

#[derive(Default, Resource)]
pub(crate) struct LayerSlice {
    document: Option<Entity>,
    pub enabled: bool,
    pub height: i32,
    limits: Option<(i32, i32)>,
}

impl LayerSlice {
    pub(crate) fn max_y(&self) -> Option<i32> {
        self.enabled.then_some(self.height)
    }

    pub(crate) fn limits(&self) -> (i32, i32) {
        self.limits.unwrap_or((i32::MIN, i32::MAX))
    }
}

pub(crate) fn controls(
    editor: Res<Editor>,
    mut slice: ResMut<LayerSlice>,
    mut events: MessageReader<NekoEvent>,
    files: Query<&SqliteWorld>,
    keys: Res<ButtonInput<KeyCode>>,
    focus: Res<NekoFocus>,
) {
    if slice.document != editor.active_world {
        *slice = LayerSlice {
            document: editor.active_world,
            ..default()
        };
    }

    let Some(root) = editor.idle_world().filter(|_| !editor.is_busy()) else {
        events.clear();
        return;
    };
    let limits = if let Some(doc) = &editor.schematic {
        Some((doc.bounds.min().y, doc.bounds.max().y))
    } else {
        files
            .get(root)
            .ok()
            .and_then(SqliteWorld::bounds)
            .map(|bounds| {
                let min = bounds.min().y.saturating_mul(16);
                let max = i64::from(bounds.max().y) * 16 + 15;
                (
                    min,
                    max.clamp(i64::from(i32::MIN), i64::from(i32::MAX)) as i32,
                )
            })
    };
    if slice.limits != limits {
        slice.limits = limits;
    }

    let mut height = slice.height;
    for event in events.read() {
        if event.value.as_str() == Some("toggle-layer-slice") {
            slice.enabled = !slice.enabled;
        } else if slice.enabled
            && event.value.get("name").and_then(Value::as_str) == Some("slice-height")
            && let Some(value) = event
                .value
                .get("value")
                .and_then(Value::as_f64)
                .filter(|value| value.is_finite())
        {
            height = value.round() as i32;
        }
    }
    if slice.enabled && focus.entity.is_none() {
        let step = i32::from(keys.just_pressed(KeyCode::ArrowUp))
            - i32::from(keys.just_pressed(KeyCode::ArrowDown));
        height = height.saturating_add(step);
    }
    let (min, max) = slice.limits();
    let height = height.clamp(min, max);
    if slice.height != height {
        slice.height = height;
    }
}

#[derive(Component)]
pub(crate) struct SliceOf(Entity);

pub(crate) struct SliceWorld {
    source: Entity,
    overlay: Entity,
    height: i32,
    copies: HashMap<Entity, Entity>,
    hidden: HashMap<Entity, Visibility>,
    open_tops: HashSet<Entity>,
    actors: HashMap<Entity, Visibility>,
}

impl SliceWorld {
    fn new(world: &mut World, source: Entity, height: i32) -> Self {
        let transform = world.get::<Transform>(source).copied().unwrap_or_default();
        let overlay = world
            .spawn((
                BWorld::default(),
                transform,
                Visibility::Inherited,
                PickableWorld::default(),
                SliceOf(source),
            ))
            .id();
        Self {
            source,
            overlay,
            height,
            copies: HashMap::default(),
            hidden: HashMap::default(),
            open_tops: HashSet::default(),
            actors: HashMap::default(),
        }
    }

    fn clear(self, world: &mut World) {
        for (entity, visibility) in self.hidden.into_iter().chain(self.actors) {
            if let Ok(mut entity) = world.get_entity_mut(entity) {
                entity.insert(visibility);
            }
        }
        for top in self.open_tops {
            if let Ok(mut entity) = world.get_entity_mut(top) {
                entity.remove::<ChunkRenderNeighbour>();
                dirty_edge(world, top, BlockFace::Top);
            }
        }
        despawn_world(world, self.overlay);
    }

    fn lower_chunk(&self, world: &World, pos: ChunkPos) -> Option<Entity> {
        world.get::<BWorld>(self.source)?.get_chunk(ChunkPos::new(
            pos.x,
            pos.y.checked_sub(1)?,
            pos.z,
        ))
    }

    fn sync_chunk(&mut self, world: &mut World, source: Entity, air: &Handle<Block>) {
        let Some(chunk) = world.get::<BChunk>(source) else {
            return;
        };
        let y = i64::from(chunk.pos().y) * 16;
        let height = i64::from(self.height);
        if y + 15 < height {
            return;
        }
        if y + 15 == height {
            if self.open_tops.insert(source) {
                world.entity_mut(source).insert(ChunkRenderNeighbour {
                    face: BlockFace::Top,
                    chunk: None,
                });
                dirty_edge(world, source, BlockFace::Top);
            }
            return;
        }

        let Some(&visibility) = world.get::<Visibility>(source) else {
            return;
        };
        if let Entry::Vacant(entry) = self.hidden.entry(source) {
            entry.insert(visibility);
            world.entity_mut(source).insert(Visibility::Hidden);
        }

        if y > height || self.hidden[&source] == Visibility::Hidden {
            return;
        }

        let chunk = world.get::<BChunk>(source).unwrap();
        let pos = chunk.pos();
        let mut copy = BChunk::new(pos, air.clone());
        for (local, block, state) in chunk
            .blocks_with_states()
            .filter(|(local, _, _)| i64::from(local.y) + y <= height)
        {
            copy.set_block_with_state_unchecked(local, block, state);
        }
        // Composite cells point into the chunk's compositions.
        copy.set_compositions_unchecked(chunk.compositions().to_vec());
        // Replacing the copy also invalidates the edges of its sliced
        // neighbours.
        if let Some(old) = self.copies.remove(&source) {
            world.despawn(old);
        }
        let lower = self.lower_chunk(world, pos);
        let entity = world
            .spawn((
                ChildOf(self.overlay),
                copy,
                RenderOnlyChunk,
                RenderedChunk::default(),
                ChunkRenderNeighbour {
                    face: BlockFace::Bottom,
                    chunk: lower,
                },
            ))
            .id();
        self.copies.insert(source, entity);
    }

    fn prune_removed(&mut self, world: &mut World) {
        self.hidden
            .retain(|entity, _| world.get::<BChunk>(*entity).is_some());
        self.open_tops
            .retain(|entity| world.get::<BChunk>(*entity).is_some());
        for (_, copy) in self
            .copies
            .extract_if(|&source, _| world.get::<BChunk>(source).is_none())
            .collect::<Vec<_>>()
        {
            world.despawn(copy);
        }
    }

    fn sync_edges(&self, world: &mut World, changed: &HashSet<Entity>) {
        for &copy in self.copies.values() {
            let pos = world.get::<BChunk>(copy).unwrap().pos();
            let lower = self.lower_chunk(world, pos);
            let mut edge = world.get_mut::<ChunkRenderNeighbour>(copy).unwrap();
            if edge.chunk != lower || lower.is_some_and(|lower| changed.contains(&lower)) {
                edge.chunk = lower;
                dirty_edge(world, copy, BlockFace::Bottom);
            }
        }
    }

    fn sync_actors(
        &mut self,
        world: &mut World,
        actors: &mut QueryState<(Entity, &FixedActor, &ChildOf, &Visibility)>,
    ) {
        self.actors
            .retain(|entity, _| world.get::<FixedActor>(*entity).is_some());
        let updates: Vec<_> = actors
            .iter(world)
            .filter_map(|(entity, actor, parent, &visibility)| {
                let chunk = parent.parent();
                if world.get::<ChildOf>(chunk)?.parent() != self.source {
                    return None;
                }
                let original = self.actors.get(&entity).copied().unwrap_or(visibility);
                let hidden_by_slice = self
                    .hidden
                    .get(&chunk)
                    .is_some_and(|v| *v != Visibility::Hidden);
                let y =
                    i64::from(world.get::<BChunk>(chunk)?.pos().y) * 16 + i64::from(actor.pos().y);
                // The anchor is the lowest occupied layer. Keep the original
                // model visible while any part of its footprint is below the
                // cut.
                let target = if y > i64::from(self.height) {
                    Visibility::Hidden
                } else if hidden_by_slice && original == Visibility::Inherited {
                    Visibility::Visible
                } else {
                    original
                };
                (target != visibility).then_some((entity, original, target))
            })
            .collect();
        for (entity, original, target) in updates {
            self.actors.entry(entity).or_insert(original);
            world.entity_mut(entity).insert(target);
        }
    }
}

fn dirty_edge(world: &mut World, chunk: Entity, face: BlockFace) {
    if let Some(mut culling) = world.get_mut::<BChunkCulling>(chunk) {
        culling.invalidate_edge(face);
    }
    if let Some(mut rendered) = world.get_mut::<RenderedChunk>(chunk) {
        rendered.is_dirty = true;
    }
}

pub(crate) fn sync(
    world: &mut World,
    mut views: Local<Vec<SliceWorld>>,
    changed: &mut QueryState<(Entity, &ChildOf), (Changed<BChunk>, Without<RenderOnlyChunk>)>,
    actors: &mut QueryState<(Entity, &FixedActor, &ChildOf, &Visibility)>,
) {
    let slice = world.resource::<LayerSlice>();
    let editor = world.resource::<Editor>();
    let height = slice.height;
    let root = editor.idle_world().filter(|_| slice.enabled);
    let markers = editor
        .schematic
        .as_ref()
        .filter(|doc| root.is_some() && doc.layer == Layer::Markers)
        .map(|doc| doc.markers);
    let sources = [root, markers];
    let mut index = 0;
    while index < views.len() {
        if views[index].height == height && sources.contains(&Some(views[index].source)) {
            index += 1;
        } else {
            views.swap_remove(index).clear(world);
        }
    }
    if root.is_none() {
        return;
    }

    let air = world.resource::<BuiltinContent>().air().clone();
    let changes: Vec<_> = changed
        .iter(world)
        .map(|(entity, parent)| (entity, parent.parent()))
        .collect();
    let changed_entities: HashSet<_> = changes.iter().map(|&(entity, _)| entity).collect();
    for source in sources.into_iter().flatten() {
        let view = if let Some(index) = views.iter().position(|view| view.source == source) {
            let view = &mut views[index];
            view.prune_removed(world);
            for &(entity, parent) in &changes {
                if parent == source {
                    view.sync_chunk(world, entity, &air);
                }
            }
            view
        } else {
            let mut view = SliceWorld::new(world, source, height);
            if let Some(children) = world.get::<Children>(source) {
                let chunks: Vec<_> = children.iter().collect();
                for entity in chunks {
                    view.sync_chunk(world, entity, &air);
                }
            }
            views.push(view);
            views.last_mut().unwrap()
        };
        view.sync_edges(world, &changed_entities);
        view.sync_actors(world, actors);
    }
}

/// The picker finds the nearest visible mesh across both worlds. The editor's
/// tools and clipboard always read that hit and queue edits on the source.
pub(crate) fn forward_hover(
    overlays: Query<(&SliceOf, &PickableWorld)>,
    mut sources: Query<&mut PickableWorld, Without<SliceOf>>,
) {
    for (source, overlay) in &overlays {
        if let Some(hit) = overlay.hovered
            && let Ok(mut picking) = sources.get_mut(source.0)
        {
            picking.hovered = Some(hit);
        }
    }
}
