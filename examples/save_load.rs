use bevy::prelude::*;
use bones_cubed::BonesCubedPlugin;
use bones_cubed::sqlite::{SqliteWorld, SqliteWorldPlugin, WorldFileEvent};
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::pack::Pack;
use bones_cubed::world::pos::{ChunkPos, LocalPos};
use bones_cubed::world::remesh::RenderedChunk;
use bones_cubed::world::world::BWorld;

#[derive(Resource)]
struct TerrainPack(Handle<Pack>);

#[derive(Resource)]
struct DemoWorld(Entity);

fn main() {
    App::new()
        .add_plugins((DefaultPlugins, BonesCubedPlugin, SqliteWorldPlugin))
        .add_systems(Startup, setup)
        .add_systems(Update, (finish_setup, control_world, report_events))
        .run();
}

fn setup(mut commands: Commands, assets: Res<AssetServer>) {
    commands.insert_resource(TerrainPack(assets.load("terrain/terrain.pack")));
    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(17.0, 15.0, 17.0).looking_at(Vec3::new(7.5, 0.0, 7.5), Vec3::Y),
    ));
    commands.spawn((
        DirectionalLight::default(),
        Transform::from_xyz(3.0, 10.0, 4.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
}

fn finish_setup(
    mut commands: Commands,
    assets: Res<AssetServer>,
    pack: Res<TerrainPack>,
    demo: Option<Res<DemoWorld>>,
) {
    if demo.is_some() || !assets.is_loaded_with_dependencies(pack.0.id()) {
        return;
    }
    let world = commands
        .spawn((BWorld::default(), Visibility::default()))
        .id();
    let air = assets.load("terrain/blocks/air.block");
    let grass = assets.load("terrain/blocks/grass.block");
    let mut chunk = BChunk::new(ChunkPos::default(), air);
    for z in 0 .. 16 {
        for x in 0 .. 16 {
            chunk.set_block_unchecked(LocalPos::new(x, 0, z), &grass);
        }
    }
    commands.spawn((ChildOf(world), chunk, RenderedChunk::default()));
    commands.insert_resource(DemoWorld(world));
    let path = std::env::args_os()
        .nth(1)
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| {
            std::env::temp_dir().join(format!("bones-cubed-demo-{}.sqlite", std::process::id()))
        });
    info!(
        "Opening {}. Press S to save and L to reload.",
        path.display()
    );
    let new_file = !path.exists();
    let mut file = SqliteWorld::open(path).expect("start SQLite worker");
    if new_file {
        file.set_auto_save(Some(bones_cubed::sqlite::AutoSave {
            delay: std::time::Duration::from_secs(2),
            max_delay: std::time::Duration::from_secs(10),
            max_batch_size: std::num::NonZeroUsize::new(32).unwrap(),
        }));
    }
    commands.entity(world).insert(file);
}

fn control_world(
    keys: Res<ButtonInput<KeyCode>>,
    demo: Option<Res<DemoWorld>>,
    file: Option<Single<&mut SqliteWorld>>,
    worlds: Query<&BWorld>,
) {
    let (Some(demo), Some(mut file)) = (demo, file) else {
        return;
    };
    let pos = ChunkPos::default();
    if keys.just_pressed(KeyCode::KeyS) {
        file.save_world();
        file.save_actors();
    } else if keys.just_pressed(KeyCode::KeyL) {
        if worlds.get(demo.0).unwrap().get_chunk(pos).is_some() {
            file.unload(pos);
        }
        file.load(pos);
    }
}

fn report_events(file: Option<Single<&mut SqliteWorld>>) {
    let Some(mut file) = file else {
        return;
    };
    while let Some(event) = file.poll() {
        match event {
            WorldFileEvent::Opened(result) => info!("Open result: {result:?}"),
            WorldFileEvent::Saved(_, result) => info!("Save result: {result:?}"),
            WorldFileEvent::Unloaded(_, result) => info!("Unload result: {result:?}"),
            WorldFileEvent::Closed(_, result) => info!("Close result: {result:?}"),
            WorldFileEvent::Loaded(_, result) => info!("Load result: {result:?}"),
            WorldFileEvent::FixedActorFailed(_, error) => error!("{error}"),
            WorldFileEvent::Raw(_, result) => info!("Raw SQL result: {result:?}"),
        }
    }
}
