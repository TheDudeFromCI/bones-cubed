use std::collections::{HashMap, HashSet};

use bevy::prelude::*;

use crate::format::{Element, FaceUv, Group, OutlinerNode, Project};
use crate::{BlockbenchError, UNITS_PER_BLOCK, invalid};

#[derive(Debug)]
pub(crate) struct Bone {
    pub id: String,
    pub name: String,
    pub parent: Option<usize>,
    pub end: usize,
    pub rest: Transform,
    pub rotation: Vec3,
    pub faces: Vec<Face>,
}

#[derive(Debug)]
/// A triangle or quad with its Blockbench texture slot.
pub struct Face {
    /// Vertices in the face's winding order.
    pub vertices: Vec<Vertex>,
    /// Triangle indices relative to this face's vertices.
    pub indices: &'static [u32],
    /// The slot in the Blockbench project's texture list, if textured.
    pub texture: Option<usize>,
}

#[derive(Clone, Copy, Debug)]
/// A vertex with a texture-local, normalized UV.
pub struct Vertex {
    /// Position in Bevy world units.
    pub position: Vec3,
    /// Surface normal in the same space as the position.
    pub normal: Vec3,
    /// UV normalized by the Blockbench texture dimensions.
    pub uv: Vec2,
}

pub(crate) fn rotation(degrees: Vec3) -> Quat {
    let rad = degrees * (std::f32::consts::PI / 180.0);
    Quat::from_euler(EulerRot::ZYX, rad.z, rad.y, rad.x)
}

pub(crate) fn load_bones(project: &Project) -> Result<Vec<Bone>, BlockbenchError> {
    let mut loader = GeometryLoader {
        project,
        groups: index_by_id(&project.groups, |group| &group.uuid)?,
        elements: index_by_id(&project.elements, |element| &element.uuid)?,
        visited: HashSet::new(),
        bones: vec![Bone {
            id: String::new(),
            name: "<root>".into(),
            parent: None,
            end: 0,
            rest: Transform::IDENTITY,
            rotation: Vec3::ZERO,
            faces: Vec::new(),
        }],
    };
    if project.outliner.is_empty() {
        for element in &project.elements {
            loader.add_element(&element.uuid, 0, Vec3::ZERO, true)?;
        }
    } else {
        loader.visit(&project.outliner, 0, Vec3::ZERO, true)?;
    }
    loader.bones[0].end = loader.bones.len();
    Ok(loader.bones)
}

fn index_by_id<T>(
    items: &[T],
    get_id: impl Fn(&T) -> &String,
) -> Result<HashMap<&str, &T>, BlockbenchError> {
    let mut map = HashMap::with_capacity(items.len());
    for item in items {
        let id = get_id(item);
        if map.insert(id.as_str(), item).is_some() {
            return Err(invalid(format!("duplicate Blockbench UUID {id:?}")));
        }
    }
    Ok(map)
}

struct GeometryLoader<'a> {
    project: &'a Project,
    groups: HashMap<&'a str, &'a Group>,
    elements: HashMap<&'a str, &'a Element>,
    visited: HashSet<String>,
    bones: Vec<Bone>,
}

impl GeometryLoader<'_> {
    fn visit(
        &mut self,
        nodes: &[OutlinerNode],
        parent: usize,
        parent_origin: Vec3,
        exported: bool,
    ) -> Result<(), BlockbenchError> {
        for node in nodes {
            match node {
                OutlinerNode::Element(id) => {
                    self.add_element(id, parent, parent_origin, exported)?
                }
                OutlinerNode::Group(node) => {
                    let id = &node.group.uuid;
                    let group = self.groups.get(id.as_str()).copied().unwrap_or(&node.group);
                    let origin = group.origin;
                    let is_exported = exported && group.export;
                    let joint = self.bones.len();
                    self.visit_id(id)?;
                    self.bones.push(Bone {
                        id: id.clone(),
                        name: group.name.clone(),
                        parent: Some(parent),
                        end: 0,
                        rest: Transform::from_translation(
                            (origin - parent_origin) / UNITS_PER_BLOCK,
                        )
                        .with_rotation(rotation(group.rotation)),
                        rotation: group.rotation,
                        faces: Vec::new(),
                    });
                    self.visit(&node.children, joint, origin, is_exported)?;
                    self.bones[joint].end = self.bones.len();
                }
            }
        }
        Ok(())
    }

    fn visit_id(&mut self, id: &str) -> Result<(), BlockbenchError> {
        if !self.visited.insert(id.to_owned()) {
            return Err(invalid(format!("outliner repeats Blockbench UUID {id:?}")));
        }
        Ok(())
    }

    fn add_element(
        &mut self,
        id: &str,
        joint: usize,
        parent_origin: Vec3,
        exported: bool,
    ) -> Result<(), BlockbenchError> {
        self.visit_id(id)?;
        let element = self
            .elements
            .get(id)
            .ok_or_else(|| invalid(format!("missing outliner element {id:?}")))?;
        if !exported || !element.export {
            return Ok(());
        }

        let mut faces = match element.kind.as_str() {
            "cube" => cube_faces(element, self.project)?,
            "mesh" => mesh_faces(element, self.project)?,
            "locator" | "null_object" | "bounding_box" => return Ok(()),
            kind => {
                return Err(invalid(format!(
                    "unsupported element type {kind:?} in {:?}",
                    element.name
                )));
            }
        };
        let orientation = rotation(element.rotation);
        for vertex in faces.iter_mut().flat_map(|face| &mut face.vertices) {
            vertex.position =
                (orientation * vertex.position + element.origin - parent_origin) / UNITS_PER_BLOCK;
            vertex.normal = orientation * vertex.normal;
        }
        self.bones[joint].faces.append(&mut faces);
        Ok(())
    }
}

fn cube_faces(element: &Element, project: &Project) -> Result<Vec<Face>, BlockbenchError> {
    let (Some(from), Some(to)) = (element.from, element.to) else {
        return Err(invalid(format!(
            "cube {:?} is missing its bounds",
            element.name
        )));
    };
    let inflate = Vec3::splat(element.inflate);
    let a = from.min(to) - element.origin - inflate;
    let b = from.max(to) - element.origin + inflate;
    let mut faces = Vec::new();

    // Vertices are top-left, top-right, bottom-left, bottom-right as seen
    // from outside each face. The same order is used for the face UVs.
    let corners = [
        (
            "east",
            Vec3::X,
            [
                [b.x, b.y, b.z],
                [b.x, b.y, a.z],
                [b.x, a.y, b.z],
                [b.x, a.y, a.z],
            ],
        ),
        (
            "west",
            Vec3::NEG_X,
            [
                [a.x, b.y, a.z],
                [a.x, b.y, b.z],
                [a.x, a.y, a.z],
                [a.x, a.y, b.z],
            ],
        ),
        (
            "up",
            Vec3::Y,
            [
                [a.x, b.y, a.z],
                [b.x, b.y, a.z],
                [a.x, b.y, b.z],
                [b.x, b.y, b.z],
            ],
        ),
        (
            "down",
            Vec3::NEG_Y,
            [
                [a.x, a.y, b.z],
                [b.x, a.y, b.z],
                [a.x, a.y, a.z],
                [b.x, a.y, a.z],
            ],
        ),
        (
            "south",
            Vec3::Z,
            [
                [a.x, b.y, b.z],
                [b.x, b.y, b.z],
                [a.x, a.y, b.z],
                [b.x, a.y, b.z],
            ],
        ),
        (
            "north",
            Vec3::NEG_Z,
            [
                [b.x, b.y, a.z],
                [a.x, b.y, a.z],
                [b.x, a.y, a.z],
                [a.x, a.y, a.z],
            ],
        ),
    ];
    let box_uv = element.box_uv.unwrap_or(project.meta.box_uv);
    let box_rects = box_uv_rects(
        (to - from).abs().floor(),
        element.uv_offset,
        element.mirror_uv,
    );
    for (face_index, (side, normal, positions)) in corners.into_iter().enumerate() {
        let Some(raw) = element.faces.get(side) else {
            continue;
        };
        let Some(texture_ref) = &raw.texture else {
            continue;
        };
        let (texture, size) = texture_ref.slot(project)?;
        let [u0, v0, u1, v1] = if box_uv {
            box_rects[face_index]
        } else if let Some(FaceUv::Cube(uv)) = raw.uv {
            uv
        } else if texture.is_none() {
            [0.0; 4]
        } else {
            return Err(invalid(format!(
                "cube {:?} has invalid UVs on its {side} face",
                element.name
            )));
        };
        let mut uvs = [
            Vec2::new(u0, v0),
            Vec2::new(u1, v0),
            Vec2::new(u1, v1),
            Vec2::new(u0, v1),
        ];
        uvs.rotate_right(raw.rotation.div_euclid(90).rem_euclid(4) as usize);
        uvs.swap(2, 3);
        let vertices = positions
            .into_iter()
            .zip(uvs)
            .map(|(position, uv)| Vertex {
                position: position.into(),
                normal,
                uv: uv / size,
            })
            .collect();
        faces.push(Face {
            vertices,
            indices: &[0, 2, 1, 2, 3, 1],
            texture,
        });
    }
    Ok(faces)
}

fn box_uv_rects(size: Vec3, offset: Vec2, mirror: bool) -> [[f32; 4]; 6] {
    let Vec3 { x, y, z } = size;
    let mut rects = [
        [0.0, z, z, z + y],
        [z + x, z, 2.0 * z + x, z + y],
        [z + x, z, z, 0.0],
        [z + 2.0 * x, 0.0, z + x, z],
        [2.0 * z + x, z, 2.0 * z + 2.0 * x, z + y],
        [z, z, z + x, z + y],
    ];
    if mirror {
        rects.swap(0, 1);
        for rect in &mut rects {
            rect.swap(0, 2);
        }
    }
    rects.map(|[u0, v0, u1, v1]| [u0 + offset.x, v0 + offset.y, u1 + offset.x, v1 + offset.y])
}

fn mesh_faces(element: &Element, project: &Project) -> Result<Vec<Face>, BlockbenchError> {
    let mut faces = Vec::new();
    let mut normal_sums = HashMap::<&str, Vec3>::new();
    let smooth = element.shading == "smooth";
    for raw in element.faces.values() {
        let Some(texture_ref) = &raw.texture else {
            continue;
        };
        if raw.vertices.len() < 3 {
            continue;
        }
        let (texture, size) = texture_ref.slot(project)?;
        if raw.vertices.len() > 4 {
            return Err(invalid(format!(
                "mesh {:?} has a face with more than four vertices",
                element.name
            )));
        }

        let mut vertices = raw
            .vertices
            .iter()
            .map(|id| {
                let position = element.vertices.get(id).copied().ok_or_else(|| {
                    invalid(format!("mesh {:?} is missing vertex {id:?}", element.name))
                })?;
                let uv = match &raw.uv {
                    Some(FaceUv::Mesh(uvs)) => uvs.get(id).copied(),
                    _ => None,
                };
                let uv = uv
                    .or_else(|| texture.is_none().then_some(Vec2::ZERO))
                    .ok_or_else(|| {
                        invalid(format!(
                            "mesh {:?} is missing UV for vertex {id:?}",
                            element.name
                        ))
                    })?;
                Ok((
                    id.as_str(),
                    Vertex {
                        position,
                        normal: Vec3::ZERO,
                        uv: uv / size,
                    },
                ))
            })
            .collect::<Result<Vec<_>, BlockbenchError>>()?;

        if let [a, b, c, d] = vertices.as_mut_slice() {
            // Blockbench can store quads in vertex creation order. Keep the
            // winding of the first triangle and move the fourth point across
            // the corresponding diagonal when required.
            let [pa, pb, pc, pd] = [a.1.position, b.1.position, c.1.position, d.1.position];
            let normal = (pb - pa).cross(pc - pa);
            if (pc - pb).cross(pd - pb).dot(normal) < 0.0 {
                vertices[.. 3].rotate_right(1);
            } else if (pb - pa).cross(pd - pa).dot(normal) < 0.0 {
                vertices.swap(1, 2);
            }
        }
        let point = |i: usize| vertices[i].1.position;
        let normal = (point(1) - point(0))
            .cross(point(2) - point(0))
            .normalize_or_zero();
        if normal == Vec3::ZERO {
            continue;
        }
        for (id, vertex) in &mut vertices {
            vertex.normal = normal;
            if smooth {
                *normal_sums.entry(id).or_default() += normal;
            }
        }
        faces.push((texture, vertices));
    }

    Ok(faces
        .into_iter()
        .map(|(texture, vertices)| Face {
            indices: if vertices.len() == 3 {
                &[0, 1, 2]
            } else {
                &[0, 1, 2, 0, 2, 3]
            },
            vertices: vertices
                .into_iter()
                .map(|(id, mut vertex)| {
                    if let Some(normal) = normal_sums
                        .get(id)
                        .and_then(|normal| normal.try_normalize())
                    {
                        vertex.normal = normal;
                    }
                    vertex
                })
                .collect(),
            texture,
        })
        .collect())
}
