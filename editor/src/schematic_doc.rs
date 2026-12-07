//! Schematic documents: a `.b3schem` file opened for editing.
//!
//! A schematic opens as two worlds over the same box: one with its blocks,
//! and one with a marker block in every cell that has a schematic marker.
//! The markers layer shows the second world, and the tools edit it. Both
//! queues are limited to the box. `Ctrl+S` writes both back to the file.
//! The document is modified while either queue's history differs from what
//! was saved.

use std::path::PathBuf;
use std::sync::Arc;

use bevy::prelude::*;
use bones_cubed::actor::asset::Actor;
use bones_cubed::block::asset::Block;
use bones_cubed::edit::gizmos::ShapePreview;
use bones_cubed::edit::queue::{EditQueue, HistoryState};
use bones_cubed::edit::shape::{BlockBox, Cuboid};
use bones_cubed::schematic::capture::SchematicCapture;
use bones_cubed::schematic::marker::SchematicMarker;
use bones_cubed::schematic::paste::PasteSchematic;
use bones_cubed::schematic::schematic::Schematic;
use bones_cubed::world::builtin::BuiltinContent;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::fixed_actor::FixedActorTypes;
use bones_cubed::world::pack::ContentRegistry;
use bones_cubed::world::picking::PickableWorld;
use bones_cubed::world::pos::BlockPos;
use bones_cubed::world::remesh::RenderedChunk;
use bones_cubed::world::world::BWorld;
use neko_maid::NekoFocus;
use neko_maid::prelude::*;

use crate::clipboard::read_schematic;
use crate::document::{Editor, file_name, frame_camera};
use crate::options::Options;
use crate::palette::{Palette, PaletteEntry};

const BOX_COLOR: Color = Color::srgb(0.55, 0.62, 0.72);

/// Which world of a schematic the tools edit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Layer {
    #[default]
    Blocks,
    Markers,
}

impl Layer {
    pub(crate) fn name(self) -> &'static str {
        match self {
            Self::Blocks => "blocks",
            Self::Markers => "markers",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        [Self::Blocks, Self::Markers]
            .into_iter()
            .find(|layer| layer.name() == name)
    }
}

/// An open schematic file. Its block world is the editor's active world.
pub(crate) struct SchematicDocument {
    pub path: PathBuf,
    /// The schematic's cells, from the world origin.
    pub bounds: BlockBox,
    /// The world of marker blocks.
    pub markers: Entity,
    pub layer: Layer,
    /// The worlds are still being filled. Their history is cleared once
    /// they are, and the tools wait meanwhile.
    pub filling: bool,
    /// The history states of the block and marker worlds when the file was
    /// last read or written.
    pub saved: [HistoryState; 2],
}

impl SchematicDocument {
    /// The history states of the block world (`root`) and marker world.
    pub(crate) fn history(
        &self,
        root: Entity,
        state: impl Fn(Entity) -> Option<HistoryState>,
    ) -> [HistoryState; 2] {
        [root, self.markers].map(|world| state(world).unwrap_or_default())
    }
}

/// The editor's block for each schematic marker. They come from the
/// editor's own assets, not from a pack, and are never saved in a world.
#[derive(Resource)]
pub(crate) struct MarkerBlocks {
    blocks: [Handle<Block>; 4],
}

impl MarkerBlocks {
    pub(crate) fn load(server: &AssetServer) -> Self {
        Self {
            blocks: SchematicMarker::ALL.map(|marker| {
                server.load(format!(
                    "editor://markers/blocks/marker/{}.block",
                    marker.name()
                ))
            }),
        }
    }

    pub(crate) fn block(&self, marker: SchematicMarker) -> &Handle<Block> {
        let index = SchematicMarker::ALL
            .iter()
            .position(|other| *other == marker)
            .unwrap();
        &self.blocks[index]
    }

    pub(crate) fn marker(&self, block: &Handle<Block>) -> Option<SchematicMarker> {
        let index = self
            .blocks
            .iter()
            .position(|other| other.id() == block.id())?;
        Some(SchematicMarker::ALL[index])
    }

    fn palette(&self) -> Vec<PaletteEntry> {
        SchematicMarker::ALL
            .into_iter()
            .map(|marker| PaletteEntry {
                label: marker_label(marker).into(),
                pack: "markers".into(),
                block: self.block(marker).clone(),
                fixed: false,
                swatch: Some(marker.name()),
            })
            .collect()
    }
}

fn marker_label(marker: SchematicMarker) -> &'static str {
    match marker {
        SchematicMarker::Any => "Any",
        SchematicMarker::AnySolid => "Any solid",
        SchematicMarker::AnyNonSolid => "Any non-solid",
        SchematicMarker::AnyNonAir => "Any non-air",
    }
}

/// Opens a schematic file as the editor's document. The open document is
/// already closed.
pub(crate) fn open_schematic(
    world: &mut World,
    editor: &mut Editor,
    path: PathBuf,
) -> Result<(), String> {
    let schematic = read_schematic(&path, world.resource::<ContentRegistry>())
        .map_err(|error| format!("Could not open {}: {error}", path.display()))?;
    // Actors of loaded packs are registered already. This catches the rest.
    world.resource_scope(|world, mut fixed_types: Mut<FixedActorTypes>| {
        world.resource_scope(|world, mut blocks: Mut<Assets<Block>>| {
            schematic.register_fixed_actors(
                world.resource::<Assets<Actor>>(),
                &mut blocks,
                &mut fixed_types,
            );
        });
    });

    let size = schematic.size();
    let bounds = BlockBox::from_corners(
        BlockPos::new(0, 0, 0),
        BlockPos((size - UVec3::ONE).as_ivec3()),
    );
    let air = world.resource::<BuiltinContent>().air().clone();
    let markers = world.resource::<MarkerBlocks>();
    let mut marker_cells = Schematic::new(size, air.clone());
    let mut blocks = schematic;
    let marked: Vec<(UVec3, SchematicMarker)> = blocks
        .cells()
        .filter_map(|(pos, _, marker)| Some((pos, marker?)))
        .collect();
    for (pos, marker) in marked {
        marker_cells.set_block(pos, markers.block(marker));
        blocks.set_marker(pos, None);
    }

    let history = world.resource::<Options>().history;
    let root = spawn_box_world(world, bounds, &air, history, Visibility::Visible, blocks);
    let markers = spawn_box_world(
        world,
        bounds,
        &air,
        history,
        Visibility::Hidden,
        marker_cells,
    );
    world.spawn((
        ChildOf(root),
        ShapePreview {
            world: root,
            shape: Arc::new(Cuboid(bounds)),
            color: BOX_COLOR,
        },
    ));

    let half = size.as_vec3() * 0.5;
    frame_camera(
        world,
        editor.camera(),
        (half, (half.length() * 3.5).max(24.0)),
    );
    editor.active_world = Some(root);
    editor.world_name = file_name(&path);
    editor.status = format!("Opened {}", path.display());
    editor.recent.add(&path);
    editor.schematic = Some(SchematicDocument {
        path,
        bounds,
        markers,
        layer: Layer::Blocks,
        filling: true,
        saved: default(),
    });
    Ok(())
}

/// A world with chunks over `bounds`, filled with `cells` from the origin.
fn spawn_box_world(
    world: &mut World,
    bounds: BlockBox,
    air: &Handle<Block>,
    history: usize,
    visibility: Visibility,
    cells: Schematic,
) -> Entity {
    let mut queue = EditQueue::default().with_limit(bounds);
    queue.set_history_limit(history);
    queue.push(PasteSchematic {
        schematic: Arc::new(cells),
        origin: BlockPos::default(),
    });
    let root = world
        .spawn((BWorld::default(), visibility, PickableWorld::default()))
        .id();
    for chunk in bounds.chunks() {
        world.spawn((
            ChildOf(root),
            BChunk::new(chunk, air.clone()),
            RenderedChunk::default(),
        ));
    }
    world.entity_mut(root).insert(queue);
    root
}

/// Finishes filling an opened schematic, switches layers, and saves it on
/// `Ctrl+S`, the save button, or when the unsaved changes dialog asks to.
#[allow(clippy::too_many_arguments, reason = "Bevy system parameters")]
pub(crate) fn update_schematic(
    mut editor: ResMut<Editor>,
    mut events: MessageReader<NekoEvent>,
    (keys, focus): (Res<ButtonInput<KeyCode>>, Res<NekoFocus>),
    mut queues: Query<&mut EditQueue>,
    mut visibility: Query<&mut Visibility>,
    marker_blocks: Res<MarkerBlocks>,
    (capture, worlds, chunks): (SchematicCapture, Query<&BWorld>, Query<&BChunk>),
    registry: Res<ContentRegistry>,
) {
    let root = editor.active_world;
    let mut layers = Vec::new();
    let mut save_button = false;
    for event in events.read() {
        if event.value.as_str() == Some("save") {
            save_button = true;
        } else if event.value.get("name").and_then(Value::as_str) == Some("layer")
            && let Some(layer) = event
                .value
                .get("value")
                .and_then(Value::as_str)
                .and_then(Layer::parse)
        {
            layers.push(layer);
        }
    }

    let Some(doc) = &mut editor.bypass_change_detection().schematic else {
        return;
    };
    let Some(root) = root else {
        return;
    };
    if doc.filling {
        let idle = [root, doc.markers]
            .iter()
            .all(|world| queues.get(*world).is_ok_and(|queue| queue.is_idle()));
        if idle {
            for world in [root, doc.markers] {
                if let Ok(mut queue) = queues.get_mut(world) {
                    queue.clear_history();
                    // Report nothing of the fill.
                    while queue.poll().is_some() {}
                }
            }
            doc.saved = doc.history(root, |world| {
                queues.get(world).ok().map(|queue| queue.history_state())
            });
            doc.filling = false;
            editor.set_changed();
        }
        return;
    }

    if let Some(&layer) = layers.last()
        && layer != doc.layer
    {
        doc.layer = layer;
        if let Ok(mut shown) = visibility.get_mut(doc.markers) {
            *shown = match layer {
                Layer::Blocks => Visibility::Hidden,
                Layer::Markers => Visibility::Inherited,
            };
        }
        editor.set_changed();
    }

    let ctrl = keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight]);
    let asked = std::mem::take(&mut editor.save_schematic);
    if asked || save_button || (focus.entity.is_none() && ctrl && keys.just_pressed(KeyCode::KeyS))
    {
        let doc = editor.schematic.as_ref().unwrap();
        let history = doc.history(root, |world| {
            queues.get(world).ok().map(|queue| queue.history_state())
        });
        let result =
            save(doc, root, &capture, &worlds, &chunks, &marker_blocks).and_then(|schematic| {
                let bytes = schematic
                    .to_file(&registry)
                    .and_then(|file| file.encode())
                    .map_err(|error| error.to_string())?;
                std::fs::write(&doc.path, bytes).map_err(|error| error.to_string())
            });
        let saved = result.is_ok();
        let message = match result {
            Ok(()) => format!("Saved {}", doc.path.display()),
            Err(error) => format!("Could not save {}: {error}", doc.path.display()),
        };
        editor.status = message;
        if saved {
            editor.schematic.as_mut().unwrap().saved = history;
        } else {
            // Whatever waited for the save does not happen.
            editor.after_save = None;
        }
    }
}

/// Lists the markers in the palette while their layer is shown.
pub(crate) fn show_layer_palette(
    editor: Res<Editor>,
    mut palette: ResMut<Palette>,
    marker_blocks: Res<MarkerBlocks>,
) {
    let showing_markers = editor
        .schematic
        .as_ref()
        .is_some_and(|doc| doc.layer == Layer::Markers);
    if showing_markers != palette.is_swapped() {
        if showing_markers {
            palette.swap_in(marker_blocks.palette());
        } else {
            palette.swap_out();
        }
    }
}

/// The schematic the document's worlds hold.
fn save(
    doc: &SchematicDocument,
    root: Entity,
    capture: &SchematicCapture,
    worlds: &Query<&BWorld>,
    chunks: &Query<&BChunk>,
    marker_blocks: &MarkerBlocks,
) -> Result<Schematic, String> {
    let mut schematic = capture
        .capture(root, doc.bounds)
        .ok_or("the schematic's world is gone")?;
    let markers = worlds
        .get(doc.markers)
        .map_err(|_| "the marker world is gone")?;
    for pos in doc.bounds.blocks() {
        let Some(chunk) = markers
            .get_chunk(pos.chunk_pos())
            .and_then(|chunk| chunks.get(chunk).ok())
        else {
            continue;
        };
        if let Some(marker) = marker_blocks.marker(chunk.get_block(pos.local_pos())) {
            let cell = (*pos - *doc.bounds.min()).as_uvec3();
            schematic.set_marker(cell, Some(marker));
        }
    }
    Ok(schematic)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn layers_parse_their_names() {
        for layer in [Layer::Blocks, Layer::Markers] {
            assert_eq!(Layer::parse(layer.name()), Some(layer));
        }
        assert_eq!(Layer::parse("actors"), None);
    }
}
