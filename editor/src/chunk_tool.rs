//! Picks chunk faces and previews adding or removing a whole chunk.

use bevy::light::NotShadowCaster;
use bevy::picking::backend::ray::{RayId, RayMap};
use bevy::picking::hover::HoverMap;
use bevy::picking::pointer::PointerId;
use bevy::prelude::*;
use bones_cubed::edit::queue::EditQueue;
use bones_cubed::sqlite::{ChunkEdit, SqliteWorld};
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::pos::ChunkPos;
use bones_cubed::world::world::BWorld;

use crate::clipboard::Clipboard;
use crate::document::Editor;
use crate::tools::{Tool, Tools, UiNodes, pointer_over_ui};

const SIZE: f32 = 16.0;
const HALF_SIZE: Vec3 = Vec3::splat(SIZE / 2.0);
const OUTLINE: Color = Color::srgba(0.8, 0.87, 1.0, 0.55);
const REMOVE: Color = Color::srgb(1.0, 0.17, 0.15);
const BLOCKED: Color = Color::srgb(1.0, 0.86, 0.11);

#[derive(Default)]
pub(crate) struct ChunkPreview {
    entity: Option<Entity>,
    mesh: Option<Handle<Mesh>>,
    material: Option<Handle<StandardMaterial>>,
}

pub(crate) fn use_chunk_tool(
    mut commands: Commands,
    mut editor: ResMut<Editor>,
    tools: Res<Tools>,
    clipboard: Res<Clipboard>,
    (keys, mouse, time): (
        Res<ButtonInput<KeyCode>>,
        Res<ButtonInput<MouseButton>>,
        Res<Time>,
    ),
    (rays, hover, nodes): (Res<RayMap>, Option<Res<HoverMap>>, UiNodes),
    mut worlds: Query<(&BWorld, &GlobalTransform, &SqliteWorld, &mut EditQueue)>,
    chunks: Query<(&BChunk, &ChildOf)>,
    mut gizmos: Gizmos,
    (mut meshes, mut materials): (ResMut<Assets<Mesh>>, ResMut<Assets<StandardMaterial>>),
    mut preview: Local<ChunkPreview>,
) {
    let mut target = None;
    if tools.tool == Tool::Chunk
        && !editor.is_busy()
        && let Some(root) = editor.idle_world()
        && let Ok((world, transform, file, mut queue)) = worlds.get_mut(root)
    {
        let positions = chunks
            .iter()
            .filter(|(_, parent)| parent.parent() == root)
            .map(|(chunk, _)| chunk.pos());
        let ray = rays
            .map
            .get(&RayId::new(editor.camera(), PointerId::Mouse))
            .filter(|_| !clipboard.is_pasting() && !pointer_over_ui(hover.as_deref(), &nodes))
            .map(|ray| {
                let inverse = transform.affine().inverse();
                (
                    inverse.transform_point3(ray.origin),
                    inverse.transform_vector3(*ray.direction),
                )
            });

        let mut nearest = None;
        let mut empty = true;
        for pos in positions {
            empty = false;
            draw_outline(&mut gizmos, transform, pos, OUTLINE);
            if let Some((origin, direction)) = ray
                && let Some((distance, normal)) = hit_face(origin, direction, pos)
                && nearest.is_none_or(|(best, _, _)| distance < best)
            {
                nearest = Some((distance, pos, normal));
            }
        }

        let removing = keys.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
        let pos = match nearest {
            Some((_, pos, _)) if removing => Some(pos),
            Some((_, pos, normal)) => {
                let adjacent = ChunkPos(*pos + normal);
                world.get_chunk(adjacent).is_none().then_some(adjacent)
            }
            // An empty world has no faces to build against.
            None if empty && ray.is_some() && !removing => Some(ChunkPos::default()),
            None => None,
        };

        if let Some(pos) = pos {
            let warning = if removing {
                None
            } else if file.chunks_locked() {
                Some("Chunk creation is locked in this world")
            } else if file.bounds().is_some_and(|bounds| !bounds.contains(pos)) {
                Some("Cannot add a chunk outside the world's size limits")
            } else {
                None
            };
            let color = if removing {
                REMOVE
            } else if warning.is_some() {
                BLOCKED
            } else {
                Color::WHITE
            };
            draw_outline(&mut gizmos, transform, pos, color);
            target = Some((root, pos, color));

            if mouse.just_pressed(MouseButton::Left) {
                if let Some(warning) = warning {
                    editor.warn(warning, time.elapsed());
                } else if removing {
                    queue.push_world(ChunkEdit::remove(pos));
                } else {
                    queue.push_world(ChunkEdit::create(pos));
                }
            }
        }
    }

    if let Some((root, pos, color)) = target {
        let mesh = preview
            .mesh
            .get_or_insert_with(|| meshes.add(Cuboid::from_size(Vec3::splat(SIZE))))
            .clone();
        let material = preview
            .material
            .get_or_insert_with(|| {
                materials.add(StandardMaterial {
                    unlit: true,
                    alpha_mode: AlphaMode::Blend,
                    cull_mode: None,
                    ..default()
                })
            })
            .clone();
        let tint = color.with_alpha(0.27);
        if let Some(mut material) = materials.get_mut(material.id())
            && material.base_color != tint
        {
            material.base_color = tint;
        }
        let transform = Transform::from_translation(center(pos));
        if let Some(entity) = preview.entity
            && let Ok(mut entity) = commands.get_entity(entity)
        {
            entity.insert((ChildOf(root), transform));
        } else {
            preview.entity = Some(
                commands
                    .spawn((
                        ChildOf(root),
                        transform,
                        Mesh3d(mesh),
                        MeshMaterial3d(material),
                        Pickable::IGNORE,
                        NotShadowCaster,
                    ))
                    .id(),
            );
        }
    } else if let Some(entity) = preview.entity.take()
        && let Ok(mut entity) = commands.get_entity(entity)
    {
        entity.despawn();
    }
}

fn center(pos: ChunkPos) -> Vec3 {
    pos.as_vec3() * SIZE + HALF_SIZE
}

fn draw_outline(gizmos: &mut Gizmos, root: &GlobalTransform, pos: ChunkPos, color: Color) {
    let cube = Transform::from_translation(center(pos)).with_scale(Vec3::splat(SIZE));
    gizmos.cube(root.mul_transform(cube).to_matrix(), color);
}

/// Intersects the chunk's slabs and returns the nearest face along the ray.
/// A camera inside the chunk hits the face where the ray exits.
fn hit_face(origin: Vec3, direction: Vec3, pos: ChunkPos) -> Option<(f32, IVec3)> {
    let center = center(pos);
    let min = center - HALF_SIZE;
    let max = center + HALF_SIZE;
    let mut enter = (f32::NEG_INFINITY, IVec3::ZERO);
    let mut exit = (f32::INFINITY, IVec3::ZERO);
    for axis in 0 .. 3 {
        let component = direction[axis];
        if component == 0.0 {
            if origin[axis] < min[axis] || origin[axis] > max[axis] {
                return None;
            }
            continue;
        }
        let a = (min[axis] - origin[axis]) / component;
        let b = (max[axis] - origin[axis]) / component;
        let mut normal = IVec3::ZERO;
        normal[axis] = if component > 0.0 { -1 } else { 1 };
        if a.min(b) > enter.0 {
            enter = (a.min(b), normal);
        }
        if a.max(b) < exit.0 {
            exit = (a.max(b), -normal);
        }
    }
    if exit.0 < enter.0.max(0.0) {
        None
    } else if enter.0 >= 0.0 {
        Some(enter)
    } else {
        Some(exit)
    }
}
