use std::thread;
use std::time::{Duration, Instant};

use bevy::asset::AssetPlugin;
use bevy::image::{CompressedImageFormats, ImageLoader};
use bevy::mesh::skinning::SkinnedMesh;
use bevy::mesh::{MeshPlugin, VertexAttributeValues};
use bevy::prelude::*;
use bevy::time::TimeUpdateStrategy;
use bones_cubed::actor::ActorPlugin;
use bones_cubed::actor::anim::ActorAnimation;
use bones_cubed::actor::asset::Actor;
use bones_cubed::actor::blockbench::BlockbenchModel;
use bones_cubed::actor::scene::{
    ActorAppearance, ActorBoneEdit, ActorInstance, ActorTextureOverlay, BoneEditMode,
};

#[test]
fn proto_shares_assets_and_blends_through_instance_edits() {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        AssetPlugin {
            file_path: format!("{}/assets", env!("CARGO_MANIFEST_DIR")),
            ..default()
        },
        ImagePlugin::default(),
        MeshPlugin,
        ActorPlugin,
    ))
    .init_asset::<StandardMaterial>()
    .register_asset_loader(ImageLoader::new(CompressedImageFormats::empty()))
    .insert_resource(TimeUpdateStrategy::ManualDuration(Duration::from_millis(
        50,
    )));
    let world = app.world_mut();
    let server = world.resource::<AssetServer>();
    let proto = server.load("actors/proto.actor");
    let parts = server.load("actors/proto-parts.bbmodel");
    let overlay = ActorTextureOverlay {
        texture_slot: 0,
        image: server.load("actors/proto-tattoo.png"),
    };
    let base = world.spawn(ActorInstance(proto.clone())).id();
    let tattoo = world
        .spawn((
            ActorInstance(proto.clone()),
            ActorAppearance {
                overlays: vec![overlay.clone()],
                ..default()
            },
        ))
        .id();
    let hat = world
        .spawn((
            ActorInstance(proto.clone()),
            ActorAppearance {
                overlays: vec![overlay],
                bone_edits: vec![ActorBoneEdit {
                    target: "head".into(),
                    model: parts.clone(),
                    source_group: "hat".into(),
                    mode: BoneEditMode::Extend,
                    offset: Transform::IDENTITY,
                }],
            },
        ))
        .id();
    let mut walk = ActorAnimation::default();
    walk.play("walk").repeat();
    let robot = world
        .spawn((
            ActorInstance(proto.clone()),
            walk,
            ActorAppearance {
                bone_edits: vec![ActorBoneEdit {
                    target: "right arm".into(),
                    model: parts,
                    source_group: "right arm".into(),
                    mode: BoneEditMode::Replace,
                    offset: Transform::IDENTITY,
                }],
                ..default()
            },
        ))
        .id();

    let start = Instant::now();
    let actors = [base, tattoo, hat, robot];
    let roots = loop {
        app.update();
        if let Some(roots) = actors
            .map(|entity| render_root(app.world(), entity))
            .into_iter()
            .collect::<Option<Vec<_>>>()
        {
            break roots;
        }
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "actor assets did not finish loading"
        );
        thread::sleep(Duration::from_millis(2));
    };
    let [base_root, tattoo_root, hat_root, robot_root] = roots.as_slice() else {
        unreachable!()
    };
    let world = app.world();
    let models = world.resource::<Assets<BlockbenchModel>>();
    let model = models
        .get(
            world
                .resource::<Assets<Actor>>()
                .get(&proto)
                .unwrap()
                .model(),
        )
        .unwrap();
    assert_eq!(
        model
            .clips()
            .iter()
            .map(|clip| clip.name())
            .collect::<Vec<_>>(),
        ["idle", "walk"]
    );
    let neck_index = model
        .joints()
        .iter()
        .position(|joint| joint.name == "neck")
        .unwrap();
    let mut pose = Vec::new();
    assert!(model.sample_animation("walk", 0.0, &mut pose));
    let rotation = pose[neck_index].rotation;
    model.sample_animation("walk", 0.125, &mut pose);
    assert!(!rotation.abs_diff_eq(pose[neck_index].rotation, 1e-3));

    let mesh_at = |root| world.get::<Mesh3d>(root).unwrap().0.id();
    assert_eq!(mesh_at(*base_root), mesh_at(*tattoo_root));
    assert_ne!(mesh_at(*base_root), mesh_at(*hat_root));
    assert_ne!(mesh_at(*robot_root), mesh_at(*hat_root));
    let atlas_at = |root| {
        let material = &world
            .get::<MeshMaterial3d<StandardMaterial>>(root)
            .unwrap()
            .0;
        world
            .resource::<Assets<StandardMaterial>>()
            .get(material)
            .unwrap()
            .base_color_texture
            .as_ref()
            .unwrap()
            .id()
    };
    let images = world.resource::<Assets<Image>>();
    let base_atlas = images.get(atlas_at(*base_root)).unwrap();
    let tattoo_atlas = images.get(atlas_at(*tattoo_root)).unwrap();
    assert_eq!(base_atlas.size(), tattoo_atlas.size());
    assert_ne!(base_atlas.data, tattoo_atlas.data);

    let skin = world.get::<SkinnedMesh>(*robot_root).unwrap();
    let forearms = skin
        .joints
        .iter()
        .enumerate()
        .filter_map(|(index, &entity)| {
            (world.get::<Name>(entity).unwrap().as_str() == "right forearm")
                .then_some((index, entity))
        })
        .collect::<Vec<_>>();
    assert_eq!(forearms.len(), 2);
    let mesh = world
        .resource::<Assets<Mesh>>()
        .get(mesh_at(*robot_root))
        .unwrap();
    let Some(VertexAttributeValues::Uint16x4(indices)) =
        mesh.attribute(Mesh::ATTRIBUTE_JOINT_INDEX)
    else {
        panic!("actor mesh is missing its joint indices");
    };
    assert!(
        !indices
            .iter()
            .any(|index| usize::from(index[0]) == forearms[0].0)
    );
    assert!(
        indices
            .iter()
            .any(|index| usize::from(index[0]) == forearms[1].0)
    );
    assert_eq!(
        world.get::<ActorAnimation>(robot).unwrap().playing(),
        "walk"
    );

    let head_joint = named_joint(world, *base_root, "neck");
    let before = world.get::<Transform>(head_joint).unwrap().rotation;
    app.world_mut()
        .get_mut::<ActorAnimation>(base)
        .unwrap()
        .play("walk")
        .repeat()
        .transition_time(Duration::from_millis(400));
    app.update();
    let rotation_at_neck = |app: &App| app.world().get::<Transform>(head_joint).unwrap().rotation;
    assert!(rotation_at_neck(&app).abs_diff_eq(before, 1e-5));
    app.update();
    let midway = rotation_at_neck(&app);
    app.world_mut()
        .get_mut::<ActorAnimation>(base)
        .unwrap()
        .play("idle")
        .repeat()
        .transition_time(Duration::from_millis(400));
    app.update();
    assert!(rotation_at_neck(&app).abs_diff_eq(midway, 1e-5));
    assert_eq!(
        app.world().get::<ActorAnimation>(base).unwrap().playing(),
        "idle"
    );

    let former_robot = *robot_root;
    app.world_mut()
        .entity_mut(robot)
        .remove::<ActorAppearance>();
    app.update();
    let world = app.world();
    assert!(world.get_entity(former_robot).is_err());
    let updated_robot = render_root(world, robot).unwrap();
    assert_eq!(
        world.get::<Mesh3d>(updated_robot),
        world.get::<Mesh3d>(*base_root)
    );
    assert_eq!(
        world.get::<ActorAnimation>(robot).unwrap().playing(),
        "walk"
    );
}

fn render_root(world: &World, actor: Entity) -> Option<Entity> {
    let mut renderers = world
        .get::<Children>(actor)?
        .iter()
        .filter(|&child| world.get::<Mesh3d>(child).is_some());
    let root = renderers.next()?;
    assert!(
        renderers.next().is_none(),
        "actor has multiple render meshes"
    );
    Some(root)
}

fn named_joint(world: &World, root: Entity, name: &str) -> Entity {
    world
        .get::<SkinnedMesh>(root)
        .unwrap()
        .joints
        .iter()
        .copied()
        .find(|&entity| world.get::<Name>(entity).unwrap().as_str() == name)
        .unwrap()
}
