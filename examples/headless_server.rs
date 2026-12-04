#[cfg(feature = "render")]
fn main() {
    eprintln!("Run with --no-default-features --features sqlite --example headless_server");
}

#[cfg(not(feature = "render"))]
fn main() {
    server::run();
}

#[cfg(not(feature = "render"))]
mod server {
    use std::path::PathBuf;
    use std::time::Duration;

    use bevy::app::ScheduleRunnerPlugin;
    use bevy::prelude::*;
    use bones_cubed::BonesCubedPlugin;
    use bones_cubed::block::asset::Block;
    use bones_cubed::sqlite::{RequestId, SqliteWorld, SqliteWorldPlugin, WorldFileEvent};
    use bones_cubed::world::chunk::BChunk;
    use bones_cubed::world::pack::Pack;
    use bones_cubed::world::param::BChunkWriter;
    use bones_cubed::world::pos::{BlockPos, ChunkPos};
    use bones_cubed::world::world::BWorld;

    #[derive(Resource)]
    struct Starting {
        pack: Handle<Pack>,
        path: PathBuf,
    }

    // Retain the pack while the world is open.
    #[derive(Resource)]
    struct TerrainPack {
        _handle: Handle<Pack>,
    }

    #[derive(Resource)]
    struct Edit {
        world: Entity,
        dirt: Handle<Block>,
    }

    #[derive(Resource)]
    struct Finishing(RequestId);

    pub fn run() {
        let path = std::env::args_os()
            .nth(1)
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::temp_dir()
                    .join(format!("bones-cubed-server-{}.sqlite", std::process::id()))
            });
        App::new()
            .add_plugins((
                MinimalPlugins.set(ScheduleRunnerPlugin::run_loop(Duration::from_millis(16))),
                AssetPlugin::default(),
                BonesCubedPlugin,
                SqliteWorldPlugin,
            ))
            .add_systems(
                Startup,
                move |mut commands: Commands, assets: Res<AssetServer>| {
                    commands.insert_resource(Starting {
                        pack: assets.load("terrain/terrain.pack"),
                        path: path.clone(),
                    });
                },
            )
            .add_systems(Update, (start_world, edit_world, wait_for_save))
            .run();
    }

    fn start_world(start: Option<Res<Starting>>, assets: Res<AssetServer>, mut commands: Commands) {
        let Some(start) = start else {
            return;
        };
        if let bevy::asset::RecursiveDependencyLoadState::Failed(error) =
            assets.recursive_dependency_load_state(start.pack.id())
        {
            panic!("terrain pack failed: {error}");
        }
        if let bevy::asset::LoadState::Failed(error) = assets.load_state(start.pack.id()) {
            panic!("terrain pack failed: {error}");
        }
        if !assets.is_loaded_with_dependencies(start.pack.id()) {
            return;
        }
        let world = commands.spawn(BWorld::default()).id();
        let air = assets.load("terrain/blocks/air.block");
        commands.spawn((
            ChildOf(world),
            BChunk::new(ChunkPos::default(), air.clone()),
        ));
        let file = SqliteWorld::open(&start.path, world, air).expect("start SQLite worker");
        println!("Saving to {}", start.path.display());
        commands.insert_resource(file);
        commands.insert_resource(Edit {
            world,
            dirt: assets.load("terrain/blocks/dirt.block"),
        });
        commands.insert_resource(TerrainPack {
            _handle: start.pack.clone(),
        });
        commands.remove_resource::<Starting>();
    }

    fn edit_world(
        edit: Option<Res<Edit>>,
        file: Option<ResMut<SqliteWorld>>,
        worlds: Query<&BWorld>,
        mut chunks: BChunkWriter,
        mut commands: Commands,
    ) {
        let (Some(edit), Some(mut file)) = (edit, file) else {
            return;
        };
        let position = BlockPos::new(1, 2, 3);
        chunks
            .set_block(worlds.get(edit.world).unwrap(), position, &edit.dirt)
            .unwrap();

        file.save_world();
        commands.insert_resource(Finishing(file.save_actors()));
        commands.remove_resource::<Edit>();
    }

    fn wait_for_save(
        file: Option<ResMut<SqliteWorld>>,
        finishing: Option<Res<Finishing>>,
        mut exit: MessageWriter<AppExit>,
    ) {
        let Some(mut file) = file else {
            return;
        };
        while let Some(event) = file.poll() {
            match event {
                WorldFileEvent::Opened(result) => result.expect("open world"),
                WorldFileEvent::Saved(id, result) => {
                    result.expect("save world");
                    if finishing.as_ref().is_some_and(|request| request.0 == id) {
                        println!("Saved edited chunk");
                        exit.write(AppExit::Success);
                    }
                }
                other => panic!("unexpected world file event: {other:?}"),
            }
        }
    }
}
