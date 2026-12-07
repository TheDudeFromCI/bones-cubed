//! The world settings panel, for `bones3.lock-chunks` and
//! `bones3.max-world-size`, and the stats panel, with counts of the open
//! document's chunks and blocks and the world's content manifest.

use std::collections::HashMap;

use bevy::prelude::*;
use bones_cubed::block::asset::Block;
use bones_cubed::sqlite::{SqliteWorld, keys};
use bones_cubed::world::builtin::BuiltinContent;
use bones_cubed::world::chunk::BChunk;
use neko_maid::prelude::*;

use crate::document::{Dialog, Editor};

/// Block types the stats panel lists. The rest are summed up.
const MAX_LISTED_BLOCKS: usize = 12;

/// What the settings and stats panels show.
#[derive(Resource, Debug, Default)]
pub(crate) struct WorldPanels {
    /// The settings panel's `bones3.lock-chunks`.
    pub lock_chunks: bool,
    /// The settings panel's `bones3.max-world-size`, as typed.
    pub max_size: String,
    /// The stats of the open document when the stats panel opened.
    pub stats: Option<WorldStats>,
}

/// Counts of a world's chunks and blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct WorldStats {
    /// Chunks in the editor.
    pub loaded_chunks: usize,
    /// Chunks in the world file, for a world.
    pub saved_chunks: Option<usize>,
    /// Each block type's name and number of cells, most first. Air is not
    /// counted.
    pub blocks: Vec<(String, usize)>,
    /// The packs in the world file's manifest, for a world.
    pub packs: Option<Vec<String>>,
}

impl WorldStats {
    /// The stats of the world `root`.
    fn of(
        root: Entity,
        file: Option<&SqliteWorld>,
        chunks: &Query<(&BChunk, &ChildOf)>,
        blocks: &Assets<Block>,
        air: &Handle<Block>,
    ) -> Self {
        let mut loaded_chunks = 0;
        let mut counts: HashMap<AssetId<Block>, usize> = HashMap::new();
        for (chunk, parent) in chunks {
            if parent.parent() != root {
                continue;
            }
            loaded_chunks += 1;
            for (block, count) in chunk.block_counts() {
                if block != air {
                    *counts.entry(block.id()).or_default() += count;
                }
            }
        }
        let mut named: HashMap<String, usize> = HashMap::new();
        for (id, count) in counts {
            let name = blocks.get(id).map_or_else(
                || "Unknown block".to_owned(),
                |block| block.name().to_owned(),
            );
            *named.entry(name).or_default() += count;
        }
        let mut blocks: Vec<(String, usize)> = named.into_iter().collect();
        blocks.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        Self {
            loaded_chunks,
            saved_chunks: file.map(|file| file.chunk_positions().len()),
            blocks,
            packs: file.map(|file| file.manifest_packs().map(str::to_owned).collect()),
        }
    }

    /// The panel's rows, as `{ label, value }`.
    fn rows(&self) -> Value {
        let total: usize = self.blocks.iter().map(|(_, count)| count).sum();
        let mut rows = vec![("Loaded chunks", self.loaded_chunks.to_string())];
        if let Some(saved) = self.saved_chunks {
            rows.push(("Chunks in the file", saved.to_string()));
        }
        rows.push(("Blocks (not air)", total.to_string()));
        rows.push(("Block types", self.blocks.len().to_string()));
        if let Some(packs) = &self.packs {
            let packs = if packs.is_empty() {
                "None yet".to_owned()
            } else {
                packs.join(", ")
            };
            rows.push(("Manifest packs", packs));
        }
        Value::list(rows.into_iter().map(|(label, value)| {
            Value::dict([("label", Value::from(label)), ("value", Value::from(value))])
        }))
    }

    /// The most common block types, as `{ label, value }`, with the rest
    /// summed up in a last row.
    fn block_rows(&self) -> Value {
        let mut rows: Vec<(String, String)> = self
            .blocks
            .iter()
            .take(MAX_LISTED_BLOCKS)
            .map(|(name, count)| (name.clone(), count.to_string()))
            .collect();
        let rest = &self.blocks[self.blocks.len().min(MAX_LISTED_BLOCKS) ..];
        if !rest.is_empty() {
            let count: usize = rest.iter().map(|(_, count)| count).sum();
            rows.push((format!("{} other types", rest.len()), count.to_string()));
        }
        Value::list(rows.into_iter().map(|(label, value)| {
            Value::dict([("label", Value::from(label)), ("value", Value::from(value))])
        }))
    }
}

/// Opens, fills and applies the settings and stats panels.
#[allow(clippy::too_many_arguments)]
pub(crate) fn panel_events(
    mut events: MessageReader<NekoEvent>,
    mut editor: ResMut<Editor>,
    mut panels: ResMut<WorldPanels>,
    mut trees: Query<&mut NekoUITree>,
    mut files: Query<&mut SqliteWorld>,
    chunks: Query<(&BChunk, &ChildOf)>,
    blocks: Res<Assets<Block>>,
    builtin: Res<BuiltinContent>,
) {
    for event in events.read() {
        let mut tree = trees.get_mut(event.tree).ok();
        if let (Some(name), Some(value)) = (event.value.get("name"), event.value.get("value")) {
            if editor.dialog == Dialog::Settings {
                match (name.as_str(), value) {
                    (Some("settings-lock"), Value::Bool(lock)) => panels.lock_chunks = *lock,
                    (Some("settings-size"), Value::String(size)) => {
                        panels.max_size = size.to_string();
                    }
                    _ => {}
                }
            }
            continue;
        }
        let Value::String(action) = &event.value else {
            continue;
        };
        let world = editor.idle_world();
        match (action.as_ref(), &editor.dialog) {
            ("settings", Dialog::None) if !editor.is_busy() => {
                let Some(file) = world.and_then(|root| files.get(root).ok()) else {
                    continue;
                };
                panels.lock_chunks = file.chunks_locked();
                panels.max_size = file
                    .setting(keys::MAX_WORLD_SIZE)
                    .unwrap_or("null")
                    .to_owned();
                if let Some(tree) = &mut tree {
                    tree.set_var("settings-lock", panels.lock_chunks);
                    tree.set_var("settings-size", panels.max_size.as_str());
                    tree.set_var("settings-error", "");
                }
                editor.dialog = Dialog::Settings;
            }
            ("apply-settings", Dialog::Settings) => {
                let Some(mut file) = world.and_then(|root| files.get_mut(root).ok()) else {
                    editor.dialog = Dialog::None;
                    continue;
                };
                match apply_settings(&mut file, panels.lock_chunks, &panels.max_size) {
                    Ok(changed) => {
                        editor.dialog = Dialog::None;
                        editor.status = if changed {
                            "Changed the world settings."
                        } else {
                            "The world settings are unchanged."
                        }
                        .into();
                    }
                    Err(error) => {
                        if let Some(tree) = &mut tree {
                            tree.set_var("settings-error", error);
                        }
                    }
                }
            }
            ("stats", Dialog::None) if !editor.is_busy() => {
                let Some(root) = world else { continue };
                let file = files.get(root).ok();
                let stats = WorldStats::of(root, file, &chunks, &blocks, builtin.air());
                if let Some(tree) = &mut tree {
                    tree.set_var("stats-rows", stats.rows());
                    tree.set_var("stats-blocks", stats.block_rows());
                }
                panels.stats = Some(stats);
                editor.dialog = Dialog::Stats;
            }
            ("close-panel", Dialog::Settings | Dialog::Stats) => editor.dialog = Dialog::None,
            _ => {}
        }
    }
}

/// Sets the world's chunk lock and size limit. Returns whether either
/// changed. A size that does not parse changes nothing.
fn apply_settings(file: &mut SqliteWorld, lock: bool, max_size: &str) -> Result<bool, String> {
    let max_size = max_size.trim();
    let max_size = if max_size.is_empty() {
        "null"
    } else {
        max_size
    };
    let mut changed = false;
    if file.setting(keys::MAX_WORLD_SIZE).unwrap_or("null") != max_size {
        file.set_setting(keys::MAX_WORLD_SIZE, max_size)
            .map_err(|error| error.to_string())?;
        changed = true;
    }
    if file.chunks_locked() != lock {
        file.set_chunks_locked(lock)
            .map_err(|error| error.to_string())?;
        changed = true;
    }
    Ok(changed)
}
