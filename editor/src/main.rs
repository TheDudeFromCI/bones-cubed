mod actions;
mod axis_gizmo;
mod block_icons;
mod block_inspector;
mod bookmarks;
mod chunk_tool;
mod clipboard;
mod document;
mod fly_camera;
mod ghost;
mod hotkeys;
mod layer_slice;
mod new_world;
mod options;
mod palette;
mod preview_volume;
mod recent;
mod save_indicator;
mod schematic_doc;
mod shape_tools;
mod ssao;
mod toast;
mod tools;
mod tooltip;
mod transform_gizmo;
mod world_panels;

use std::path::Path;

use bevy::anti_alias::taa::TemporalAntiAliasing;
use bevy::asset::io::AssetSourceBuilder;
use bevy::asset::{AssetApp, AssetPlugin};
use bevy::prelude::*;
use bevy_panorbit_camera::{PanOrbitCamera, PanOrbitCameraPlugin};
use bones_cubed::BonesCubedPlugin;
use bones_cubed::actor::ActorSystemSets;
use bones_cubed::edit::queue::EditQueue;
use bones_cubed::sqlite::{PackLoadOptions, SqliteWorldPlugin};
use bones_cubed::tileset::TilesetSystemSet;
use bones_cubed::world::WorldSystemSets;
use bones_cubed::world::pack::Pack;
use bones_cubed::world::picking::B3Camera;
use document::{Dialog, Editor, choose_world, update_document};
use neko_maid::prelude::*;
use options::Options;

/// The asset source packs load from.
const PACK_SOURCE: &str = "packs";

#[derive(Resource)]
struct EditorAssets {
    packs: Vec<Handle<Pack>>,
}

impl EditorAssets {
    fn pack_options(&self) -> PackLoadOptions {
        self.packs.iter().cloned().fold(
            PackLoadOptions::default().with_pack_source(PACK_SOURCE),
            PackLoadOptions::with_pack,
        )
    }
}

fn main() {
    let mut options = Options::from_env();
    options.packs = std::path::absolute(&options.packs).expect("resolve the packs folder");

    App::new()
        .register_asset_source(
            "editor",
            AssetSourceBuilder::platform_default(
                concat!(env!("CARGO_MANIFEST_DIR"), "/assets"),
                None,
            ),
        )
        .register_asset_source(
            PACK_SOURCE,
            AssetSourceBuilder::platform_default(&options.packs.to_string_lossy(), None),
        )
        .insert_resource(options)
        .insert_resource(ClearColor(Color::srgb_u8(30, 39, 53)))
        .add_plugins((
            DefaultPlugins
                .set(AssetPlugin {
                    // Everything loads from `packs://` or `editor://`.
                    file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/assets").into(),
                    ..default()
                })
                .set(WindowPlugin {
                    primary_window: Some(Window {
                        title: "Bones³ World Editor".into(),
                        ..default()
                    }),
                    // The editor closes the open document first, and asks
                    // about unsaved changes.
                    close_when_requested: false,
                    ..default()
                }),
            BonesCubedPlugin,
            SqliteWorldPlugin,
            NekoMaidPlugin,
            PanOrbitCameraPlugin,
            // After `DefaultPlugins`, so it replaces Bevy's SSAO shader.
            ssao::plugin,
        ))
        .init_resource::<save_indicator::SaveIndicator>()
        .init_resource::<palette::Palette>()
        .init_resource::<tools::Tools>()
        .insert_resource(
            bookmarks::default_file()
                .map(bookmarks::Bookmarks::load)
                .unwrap_or_default(),
        )
        .init_resource::<block_inspector::Inspector>()
        .init_resource::<clipboard::Clipboard>()
        .add_message::<toast::Toast>()
        .init_resource::<layer_slice::LayerSlice>()
        .init_resource::<world_panels::WorldPanels>()
        .init_resource::<transform_gizmo::TransformGizmo>()
        .init_gizmo_group::<transform_gizmo::TransformGizmos>()
        .add_observer(tools::make_chunks_pickable)
        .add_systems(
            Startup,
            (setup, axis_gizmo::spawn, transform_gizmo::configure),
        )
        .add_systems(
            Update,
            (ghost::show_placement, preview_volume::show_volumes).after(clipboard::use_clipboard),
        )
        .add_systems(
            Update,
            (
                ghost::show_worlds
                    .after(WorldSystemSets::RemeshChunks)
                    .after(ActorSystemSets::BuildActorModel)
                    .before(TilesetSystemSet::UpdateMaterialReference),
                block_inspector::controls.after(clipboard::use_clipboard),
                toast::show.after(clipboard::use_clipboard),
            ),
        )
        .add_systems(
            PostUpdate,
            fly_camera::fly
                .after(bevy_panorbit_camera::PanOrbitCameraSystemSet)
                .before(TransformSystems::Propagate)
                .before(axis_gizmo::update),
        )
        .add_systems(
            PostUpdate,
            axis_gizmo::update
                .after(bevy_panorbit_camera::PanOrbitCameraSystemSet)
                .before(bevy::ui::UiSystems::Layout),
        )
        .add_systems(
            Update,
            hotkeys::hotkey_dialog
                .after(clipboard::use_clipboard)
                .after(block_inspector::controls)
                .before(update_toolbar),
        )
        .add_systems(Update, tooltip::register.after(neko_maid::NekoMaidSystems))
        .add_systems(
            PostUpdate,
            tooltip::keep_on_screen
                .after(bevy::ui::UiSystems::Layout)
                .before(bevy::ui::UiSystems::PostLayout),
        )
        .add_systems(
            Update,
            (
                choose_world,
                world_panels::panel_events,
                document::watch_quit,
                update_document,
                schematic_doc::update_schematic,
                layer_slice::controls,
                layer_slice::sync
                    .after(WorldSystemSets::SyncFixedActors)
                    .before(WorldSystemSets::FindDirtyChunks),
                layer_slice::forward_hover.after(WorldSystemSets::UpdateHover),
                schematic_doc::show_layer_palette,
                palette::build_palette,
                block_icons::render_icons,
                (
                    transform_gizmo::update,
                    tools::tool_events,
                    bookmarks::controls,
                ),
                (tools::use_tools, chunk_tool::use_chunk_tool).chain(),
                clipboard::use_clipboard,
                save_indicator::track_saves,
                document::track_modified,
                tools::show_tools,
                palette::show_tooltip,
                clipboard::show_clipboard,
                update_toolbar,
            )
                .chain()
                .after(neko_maid::NekoMaidSystems),
        )
        .run();
}

fn setup(mut commands: Commands, assets: Res<AssetServer>, options: Res<Options>) {
    // A shadow blocks half of the direct light on a top face. The other half
    // comes from ambient light, so back faces are as dark as shadowed faces.
    const SUN_ILLUMINANCE: f32 = 5_500.0;
    let light_transform = Transform::from_xyz(-4.0, 12.0, -7.0).looking_at(Vec3::ZERO, Vec3::Y);
    // Direct diffuse light is `albedo * lux * N·L / π`. Bevy's ambient light
    // is `albedo * brightness * F_AB.x`, where `F_AB.x` is about 0.45 for the
    // fully rough tileset material. Match the sun's light on a top face.
    const AMBIENT_DIFFUSE_FACTOR: f32 = 0.4524;
    let ambient_brightness = SUN_ILLUMINANCE * light_transform.forward().dot(Vec3::NEG_Y)
        / std::f32::consts::PI
        / AMBIENT_DIFFUSE_FACTOR;
    let camera = commands
        .spawn((
            Camera3d::default(),
            camera_transform(Vec3::ZERO, 24.0),
            orbit_camera(Vec3::ZERO),
            B3Camera,
            AmbientLight {
                brightness: ambient_brightness,
                ..default()
            },
            // SSAO darkens creases and contact points in the ambient light.
            // It needs MSAA off, and TAA smooths its noise and replaces MSAA.
            ssao::settings(),
            Msaa::Off,
            TemporalAntiAliasing::default(),
        ))
        .id();
    commands.spawn((
        DirectionalLight {
            illuminance: SUN_ILLUMINANCE,
            shadow_maps_enabled: true,
            ..default()
        },
        light_transform,
    ));
    commands.spawn(NekoUITree::new(assets.load("editor://toolbar.neko_ui")));
    commands.insert_resource(schematic_doc::MarkerBlocks::load(&assets));

    let (packs, status) = match discover_packs(&options.packs) {
        Ok(paths) if paths.is_empty() => (
            Vec::new(),
            format!("No packs found in {}", options.packs.display()),
        ),
        Ok(paths) => (
            paths
                .into_iter()
                .map(|path| assets.load(format!("{PACK_SOURCE}://{path}")))
                .collect(),
            String::new(),
        ),
        Err(error) => (
            Vec::new(),
            format!(
                "Could not read packs from {}: {error}",
                options.packs.display()
            ),
        ),
    };
    if !status.is_empty() {
        warn!("{status}");
    }
    commands.insert_resource(EditorAssets { packs });
    let mut editor = Editor::new(camera);
    editor.status = status;
    if let Some(file) = recent::default_file() {
        editor.recent = recent::RecentFiles::load(file);
    }
    commands.insert_resource(editor);
}

/// The `.pack` files one folder down, as `<folder>/<file>.pack` paths.
fn discover_packs(root: &Path) -> std::io::Result<Vec<String>> {
    let mut packs = Vec::new();
    for folder in std::fs::read_dir(root)? {
        let folder = folder?.path();
        let Ok(files) = std::fs::read_dir(&folder) else {
            continue;
        };
        for file in files.filter_map(Result::ok).map(|entry| entry.path()) {
            if file.is_file() && file.extension().is_some_and(|ext| ext == "pack") {
                let relative = file.strip_prefix(root).unwrap();
                let parts: Vec<_> = relative.iter().map(|part| part.to_string_lossy()).collect();
                packs.push(parts.join("/"));
            }
        }
    }
    packs.sort();
    Ok(packs)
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

fn update_toolbar(
    editor: Res<Editor>,
    time: Res<Time>,
    slice: Res<layer_slice::LayerSlice>,
    queues: Query<&EditQueue>,
    mut toolbar: Single<&mut NekoUITree>,
    mut last_warning: Local<String>,
) {
    if slice.is_changed() {
        let (min, max) = slice.limits();
        toolbar.set_var("slice-enabled", slice.enabled);
        toolbar.set_var("slice-height", f64::from(slice.height));
        toolbar.set_var("slice-min", f64::from(min));
        toolbar.set_var("slice-max", f64::from(max));
    }
    let queue = editor
        .edit_world()
        .filter(|_| !editor.is_busy())
        .and_then(|root| queues.get(root).ok());
    toolbar.set_var("can-undo", queue.is_some_and(|queue| queue.undo_len() > 0));
    toolbar.set_var("can-redo", queue.is_some_and(|queue| queue.redo_len() > 0));
    let warning = editor.warning(time.elapsed());
    if warning != *last_warning {
        toolbar.set_var("warning-toast", warning);
        warning.clone_into(&mut last_warning);
    }
    if editor.is_changed() {
        toolbar.set_var("busy", editor.is_busy());
        toolbar.set_var("world-open", editor.idle_world().is_some());
        toolbar.set_var("world-name", editor.world_name.as_str());
        toolbar.set_var("modified", editor.modified);
        toolbar.set_var("status", editor.status.as_str());
        toolbar.set_var("dialog", editor.dialog.name());
        toolbar.set_var("schematic-open", editor.schematic.is_some());
        toolbar.set_var(
            "layer",
            editor
                .schematic
                .as_ref()
                .map_or("blocks", |doc| doc.layer.name()),
        );
        toolbar.set_var(
            "floor-blocks",
            Value::list(editor.floor_blocks.iter().map(String::as_str)),
        );
        if let Dialog::UnlistedPacks(packs) = &editor.dialog {
            toolbar.set_var("unlisted-packs", packs.join(", "));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use bevy::asset::LoadState;
    use bevy::text::Font;

    use super::*;

    /// The toolbar, its dialogs, tools, palette and save indicator compile and
    /// build.
    #[test]
    fn toolbar_ui_loads_with_each_panel() {
        let mut app = App::new();
        // The icons load from `editor://`.
        app.register_asset_source(
            "editor",
            AssetSourceBuilder::platform_default(
                concat!(env!("CARGO_MANIFEST_DIR"), "/assets"),
                None,
            ),
        )
        .add_plugins((
            MinimalPlugins,
            AssetPlugin {
                file_path: concat!(env!("CARGO_MANIFEST_DIR"), "/assets").into(),
                ..default()
            },
            NekoMaidPlugin,
        ))
        .init_asset::<Font>()
        .init_asset::<Image>()
        .add_systems(Update, tooltip::register.after(neko_maid::NekoMaidSystems));
        let icon = app
            .world_mut()
            .resource_mut::<Assets<Image>>()
            .add(Image::default());
        let actor_icon = app
            .world_mut()
            .resource_mut::<Assets<Image>>()
            .add(Image::default());
        let ui = app
            .world()
            .resource::<AssetServer>()
            .load("toolbar.neko_ui");
        let tree = app.world_mut().spawn(NekoUITree::new(ui.clone())).id();
        let start = Instant::now();
        loop {
            app.update();
            match app
                .world()
                .resource::<AssetServer>()
                .get_load_state(ui.id())
            {
                Some(LoadState::Loaded) => break,
                Some(LoadState::Failed(error)) => panic!("toolbar failed to load: {error}"),
                _ => {}
            }
            assert!(
                start.elapsed() < Duration::from_secs(20),
                "toolbar timed out"
            );
        }
        let nodes = |app: &mut App| app.world_mut().query::<&Node>().iter(app.world()).count();
        app.update();
        let closed = nodes(&mut app);
        assert!(closed > 0);
        let mut tooltips = app.world_mut().query::<&tooltip::EditorTooltip>();
        assert!(tooltips.iter(app.world()).next().is_some());
        let row = |label: &str, value: &str| {
            Value::list([Value::dict([
                ("label", Value::from(label)),
                ("value", Value::from(value)),
            ])])
        };

        for (dialog, vars) in [
            (
                "new-world",
                vec![(
                    "floor-blocks",
                    Value::list(["<block:terrain:grass>", "<block:terrain:dirt>"]),
                )],
            ),
            (
                "unlisted-packs",
                vec![("unlisted-packs", Value::from("terrain"))],
            ),
            ("unsaved", vec![]),
            ("hotkeys", vec![("hotkeys", hotkeys::hotkeys_value())]),
            (
                "settings",
                vec![("settings-error", Value::from("invalid size"))],
            ),
            ("settings", vec![("size-mode", Value::from("radius"))]),
            ("settings", vec![("size-mode", Value::from("cuboid"))]),
            ("settings", vec![("size-mode", Value::from("region"))]),
            (
                "stats",
                vec![
                    ("stats-rows", row("Loaded chunks", "4")),
                    ("stats-blocks", row("Grass", "1024")),
                ],
            ),
            (
                "recent",
                vec![(
                    "recent-files",
                    Value::list([Value::dict([
                        ("name", Value::from("w.sqlite")),
                        ("path", Value::from("/tmp/w.sqlite")),
                    ])]),
                )],
            ),
        ] {
            let mut ui = app.world_mut().get_mut::<NekoUITree>(tree).unwrap();
            ui.set_var("dialog", dialog);
            for (name, value) in vars {
                ui.set_var(name, value);
            }
            app.update();
            app.update();
            assert!(nodes(&mut app) > closed, "{dialog} adds its panel");
            app.world_mut()
                .get_mut::<NekoUITree>(tree)
                .unwrap()
                .set_var("dialog", "");
            app.update();
            app.update();
            assert_eq!(nodes(&mut app), closed, "{dialog} closes");
        }

        // The tools and the palette, once a world is open.
        let set = |app: &mut App, vars: Vec<(&str, Value)>| {
            let mut ui = app.world_mut().get_mut::<NekoUITree>(tree).unwrap();
            for (name, value) in vars {
                ui.set_var(name, value);
            }
            app.update();
            app.update();
            nodes(app)
        };
        let item = |index: f64, label: &str, fixed: bool, image: Value, swatch: &str| {
            Value::dict([
                ("index", Value::from(index)),
                ("label", Value::from(label)),
                ("fixed", Value::from(fixed)),
                ("icon", image),
                ("swatch", Value::from(swatch)),
            ])
        };
        let groups = |swatch: &str| {
            Value::list([
                Value::dict([
                    ("name", Value::from("terrain")),
                    (
                        "items",
                        Value::list([
                            item(0.0, "Grass", false, Value::from(icon.clone()), ""),
                            item(1.0, "Dirt", false, Value::Null, ""),
                        ]),
                    ),
                ]),
                Value::dict([
                    ("name", Value::from("placement")),
                    (
                        "items",
                        Value::list([item(2.0, "Door", true, Value::from(actor_icon.clone()), "")]),
                    ),
                ]),
                Value::dict([
                    ("name", Value::from("markers")),
                    (
                        "items",
                        Value::list([item(3.0, "Any solid", false, Value::Null, swatch)]),
                    ),
                ]),
            ])
        };
        let open = set(
            &mut app,
            vec![
                ("world-open", Value::from(true)),
                ("palette-groups", groups("any_solid")),
                ("palette-selected", Value::from(1.0)),
            ],
        );
        assert!(open > closed, "the tools and palette show");
        let tip = |image: Value| {
            Value::dict([
                ("label", Value::from("Grass")),
                ("image", image),
                ("image-size", Value::from(Val::Px(160.0))),
                ("max-width", Value::from(Val::Px(220.0))),
                ("right", Value::from(Val::Px(8.0))),
                ("bottom", Value::from(Val::Px(8.0))),
            ])
        };
        let small = set(&mut app, vec![("palette-tooltip", tip(Value::Null))]);
        assert!(small > open, "the palette tooltip shows");
        let large = set(
            &mut app,
            vec![("palette-tooltip", tip(Value::from(icon.clone())))],
        );
        assert_eq!(large, small + 1, "the tooltip shows the enlarged icon");
        // NekoMaid's pointer ignores the tooltip and what is in it, so a
        // tooltip pushed over its icon does not end the hover.
        app.update();
        let tips: Vec<Entity> = app
            .world_mut()
            .query_filtered::<Entity, With<tooltip::EditorTooltip>>()
            .iter(app.world())
            .collect();
        for tip in tips {
            let mut inside = vec![tip];
            let mut index = 0;
            while index < inside.len() {
                if let Some(children) = app.world().get::<Children>(inside[index]) {
                    inside.extend(children.iter());
                }
                index += 1;
            }
            for entity in inside {
                assert!(
                    app.world()
                        .get::<bevy::ui::RelativeCursorPosition>(entity)
                        .is_none(),
                    "a tooltip takes the pointer"
                );
            }
        }
        assert_eq!(set(&mut app, vec![("palette-tooltip", Value::Null)]), open);
        let warning = set(
            &mut app,
            vec![
                ("tool", Value::from("chunk")),
                (
                    "warning-toast",
                    Value::from("Chunk is outside the world limits"),
                ),
            ],
        );
        assert!(warning > closed, "the chunk warning toast shows");
        let cleared = set(
            &mut app,
            vec![
                ("warning-toast", Value::from("")),
                ("tool", Value::from("brush")),
            ],
        );
        assert_eq!(cleared, open, "clearing the warning hides the toast");
        let sliced = set(
            &mut app,
            vec![
                ("slice-enabled", Value::from(true)),
                ("slice-height", Value::from(-3.0)),
            ],
        );
        assert!(sliced > open, "Layer Slice shows its height field");
        set(&mut app, vec![("slice-enabled", Value::from(false))]);
        for icon in [&icon, &actor_icon] {
            assert!(
                app.world_mut()
                    .query::<&ImageNode>()
                    .iter(app.world())
                    .any(|node| &node.image == icon),
                "the palette displays the rendered block or actor image"
            );
        }
        let plain = set(&mut app, vec![("palette-groups", groups(""))]);
        assert_eq!(plain + 1, open, "a marker entry has a color swatch");
        set(&mut app, vec![("palette-groups", groups("any_solid"))]);
        let shape = set(&mut app, vec![("brush", Value::from("sphere"))]);
        assert_eq!(shape, open, "region brushes share the fill settings");
        let select = set(&mut app, vec![("tool-mode", Value::from("select"))]);
        assert!(select < shape, "selection hides the fill settings");
        let combine = set(&mut app, vec![("tool", Value::from("composite"))]);
        assert!(combine < shape, "the composite tool has no fill settings");
        set(
            &mut app,
            vec![
                ("tool", Value::from("brush")),
                ("tool-mode", Value::from("paint")),
                ("brush", Value::from("sphere")),
            ],
        );
        let searched = set(&mut app, vec![("palette-groups", Value::list::<Value>([]))]);
        assert!(searched < shape, "the palette lists only matches");
        set(
            &mut app,
            vec![
                ("world-open", Value::from(false)),
                ("tool", Value::from("brush")),
            ],
        );
        assert_eq!(nodes(&mut app), closed);

        // The save indicator, with its spinner while saving.
        for state in ["saving", "saved", "failed"] {
            let mut ui = app.world_mut().get_mut::<NekoUITree>(tree).unwrap();
            ui.set_var("save-state", state);
            ui.set_var("save-text", "Saving");
            ui.set_var("save-opacity", 1.0);
            app.update();
            app.update();
            assert!(
                nodes(&mut app) > closed,
                "the indicator shows while {state}"
            );
        }
        let saving_nodes = {
            let mut ui = app.world_mut().get_mut::<NekoUITree>(tree).unwrap();
            ui.set_var("save-state", "saving");
            app.update();
            app.update();
            nodes(&mut app)
        };
        app.world_mut()
            .get_mut::<NekoUITree>(tree)
            .unwrap()
            .set_var("save-state", "saved");
        app.update();
        app.update();
        assert!(
            nodes(&mut app) < saving_nodes,
            "the spinner only shows while saving"
        );
        app.world_mut()
            .get_mut::<NekoUITree>(tree)
            .unwrap()
            .set_var("save-state", "");
        app.update();
        app.update();
        assert_eq!(nodes(&mut app), closed);
    }
}
