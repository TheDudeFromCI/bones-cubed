use bevy::picking::Pickable;
use bevy::prelude::*;
use bevy::ui::{
    ComputedUiRenderTargetInfo,
    GlobalZIndex,
    RelativeCursorPosition,
    UiGlobalTransform,
};
use neko_maid::prelude::NekoElement;

#[derive(Component)]
pub(crate) struct EditorTooltip;

// Matches the tooltip layer in toolbar.neko_ui. NekoMaid does not expose
// an element's style classes to Rust.
const TOOLTIP_LAYER: i32 = 100;

/// Marks tooltips and keeps them, and everything in them, from taking the
/// pointer from the element they belong to. NekoMaid finds the element
/// under the pointer among those with a `RelativeCursorPosition`, ignoring
/// `Pickable`, so both are needed. Content added later, such as the
/// palette's enlarged icon, is covered too.
pub(crate) fn register(
    mut commands: Commands,
    nodes: Query<(Entity, &GlobalZIndex), (With<NekoElement>, Changed<GlobalZIndex>)>,
    tooltips: Query<Entity, With<EditorTooltip>>,
    children: Query<&Children>,
    tracked: Query<(), With<RelativeCursorPosition>>,
) {
    let mut release = |entity: Entity, tooltip: bool| {
        let mut entity = commands.entity(entity);
        entity
            .insert(Pickable::IGNORE)
            .remove::<RelativeCursorPosition>();
        if tooltip {
            entity.insert(EditorTooltip);
        }
    };
    for (entity, layer) in &nodes {
        if layer.0 != TOOLTIP_LAYER {
            continue;
        }
        release(entity, true);
        for child in children.iter_descendants(entity) {
            release(child, false);
        }
    }
    for tooltip in &tooltips {
        for child in children.iter_descendants(tooltip) {
            if tracked.contains(child) {
                release(child, false);
            }
        }
    }
}

pub(crate) fn keep_on_screen(
    tooltips: Query<
        (
            Entity,
            &ComputedNode,
            &ComputedUiRenderTargetInfo,
            &Children,
        ),
        With<EditorTooltip>,
    >,
    mut transforms: Query<&mut UiGlobalTransform>,
) {
    for (entity, node, target, children) in &tooltips {
        let Ok(mut transform) = transforms.get_mut(entity) else {
            continue;
        };
        let half_size = node.size() / 2.0;
        let mut affine = transform.affine();
        let center = affine.translation;
        let last_center = (target.physical_size().as_vec2() - half_size).max(half_size);
        affine.translation = center.clamp(half_size, last_center);
        let offset = affine.translation - center;
        if offset == Vec2::ZERO {
            continue;
        }

        // Layout recalculates global transforms each frame. Move the label
        // with its background before Bevy computes clipping and extracts UI.
        *transform = affine.into();
        for child in children.iter() {
            if let Ok(mut transform) = transforms.get_mut(child) {
                let mut affine = transform.affine();
                affine.translation += offset;
                *transform = affine.into();
            }
        }
    }
}
