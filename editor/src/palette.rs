//! The palette: the blocks and fixed actors of the loaded packs.

use bevy::platform::collections::HashMap;
use bevy::prelude::*;
use bevy::ui::UiGlobalTransform;
use bevy::window::PrimaryWindow;
use bones_cubed::actor::asset::Actor;
use bones_cubed::block::asset::Block;
use bones_cubed::world::fixed_actor::FixedActorTypes;
use bones_cubed::world::pack::{Pack, PlacementEntry};
use neko_maid::prelude::*;

use crate::EditorAssets;

/// One block or fixed actor that tools can place.
#[derive(Debug, Clone)]
pub(crate) struct PaletteEntry {
    pub label: String,
    pub pack: String,
    /// The block, or the fixed actor's marker block.
    pub block: Handle<Block>,
    pub fixed: bool,
    /// A colored square shown before the label: one of the toolbar's
    /// `swatch-<name>` classes, such as a schematic marker's name.
    pub swatch: Option<&'static str>,
}

#[derive(Resource, Default)]
pub(crate) struct Palette {
    pub entries: Vec<PaletteEntry>,
    pub selected: Option<usize>,
    /// Only entries whose name or pack contains this are listed.
    pub search: String,
    /// Cached captures by backing block, including entries with no geometry.
    pub icons: HashMap<AssetId<Block>, Option<Handle<Image>>>,
    /// Every pack has loaded or failed, and the palette is complete.
    built: bool,
    /// The pack entries and their selection, while other entries are
    /// listed instead.
    stashed: Option<(Vec<PaletteEntry>, Option<usize>)>,
}

impl Palette {
    /// Lists `entries` instead of the packs' blocks, until [`Self::swap_out`].
    pub fn swap_in(&mut self, entries: Vec<PaletteEntry>) {
        let selected = (!entries.is_empty()).then_some(0);
        let old = std::mem::replace(&mut self.entries, entries);
        let old_selected = std::mem::replace(&mut self.selected, selected);
        self.stashed.get_or_insert((old, old_selected));
    }

    /// Lists the packs' blocks again.
    pub fn swap_out(&mut self) {
        if let Some((entries, selected)) = self.stashed.take() {
            self.entries = entries;
            self.selected = selected;
        }
    }

    /// Whether other entries are listed instead of the packs' blocks.
    pub fn is_swapped(&self) -> bool {
        self.stashed.is_some()
    }

    pub fn selected(&self) -> Option<&PaletteEntry> {
        self.entries.get(self.selected?)
    }

    pub fn select(&mut self, index: usize) {
        if index < self.entries.len() {
            self.selected = Some(index);
        }
    }

    /// Selects the entry for this block. Returns its label, if there is one.
    pub fn select_block(&mut self, block: &Handle<Block>) -> Option<&str> {
        let index = self
            .entries
            .iter()
            .position(|entry| entry.block.id() == block.id())?;
        self.selected = Some(index);
        Some(&self.entries[index].label)
    }

    /// The listed entries by pack, in pack order, for the UI:
    /// `[{ name, items: [{ index, label, fixed, icon, swatch }] }]`. `swatch`
    /// is `""` for entries without one.
    pub fn groups(&self) -> Value {
        let search = self.search.trim().to_lowercase();
        let mut groups: Vec<(&str, Vec<Value>)> = Vec::new();
        for (index, entry) in self.entries.iter().enumerate() {
            if !search.is_empty()
                && !entry.label.to_lowercase().contains(&search)
                && !entry.pack.to_lowercase().contains(&search)
            {
                continue;
            }
            let item = Value::dict([
                ("index", Value::from(index as f64)),
                ("label", Value::from(entry.label.as_str())),
                ("fixed", Value::from(entry.fixed)),
                (
                    "icon",
                    self.icons
                        .get(&entry.block.id())
                        .and_then(Option::as_ref)
                        .cloned()
                        .map_or(Value::Null, Value::from),
                ),
                ("swatch", Value::from(entry.swatch.unwrap_or_default())),
            ]);
            match groups.last_mut() {
                Some((pack, items)) if *pack == entry.pack => items.push(item),
                _ => groups.push((&entry.pack, vec![item])),
            }
        }
        Value::list(groups.into_iter().map(|(name, items)| {
            Value::dict([("name", Value::from(name)), ("items", Value::list(items))])
        }))
    }

    pub fn show(&self, tree: &mut NekoUITree) {
        tree.set_var("palette-groups", self.groups());
        tree.set_var(
            "palette-fixed",
            self.selected().is_some_and(|entry| entry.fixed),
        );
        tree.set_var(
            "palette-selected",
            self.selected
                .map_or(Value::Null, |index| Value::from(index as f64)),
        );
        tree.set_var(
            "palette-label",
            self.selected()
                .map_or("Nothing selected", |entry| entry.label.as_str()),
        );
    }
}

/// Builds the palette once every pack has loaded, or failed to.
pub(crate) fn build_palette(
    mut palette: ResMut<Palette>,
    editor_assets: Res<EditorAssets>,
    server: Res<AssetServer>,
    packs: Res<Assets<Pack>>,
    actors: Res<Assets<Actor>>,
    mut blocks: ResMut<Assets<Block>>,
    mut fixed_types: ResMut<FixedActorTypes>,
) {
    if palette.built || palette.is_swapped() {
        return;
    }
    let failed = |pack: &Handle<Pack>| {
        server.load_state(pack.id()).is_failed()
            || server
                .recursive_dependency_load_state(pack.id())
                .is_failed()
    };
    let mut ready = Vec::new();
    for handle in &editor_assets.packs {
        if failed(handle) {
            continue;
        }
        let Some(pack) = packs.get(handle) else {
            return;
        };
        if !server.is_loaded_with_dependencies(handle.id()) {
            return;
        }
        let Some(entries) = pack.resolve_placement(&actors, &mut blocks, &mut fixed_types) else {
            return;
        };
        ready.push((pack.name().to_owned(), entries));
    }

    let mut entries = Vec::new();
    for (pack, placements) in ready {
        for placement in placements {
            // The editor places blocks and fixed actors only.
            let PlacementEntry::Block(block) = placement else {
                continue;
            };
            let fixed = fixed_types.actor(&block).is_some();
            let Some(asset) = blocks.get(&block) else {
                continue;
            };
            // Air and other empty blocks are what the eraser leaves. The
            // composite block is made by the composite tool.
            if !fixed && (asset.model().is_empty() || asset.is_composite()) {
                continue;
            }
            entries.push(PaletteEntry {
                label: asset.name().to_owned(),
                pack: pack.clone(),
                block,
                fixed,
                swatch: None,
            });
        }
    }
    palette.selected = (!entries.is_empty()).then_some(0);
    palette.entries = entries;
    palette.built = true;
}

/// The tooltip lives outside the scroll pane so the pane cannot clip it.
pub(crate) fn show_tooltip(
    mut hover: Local<Option<(Entity, String)>>,
    mut events: MessageReader<NekoEvent>,
    nodes: Query<(&ComputedNode, &UiGlobalTransform)>,
    window: Single<&Window, With<PrimaryWindow>>,
    mut toolbar: Single<&mut NekoUITree>,
) {
    for event in events.read() {
        if event.value.get("name").and_then(Value::as_str) != Some("palette-hover") {
            continue;
        }
        let Some(entity) = event.element else {
            continue;
        };
        if let Some(name) = event.value.get("value").and_then(Value::as_str) {
            *hover = Some((entity, name.to_owned()));
        } else if hover
            .as_ref()
            .is_some_and(|(current, _)| *current == entity)
        {
            *hover = None;
        }
    }

    let tooltip = hover.as_ref().and_then(|(entity, name)| {
        let (node, position) = nodes.get(*entity).ok()?;
        let inverse_scale = node.inverse_scale_factor();
        let right = (window.physical_width() as f32 - position.translation.x - node.size().x / 2.0)
            * inverse_scale;
        let bottom = (window.physical_height() as f32 - position.translation.y
            + node.size().y / 2.0)
            * inverse_scale;
        Some(Value::dict([
            ("label", Value::from(name.as_str())),
            (
                "max-width",
                Value::from(Val::Px(
                    (window.physical_width() as f32 * inverse_scale).min(220.0),
                )),
            ),
            ("right", Value::from(Val::Px(right.max(8.0)))),
            ("bottom", Value::from(Val::Px(bottom + 6.0))),
        ]))
    });
    if tooltip.is_none() {
        *hover = None;
    }
    toolbar.set_var("palette-tooltip", tooltip.unwrap_or(Value::Null));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(label: &str, pack: &str) -> PaletteEntry {
        PaletteEntry {
            label: label.into(),
            pack: pack.into(),
            block: Handle::default(),
            fixed: false,
            swatch: None,
        }
    }

    fn names(groups: &Value) -> Vec<(String, Vec<String>)> {
        groups
            .as_list()
            .unwrap()
            .iter()
            .map(|group| {
                let items = group.get("items").unwrap().as_list().unwrap();
                (
                    group.get("name").unwrap().as_str().unwrap().to_owned(),
                    items
                        .iter()
                        .map(|item| item.get("label").unwrap().as_str().unwrap().to_owned())
                        .collect(),
                )
            })
            .collect()
    }

    #[test]
    fn entries_are_grouped_by_pack_and_searched() {
        let mut palette = Palette {
            entries: vec![
                entry("Grass", "terrain"),
                entry("Dirt", "terrain"),
                entry("Door", "placement"),
            ],
            ..default()
        };
        assert_eq!(
            names(&palette.groups()),
            [
                ("terrain".into(), vec!["Grass".into(), "Dirt".into()]),
                ("placement".into(), vec!["Door".into()]),
            ]
        );
        palette.search = " gra ".into();
        assert_eq!(
            names(&palette.groups()),
            [("terrain".into(), vec!["Grass".into()])]
        );
        palette.search = "PLACE".into();
        assert_eq!(
            names(&palette.groups()),
            [("placement".into(), vec!["Door".into()])]
        );
    }

    #[test]
    fn icons_follow_blocks_when_the_palette_switches_layers() {
        let blocks = Assets::<Block>::default();
        let images = Assets::<Image>::default();
        let mut block = entry("Grass", "terrain");
        block.block = blocks.reserve_handle();
        let mut marker = entry("Any", "markers");
        marker.block = blocks.reserve_handle();
        let icon = images.reserve_handle();
        let mut palette = Palette {
            entries: vec![block.clone()],
            ..default()
        };

        // A pack block's capture can finish while the markers are visible.
        palette.swap_in(vec![marker]);
        palette.icons.insert(block.block.id(), Some(icon.clone()));
        let first_icon = |palette: &Palette| {
            palette.groups().as_list().unwrap()[0]
                .get("items")
                .unwrap()
                .as_list()
                .unwrap()[0]
                .get("icon")
                .unwrap()
                .clone()
        };
        assert_eq!(first_icon(&palette), Value::Null);
        palette.swap_out();
        assert_eq!(first_icon(&palette), Value::from(icon));
    }
}
