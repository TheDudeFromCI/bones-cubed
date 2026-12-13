use std::sync::Arc;

use bevy::asset::{Handle, LoadContext};
use bevy::prelude::{Color, Transform, Vec2};
use bones_cubed_blockbench::{StaticVertex, read_static_faces};
use bones_cubed_common::ContentKind;
use bones_cubed_common::mesh::{TerrainMesh, TerrainQuad, TerrainTriangle, TerrainVertex};
use bones_cubed_tileset::material::Tileset;

use crate::asset::BlockLoaderError;
use crate::filelayout::CustomPropertiesLayout;
use crate::models::BlockModel;
use crate::models::helper::LoadedBlockTileset;

/// A static block mesh with texture layers resolved against its tileset.
#[derive(Debug, Clone)]
pub struct CustomProperties {
    /// The tileset that supplies the textures for all faces.
    pub tileset: Handle<Tileset>,
    mesh: Arc<TerrainMesh>,
}

impl CustomProperties {
    pub(super) fn append(&self, transform: Transform, target: &mut TerrainMesh) {
        target.append(&self.mesh, transform);
    }

    pub(crate) fn mesh(&self) -> &TerrainMesh {
        &self.mesh
    }
}

pub(crate) async fn load(
    properties: CustomPropertiesLayout,
    ctx: &mut LoadContext<'_>,
) -> Result<BlockModel, BlockLoaderError> {
    let path = properties.model.resolve(ctx, ContentKind::Model)?;
    let faces = read_static_faces(&ctx.read_asset_bytes(path).await?)?;
    let tileset = LoadedBlockTileset::load(ctx, &properties.tileset).await?;
    let layers = properties
        .tiles
        .iter()
        .map(|tile| tileset.tile_index(tile).map(u32::from))
        .collect::<Result<Vec<_>, _>>()?;

    let mut mesh = TerrainMesh::default();
    for face in faces {
        let slot = face.texture.ok_or(BlockLoaderError::UntexturedFace)?;
        let layer = *layers
            .get(slot)
            .ok_or(BlockLoaderError::UnmappedTexture(slot))?;
        let vertex = |v: &StaticVertex| TerrainVertex {
            position: v.position,
            normal: v.normal,
            uv: v.uv.clamp(Vec2::ZERO, Vec2::ONE),
            layer,
            color: Color::WHITE,
        };
        match face.vertices.as_slice() {
            [a, b, c] => mesh.add_triangle(TerrainTriangle(vertex(a), vertex(b), vertex(c))),
            [a, b, c, d] => mesh.add_quad(TerrainQuad(vertex(a), vertex(b), vertex(c), vertex(d))),
            _ => unreachable!("Blockbench faces are triangles or quads"),
        }
    }
    Ok(BlockModel::Custom(CustomProperties {
        tileset: tileset.handle().clone(),
        mesh: Arc::new(mesh),
    }))
}
