//! A small house built from shaped blocks: slab walls with brick outside and
//! wallpaper inside, a carpet floor, a roof of thin ramps over gables of
//! narrow ones, some of them mirrored, and windows made of two
//! wooden edges and a glass pane, all flush with the outside of the wall. The
//! door is the placement pack's door fixed actor.
//!
//! Cells that hold more than one piece, such as wall corners, wall bases with
//! carpet and the windows, are composite blocks. A composite block draws its
//! later pieces over earlier ones where their faces meet in the same plane,
//! so the order the pieces go in matters.
//!
//! Controls: Left and Right orbit the camera, Up and Down raise and lower it,
//! and Space takes the roof off or puts it back.

use std::collections::BTreeMap;

use bevy::prelude::*;
use bevy::window::WindowResolution;
use bones_cubed::BonesCubedPlugin;
use bones_cubed::actor::ActorUuid;
use bones_cubed::actor::asset::Actor;
use bones_cubed::block::asset::Block;
use bones_cubed::block::rotation::RotationAxis;
use bones_cubed::block::shape::{
    Edge,
    Ramp,
    RampProfile,
    ShapeProperties,
    Slab,
    with_rotation_bits,
};
use bones_cubed::world::builtin::BuiltinContent;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::fixed_actor::{FixedActorRotation, FixedActorTypes};
use bones_cubed::world::pack::{Pack, PlacementEntry};
use bones_cubed::world::param::BChunkWriter;
use bones_cubed::world::pos::{BlockPos, ChunkPos, LocalPos};
use bones_cubed::world::remesh::RenderedChunk;
use bones_cubed::world::world::BWorld;

/// The house's minimum corner in the chunk: its floor is one block above
/// the ground.
const ORIGIN: IVec3 = IVec3::new(4, 1, 4);
/// The house's size in cells along X and Z.
const WIDTH: i32 = 7;
const DEPTH: i32 = 6;
/// The number of wall cells stacked on each other.
const WALL_HEIGHT: i32 = 3;
/// The cell column the door is in, on the south (−Z) wall.
const DOOR_X: i32 = 3;

fn main() {
    App::new()
        .insert_resource(ClearColor(Color::srgb(0.52, 0.71, 0.86)))
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Bones³ · House".into(),
                resolution: WindowResolution::new(1280, 820),
                ..default()
            }),
            ..default()
        }))
        .add_plugins((BonesCubedPlugin, plugin))
        .add_systems(Update, controls)
        .run();
}

/// Builds the scene. The window and the controls are added by `main`.
pub fn plugin(app: &mut App) {
    app.insert_resource(View {
        angle: -0.6,
        height: 9.0,
        roof: true,
    })
    .add_systems(Startup, setup)
    .add_systems(Update, (load_door, rebuild, place_camera).chain());
}

/// What the camera shows.
#[derive(Resource, Debug, Clone, Copy, PartialEq)]
pub struct View {
    /// The camera's angle around the house, in radians.
    pub angle: f32,
    /// The camera's height above the ground.
    pub height: f32,
    /// Whether the roof is built.
    pub roof: bool,
}

#[derive(Resource)]
struct Blocks {
    air: Handle<Block>,
    grass: Handle<Block>,
    carpet: Handle<Block>,
    wall: Handle<Block>,
    gable: Handle<Block>,
    roof: Handle<Block>,
    beam: Handle<Block>,
    glass: Handle<Block>,
}

impl Blocks {
    fn all(&self) -> [&Handle<Block>; 8] {
        [
            &self.air,
            &self.grass,
            &self.carpet,
            &self.wall,
            &self.gable,
            &self.roof,
            &self.beam,
            &self.glass,
        ]
    }
}

/// The placement pack, which holds the door, until its fixed actors are
/// registered.
#[derive(Resource)]
struct PendingDoor {
    pack: Handle<Pack>,
    door: Handle<Actor>,
}

/// The marker block that places the door fixed actor.
#[derive(Resource)]
struct Door(Handle<Block>);

fn setup(asset_server: Res<AssetServer>, mut commands: Commands) {
    commands.spawn(Camera3d::default());
    commands.spawn((
        DirectionalLight {
            illuminance: 11_000.0,
            shadow_maps_enabled: true,
            ..default()
        },
        Transform::from_xyz(-4.0, 12.0, -7.0).looking_at(Vec3::ZERO, Vec3::Y),
    ));
    commands.spawn((
        Text::new("Left/Right: orbit    Up/Down: camera height    Space: toggle roof"),
        TextFont::from_font_size(18.0),
        Node {
            position_type: PositionType::Absolute,
            left: px(20),
            top: px(16),
            ..default()
        },
    ));
    commands.spawn((BWorld::default(), Visibility::default()));
    commands.insert_resource(Blocks {
        air: asset_server.load("terrain/blocks/air.block"),
        grass: asset_server.load("terrain/blocks/grass.block"),
        carpet: asset_server.load("house/blocks/carpet.block"),
        wall: asset_server.load("house/blocks/brick_wall.block"),
        gable: asset_server.load("house/blocks/brick_gable.block"),
        roof: asset_server.load("house/blocks/roof.block"),
        beam: asset_server.load("house/blocks/wood_edge.block"),
        glass: asset_server.load("house/blocks/glass_pane.block"),
    });
    commands.insert_resource(PendingDoor {
        pack: asset_server.load("placement/placement.pack"),
        door: asset_server.load("placement/actors/door.actor"),
    });
}

/// Registers the placement pack's fixed actors and finds the door's marker
/// block.
fn load_door(
    pending: Option<Res<PendingDoor>>,
    asset_server: Res<AssetServer>,
    packs: Res<Assets<Pack>>,
    actors: Res<Assets<Actor>>,
    mut blocks: ResMut<Assets<Block>>,
    mut fixed_types: ResMut<FixedActorTypes>,
    mut commands: Commands,
) {
    let Some(pending) = pending else {
        return;
    };
    let Some(pack) = packs.get(&pending.pack) else {
        return;
    };
    if !asset_server.is_loaded_with_dependencies(pending.pack.id()) {
        return;
    }
    let Some(choices) = pack.resolve_placement(&actors, &mut blocks, &mut fixed_types) else {
        return;
    };
    let door = choices.into_iter().find_map(|entry| match entry {
        PlacementEntry::Block(block) if fixed_types.actor(&block) == Some(&pending.door) => {
            Some(block)
        }
        _ => None,
    });
    commands.remove_resource::<PendingDoor>();
    commands.insert_resource(Door(door.expect("the placement pack has a door")));
}

fn controls(keys: Res<ButtonInput<KeyCode>>, time: Res<Time>, mut view: ResMut<View>) {
    let step = time.delta_secs();
    if keys.pressed(KeyCode::ArrowLeft) {
        view.angle -= step;
    }
    if keys.pressed(KeyCode::ArrowRight) {
        view.angle += step;
    }
    if keys.pressed(KeyCode::ArrowUp) {
        view.height = (view.height + 6.0 * step).min(20.0);
    }
    if keys.pressed(KeyCode::ArrowDown) {
        view.height = (view.height - 6.0 * step).max(1.5);
    }
    if keys.just_pressed(KeyCode::Space) {
        view.roof = !view.roof;
    }
}

fn place_camera(view: Res<View>, mut camera: Single<&mut Transform, With<Camera3d>>) {
    let center = ORIGIN.as_vec3() + Vec3::new(WIDTH as f32, 3.0, DEPTH as f32) / 2.0;
    let offset = Vec3::new(view.angle.sin(), 0.0, -view.angle.cos()) * 15.0;
    **camera = Transform::from_translation(center + offset + Vec3::Y * view.height)
        .looking_at(center, Vec3::Y);
}

/// Rebuilds the chunk once the blocks have loaded, and whenever the roof is
/// toggled.
fn rebuild(
    view: Res<View>,
    blocks: Res<Blocks>,
    door: Option<Res<Door>>,
    assets: Res<Assets<Block>>,
    builtin: Res<BuiltinContent>,
    world: Single<Entity, With<BWorld>>,
    mut built: Local<Option<(Entity, bool)>>,
    mut commands: Commands,
) {
    let Some(door) = door else {
        return;
    };
    if built.is_some_and(|(_, roof)| roof == view.roof)
        || blocks.all().iter().any(|block| !assets.contains(*block))
    {
        return;
    }
    if let Some((chunk, _)) = built.take() {
        commands.entity(chunk).despawn();
    }
    let mut house = House {
        assets: &assets,
        blocks: &blocks,
        cells: BTreeMap::new(),
    };
    house.build(view.roof);

    let mut chunk = BChunk::new(ChunkPos::default(), blocks.air.clone());
    for x in 0 .. 16 {
        for z in 0 .. 16 {
            chunk.set_block_unchecked(LocalPos::new(x, 0, z), &blocks.grass);
        }
    }
    for (pos, parts) in house.cells {
        let pos = LocalPos::new(pos[0], pos[1], pos[2]);
        match parts.as_slice() {
            [(block, state)] => {
                chunk.set_block_with_state_unchecked(pos, block, *state);
            }
            _ => {
                // A cell with several pieces is a composite block whose state
                // points at its parts in the chunk's composition list.
                let index = chunk
                    .add_composition(parts)
                    .expect("a chunk holds 65536 compositions");
                chunk.set_block_with_state_unchecked(pos, builtin.composite(), index);
            }
        }
    }
    let entity = commands
        .spawn((ChildOf(*world), chunk, RenderedChunk::default()))
        .id();
    // The door actor is a child of the chunk, so it goes when the chunk is
    // rebuilt. Fixed actors need empty cells, so the doorway has no carpet.
    let pos = BlockPos(ORIGIN + IVec3::new(DOOR_X, 0, 0));
    commands.run_system_cached_with(
        place_door,
        (*world, pos, door.0.clone(), blocks.air.clone()),
    );
    *built = Some((entity, view.roof));
}

fn place_door(
    In((world, pos, door, air)): In<(Entity, BlockPos, Handle<Block>, Handle<Block>)>,
    worlds: Query<&BWorld>,
    mut chunks: BChunkWriter,
) {
    let world = worlds.get(world).expect("the world exists");
    // Turned around, the door faces out of the house.
    let placed = chunks.try_place_rotated_fixed_actor(
        world,
        pos,
        &door,
        &air,
        ActorUuid::default(),
        FixedActorRotation::Half,
    );
    assert!(placed.is_some(), "the doorway is empty");
}

/// The pieces of every cell, before they become blocks.
struct House<'a> {
    assets: &'a Assets<Block>,
    blocks: &'a Blocks,
    cells: BTreeMap<[i32; 3], Vec<(Handle<Block>, u16)>>,
}

impl House<'_> {
    /// Adds a piece to a cell, in house coordinates.
    fn put(&mut self, pos: IVec3, block: &Handle<Block>, state: u16) {
        let pos = ORIGIN + pos;
        self.cells
            .entry(pos.to_array())
            .or_default()
            .push((block.clone(), state));
    }

    /// The state of a shape turned so that its local up points along `up`
    /// and its local front (+Z) along `front`.
    fn turned(
        &self,
        block: &Handle<Block>,
        shape: ShapeProperties,
        up: IVec3,
        front: IVec3,
    ) -> u16 {
        let block = self.assets.get(block).expect("the blocks have loaded");
        let state = shape.apply(0);
        (0 .. 24)
            .map(|rotation| with_rotation_bits(state, rotation))
            .find(|&state| {
                let [_, local_up, local_front] = block.basis(state);
                local_up == up && local_front == front
            })
            .expect("a block with full rotation turns every way")
    }

    fn build(&mut self, roof: bool) {
        let blocks = self.blocks;
        // A carpet slab, one eighth thick, on the floor of every cell but the
        // doorway, which the door actor needs empty.
        let carpet = ShapeProperties::Slab(Slab::default()).apply(0);
        for x in 0 .. WIDTH {
            for z in 0 .. DEPTH {
                if (x, z) != (DOOR_X, 0) {
                    self.put(IVec3::new(x, 0, z), &blocks.carpet, carpet);
                }
            }
        }

        // Walls are quarter-block slabs against the outside faces of the edge
        // cells: brick on the outside (the slab's bottom), wallpaper inside.
        // Their front points down so the brick rows lie flat.
        for y in 0 .. WALL_HEIGHT {
            for x in 0 .. WIDTH {
                for z in 0 .. DEPTH {
                    for inward in wall_sides(x, z) {
                        let pos = IVec3::new(x, y, z);
                        if inward == IVec3::Z && x == DOOR_X && y < 2 {
                            continue;
                        }
                        if is_window(pos, inward) {
                            self.window(pos, inward);
                        } else {
                            self.wall(pos, inward);
                        }
                    }
                }
            }
        }

        if roof {
            self.roof();
        }
    }

    fn wall(&mut self, pos: IVec3, inward: IVec3) {
        let blocks = self.blocks;
        let wall = ShapeProperties::Slab(Slab {
            height: 1,
            centered: false,
        });
        let state = self.turned(&blocks.wall, wall, inward, IVec3::NEG_Y);
        self.put(pos, &blocks.wall, state);
    }

    /// A window: a thin glass pane on the outside face of the cell, crossed
    /// by a horizontal and a vertical wooden beam as thick as the wall. The
    /// pane goes into the cell first, so the beams are drawn over it where
    /// their faces share the outside face of the wall.
    ///
    /// An edge runs along its local X axis. Without `face` it lies against
    /// the cell's local −Z face, so local +Z points into the house; `center`
    /// puts it halfway along local Y. The beams differ in which way local X
    /// points: along the wall, or up.
    fn window(&mut self, pos: IVec3, inward: IVec3) {
        let blocks = self.blocks;
        let pane = ShapeProperties::Slab(Slab {
            height: 0,
            centered: false,
        });
        let pane = self.turned(&blocks.glass, pane, inward, IVec3::NEG_Y);
        let beam = ShapeProperties::Edge(Edge {
            thickness: 3,
            face: false,
            center: true,
        });
        let along_wall = inward.cross(IVec3::Y);
        let across = self.turned(&blocks.beam, beam, IVec3::Y, inward);
        let upright = self.turned(&blocks.beam, beam, along_wall, inward);
        self.put(pos, &blocks.glass, pane);
        self.put(pos, &blocks.beam, across);
        self.put(pos, &blocks.beam, upright);
    }

    /// A gable roof whose ridge runs east to west. Each row of thin ramps
    /// climbs one block towards the ridge, and the roof overhangs the walls by
    /// one cell on every side. Wall slabs close the gables under the roof
    /// rows, and narrow brick ramps fill the triangles under the ramps.
    fn roof(&mut self) {
        let blocks = self.blocks;
        // From the floor of the cell to its top, a quarter block thick.
        let ramp = ShapeProperties::Ramp(Ramp {
            profile: RampProfile::Thickness(2),
            ..Ramp::default()
        });
        let north = self.turned(&blocks.roof, ramp, IVec3::Y, IVec3::Z);
        let south = self.turned(&blocks.roof, ramp, IVec3::Y, IVec3::NEG_Z);
        // The gables go in first, so that the roof's wooden edge, which lies
        // in the same plane as the gable's brick, is drawn over it.
        for z in 0 .. DEPTH {
            for y in WALL_HEIGHT .. roof_level(z) {
                self.wall(IVec3::new(0, y, z), IVec3::X);
                self.wall(IVec3::new(WIDTH - 1, y, z), IVec3::NEG_X);
            }
            let front = if z < DEPTH / 2 {
                IVec3::Z
            } else {
                IVec3::NEG_Z
            };
            self.gable(IVec3::new(0, roof_level(z), z), front, IVec3::X);
            self.gable(IVec3::new(WIDTH - 1, roof_level(z), z), front, IVec3::NEG_X);
        }
        for z in -1 ..= DEPTH {
            let level = roof_level(z);
            let state = if z < DEPTH / 2 { north } else { south };
            for x in -1 ..= WIDTH {
                self.put(IVec3::new(x, level, z), &blocks.roof, state);
            }
        }
    }

    /// The top of a gable wall: a ramp as wide as the wall slabs, under the
    /// roof ramp of the cell and climbing the same way. A narrow ramp stands
    /// against its local −X face, which is brick, with wallpaper on its local
    /// +X side. Where its −X face would be inside the house, it is mirrored
    /// east to west, so that it is flush with the wall below and its
    /// wallpaper still faces in.
    ///
    /// It stops an eighth short of the top of the cell, so that its slope
    /// stays inside the roof rather than in the same plane as the roof's top.
    fn gable(&mut self, pos: IVec3, front: IVec3, inward: IVec3) {
        let blocks = self.blocks;
        let gable = ShapeProperties::Ramp(Ramp {
            start: 0,
            end: Ramp::MAX_HEIGHT - 1,
            profile: RampProfile::Width(2),
        });
        let mut state = self.turned(&blocks.gable, gable, IVec3::Y, front);
        let block = self
            .assets
            .get(&blocks.gable)
            .expect("the blocks have loaded");
        if block.basis(state)[0] != inward {
            state = block.mirror(state, RotationAxis::X);
        }
        self.put(pos, &blocks.gable, state);
    }
}

/// The directions pointing into the house from the outside faces of a cell.
/// Corner cells have two.
fn wall_sides(x: i32, z: i32) -> Vec<IVec3> {
    let mut sides = Vec::new();
    if x == 0 {
        sides.push(IVec3::X);
    }
    if x == WIDTH - 1 {
        sides.push(IVec3::NEG_X);
    }
    if z == 0 {
        sides.push(IVec3::Z);
    }
    if z == DEPTH - 1 {
        sides.push(IVec3::NEG_Z);
    }
    sides
}

/// Windows sit in the middle row of wall cells, away from corners and the
/// door.
fn is_window(pos: IVec3, inward: IVec3) -> bool {
    if pos.y != 1 {
        return false;
    }
    match inward {
        IVec3::X | IVec3::NEG_X => pos.z == 2 || pos.z == 3,
        IVec3::Z => pos.x == 1 || pos.x == WIDTH - 2,
        _ => pos.x == 2 || pos.x == WIDTH - 3,
    }
}

/// The height of the roof row above cell row `z`, in house coordinates.
fn roof_level(z: i32) -> i32 {
    let from_edge = z.min(DEPTH - 1 - z);
    WALL_HEIGHT + from_edge
}
