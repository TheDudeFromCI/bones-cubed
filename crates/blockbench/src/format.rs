//! The fields used from Blockbench project JSON. Editor and plugin metadata
//! is ignored by Serde.

use std::collections::BTreeMap;
use std::io::Cursor;
use std::path::Path;

use base64::Engine;
use bevy::asset::LoadContext;
use bevy_math::{Vec2, Vec3};
use serde::Deserialize;

use crate::animation::RawAnimation;
use crate::{BlockbenchError, invalid};

#[derive(Deserialize)]
pub(crate) struct Project {
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub meta: Meta,
    #[serde(default)]
    pub resolution: Resolution,
    #[serde(default)]
    pub textures: Vec<Texture>,
    #[serde(default)]
    pub elements: Vec<Element>,
    #[serde(default)]
    pub groups: Vec<Group>,
    #[serde(default)]
    pub outliner: Vec<OutlinerNode>,
    #[serde(default)]
    pub animations: Vec<RawAnimation>,
}

#[derive(Default, Deserialize)]
pub(crate) struct Meta {
    #[serde(default)]
    pub box_uv: bool,
}

#[derive(Clone, Copy, Deserialize)]
pub(crate) struct Resolution {
    pub width: u32,
    pub height: u32,
}

impl Default for Resolution {
    fn default() -> Self {
        Self {
            width: 16,
            height: 16,
        }
    }
}

#[derive(Deserialize)]
pub(crate) struct Texture {
    #[serde(default)]
    name: String,
    source: Option<String>,
    relative_path: Option<String>,
    uv_width: Option<u32>,
    uv_height: Option<u32>,
}

impl Texture {
    pub fn uv_size(&self, resolution: Resolution) -> Vec2 {
        Vec2::new(
            self.uv_width
                .filter(|size| *size > 0)
                .unwrap_or(resolution.width) as f32,
            self.uv_height
                .filter(|size| *size > 0)
                .unwrap_or(resolution.height) as f32,
        )
    }

    pub async fn load(
        self,
        context: &mut LoadContext<'_>,
    ) -> Result<image::RgbaImage, BlockbenchError> {
        let decode_error = |message: String| BlockbenchError::Texture {
            name: self.name.clone(),
            message,
        };
        let bytes = if let Some(source) = self
            .source
            .as_deref()
            .filter(|source| source.starts_with("data:"))
        {
            let (_, data) = source
                .split_once(";base64,")
                .ok_or_else(|| decode_error("expected a base64 image data URL".into()))?;
            base64::engine::general_purpose::STANDARD
                .decode(data)
                .map_err(|err| decode_error(err.to_string()))?
        } else {
            let relative = self
                .relative_path
                .as_deref()
                .filter(|path| !path.is_empty())
                .unwrap_or(&self.name);
            if relative.is_empty() || Path::new(relative).is_absolute() || relative.contains(':') {
                return Err(decode_error(
                    "expected a texture path relative to the model".into(),
                ));
            }
            let path = context
                .path()
                .resolve_str(&format!("../{}", relative.replace('\\', "/")))
                .map_err(|err| decode_error(err.to_string()))?;
            context.read_asset_bytes(path).await?
        };

        let mut reader = image::ImageReader::new(Cursor::new(bytes))
            .with_guessed_format()
            .map_err(|err| decode_error(err.to_string()))?;
        let mut limits = image::Limits::default();
        limits.max_image_width = Some(crate::assembly::MAX_ATLAS_SIDE - 2);
        limits.max_image_height = limits.max_image_width;
        reader.limits(limits);
        let image = reader
            .decode()
            .map_err(|err| decode_error(err.to_string()))?
            .into_rgba8();
        if image.width() == 0 || image.height() == 0 {
            return Err(decode_error("image has no pixels".into()));
        }
        Ok(image)
    }
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum OutlinerNode {
    Element(String),
    Group(OutlinerGroup),
}

#[derive(Deserialize)]
pub(crate) struct OutlinerGroup {
    #[serde(flatten)]
    pub group: Group,
    #[serde(default)]
    pub children: Vec<OutlinerNode>,
}

#[derive(Default, Deserialize)]
pub(crate) struct Group {
    pub uuid: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub origin: Vec3,
    #[serde(default)]
    pub rotation: Vec3,
    #[serde(default = "enabled")]
    pub export: bool,
}

#[derive(Deserialize)]
pub(crate) struct Element {
    pub uuid: String,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "type", default = "cube_type")]
    pub kind: String,
    #[serde(default)]
    pub origin: Vec3,
    #[serde(default)]
    pub rotation: Vec3,
    #[serde(default = "enabled")]
    pub export: bool,
    pub from: Option<Vec3>,
    pub to: Option<Vec3>,
    #[serde(default)]
    pub inflate: f32,
    pub box_uv: Option<bool>,
    #[serde(default)]
    pub uv_offset: Vec2,
    #[serde(default)]
    pub mirror_uv: bool,
    #[serde(default)]
    pub vertices: BTreeMap<String, Vec3>,
    #[serde(default)]
    pub faces: BTreeMap<String, RawFace>,
    #[serde(default)]
    pub shading: String,
}

#[derive(Deserialize)]
pub(crate) struct RawFace {
    pub texture: Option<TextureRef>,
    pub uv: Option<FaceUv>,
    #[serde(default)]
    pub rotation: i32,
    #[serde(default)]
    pub vertices: Vec<String>,
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum FaceUv {
    Cube([f32; 4]),
    Mesh(BTreeMap<String, Vec2>),
}

#[derive(Deserialize)]
#[serde(untagged)]
pub(crate) enum TextureRef {
    Slot(usize),
    Untextured(bool),
}

impl TextureRef {
    pub fn slot(&self, project: &Project) -> Result<(Option<usize>, Vec2), BlockbenchError> {
        match *self {
            Self::Slot(index) => {
                let texture = project.textures.get(index).ok_or_else(|| {
                    invalid(format!("face references missing texture slot {index}"))
                })?;
                Ok((Some(index), texture.uv_size(project.resolution)))
            }
            Self::Untextured(false) => Ok((None, Vec2::ONE)),
            Self::Untextured(true) => Err(invalid("invalid face texture value 'true'")),
        }
    }
}

fn cube_type() -> String {
    "cube".into()
}

fn enabled() -> bool {
    true
}
