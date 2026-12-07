//! The world settings panel, for `bones3.lock-chunks` and
//! `bones3.max-world-size`, and the stats panel, with counts of the open
//! document's chunks and blocks and the world's content manifest.

use std::collections::HashMap;

use bevy::prelude::*;
use bones_cubed::block::asset::Block;
use bones_cubed::sqlite::{SqliteWorld, keys};
use bones_cubed::world::bounds::WorldBounds;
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
    /// The settings panel's `bones3.max-world-size`.
    pub size: SizeForm,
    /// The stats of the open document when the stats panel opened.
    pub stats: Option<WorldStats>,
}

/// The forms of `bones3.max-world-size` the settings panel offers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum SizeMode {
    /// `null`: no limit.
    #[default]
    None,
    /// The same half-extent on every axis.
    Radius,
    /// Half-extents around the origin chunk.
    Cuboid,
    /// Two corners.
    Region,
}

impl SizeMode {
    const ALL: [Self; 4] = [Self::None, Self::Radius, Self::Cuboid, Self::Region];

    fn name(self) -> &'static str {
        match self {
            Self::None => "none",
            Self::Radius => "radius",
            Self::Cuboid => "cuboid",
            Self::Region => "region",
        }
    }

    fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.name() == name)
    }
}

/// The settings panel's `bones3.max-world-size` fields. Each form keeps its
/// own fields, so switching between them loses nothing.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct SizeForm {
    pub mode: SizeMode,
    pub radius: u32,
    pub half_extents: UVec3,
    /// The region's corners, as typed.
    pub from: [String; 3],
    pub to: [String; 3],
}

impl Default for SizeForm {
    fn default() -> Self {
        Self::with_bounds(SizeMode::None, IVec3::new(-2, 0, -2), IVec3::new(2, 1, 2))
    }
}

impl SizeForm {
    /// Every form's fields filled from the bounds `min..=max`.
    fn with_bounds(mode: SizeMode, min: IVec3, max: IVec3) -> Self {
        let half_extents = (-min).max(max).max(IVec3::ZERO).as_uvec3();
        let text = |v: IVec3| [v.x, v.y, v.z].map(|n| n.to_string());
        Self {
            mode,
            radius: half_extents.max_element(),
            half_extents,
            from: text(min),
            to: text(max),
        }
    }

    /// The fields for a `bones3.max-world-size` value, in the form it is
    /// written in. An invalid value gives no limit.
    pub(crate) fn from_setting(value: &str) -> Self {
        let Ok(Some(bounds)) = WorldBounds::parse_setting(value) else {
            return Self::default();
        };
        let mode = match value.split(',').count() {
            1 => SizeMode::Radius,
            3 => SizeMode::Cuboid,
            _ => SizeMode::Region,
        };
        Self::with_bounds(mode, *bounds.min(), *bounds.max())
    }

    /// The `bones3.max-world-size` value of the chosen form.
    pub(crate) fn setting(&self) -> Result<String, String> {
        let h = self.half_extents;
        Ok(match self.mode {
            SizeMode::None => "null".to_owned(),
            SizeMode::Radius => self.radius.to_string(),
            SizeMode::Cuboid => format!("({},{},{})", h.x, h.y, h.z),
            SizeMode::Region => {
                let mut corners = Vec::with_capacity(6);
                for field in self.from.iter().chain(&self.to) {
                    let n: i32 = field.trim().parse().map_err(|_| {
                        format!("\"{}\" is not a whole number. The region's corners are chunk positions.", field.trim())
                    })?;
                    corners.push(n.to_string());
                }
                format!("({})", corners.join(","))
            }
        })
    }

    /// Applies a field's event. Returns whether `name` is one of the
    /// fields.
    fn apply(&mut self, name: &str, value: &Value) -> bool {
        let count = || value.as_f64().map(|n| n.max(0.0).round() as u32);
        let text = || value.as_str().map(str::to_owned);
        let axis = |name: &str| match name.chars().last() {
            Some('x') => 0,
            Some('y') => 1,
            _ => 2,
        };
        match name {
            "size-mode" => {
                if let Some(mode) = value.as_str().and_then(SizeMode::parse) {
                    self.mode = mode;
                }
            }
            "size-radius" => self.radius = count().unwrap_or(self.radius),
            "size-x" | "size-y" | "size-z" => {
                let i = axis(name);
                self.half_extents[i] = count().unwrap_or(self.half_extents[i]);
            }
            "size-from-x" | "size-from-y" | "size-from-z" => {
                let i = axis(name);
                self.from[i] = text().unwrap_or_else(|| self.from[i].clone());
            }
            "size-to-x" | "size-to-y" | "size-to-z" => {
                let i = axis(name);
                self.to[i] = text().unwrap_or_else(|| self.to[i].clone());
            }
            _ => return false,
        }
        true
    }

    /// Sets the panel's variables to these fields.
    fn show(&self, tree: &mut NekoUITree) {
        tree.set_var("size-mode", self.mode.name());
        tree.set_var("size-radius", self.radius);
        for (i, axis) in ["x", "y", "z"].into_iter().enumerate() {
            tree.set_var(&format!("size-{axis}"), self.half_extents[i]);
            tree.set_var(&format!("size-from-{axis}"), self.from[i].as_str());
            tree.set_var(&format!("size-to-{axis}"), self.to[i].as_str());
        }
    }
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
                    (Some(name), value) => {
                        let mode = panels.size.mode;
                        if panels.size.apply(name, value)
                            && panels.size.mode != mode
                            && let Some(tree) = &mut tree
                        {
                            tree.set_var("size-mode", panels.size.mode.name());
                        }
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
                panels.size =
                    SizeForm::from_setting(file.setting(keys::MAX_WORLD_SIZE).unwrap_or("null"));
                if let Some(tree) = &mut tree {
                    tree.set_var("settings-lock", panels.lock_chunks);
                    panels.size.show(tree);
                    tree.set_var("settings-error", "");
                }
                editor.dialog = Dialog::Settings;
            }
            ("apply-settings", Dialog::Settings) => {
                let Some(mut file) = world.and_then(|root| files.get_mut(root).ok()) else {
                    editor.dialog = Dialog::None;
                    continue;
                };
                let applied = panels
                    .size
                    .setting()
                    .and_then(|size| apply_settings(&mut file, panels.lock_chunks, &size));
                match applied {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn size_forms_keep_the_setting_form_they_were_written_in() {
        for (value, mode) in [
            ("null", SizeMode::None),
            ("3", SizeMode::Radius),
            ("(1,2,1)", SizeMode::Cuboid),
            ("(-4,0,-4,3,2,5)", SizeMode::Region),
        ] {
            let form = SizeForm::from_setting(value);
            assert_eq!(form.mode, mode, "{value}");
            assert_eq!(form.setting().unwrap(), value);
        }

        // Every form is filled from the bounds, to switch to.
        let mut form = SizeForm::from_setting("(-4,0,-4,3,2,5)");
        assert_eq!(form.half_extents, UVec3::new(4, 2, 5));
        assert_eq!(form.radius, 5);
        form.apply("size-mode", &Value::from("cuboid"));
        form.apply("size-y", &Value::from(-3.0));
        assert_eq!(form.setting().unwrap(), "(4,0,5)");

        form.apply("size-mode", &Value::from("region"));
        form.apply("size-from-x", &Value::from(" -12 "));
        assert_eq!(form.setting().unwrap(), "(-12,0,-4,3,2,5)");
        form.apply("size-to-z", &Value::from("five"));
        assert!(form.setting().is_err());
    }
}
