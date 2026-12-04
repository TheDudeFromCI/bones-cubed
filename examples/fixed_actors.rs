//! Place blocks and actors from an asset-defined palette.

use std::f32::consts::FRAC_PI_4;
use std::time::Duration;

use bevy::prelude::*;
use bevy_panorbit_camera::{PanOrbitCamera, PanOrbitCameraPlugin};
use bones_cubed::BonesCubedPlugin;
use bones_cubed::actor::anim::ActorAnimation;
use bones_cubed::actor::asset::Actor;
use bones_cubed::actor::scene::ActorInstance;
use bones_cubed::block::asset::Block;
use bones_cubed::world::WorldSystemSets;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::fixed_actor::FixedActorTypes;
use bones_cubed::world::pack::{Pack, PlacementEntry};
use bones_cubed::world::param::BChunkWriter;
use bones_cubed::world::picking::{B3Camera, HoveredFixedActor, PickableChunk, PickableWorld};
use bones_cubed::world::pos::{BlockPos, ChunkPos, LocalPos};
use bones_cubed::world::remesh::RenderedChunk;
use bones_cubed::world::world::BWorld;

#[derive(Resource)]
struct PendingPalette(Handle<Pack>);

#[derive(Resource)]
struct Palette {
    air: Handle<Block>,
    choices: Vec<PlacementEntry>,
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
                load_palette,
                (
                    expire_message,
                    edit_chunk.after(WorldSystemSets::UpdateHover),
                    interact,
                )
                    .chain()
                    .run_if(resource_exists::<Palette>),
            ),
        )
        .run();
}

fn setup(assets: Res<AssetServer>, mut commands: Commands) {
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
    commands.insert_resource(PendingPalette(assets.load("placement/placement.pack")));
}

fn load_palette(
    pending: Option<Res<PendingPalette>>,
    assets: Res<AssetServer>,
    packs: Res<Assets<Pack>>,
    actors: Res<Assets<Actor>>,
    mut blocks: ResMut<Assets<Block>>,
    mut fixed_types: ResMut<FixedActorTypes>,
    mut commands: Commands,
) {
    let Some(pending) = pending else {
        return;
    };
    let Some(pack) = packs.get(&pending.0) else {
        return;
    };
    if !assets.is_loaded_with_dependencies(pending.0.id()) {
        return;
    }
    let Some(choices) = pack.resolve_placement(&actors, &mut blocks, &mut fixed_types) else {
        return;
    };
    commands.remove_resource::<PendingPalette>();
    let air = assets.load("terrain/blocks/air.block");
    let grass = assets.load("terrain/blocks/grass.block");

    let world = commands
        .spawn((
            BWorld::default(),
            PickableWorld::default(),
            Visibility::default(),
        ))
        .id();
    let mut chunk = BChunk::new(ChunkPos::default(), air.clone());
    for z in 0 .. 16 {
        for x in 0 .. 16 {
            chunk.set_block_unchecked(LocalPos::new(x, 0, z), &grass);
        }
    }
    commands.spawn((
        ChildOf(world),
        chunk,
        PickableChunk,
        RenderedChunk::default(),
    ));
    for (x, entry) in [7, 9]
        .into_iter()
        .zip(choices.iter().skip(pack.blocks().len()))
    {
        let pos = BlockPos::new(x, 1, 7);
        match entry {
            PlacementEntry::Block(block) => {
                commands.run_system_cached_with(
                    place_initial_block,
                    (world, pos, block.clone(), air.clone()),
                );
            }
            PlacementEntry::DynamicActor(actor) => {
                commands.spawn((
                    ActorInstance(actor.clone()),
                    Transform::from_translation(pos.as_vec3() + Vec3::new(0.5, 0.0, 0.5)),
                ));
            }
        }
    }
    let palette = Palette {
        air,
        choices,
        selected: 0,
    };
    let label = selected_label(&palette, &blocks, &actors);
    commands.insert_resource(palette);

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
                Text::new("1–3 Select   Tab Next\nF Place   Q Remove block   E Interact"),
                TextFont::from_font_size(17.0)
            ),
            (
                SelectedItem,
                Text::new(label),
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

fn place_initial_block(
    In((world, pos, block, air)): In<(Entity, BlockPos, Handle<Block>, Handle<Block>)>,
    worlds: Query<&BWorld>,
    mut chunks: BChunkWriter,
) {
    if let Ok(world) = worlds.get(world) {
        chunks.try_place_block(world, pos, &block, &air);
    }
}

fn selected_label(palette: &Palette, blocks: &Assets<Block>, actors: &Assets<Actor>) -> String {
    let name = match palette.choices.get(palette.selected) {
        Some(PlacementEntry::Block(block)) => blocks.get(block).map(Block::name),
        Some(PlacementEntry::DynamicActor(actor)) => actors.get(actor).map(Actor::name),
        None => None,
    };
    name.map_or_else(
        || "Palette is empty".into(),
        |name| format!("Selected: {name}"),
    )
}

fn edit_chunk(
    keys: Res<ButtonInput<KeyCode>>,
    mut palette: ResMut<Palette>,
    blocks: Res<Assets<Block>>,
    actors: Res<Assets<Actor>>,
    selected: Single<&mut Text, With<SelectedItem>>,
    world: Single<(&BWorld, &PickableWorld)>,
    mut chunks: BChunkWriter,
    mut commands: Commands,
) {
    let next = [KeyCode::Digit1, KeyCode::Digit2, KeyCode::Digit3]
        .into_iter()
        .take(palette.choices.len())
        .position(|key| keys.just_pressed(key));
    let next = next.or_else(|| {
        (keys.just_pressed(KeyCode::Tab) && !palette.choices.is_empty())
            .then(|| (palette.selected + 1) % palette.choices.len())
    });
    if let Some(index) = next {
        palette.selected = index;
        selected.into_inner().0 = selected_label(&palette, &blocks, &actors);
    }

    let (world, picking) = world.into_inner();
    let Some(hit) = picking.hovered else {
        return;
    };

    if keys.just_pressed(KeyCode::KeyF) {
        let pos = hit.pos.shift(hit.face);
        match palette.choices.get(palette.selected) {
            Some(PlacementEntry::Block(block)) => {
                chunks.try_place_block(world, pos, block, &palette.air);
            }
            Some(PlacementEntry::DynamicActor(actor)) => {
                if let Some(entity) = world.get_chunk(pos.chunk_pos())
                    && let Ok(chunk) = chunks.chunk_mut(entity)
                    && chunk.get_block(pos.local_pos()) == &palette.air
                {
                    commands.spawn((
                        ActorInstance(actor.clone()),
                        Transform::from_translation(pos.as_vec3() + Vec3::new(0.5, 0.0, 0.5)),
                    ));
                }
            }
            None => {}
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
    definitions: Res<Assets<Actor>>,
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

    let interaction = definitions
        .get(&actor.0)
        .and_then(|actor| actor.get_property("interaction"));
    if interaction == Some("door") {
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
    } else if interaction == Some("sign") {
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
