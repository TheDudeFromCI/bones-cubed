//! Custom per-chunk data saved in a SQLite world.

use std::collections::BTreeMap;

use bevy::prelude::*;

/// Custom data that apps keep with a chunk, such as fog of war or
/// per-chunk game state, saved in the world file's `chunk_data` table.
///
/// Chunks a [`SqliteWorld`](super::SqliteWorld) loads or creates have this
/// component, empty if the file has no data for them. Changing it marks the
/// chunk as unsaved, and saving the chunk writes only the keys whose values
/// changed. Deleting the chunk deletes its data.
///
/// Remove keys rather than the component: a chunk without the component
/// saves as having no data, but removing the component does not mark the
/// chunk as unsaved.
///
/// Keys without the `bones3.` prefix belong to apps.
#[derive(Clone, Debug, Default, PartialEq, Eq, Component)]
pub struct ChunkData(BTreeMap<String, Vec<u8>>);

impl ChunkData {
    /// The value of a key.
    pub fn get(&self, key: &str) -> Option<&[u8]> {
        self.0.get(key).map(Vec::as_slice)
    }

    /// Sets a key's value, and returns the previous one.
    pub fn insert(&mut self, key: impl Into<String>, value: impl Into<Vec<u8>>) -> Option<Vec<u8>> {
        self.0.insert(key.into(), value.into())
    }

    /// Removes a key, and returns its value.
    pub fn remove(&mut self, key: &str) -> Option<Vec<u8>> {
        self.0.remove(key)
    }

    /// Whether the key has a value.
    pub fn contains_key(&self, key: &str) -> bool {
        self.0.contains_key(key)
    }

    /// Every key and value, in key order.
    pub fn iter(&self) -> impl ExactSizeIterator<Item = (&str, &[u8])> {
        self.0
            .iter()
            .map(|(key, value)| (key.as_str(), value.as_slice()))
    }

    /// The number of keys.
    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// Whether the chunk has no data.
    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    pub(super) fn from_map(data: BTreeMap<String, Vec<u8>>) -> Self {
        Self(data)
    }

    pub(super) fn to_map(&self) -> BTreeMap<String, Vec<u8>> {
        self.0.clone()
    }
}

impl<K: Into<String>, V: Into<Vec<u8>>> FromIterator<(K, V)> for ChunkData {
    fn from_iter<I: IntoIterator<Item = (K, V)>>(iter: I) -> Self {
        Self(
            iter.into_iter()
                .map(|(key, value)| (key.into(), value.into()))
                .collect(),
        )
    }
}
