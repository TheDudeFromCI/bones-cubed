use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use bevy::asset::RenderAssetUsages;
use bevy::image::ImageSampler;
use bevy::mesh::skinning::SkinnedMeshInverseBindposes;
use bevy::mesh::{Indices, PrimitiveTopology, VertexAttributeValues};
use bevy::prelude::*;
use image::{DynamicImage, Rgba, RgbaImage};

use crate::geometry::{Bone, Face};
use crate::{BlockbenchError, BlockbenchModel, invalid};

pub(crate) const MAX_ATLAS_SIDE: u32 = 8192;
// Bevy's skinning palette limit, including the model's internal root.
const MAX_JOINTS: usize = 256;

/// A joint in a prepared render mesh, in parent-first order.
#[derive(Clone, Debug)]
pub struct Joint {
    pub name: String,
    pub parent: Option<usize>,
    pub rest: Transform,
    /// Index into the base model's animation pose, when this joint is driven by
    /// it.
    pub animation_bone: Option<usize>,
}

/// A decal or other transparent image aligned with a base texture's pixels.
pub struct TextureOverlay<'a> {
    pub texture_slot: usize,
    pub image: &'a Image,
}

/// How the pieces from another Blockbench group are attached.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum BoneEditMode {
    #[default]
    Extend,
    Replace,
}

/// An attachment assembled by aligning its source pivot to the target pivot.
pub struct BoneEdit<'a> {
    pub target: &'a str,
    pub source: &'a BlockbenchModel,
    pub source_group: &'a str,
    pub mode: BoneEditMode,
    pub offset: Transform,
}

/// One skinned mesh and one atlas for a particular combination of groups.
pub struct BuiltModel {
    pub joints: Arc<[Joint]>,
    pub mesh: Mesh,
    pub atlas: Image,
    pub inverse_bindposes: SkinnedMeshInverseBindposes,
    pub has_geometry: bool,
}

impl BlockbenchModel {
    /// Composites instance overlays without rebuilding the shared base mesh.
    pub fn compose_atlas(&self, overlays: &[TextureOverlay<'_>]) -> Result<Image, BlockbenchError> {
        Assembly::new(&self.bones, &self.textures, &[])
            .atlas(overlays)
            .map(|atlas| atlas.into_image())
    }

    /// Builds a single skinned mesh for this model and the supplied group
    /// edits. Group selectors accept UUIDs or unique names. Replacing a group
    /// hides all base geometry beneath it and preserves its animation. Matching
    /// child groups in the source also follow the corresponding base
    /// animations.
    pub fn build_variant(
        &self,
        overlays: &[TextureOverlay<'_>],
        edits: &[BoneEdit<'_>],
    ) -> Result<BuiltModel, BlockbenchError> {
        let edits: Vec<_> = edits
            .iter()
            .map(|edit| {
                let target = find_group(&self.bones, edit.target)?;
                let source = find_group(&edit.source.bones, edit.source_group)?;
                Ok((edit, target, source))
            })
            .collect::<Result<_, BlockbenchError>>()?;

        let mut hidden = vec![false; self.bones.len()];
        for (edit, target, _) in &edits {
            if edit.mode == BoneEditMode::Replace {
                let replaced = &mut hidden[*target .. self.bones[*target].end];
                if replaced.iter().any(|hidden| *hidden) {
                    return Err(invalid(format!(
                        "replacement overlaps another replacement at {:?}",
                        edit.target
                    )));
                }
                replaced.fill(true);
            }
        }
        let mut assembly = Assembly::new(&self.bones, &self.textures, &hidden);
        for (edit, target, source) in edits {
            assembly.attach(&self.bones, target, edit, source)?;
        }
        assembly.build(overlays)
    }
}

pub(crate) fn build_base(
    bones: &[Bone],
    textures: &[RgbaImage],
) -> Result<BuiltModel, BlockbenchError> {
    Assembly::new(bones, textures, &[]).build(&[])
}

fn find_group(bones: &[Bone], selector: &str) -> Result<usize, BlockbenchError> {
    let groups = bones.iter().enumerate().skip(1);
    if let Some((index, _)) = groups.clone().find(|(_, bone)| bone.id == selector) {
        return Ok(index);
    }
    let mut matching = groups.filter(|(_, bone)| bone.name == selector);
    match (matching.next(), matching.next()) {
        (Some((index, _)), None) => Ok(index),
        (None, _) => Err(invalid(format!(
            "Blockbench group {selector:?} was not found"
        ))),
        _ => Err(invalid(format!(
            "Blockbench group {selector:?} is ambiguous; use its UUID"
        ))),
    }
}

struct Section<'a> {
    joint: usize,
    source: usize,
    faces: &'a [Face],
}

struct Assembly<'a> {
    sections: Vec<Section<'a>>,
    sources: Vec<&'a [RgbaImage]>,
    joints: Vec<Joint>,
}

impl<'a> Assembly<'a> {
    fn new(bones: &'a [Bone], textures: &'a [RgbaImage], hidden: &[bool]) -> Self {
        let sections = bones
            .iter()
            .enumerate()
            .filter_map(|(index, bone)| {
                (!bone.faces.is_empty() && !hidden.get(index).copied().unwrap_or(false)).then_some(
                    Section {
                        joint: index,
                        source: 0,
                        faces: &bone.faces,
                    },
                )
            })
            .collect();
        let joints = bones
            .iter()
            .enumerate()
            .map(|(index, bone)| Joint {
                name: bone.name.clone(),
                parent: bone.parent,
                rest: bone.rest,
                animation_bone: Some(index),
            })
            .collect();
        Self {
            sections,
            joints,
            sources: vec![textures],
        }
    }

    fn attach(
        &mut self,
        base: &[Bone],
        target: usize,
        edit: &BoneEdit<'a>,
        source: usize,
    ) -> Result<(), BlockbenchError> {
        let bones = &edit.source.bones;
        let textures = edit.source.textures.as_slice();
        let texture_source = self
            .sources
            .iter()
            .position(|current| std::ptr::eq(*current, textures))
            .unwrap_or_else(|| {
                self.sources.push(textures);
                self.sources.len() - 1
            });

        let range = source .. bones[source].end;
        let mut attached = Vec::with_capacity(range.len());
        let attach_root = if edit.offset == Transform::IDENTITY {
            target
        } else {
            self.add_joint(&bones[source].name, target, edit.offset, None)?
        };
        attached.push((attach_root, Some(target)));
        self.add_section(attach_root, texture_source, &bones[source].faces);

        for bone in &bones[source + 1 .. range.end] {
            let parent = bone.parent.expect("a descendant has a parent");
            let (parent, parent_driver) = attached[parent - source];
            let driver = parent_driver.and_then(|driver| matching_child(base, driver, &bone.name));
            let joint = self.add_joint(&bone.name, parent, bone.rest, driver)?;
            attached.push((joint, driver));
            self.add_section(joint, texture_source, &bone.faces);
        }
        Ok(())
    }

    fn add_joint(
        &mut self,
        name: &str,
        parent: usize,
        rest: Transform,
        driver: Option<usize>,
    ) -> Result<usize, BlockbenchError> {
        if !rest.translation.is_finite()
            || !rest.rotation.is_normalized()
            || !rest.scale.is_finite()
            || rest.scale.abs().min_element() < f32::EPSILON
        {
            return Err(invalid(format!(
                "invalid attachment transform for {name:?}"
            )));
        }
        let index = self.joints.len();
        self.joints.push(Joint {
            name: name.into(),
            parent: Some(parent),
            rest,
            animation_bone: driver,
        });
        Ok(index)
    }

    fn add_section(&mut self, joint: usize, source: usize, faces: &'a [Face]) {
        if !faces.is_empty() {
            self.sections.push(Section {
                joint,
                source,
                faces,
            });
        }
    }

    fn build(self, overlays: &[TextureOverlay<'_>]) -> Result<BuiltModel, BlockbenchError> {
        if self.joints.len() > MAX_JOINTS {
            return Err(invalid(format!(
                "model has {} joints; Bevy supports {MAX_JOINTS}",
                self.joints.len()
            )));
        }
        let atlas = self.atlas(overlays)?;
        let mut bind = Vec::<Mat4>::with_capacity(self.joints.len());
        for joint in &self.joints {
            let local = joint.rest.to_matrix();
            bind.push(joint.parent.map_or(local, |parent| bind[parent] * local));
        }

        let mut positions = Vec::<[f32; 3]>::new();
        let mut normals = Vec::<[f32; 3]>::new();
        let mut uvs = Vec::<[f32; 2]>::new();
        let mut joint_indices = Vec::new();
        let mut indices = Vec::new();
        for section in &self.sections {
            let transform = bind[section.joint];
            let normal_transform = transform.inverse().transpose();
            for face in section.faces {
                let first = u32::try_from(positions.len())
                    .map_err(|_| invalid("model has too many vertices"))?;
                let rect = atlas.rects[&texture_at(section.source, face)];
                for vertex in &face.vertices {
                    positions.push(transform.transform_point3(vertex.position).to_array());
                    normals.push(
                        normal_transform
                            .transform_vector3(vertex.normal)
                            .normalize_or_zero()
                            .to_array(),
                    );
                    uvs.push(rect.uv(vertex.uv, atlas.image.dimensions()).to_array());
                    joint_indices.push([section.joint as u16, 0, 0, 0]);
                }
                indices.extend(face.indices.iter().map(|index| first + index));
            }
        }
        let has_geometry = !indices.is_empty();
        let weights = vec![[1.0, 0.0, 0.0, 0.0]; positions.len()];
        // Bevy uses the main-world mesh and this generated joint bound data to
        // cull the final skinned mesh in its animated pose.
        let mut mesh = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::default(),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_UV_0, uvs)
        .with_inserted_attribute(
            Mesh::ATTRIBUTE_JOINT_INDEX,
            VertexAttributeValues::Uint16x4(joint_indices),
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_JOINT_WEIGHT, weights)
        .with_inserted_indices(Indices::U32(indices));
        if has_geometry {
            mesh.generate_skinned_mesh_bounds()
                .map_err(|error| invalid(error.to_string()))?;
        }

        Ok(BuiltModel {
            joints: self.joints.into(),
            mesh,
            atlas: atlas.into_image(),
            inverse_bindposes: bind
                .into_iter()
                .map(|transform| transform.inverse())
                .collect::<Vec<_>>()
                .into(),
            has_geometry,
        })
    }

    fn atlas(&self, overlays: &[TextureOverlay<'_>]) -> Result<Atlas, BlockbenchError> {
        let mut composited = BTreeMap::<usize, RgbaImage>::new();
        for layer in overlays {
            let source = self.sources[0].get(layer.texture_slot).ok_or_else(|| {
                invalid(format!(
                    "overlay references missing base texture slot {}",
                    layer.texture_slot
                ))
            })?;
            if layer.image.texture_descriptor.size.depth_or_array_layers != 1
                || (layer.image.width(), layer.image.height()) != source.dimensions()
            {
                return Err(invalid(format!(
                    "overlay for texture slot {} must be {} by {} pixels",
                    layer.texture_slot,
                    source.width(),
                    source.height()
                )));
            }
            let layer_image = layer
                .image
                .clone()
                .try_into_dynamic()
                .map_err(|error| {
                    invalid(format!(
                        "cannot read overlay for texture slot {}: {error}",
                        layer.texture_slot
                    ))
                })?
                .into_rgba8();
            let destination = composited
                .entry(layer.texture_slot)
                .or_insert_with(|| source.clone());
            image::imageops::overlay(destination, &layer_image, 0, 0);
        }
        let mut used = self
            .sections
            .iter()
            .flat_map(|section| {
                section
                    .faces
                    .iter()
                    .map(|face| texture_at(section.source, face))
            })
            .collect::<BTreeSet<_>>();
        if used.is_empty() {
            used.insert(None);
        }
        let white = RgbaImage::from_pixel(1, 1, Rgba([255; 4]));
        let images = used
            .into_iter()
            .map(|key| {
                let image = match key {
                    None => &white,
                    Some((0, slot)) => composited.get(&slot).unwrap_or(&self.sources[0][slot]),
                    Some((source, slot)) => &self.sources[source][slot],
                };
                (key, image)
            })
            .collect();
        Atlas::pack(images)
    }
}

fn matching_child(bones: &[Bone], parent: usize, name: &str) -> Option<usize> {
    let mut matches = (parent + 1 .. bones[parent].end).filter(|&index| {
        let bone = &bones[index];
        bone.parent == Some(parent) && bone.name == name
    });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

type TextureKey = Option<(usize, usize)>;

fn texture_at(source: usize, face: &Face) -> TextureKey {
    face.texture.map(|slot| (source, slot))
}

#[derive(Clone, Copy)]
struct Rect {
    x: u32,
    y: u32,
    width: u32,
    height: u32,
}

impl Rect {
    fn uv(self, uv: Vec2, (width, height): (u32, u32)) -> Vec2 {
        (Vec2::new(self.x as f32, self.y as f32)
            + uv.clamp(Vec2::ZERO, Vec2::ONE) * Vec2::new(self.width as f32, self.height as f32))
            / Vec2::new(width as f32, height as f32)
    }
}

struct Atlas {
    rects: BTreeMap<TextureKey, Rect>,
    image: RgbaImage,
}

impl Atlas {
    fn pack(mut images: Vec<(TextureKey, &RgbaImage)>) -> Result<Self, BlockbenchError> {
        // Add a one-pixel gutter with edge colors so UVs at the edge of a
        // tile never sample an adjacent texture.
        images.sort_by_key(|(_, image)| std::cmp::Reverse(image.height()));
        let min_width = images
            .iter()
            .map(|(_, image)| image.width() + 2)
            .max()
            .unwrap_or(1);
        let area: u64 = images
            .iter()
            .map(|(_, image)| u64::from(image.width() + 2) * u64::from(image.height() + 2))
            .sum();
        let mut width = min_width
            .max((area as f64).sqrt().ceil() as u32)
            .min(MAX_ATLAS_SIDE);
        let (rects, height) = loop {
            let (rects, height) = place_on_shelves(&images, width);
            if height <= MAX_ATLAS_SIDE {
                break (rects, height);
            }
            if width == MAX_ATLAS_SIDE {
                return Err(invalid(format!(
                    "model textures exceed the {MAX_ATLAS_SIDE} x {MAX_ATLAS_SIDE} atlas"
                )));
            }
            width = (width * 2).min(MAX_ATLAS_SIDE);
        };
        let mut image = RgbaImage::new(width, height);
        for (key, tile) in images {
            let rect = rects[&key];
            for y in 0 .. rect.height + 2 {
                for x in 0 .. rect.width + 2 {
                    let pixel = tile.get_pixel(
                        x.saturating_sub(1).min(rect.width - 1),
                        y.saturating_sub(1).min(rect.height - 1),
                    );
                    *image.get_pixel_mut(rect.x - 1 + x, rect.y - 1 + y) = *pixel;
                }
            }
        }
        Ok(Self { rects, image })
    }

    fn into_image(self) -> Image {
        let mut image = Image::from_dynamic(
            DynamicImage::ImageRgba8(self.image),
            true,
            RenderAssetUsages::RENDER_WORLD,
        );
        image.sampler = ImageSampler::nearest();
        image
    }
}

fn place_on_shelves(
    images: &[(TextureKey, &RgbaImage)],
    width: u32,
) -> (BTreeMap<TextureKey, Rect>, u32) {
    let (mut x, mut y, mut row_height) = (0, 0, 0);
    let mut rects = BTreeMap::new();
    for &(key, tile) in images {
        let (w, h) = tile.dimensions();
        if x + w + 2 > width {
            x = 0;
            y += row_height;
            row_height = 0;
        }
        rects.insert(
            key,
            Rect {
                x: x + 1,
                y: y + 1,
                width: w,
                height: h,
            },
        );
        x += w + 2;
        row_height = row_height.max(h + 2);
    }
    (rects, y + row_height)
}
