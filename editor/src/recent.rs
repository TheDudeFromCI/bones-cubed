//! The recently opened worlds and schematics, kept in a text file in the
//! user's config folder, one path per line, newest first.

use std::path::{Path, PathBuf};

use bevy::prelude::*;

/// The most files the list keeps.
pub(crate) const MAX_RECENT: usize = 10;

/// The recently opened files. Without a file to keep them in, the list
/// lasts until the editor closes.
#[derive(Debug, Default)]
pub(crate) struct RecentFiles {
    file: Option<PathBuf>,
    paths: Vec<PathBuf>,
}

impl RecentFiles {
    /// Reads the list from `file`. A missing or unreadable file gives an
    /// empty list.
    pub(crate) fn load(file: PathBuf) -> Self {
        let paths = std::fs::read_to_string(&file)
            .map(|text| parse(&text))
            .unwrap_or_default();
        Self {
            file: Some(file),
            paths,
        }
    }

    /// Moves `path` to the front of the list, and writes the list.
    pub(crate) fn add(&mut self, path: &Path) {
        let path = std::path::absolute(path).unwrap_or_else(|_| path.to_owned());
        self.paths.retain(|old| *old != path);
        self.paths.insert(0, path);
        self.paths.truncate(MAX_RECENT);
        if let Some(file) = &self.file
            && let Err(error) = write(file, &self.paths)
        {
            warn!(
                "Could not write the recent files to {}: {error}",
                file.display()
            );
        }
    }

    /// The files in the list that still exist, newest first.
    pub(crate) fn existing(&self) -> Vec<PathBuf> {
        self.paths
            .iter()
            .filter(|path| path.is_file())
            .cloned()
            .collect()
    }

    /// The folder of the newest file, for file dialogs to start in.
    pub(crate) fn last_directory(&self) -> Option<PathBuf> {
        self.paths
            .iter()
            .filter_map(|path| path.parent())
            .find(|dir| dir.is_dir())
            .map(Path::to_owned)
    }
}

fn parse(text: &str) -> Vec<PathBuf> {
    text.lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .map(PathBuf::from)
        .take(MAX_RECENT)
        .collect()
}

fn write(file: &Path, paths: &[PathBuf]) -> std::io::Result<()> {
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut text = String::new();
    for path in paths {
        text.push_str(&path.to_string_lossy());
        text.push('\n');
    }
    std::fs::write(file, text)
}

/// Where the list is kept: `bones-cubed-editor/recent.txt` in the user's
/// config folder. `None` if there is no such folder.
pub(crate) fn default_file() -> Option<PathBuf> {
    let env = |name| std::env::var_os(name).filter(|value| !value.is_empty());
    let config = if cfg!(windows) {
        env("APPDATA").map(PathBuf::from)
    } else if cfg!(target_os = "macos") {
        env("HOME").map(|home| Path::new(&home).join("Library/Application Support"))
    } else {
        env("XDG_CONFIG_HOME")
            .map(PathBuf::from)
            .or_else(|| env("HOME").map(|home| Path::new(&home).join(".config")))
    }?;
    Some(config.join("bones-cubed-editor").join("recent.txt"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recent_files_keep_the_newest_first_without_repeats() {
        let dir = std::env::temp_dir().join(format!(
            "bones-cubed-recent-{}",
            bones_cubed::actor::ActorUuid::default().0
        ));
        let file = dir.join("config").join("recent.txt");
        let world = |n: usize| {
            let path = dir.join(format!("w{n}.sqlite"));
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(&path, "").unwrap();
            path
        };

        let mut recent = RecentFiles::load(file.clone());
        assert!(recent.existing().is_empty());
        for n in 0 .. MAX_RECENT + 2 {
            recent.add(&world(n));
        }
        recent.add(&world(3));
        let reloaded = RecentFiles::load(file);
        let paths = reloaded.existing();
        assert_eq!(paths.len(), MAX_RECENT);
        assert_eq!(paths[0], world(3));
        assert_eq!(paths[1], world(MAX_RECENT + 1));
        assert_eq!(paths.iter().filter(|path| **path == world(3)).count(), 1);
        assert_eq!(reloaded.last_directory(), Some(dir.clone()));

        // Deleted files are not offered.
        std::fs::remove_file(world(3)).unwrap();
        assert_eq!(reloaded.existing().len(), MAX_RECENT - 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
