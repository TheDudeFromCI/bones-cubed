mod document;

use std::path::{Path, PathBuf};

use bevy::asset::io::AssetSourceBuilder;
use bevy::asset::{AssetApp, AssetPlugin};
use bevy::prelude::*;
use bevy_panorbit_camera::{PanOrbitCamera, PanOrbitCameraPlugin};
use bones_cubed::BonesCubedPlugin;
use bones_cubed::block::asset::Block;
use bones_cubed::sqlite::{PackLoadOptions, SqliteWorldPlugin};
use document::{Editor, choose_world, update_document};
use neko_maid::prelude::*;

const EDITOR_DIR: &str = env!("CARGO_MANIFEST_DIR");

#[derive(Resource)]
struct ContentRoot(PathBuf);

#[derive(Resource)]
struct EditorAssets {
    air: Handle<Block>,
    packs: Vec<Handle<bones_cubed::world::pack::Pack>>,
}

impl EditorAssets {
    fn pack_options(&self) -> PackLoadOptions {
        self.packs
            .iter()
            .cloned()
            .fold(PackLoadOptions::default(), PackLoadOptions::with_pack)
    }
}

fn main() {
    let content_root = std::env::var_os("BEVY_ASSET_ROOT")
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(EDITOR_DIR).join(".."))
        .join("assets");
    let content_root = std::path::absolute(content_root).expect("resolve project assets directory");

    App::new()
        .register_asset_source(
            "editor",
            AssetSourceBuilder::platform_default(
                concat!(env!("CARGO_MANIFEST_DIR"), "/assets"),
                None,
            ),
        )
        .insert_resource(ContentRoot(content_root.clone()))
        .insert_resource(ClearColor(Color::srgb_u8(30, 39, 53)))
        .add_plugins((
            DefaultPlugins
                .set(AssetPlugin {
                    file_path: content_root.to_string_lossy().into_owned(),
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "Bones³ World Editor".into(),
                        ..default()
                    }),
                    ..default()
                }),
            BonesCubedPlugin,
            SqliteWorldPlugin,
            NekoMaidPlugin,
            PanOrbitCameraPlugin,
        ))
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (choose_world, update_document, update_toolbar)
                .chain()
                .after(neko_maid::NekoMaidSystems),
        )
        .run();
}

fn setup(mut commands: Commands, assets: Res<AssetServer>, content_root: Res<ContentRoot>) {
    let camera = commands
        .spawn((
            Camera3d::default(),
            camera_transform(Vec3::ZERO, 24.0),
            orbit_camera(Vec3::ZERO),
        ))
        .id();
    commands.spawn((
        DirectionalLight {
            illuminance: 12_000.0,
            ..default()
        },
        Transform::from_xyz(4.0, 8.0, 3.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn(NekoUITree::new(assets.load("editor://toolbar.neko_ui")));

    let packs = match std::fs::read_dir(&content_root.0) {
        Ok(folders) => folders
            .filter_map(Result::ok)
            .filter_map(|folder| std::fs::read_dir(folder.path()).ok())
            .flatten()
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == "pack"))
            .map(|path| {
                let relative = path.strip_prefix(&content_root.0).unwrap().to_path_buf();
                assets.load(relative)
            })
            .collect(),
        Err(error) => {
            warn!(
                "Could not read packs from {}: {error}",
                content_root.0.display()
            );
            Vec::new()
        }
    };
    commands.insert_resource(EditorAssets {
        air: assets.load("editor://air.block"),
        packs,
    });
    commands.insert_resource(Editor::new(camera));
}

fn camera_transform(focus: Vec3, distance: f32) -> Transform {
    let direction = Vec3::new(1.0, 0.85, 1.0).normalize();
    Transform::from_translation(focus + direction * distance).looking_at(focus, Vec3::Y)
}

fn orbit_camera(focus: Vec3) -> PanOrbitCamera {
    PanOrbitCamera {
        focus,
        button_orbit: MouseButton::Middle,
        ..default()
    }
}

fn update_toolbar(editor: Res<Editor>, mut toolbar: Single<&mut NekoUITree>) {
    if editor.is_changed() {
        toolbar.set_var("busy", editor.is_busy());
        toolbar.set_var("world-name", editor.world_name.as_str());
        toolbar.set_var("status", editor.status.as_str());
    }
}
