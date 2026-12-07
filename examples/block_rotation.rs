use bevy::camera::ScalingMode;
use bevy::prelude::*;
use bevy::window::WindowResolution;
use bones_cubed::BonesCubedPlugin;
use bones_cubed::block::asset::Block;
use bones_cubed::block::rotation::RotationAxis;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::pos::{ChunkPos, LocalPos};
use bones_cubed::world::remesh::RenderedChunk;
use bones_cubed::world::world::BWorld;

fn main() {
    App::new()
        .insert_resource(ClearColor(Color::srgb(0.055, 0.085, 0.12)))
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Bones³ · Block rotation".into(),
                resolution: WindowResolution::new(1280, 820),
                ..default()
            }),
            ..default()
        }))
        .add_plugins(BonesCubedPlugin)
        .add_systems(Startup, setup)
        .add_systems(Update, show_blocks.run_if(resource_exists::<Samples>))
        .run();
}

#[derive(Resource)]
struct Samples {
    air: Handle<Block>,
    cube: Handle<Block>,
    vase: Handle<Block>,
}

fn setup(
    asset_server: Res<AssetServer>,
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut materials: ResMut<Assets<StandardMaterial>>,
) {
    commands.spawn((
        Camera3d::default(),
        Projection::Orthographic(OrthographicProjection {
            scaling_mode: ScalingMode::FixedVertical {
                viewport_height: 8.6,
            },
            ..OrthographicProjection::default_3d()
        }),
        Transform::from_xyz(8.0, 12.0, 17.0).looking_at(Vec3::new(5.5, 0.0, 3.4), Vec3::Y),
    ));
    commands.spawn((
        DirectionalLight {
            illuminance: 13_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(2.0, 8.0, 5.0).looking_at(Vec3::new(6.0, 0.0, 3.0), Vec3::Y),
    ));
    let stage = materials.add(Color::srgb(0.15, 0.21, 0.28));
    for (z, width) in [(1.5, 11.0), (5.5, 8.0)] {
        commands.spawn((
            Mesh3d(meshes.add(Cuboid::new(width, 0.32, 1.9))),
            MeshMaterial3d(stage.clone()),
            Transform::from_xyz(5.5, -0.16, z),
        ));
    }
    commands
        .spawn(Node {
            position_type: PositionType::Absolute,
            left: px(44),
            top: px(34),
            flex_direction: FlexDirection::Column,
            row_gap: px(9),
            ..default()
        })
        .with_children(|parent| {
            parent.spawn((Text::new("Block rotation"), TextFont::from_font_size(38.0)));
            parent.spawn((
                Text::new("Directional cubes (full)    /    Glazed vases (axis)"),
                TextFont::from_font_size(19.0),
                TextColor(Color::srgb(0.72, 0.8, 0.89)),
            ));
        });
    commands.insert_resource(Samples {
        air: asset_server.load("terrain/blocks/air.block"),
        cube: asset_server.load("placement/blocks/debug.block"),
        vase: asset_server.load("terrain/blocks/vase.block"),
    });
}

fn show_blocks(samples: Res<Samples>, assets: Res<Assets<Block>>, mut commands: Commands) {
    let (Some(cube), Some(vase)) = (assets.get(&samples.cube), assets.get(&samples.vase)) else {
        return;
    };
    let mut chunk = BChunk::new(ChunkPos::default(), samples.air.clone());
    let x_turn = cube.rotate_around(0, RotationAxis::X);
    for (x, state) in [
        (1, 0),
        (3, x_turn),
        (5, cube.rotate_around(0, RotationAxis::Y)),
        (7, cube.rotate_around(0, RotationAxis::Z)),
        (9, cube.rotate_around(x_turn, RotationAxis::Z)),
    ] {
        chunk.set_block_with_state_unchecked(LocalPos::new(x, 0, 1), &samples.cube, state);
    }
    let mut state = 0;
    for x in [3, 5, 7] {
        chunk.set_block_with_state_unchecked(LocalPos::new(x, 0, 5), &samples.vase, state);
        state = vase.rotate(state);
    }
    let world = commands
        .spawn((BWorld::default(), Visibility::default()))
        .id();
    commands.spawn((ChildOf(world), chunk, RenderedChunk::default()));
    commands.remove_resource::<Samples>();
}
