//! Command line options.

use std::path::PathBuf;
use std::time::Duration;

use bevy::prelude::*;
use bones_cubed::edit::queue::DEFAULT_HISTORY_LIMIT;
use bones_cubed::sqlite::AutoSave;

const USAGE: &str = "\
Usage: bones-cubed-editor [options]

Options:
  --packs <dir>     Folder to load packs from, one folder per pack
                    (default: ./packs)
  --no-auto-save    Only save when asked
  --history <n>     Edits kept for undo (default: 256)
  -h, --help        Show this message";

/// Settings from the command line.
#[derive(Resource, Debug, Clone, PartialEq)]
pub(crate) struct Options {
    /// Registered as the `packs://` asset source.
    pub packs: PathBuf,
    pub auto_save: bool,
    /// Edits kept for undo.
    pub history: usize,
}

impl Default for Options {
    fn default() -> Self {
        Self {
            packs: PathBuf::from("packs"),
            auto_save: true,
            history: DEFAULT_HISTORY_LIMIT,
        }
    }
}

impl Options {
    /// Reads the process arguments, or prints usage and exits.
    pub fn from_env() -> Self {
        match Self::parse(std::env::args().skip(1)) {
            Ok(Some(options)) => options,
            Ok(None) => {
                println!("{USAGE}");
                std::process::exit(0);
            }
            Err(error) => {
                eprintln!("{error}\n\n{USAGE}");
                std::process::exit(2);
            }
        }
    }

    /// Parses arguments. `Ok(None)` means help was asked for.
    fn parse(args: impl IntoIterator<Item = String>) -> Result<Option<Self>, String> {
        let mut options = Self::default();
        let mut args = args.into_iter();
        while let Some(arg) = args.next() {
            match arg.as_str() {
                "--packs" => {
                    options.packs = args.next().ok_or("--packs needs a folder")?.into();
                }
                "--no-auto-save" => options.auto_save = false,
                "--history" => {
                    let count = args.next().ok_or("--history needs a number")?;
                    options.history = count
                        .parse()
                        .map_err(|_| format!("--history needs a number, not {count}"))?;
                }
                "-h" | "--help" => return Ok(None),
                other => return Err(format!("Unknown option: {other}")),
            }
        }
        Ok(Some(options))
    }

    /// The auto-save settings for opened worlds.
    pub fn auto_save(&self) -> Option<AutoSave> {
        self.auto_save.then(|| AutoSave {
            delay: Duration::from_secs(2),
            max_delay: Duration::from_secs(30),
            max_batch_size: 256.try_into().unwrap(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<Option<Options>, String> {
        Options::parse(args.iter().map(|arg| arg.to_string()))
    }

    #[test]
    fn parses_options() {
        assert_eq!(parse(&[]), Ok(Some(Options::default())));
        assert_eq!(
            parse(&["--packs", "assets", "--no-auto-save", "--history", "10"]),
            Ok(Some(Options {
                packs: "assets".into(),
                auto_save: false,
                history: 10,
            }))
        );
        assert_eq!(parse(&["--help"]), Ok(None));
        assert!(parse(&["--packs"]).is_err());
        assert!(parse(&["--history", "lots"]).is_err());
        assert!(parse(&["--nope"]).is_err());
    }
}
