//! Place blocks, animated doors, and interactive signs in a chunk.

use std::{f32::consts::FRAC_PI_4, time::Duration};

use bevy::prelude::*;
use bevy_panorbit_camera::{PanOrbitCamera, PanOrbitCameraPlugin};
use bones_cubed::BonesCubedPlugin;
use bones_cubed::actor::{anim::ActorAnimation, scene::ActorInstance};
use bones_cubed::block::asset::Block;
use bones_cubed::world::WorldSystemSets;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::fixed_actor::FixedActorTypes;
use bones_cubed::world::param::BChunkWriter;
use bones_cubed::world::picking::{B3Camera, HoveredFixedActor, PickableChunk, PickableWorld};
use bones_cubed::world::pos::{ChunkPos, LocalPos};
use bones_cubed::world::remesh::RenderedChunk;
use bones_cubed::world::world::BWorld;

#[derive(Resource)]
struct Palette {
    air: Handle<Block>,
    choices: [Handle<Block>; 3],
    selected: usize,
}

#[derive(Component)]
struct OpenDoor;

#[derive(Component)]
struct SignMessage(Timer);

#[derive(Component)]
struct SelectedItem;

fn main() {
    App::new()
        .add_plugins((DefaultPlugins, PanOrbitCameraPlugin, BonesCubedPlugin))
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                expire_message,
                edit_chunk.after(WorldSystemSets::UpdateHover),
                interact,
            )
                .chain(),
        )
        .run();
}

fn setup(
    assets: Res<AssetServer>,
    mut blocks: ResMut<Assets<Block>>,
    mut fixed_types: ResMut<FixedActorTypes>,
    mut commands: Commands,
) {
    let focus = Vec3::new(7.5, 1.8, 7.5);
    commands.spawn((
        B3Camera,
        Camera3d::default(),
        Transform::from_xyz(10.0, 5.0, 13.0).looking_at(focus, Vec3::Y),
        PanOrbitCamera { focus, ..default() },
    ));
    commands.spawn((
        DirectionalLight {
            illuminance: 12_000.,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_rotation(Quat::from_euler(EulerRot::YXZ, FRAC_PI_4, -FRAC_PI_4, 0.0)),
    ));

    let air = assets.load("blocks/air.block");
    let grass = assets.load("blocks/grass.block");
    let block = assets.load("blocks/debug.block");
    let door = fixed_types.register(&mut blocks, assets.load("actors/door.actor"), "Door");
    let sign = fixed_types.register(&mut blocks, assets.load("actors/sign.actor"), "Sign");

    let world = commands
        .spawn((
            BWorld::default(),
            PickableWorld::default(),
            Visibility::default(),
        ))
        .id();
    let mut chunk = BChunk::new(ChunkPos::default(), air.clone());
    for z in 0..16 {
        for x in 0..16 {
            chunk.set_block_unchecked(LocalPos::new(x, 0, z), &grass);
        }
    }
    chunk.set_block_unchecked(LocalPos::new(7, 1, 7), &door);
    chunk.set_block_unchecked(LocalPos::new(9, 1, 7), &sign);
    commands.spawn((
        ChildOf(world),
        chunk,
        PickableChunk,
        RenderedChunk::default(),
    ));
    commands.insert_resource(Palette {
        air,
        choices: [block, door, sign],
        selected: 0,
    });

    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            top: px(16),
            left: px(16),
            flex_direction: FlexDirection::Column,
            padding: UiRect::all(px(12)),
            row_gap: px(6),
            ..default()
        },
        BackgroundColor(Color::srgba(0.05, 0.07, 0.09, 0.88)),
        children![
            (
                Text::new("1 Block   2 Door   3 Sign\nF Place   Q Remove   E Interact"),
                TextFont::from_font_size(17.0)
            ),
            (
                SelectedItem,
                Text::new("Selected: Block"),
                TextFont::from_font_size(17.0)
            ),
        ],
    ));

    commands.spawn((
        Node {
            position_type: PositionType::Absolute,
            left: px(0),
            right: px(0),
            bottom: px(32),
            justify_content: JustifyContent::Center,
            ..default()
        },
        children![(
            SignMessage(Timer::from_seconds(3.0, TimerMode::Once)),
            Visibility::Hidden,
            Text::new("Hello, world!"),
            TextFont::from_font_size(30.0),
            Node {
                padding: UiRect::axes(px(20), px(10)),
                ..default()
            },
            BackgroundColor(Color::srgba(0.05, 0.07, 0.09, 0.92)),
        )],
    ));
}

fn edit_chunk(
    keys: Res<ButtonInput<KeyCode>>,
    mut palette: ResMut<Palette>,
    selected: Single<&mut Text, With<SelectedItem>>,
    world: Single<(&BWorld, &PickableWorld)>,
    mut chunks: BChunkWriter,
) {
    for (index, (key, label)) in [
        (KeyCode::Digit1, "Block"),
        (KeyCode::Digit2, "Door"),
        (KeyCode::Digit3, "Sign"),
    ]
    .into_iter()
    .enumerate()
    {
        if keys.just_pressed(key) {
            palette.selected = index;
            selected.into_inner().0 = format!("Selected: {label}");
            break;
        }
    }

    let (world, picking) = world.into_inner();
    let Some(hit) = picking.hovered else {
        return;
    };

    if keys.just_pressed(KeyCode::KeyF) {
        let pos = hit.pos.shift(hit.face);
        if let Some(entity) = world.get_chunk(pos.chunk_pos())
            && let Ok(mut chunk) = chunks.chunk_mut(entity)
        {
            chunk.try_place_block(
                pos.local_pos(),
                &palette.choices[palette.selected],
                &palette.air,
            );
        }
        return;
    }

    if keys.just_pressed(KeyCode::KeyQ)
        && let Some(entity) = world.get_chunk(hit.pos.chunk_pos())
        && let Ok(mut chunk) = chunks.chunk_mut(entity)
    {
        chunk.set_block(hit.pos.local_pos(), &palette.air);
    }
}

fn interact(
    keys: Res<ButtonInput<KeyCode>>,
    palette: Res<Palette>,
    types: Res<FixedActorTypes>,
    hover: Single<&HoveredFixedActor>,
    message: Single<(&mut SignMessage, &mut Visibility)>,
    mut actors: Query<(&ActorInstance, &mut ActorAnimation, Has<OpenDoor>)>,
    mut commands: Commands,
) {
    if !keys.just_pressed(KeyCode::KeyE) || keys.any_just_pressed([KeyCode::KeyF, KeyCode::KeyQ]) {
        return;
    }
    let Some(entity) = hover.0 else {
        return;
    };
    let Ok((actor, mut animation, open)) = actors.get_mut(entity) else {
        return;
    };

    if types.actor(&palette.choices[1]) == Some(&actor.0) {
        let clip = if open {
            commands.entity(entity).remove::<OpenDoor>();
            "close"
        } else {
            commands.entity(entity).insert(OpenDoor);
            "open"
        };
        animation
            .play(clip)
            .use_model_loop()
            .transition_time(Duration::from_millis(120));
    } else if types.actor(&palette.choices[2]) == Some(&actor.0) {
        let (mut timer, mut visibility) = message.into_inner();
        timer.0.reset();
        *visibility = Visibility::Inherited;
    }
}

fn expire_message(time: Res<Time<Real>>, message: Single<(&mut SignMessage, &mut Visibility)>) {
    let (mut timer, mut visibility) = message.into_inner();
    if *visibility != Visibility::Hidden && timer.0.tick(time.delta()).is_finished() {
        *visibility = Visibility::Hidden;
    }
}
