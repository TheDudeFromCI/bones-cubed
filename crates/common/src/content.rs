use std::fmt;
use std::str::FromStr;

use bevy::asset::{AssetPath, LoadContext};
use serde::{Deserialize, Deserializer, Serialize, Serializer};

/// The asset type encoded in a content ID.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ContentKind {
    Block,
    Actor,
    Model,
    Tileset,
    Texture,
    Shader,
}

impl ContentKind {
    const ALL: [Self; 6] = [
        Self::Block,
        Self::Actor,
        Self::Model,
        Self::Tileset,
        Self::Texture,
        Self::Shader,
    ];

    fn layout(self) -> (&'static str, &'static str, &'static str) {
        match self {
            Self::Block => ("block", "blocks", "block"),
            Self::Actor => ("actor", "actors", "actor"),
            Self::Model => ("model", "models", "bbmodel"),
            Self::Tileset => ("tileset", "tilesets", "tiles"),
            Self::Texture => ("texture", "textures", "png"),
            Self::Shader => ("shader", "shaders", "wesl"),
        }
    }
}

impl fmt::Display for ContentKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.layout().0)
    }
}

/// An asset identifier written as `<kind:pack:path>`, with an optional
/// `#label` after the path for block sub-assets.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ContentId {
    kind: ContentKind,
    pack: Box<str>,
    path: Box<str>,
    label: Option<Box<str>>,
}

impl ContentId {
    pub fn kind(&self) -> ContentKind {
        self.kind
    }

    pub fn pack(&self) -> &str {
        &self.pack
    }

    /// The extensionless path within the kind's folder.
    pub fn path(&self) -> &str {
        &self.path
    }

    /// The label of the sub-asset, if specified.
    pub fn label(&self) -> Option<&str> {
        self.label.as_deref()
    }

    pub fn asset_path(&self) -> AssetPath<'static> {
        let (_, folder, extension) = self.kind.layout();
        let path = AssetPath::from(format!(
            "{}/{}/{}.{}",
            self.pack, folder, self.path, extension
        ));
        match self.label() {
            Some(label) => path.with_label(label.to_owned()),
            None => path,
        }
    }

    /// Resolves a reference in the same asset source as the file being loaded.
    pub fn resolve(
        &self,
        ctx: &LoadContext<'_>,
        expected: ContentKind,
    ) -> Result<AssetPath<'static>, ContentIdError> {
        if self.kind != expected {
            return Err(ContentIdError::WrongKind {
                id: self.clone(),
                expected,
            });
        }
        Ok(self
            .asset_path()
            .with_source(ctx.path().source().clone_owned()))
    }
}

fn valid_segment(segment: &str) -> bool {
    !segment.is_empty()
        && !matches!(segment, "." | "..")
        && !segment.contains([':', '<', '>', '\\', '#', '/'])
        && !segment.chars().any(char::is_control)
}

impl FromStr for ContentId {
    type Err = ContentIdError;

    fn from_str(value: &str) -> Result<Self, Self::Err> {
        let malformed = || ContentIdError::Malformed(value.into());
        let inner = value
            .strip_prefix('<')
            .and_then(|value| value.strip_suffix('>'))
            .ok_or_else(malformed)?;
        let mut parts = inner.splitn(3, ':');
        let kind = parts.next().unwrap_or_default();
        let pack = parts.next().ok_or_else(malformed)?;
        let path = parts.next().ok_or_else(malformed)?;
        let kind = ContentKind::ALL
            .into_iter()
            .find(|candidate| candidate.layout().0 == kind)
            .ok_or_else(malformed)?;
        let (path, label) = match path.split_once('#') {
            Some((path, label)) if kind == ContentKind::Block && valid_segment(label) => {
                (path, Some(label.into()))
            }
            Some(_) => return Err(malformed()),
            None => (path, None),
        };
        if !valid_segment(pack) || !path.split('/').all(valid_segment) {
            return Err(malformed());
        }
        Ok(Self {
            kind,
            pack: pack.into(),
            path: path.into(),
            label,
        })
    }
}

impl fmt::Display for ContentId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "<{}:{}:{}", self.kind, self.pack, self.path)?;
        if let Some(label) = self.label() {
            write!(f, "#{label}")?;
        }
        f.write_str(">")
    }
}

impl Serialize for ContentId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ContentId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Debug, thiserror::Error)]
pub enum ContentIdError {
    #[error("malformed content ID {0:?}")]
    Malformed(String),
    #[error("expected a {expected} content ID, got {id}")]
    WrongKind {
        id: ContentId,
        expected: ContentKind,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip_and_resolve() {
        for (kind, folder, extension) in ContentKind::ALL.map(ContentKind::layout) {
            let value = format!("<{kind}:pack1:nested/item>");
            let id: ContentId = value.parse().unwrap();
            assert_eq!(id.to_string(), value);
            assert_eq!(
                id.asset_path().to_string(),
                format!("pack1/{folder}/nested/item.{extension}")
            );
            let encoded = ron::to_string(&id).unwrap();
            assert_eq!(encoded, format!("\"{value}\""));
            assert_eq!(ron::from_str::<ContentId>(&encoded).unwrap(), id);
        }
    }

    #[test]
    fn block_labels_round_trip_and_resolve() {
        let value = "<block:house:interior/brick#stairs>";
        let id: ContentId = value.parse().unwrap();
        assert_eq!(id.path(), "interior/brick");
        assert_eq!(id.label(), Some("stairs"));
        assert_eq!(id.to_string(), value);
        assert_eq!(
            id.asset_path().to_string(),
            "house/blocks/interior/brick.block#stairs"
        );
        assert_ne!(id, "<block:house:interior/brick>".parse().unwrap());
        assert_eq!(
            ron::from_str::<ContentId>(&ron::to_string(&id).unwrap()).unwrap(),
            id
        );
    }

    #[test]
    fn malformed_ids_fail() {
        for value in [
            "block:pack:dirt",
            "<Block:pack:dirt>",
            "<:pack:dirt>",
            "<block::dirt>",
            "<block:pack:>",
            "<block:p/ack:dirt>",
            "<block:pack:../dirt>",
            "<block:pack:/dirt>",
            "<block:pack:dirt/>",
            "<block:pack:dirt#>",
            "<block:pack:#slab>",
            "<block:pack:dirt#ramp#slab>",
            "<block:pack:../dirt#slab>",
            "<block:pack:dirt#../slab>",
            "<actor:pack:thing#slab>",
            "<block:pack:other:dirt>",
            "<block:pack:a//b>",
            "<block:pack:a\\b>",
        ] {
            assert!(value.parse::<ContentId>().is_err(), "{value}");
        }
    }
}
