//! The asset loader for `.b3schem` files.

use bevy::asset::io::Reader;
use bevy::asset::{AssetLoader, AssetPath, LoadContext};
use bevy::prelude::*;
use bones_cubed_common::{ContentId, ContentKind};
use bones_cubed_world::builtin::BUILTIN_PACK;

use crate::format::{EXTENSION, SchematicError, SchematicFile};
use crate::schematic::{ActorConstructor, Schematic};

/// Loads `.b3schem` files as [`Schematic`] assets. Added by
/// [`SchematicPlugin`](crate::SchematicPlugin).
///
/// Each content ID loads from the same asset source as the schematic, except
/// `bones3` content, which is embedded. The loader does not check the pack
/// manifest against loaded pack versions; [`Schematic::from_file`] does.
#[derive(Default, TypePath)]
#[type_path = "bones_cubed::schematic::loader"]
pub struct SchematicLoader;

fn content_path(
    ctx: &LoadContext<'_>,
    id: &ContentId,
    kind: ContentKind,
) -> Result<AssetPath<'static>, SchematicError> {
    if id.pack() == BUILTIN_PACK {
        return Ok(id.asset_path().with_source("embedded"));
    }
    id.resolve(ctx, kind)
        .map_err(|error| SchematicError::Invalid(error.to_string()))
}

impl AssetLoader for SchematicLoader {
    type Asset = Schematic;
    type Settings = ();
    type Error = SchematicError;

    async fn load(
        &self,
        reader: &mut dyn Reader,
        _: &Self::Settings,
        ctx: &mut LoadContext<'_>,
    ) -> Result<Self::Asset, Self::Error> {
        let mut bytes = Vec::new();
        reader.read_to_end(&mut bytes).await?;
        let file = SchematicFile::decode(&bytes)?;
        let palette = file
            .palette
            .iter()
            .map(|id| Ok(ctx.load(content_path(ctx, id, ContentKind::Block)?)))
            .collect::<Result<Vec<_>, SchematicError>>()?;
        let actors = file
            .actors
            .iter()
            .map(|actor| {
                Ok(ActorConstructor {
                    anchor: actor.anchor,
                    size: actor.size,
                    rotation: actor.rotation,
                    actor: ctx.load(content_path(ctx, &actor.actor, ContentKind::Actor)?),
                })
            })
            .collect::<Result<Vec<_>, SchematicError>>()?;
        Ok(Schematic::from_parts(&file, palette, actors))
    }

    fn extensions(&self) -> &[&str] {
        &[EXTENSION]
    }
}
