use std::collections::HashMap;

use bones_cubed_common::ContentId;
use serde::Deserialize;

#[derive(Deserialize)]
#[serde(rename = "Actor", deny_unknown_fields)]
pub(super) struct ActorFileLayout {
    pub name: Option<Box<str>>,
    pub model: ContentId,
    pub default_animation: Option<Box<str>>,
    pub variety: Option<Box<str>>,
    pub fixed: Option<bool>,
    pub size: Option<Vec<u32>>,
    pub face_shading: Option<f32>,
    #[serde(default)]
    pub properties: HashMap<Box<str>, Box<str>>,
}
