//! Bookmarked blocks and states, listed first in the palette.
//!
//! Bookmarks are kept in `bookmarks.txt` beside the recent files list, one
//! per line, by content ID:
//!
//! ```text
//! block <block:terrain:grass> - -
//! block <block:house:brick_slab> 1234 -
//! block <block:house:brick_slab> - 5
//! actor <block:placement:door> 1
//! composite <block:house:glass_pane> 3 <block:house:frame> 0
//! ```
//!
//! A `block` line has the picked state, then the state that holds the shape
//! tools' settings, each `-` if there is none. An `actor` line has the
//! actor's quarter turns. Lines whose packs are not loaded are kept as they
//! are.

use std::path::{Path, PathBuf};

use bevy::prelude::*;
use bones_cubed::block::asset::Block;
use bones_cubed::block::shape::ShapeProperties;
use bones_cubed::common::ContentId;
use bones_cubed::world::chunk::Composition;
use bones_cubed::world::fixed_actor::FixedActorRotation;
use bones_cubed::world::pack::ContentRegistry;
use neko_maid::NekoFocus;
use neko_maid::prelude::*;

use crate::document::Editor;
use crate::palette::Palette;
use crate::tools::Tools;

/// A palette entry with the exact state the tools place it with.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Bookmark {
    /// A block. `state` is a picked state, placed as it is. Without one,
    /// the block is placed as the palette places it. `shape` is only read
    /// from files saved while the editor had shape tools: their settings,
    /// restored as a picked state.
    Block {
        block: Handle<Block>,
        state: Option<u16>,
        shape: Option<ShapeProperties>,
    },
    /// A fixed actor, turned.
    Actor {
        block: Handle<Block>,
        rotation: FixedActorRotation,
    },
    /// A picked composite block.
    Composite(Composition),
}

impl Bookmark {
    /// The palette entry's block, for a block or fixed actor.
    pub(crate) fn block(&self) -> Option<&Handle<Block>> {
        match self {
            Self::Block { block, .. } | Self::Actor { block, .. } => Some(block),
            Self::Composite(_) => None,
        }
    }

    /// The block states its icon shows, when they differ from the palette
    /// entry's icon.
    pub(crate) fn icon_parts(&self) -> Option<Composition> {
        match self {
            Self::Block {
                block,
                state: Some(state),
                ..
            } => Some(vec![(block.clone(), *state)]),
            Self::Block {
                block,
                state: None,
                shape: Some(shape),
            } => Some(vec![(block.clone(), shape.apply(0))]),
            Self::Composite(parts) => Some(parts.clone()),
            _ => None,
        }
    }

    /// The bookmark's label: the block's name, or its parts' names.
    fn label(&self, blocks: &Assets<Block>) -> String {
        let name = |block: &Handle<Block>| blocks.get(block).map_or("Block", Block::name);
        match self {
            Self::Block { block, .. } | Self::Actor { block, .. } => name(block).to_owned(),
            Self::Composite(parts) => parts
                .iter()
                .map(|(block, _)| name(block))
                .collect::<Vec<_>>()
                .join(" + "),
        }
    }

    /// The bookmark as a line of the bookmarks file.
    fn to_line(&self, registry: &ContentRegistry) -> Option<String> {
        let id = |block: &Handle<Block>| registry.id(block).map(ToString::to_string);
        let state = |state: Option<u16>| state.map_or("-".to_owned(), |state| state.to_string());
        Some(match self {
            Self::Block {
                block,
                state: picked,
                shape,
            } => format!(
                "block {} {} {}",
                id(block)?,
                state(*picked),
                state(shape.map(|shape| shape.apply(0)))
            ),
            Self::Actor { block, rotation } => {
                format!("actor {} {}", id(block)?, rotation.turns())
            }
            Self::Composite(parts) => {
                let mut line = "composite".to_owned();
                for (block, state) in parts {
                    line.push_str(&format!(" {} {state}", id(block)?));
                }
                line
            }
        })
    }

    /// Reads a line of the bookmarks file. `None` if it is malformed or
    /// names a block that is not loaded.
    fn from_line(line: &str, registry: &ContentRegistry, blocks: &Assets<Block>) -> Option<Self> {
        let block = |id: &str| -> Option<Handle<Block>> {
            let id: ContentId = id.parse().ok()?;
            registry.handle(&id)?.clone().try_typed::<Block>().ok()
        };
        let state = |text: &str| -> Option<Option<u16>> {
            match text {
                "-" => Some(None),
                text => text.parse().ok().map(Some),
            }
        };
        let words: Vec<&str> = line.split_whitespace().collect();
        match words.as_slice() {
            ["block", id, picked, shape] => {
                let block = block(id)?;
                let picked = state(picked)?;
                let shape = match state(shape)? {
                    Some(bits) => Some(blocks.get(&block)?.shape(bits)?),
                    None => None,
                };
                Some(Self::Block {
                    block,
                    state: picked,
                    shape,
                })
            }
            ["actor", id, turns] => Some(Self::Actor {
                block: block(id)?,
                rotation: FixedActorRotation::new(turns.parse().ok()?),
            }),
            ["composite", parts @ ..] if !parts.is_empty() && parts.len() % 2 == 0 => {
                let parts = parts
                    .chunks(2)
                    .map(|part| Some((block(part[0])?, part[1].parse().ok()?)))
                    .collect::<Option<Composition>>()?;
                Some(Self::Composite(parts))
            }
            _ => None,
        }
    }
}

/// A bookmark and its label.
#[derive(Debug, Clone)]
pub(crate) struct Saved {
    pub bookmark: Bookmark,
    pub label: String,
}

/// The bookmarks, oldest first.
#[derive(Resource, Debug, Default)]
pub(crate) struct Bookmarks {
    pub list: Vec<Saved>,
    /// Where they are kept. Without a file, they last until the editor
    /// closes.
    file: Option<PathBuf>,
    /// Lines of the file, read once the packs have loaded.
    unresolved: Option<Vec<String>>,
    /// Lines that name content that is not loaded, or that could not be
    /// read. They are written back as they are.
    kept: Vec<String>,
}

impl Bookmarks {
    /// Reads the bookmarks from `file` once the palette is built. A missing
    /// or unreadable file gives no bookmarks.
    pub(crate) fn load(file: PathBuf) -> Self {
        let lines = std::fs::read_to_string(&file)
            .map(|text| {
                text.lines()
                    .map(str::trim)
                    .filter(|line| !line.is_empty())
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default();
        Self {
            list: Vec::new(),
            file: Some(file),
            unresolved: Some(lines),
            kept: Vec::new(),
        }
    }

    /// The bookmark's position in the list.
    pub(crate) fn position(&self, bookmark: &Bookmark) -> Option<usize> {
        self.list
            .iter()
            .position(|saved| saved.bookmark == *bookmark)
    }

    /// The `index` the palette lists the bookmark under: negative, so it
    /// never matches an entry's.
    pub(crate) fn item_index(position: usize) -> i64 {
        -(position as i64) - 1
    }

    /// The position of the bookmark a palette `index` names.
    pub(crate) fn from_item_index(index: f64) -> Option<usize> {
        (index < 0.0 && index.fract() == 0.0).then(|| (-index - 1.0) as usize)
    }

    /// Adds `bookmark`, or removes it if it is bookmarked already. Returns
    /// whether it was added.
    pub(crate) fn toggle(&mut self, bookmark: Bookmark, label: String) -> bool {
        match self.position(&bookmark) {
            Some(index) => {
                self.list.remove(index);
                false
            }
            None => {
                self.list.push(Saved { bookmark, label });
                true
            }
        }
    }

    /// Reads the file's lines once the packs' content is registered.
    fn resolve(&mut self, registry: &ContentRegistry, blocks: &Assets<Block>) {
        let Some(lines) = self.unresolved.take() else {
            return;
        };
        let mut unresolved = Vec::new();
        for line in lines {
            match Bookmark::from_line(&line, registry, blocks) {
                Some(bookmark) if self.position(&bookmark).is_none() => {
                    let label = bookmark.label(blocks);
                    self.list.push(Saved { bookmark, label });
                }
                Some(_) => {}
                None => unresolved.push(line),
            }
        }
        self.kept = unresolved;
    }

    /// Writes the bookmarks, and the lines that could not be read.
    fn write(&self, registry: &ContentRegistry) {
        let Some(file) = &self.file else {
            return;
        };
        let mut text = String::new();
        for line in self
            .list
            .iter()
            .filter_map(|saved| saved.bookmark.to_line(registry))
            .chain(self.kept.iter().cloned())
        {
            text.push_str(&line);
            text.push('\n');
        }
        if let Err(error) = write_file(file, &text) {
            warn!(
                "Could not write the bookmarks to {}: {error}",
                file.display()
            );
        }
    }
}

fn write_file(file: &Path, text: &str) -> std::io::Result<()> {
    if let Some(folder) = file.parent() {
        std::fs::create_dir_all(folder)?;
    }
    std::fs::write(file, text)
}

/// The bookmarks file beside the recent files list.
pub(crate) fn default_file() -> Option<PathBuf> {
    Some(crate::recent::default_file()?.with_file_name("bookmarks.txt"))
}

/// Reads the bookmarks once the palette is built. Bookmarks the selection
/// with the palette's button or Ctrl+D, and selects a bookmark clicked in
/// the palette.
#[allow(clippy::too_many_arguments, reason = "Bevy system parameters")]
pub(crate) fn controls(
    mut bookmarks: ResMut<Bookmarks>,
    mut tools: ResMut<Tools>,
    mut palette: ResMut<Palette>,
    mut editor: ResMut<Editor>,
    mut events: MessageReader<NekoEvent>,
    (keys, focus): (Res<ButtonInput<KeyCode>>, Res<NekoFocus>),
    (registry, blocks): (Res<ContentRegistry>, Res<Assets<Block>>),
) {
    if bookmarks.unresolved.is_some() && palette.is_built() {
        bookmarks.resolve(&registry, &blocks);
    }
    let open = editor.idle_world().is_some() && !editor.is_busy();
    let mut toggle = open
        && focus.entity.is_none()
        && keys.any_pressed([KeyCode::ControlLeft, KeyCode::ControlRight])
        && keys.just_pressed(KeyCode::KeyD);
    let mut chosen = None;
    for event in events.read() {
        if event.value.as_str() == Some("toggle-bookmark") {
            toggle = true;
        } else if event.value.get("name").and_then(Value::as_str) == Some("palette")
            && let Some(index) = event
                .value
                .get("value")
                .and_then(Value::as_f64)
                .and_then(Bookmarks::from_item_index)
        {
            chosen = Some(index);
        }
    }
    if !open {
        return;
    }

    if let Some(saved) = chosen.and_then(|index| bookmarks.list.get(index)) {
        match tools.restore(&saved.bookmark, &mut palette, &blocks) {
            Ok(()) => editor.status = format!("Selected bookmark {}", saved.label),
            Err(message) => editor.status = message.into(),
        }
    }
    if toggle {
        let Some(bookmark) = tools.bookmark(&palette) else {
            editor.status = "Select a block in the palette to bookmark it".into();
            return;
        };
        let label = bookmark.label(&blocks);
        editor.status = if bookmarks.toggle(bookmark, label.clone()) {
            format!("Bookmarked {label}")
        } else {
            format!("Removed the bookmark {label}")
        };
        bookmarks.write(&registry);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(blocks: &Assets<Block>) -> Handle<Block> {
        blocks.reserve_handle()
    }

    #[test]
    fn toggling_adds_and_removes_a_bookmark() {
        let blocks = Assets::<Block>::default();
        let grass = block(&blocks);
        let mut bookmarks = Bookmarks::default();
        let picked = Bookmark::Block {
            block: grass.clone(),
            state: Some(3),
            shape: None,
        };
        let plain = Bookmark::Block {
            block: grass,
            state: None,
            shape: None,
        };
        assert!(bookmarks.toggle(picked.clone(), "Grass".into()));
        assert!(bookmarks.toggle(plain.clone(), "Grass".into()));
        assert_eq!(bookmarks.position(&plain), Some(1));
        assert!(!bookmarks.toggle(picked.clone(), "Grass".into()));
        assert_eq!(bookmarks.position(&picked), None);
        assert_eq!(bookmarks.position(&plain), Some(0));
    }

    #[test]
    fn item_indices_never_match_palette_entries() {
        for position in 0 .. 4 {
            let index = Bookmarks::item_index(position);
            assert!(index < 0);
            assert_eq!(Bookmarks::from_item_index(index as f64), Some(position));
        }
        assert_eq!(Bookmarks::from_item_index(0.0), None);
        assert_eq!(Bookmarks::from_item_index(2.0), None);
    }

    #[test]
    fn icons_show_states_that_differ_from_the_palette() {
        let blocks = Assets::<Block>::default();
        let brick = block(&blocks);
        let plain = Bookmark::Block {
            block: brick.clone(),
            state: None,
            shape: None,
        };
        assert_eq!(plain.icon_parts(), None);
        let actor = Bookmark::Actor {
            block: brick.clone(),
            rotation: FixedActorRotation::Left,
        };
        assert_eq!(actor.icon_parts(), None);
        let picked = Bookmark::Block {
            block: brick.clone(),
            state: Some(7),
            shape: None,
        };
        assert_eq!(picked.icon_parts(), Some(vec![(brick.clone(), 7)]));
        let composite = Bookmark::Composite(vec![(brick.clone(), 1), (brick.clone(), 2)]);
        assert_eq!(composite.icon_parts().unwrap().len(), 2);
    }

    #[test]
    fn malformed_lines_are_not_bookmarks() {
        let registry = ContentRegistry::default();
        let blocks = Assets::<Block>::default();
        for line in [
            "",
            "block",
            "block <block:terrain:grass> - -",
            "actor <block:placement:door>",
            "composite <block:house:glass> 1 <block:house:frame>",
            "tree <block:terrain:oak> 0",
        ] {
            assert_eq!(
                Bookmark::from_line(line, &registry, &blocks),
                None,
                "{line}"
            );
        }
    }
}
