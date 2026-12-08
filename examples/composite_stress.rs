//! A benchmark for composite blocks: one chunk with a grass floor and 1024
//! composite blocks scattered above it, each a seeded random stack of two to
//! five shaped blocks with random sizes and orientations.
//!
//! Every frame, one grass block is removed or put back, so the chunk is
//! remeshed every frame. Every ten seconds the composite blocks are scattered
//! again with the next seed: seed 1, seed 2, seed 3, and so on.
//!
//! The run lasts one minute, then prints the average frame rate and the
//! average time spent in the chunk mesher, and exits. Build it in release
//! mode:
//!
//! ```sh
//! cargo run --release --example composite_stress -- --cache latest-256
//! ```
//!
//! `--cache` sets the [`CompositeCacheSettings`]: `none`, `latest-256`,
//! `complex-256`, `latest-512`, `complex-512` or `all-1024`. `--seconds`
//! changes the length of the run.

use std::f32::consts::FRAC_PI_4;
use std::time::{Duration, Instant};

use bevy::prelude::*;
use bevy::window::{PresentMode, WindowResolution};
use bevy::winit::{UpdateMode, WinitSettings};
use bones_cubed::BonesCubedPlugin;
use bones_cubed::block::asset::Block;
use bones_cubed::block::rotation::MIRRORED;
use bones_cubed::block::shape::with_property_bits;
use bones_cubed::world::WorldSystemSets;
use bones_cubed::world::builtin::BuiltinContent;
use bones_cubed::world::chunk::BChunk;
use bones_cubed::world::param::BChunkWriter;
use bones_cubed::world::pos::{ChunkPos, LocalPos};
use bones_cubed::world::remesh::{CacheKeep, CompositeCacheSettings, RenderedChunk};
use bones_cubed::world::world::BWorld;

/// How many composite blocks the chunk holds.
const COMPOSITES: usize = 1024;
/// How long each seed's layout stays before the next one.
const RESEED_EVERY: Duration = Duration::from_secs(10);

/// The shaped blocks the composites are made of: every shape, in four
/// tilesets.
const SHAPES: [&str; 12] = [
    "terrain/blocks/dirt_slab.block",
    "terrain/blocks/dirt_ramp.block",
    "terrain/blocks/dirt_edge.block",
    "terrain/blocks/dirt_corner.block",
    "terrain/blocks/dirt_stairs.block",
    "house/blocks/brick_wall.block",
    "house/blocks/brick_gable.block",
    "house/blocks/roof.block",
    "house/blocks/wood_edge.block",
    "house/blocks/wood_slab.block",
    "house/blocks/carpet.block",
    "house/blocks/glass_pane.block",
];

fn main() {
    let (mode, cache, seconds) = arguments();
    App::new()
        .insert_resource(ClearColor(Color::srgb(0.52, 0.71, 0.86)))
        // Draw as fast as possible, focused or not.
        .insert_resource(WinitSettings {
            focused_mode: UpdateMode::Continuous,
            unfocused_mode: UpdateMode::Continuous,
        })
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "Bones³ · Composite stress".into(),
                resolution: WindowResolution::new(1280, 720),
                present_mode: PresentMode::AutoNoVsync,
                ..default()
            }),
            ..default()
        }))
        .add_plugins(BonesCubedPlugin)
        .insert_resource(cache)
        .insert_resource(Run {
            mode,
            length: Duration::from_secs_f32(seconds),
            ..default()
        })
        .add_systems(Startup, setup)
        .add_systems(Update, (scatter, toggle_grass).chain())
        .add_systems(
            Update,
            (
                start_remesh_timer.before(WorldSystemSets::RemeshChunks),
                stop_remesh_timer.after(WorldSystemSets::RemeshChunks),
            ),
        )
        .add_systems(Last, count_frame)
        .run();
}

/// Reads `--cache` and `--seconds`.
fn arguments() -> (String, CompositeCacheSettings, f32) {
    let mut mode = String::from("none");
    let mut seconds = 60.0;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--cache" => mode = args.next().expect("--cache needs a mode"),
            "--seconds" => {
                seconds = args
                    .next()
                    .and_then(|s| s.parse().ok())
                    .expect("--seconds needs a number")
            }
            other => panic!("unknown argument {other}"),
        }
    }
    let (capacity, keep) = match mode.as_str() {
        "none" => (0, CacheKeep::Latest),
        "latest-256" => (256, CacheKeep::Latest),
        "complex-256" => (256, CacheKeep::MostComplex),
        "latest-512" => (512, CacheKeep::Latest),
        "complex-512" => (512, CacheKeep::MostComplex),
        "all-1024" => (1024, CacheKeep::Latest),
        other => panic!("unknown cache mode {other}"),
    };
    (mode, CompositeCacheSettings { capacity, keep }, seconds)
}

#[derive(Resource)]
struct Blocks {
    air: Handle<Block>,
    grass: Handle<Block>,
    shapes: Vec<Handle<Block>>,
}

/// The state of the benchmark run.
#[derive(Resource, Default)]
struct Run {
    mode: String,
    length: Duration,
    /// When the first layout was meshed and the measurement began.
    started: Option<Instant>,
    /// The seed of the current layout.
    seed: u64,
    chunk: Option<Entity>,
    /// The next grass block to toggle.
    toggle: u32,
    frames: u64,
    remesh_started: Option<Instant>,
    remesh_time: Duration,
    remeshes: u64,
}

fn setup(asset_server: Res<AssetServer>, mut commands: Commands) {
    commands.spawn((
        Camera3d::default(),
        Transform::from_xyz(-6.0, 20.0, -6.0).looking_at(Vec3::new(8.0, 4.0, 8.0), Vec3::Y),
    ));
    commands.spawn((
        DirectionalLight {
            illuminance: 15_000.,
            ..default()
        },
        Transform::from_rotation(Quat::from_euler(EulerRot::ZYX, 0.0, FRAC_PI_4, -FRAC_PI_4)),
    ));
    commands.spawn((BWorld::default(), Visibility::default()));
    commands.insert_resource(Blocks {
        air: asset_server.load("terrain/blocks/air.block"),
        grass: asset_server.load("terrain/blocks/grass.block"),
        shapes: SHAPES.iter().map(|path| asset_server.load(*path)).collect(),
    });
}

/// SplitMix64: a small, seeded random number generator.
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

/// Builds the chunk for the first seed once the blocks load, and again with
/// the next seed every ten seconds.
fn scatter(
    blocks: Res<Blocks>,
    assets: Res<Assets<Block>>,
    builtin: Res<BuiltinContent>,
    world: Single<Entity, With<BWorld>>,
    mut run: ResMut<Run>,
    mut commands: Commands,
) {
    let due = match run.started {
        None => {
            let loaded = std::iter::once(&blocks.air)
                .chain([&blocks.grass])
                .chain(&blocks.shapes)
                .all(|block| assets.contains(block));
            loaded && run.chunk.is_none()
        }
        Some(started) => started.elapsed() >= RESEED_EVERY * run.seed as u32,
    };
    if !due {
        return;
    }
    run.seed += 1;
    let mut random = Random(run.seed);

    let mut chunk = BChunk::new(ChunkPos::default(), blocks.air.clone());
    for x in 0 .. 16 {
        for z in 0 .. 16 {
            chunk.set_block_unchecked(LocalPos::new(x, 0, z), &blocks.grass);
        }
    }
    // Shuffle the cells above the floor and fill the first 1024.
    let mut cells: Vec<LocalPos> = (1 .. 16)
        .flat_map(|y| (0 .. 16).flat_map(move |z| (0 .. 16).map(move |x| LocalPos::new(x, y, z))))
        .collect();
    for i in (1 .. cells.len()).rev() {
        cells.swap(i, random.below(i as u64 + 1) as usize);
    }
    for &pos in &cells[.. COMPOSITES] {
        let count = 2 + random.below(4) as usize;
        let parts = (0 .. count)
            .map(|_| {
                let block = blocks.shapes[random.below(SHAPES.len() as u64) as usize].clone();
                let rotation = random.below(24) as u16 | (random.below(2) as u16 * MIRRORED);
                let state = with_property_bits(rotation, random.below(1 << 10) as u16);
                (block, state)
            })
            .collect();
        let index = chunk
            .add_composition(parts)
            .expect("a chunk holds 65536 compositions");
        chunk.set_block_with_state_unchecked(pos, builtin.composite(), index);
    }

    if let Some(old) = run.chunk.take() {
        commands.entity(old).despawn();
    }
    run.chunk = Some(
        commands
            .spawn((ChildOf(*world), chunk, RenderedChunk::default()))
            .id(),
    );
    if run.started.is_none() {
        run.started = Some(Instant::now());
    }
    info!("Scattered composite blocks with seed {}", run.seed);
}

/// Removes or puts back one grass block, so the chunk remeshes every frame.
fn toggle_grass(blocks: Res<Blocks>, mut run: ResMut<Run>, mut writer: BChunkWriter) {
    let Some(entity) = run.chunk else {
        return;
    };
    let Ok(mut chunk) = writer.chunk_mut(entity) else {
        return;
    };
    let index = run.toggle % 256;
    let pos = LocalPos::new((index % 16) as i32, 0, (index / 16) as i32);
    let block = if chunk.get_block(pos) == &blocks.grass {
        &blocks.air
    } else {
        &blocks.grass
    };
    chunk.set_block(pos, block);
    run.toggle += 1;
}

fn start_remesh_timer(mut run: ResMut<Run>) {
    run.remesh_started = Some(Instant::now());
}

fn stop_remesh_timer(mut run: ResMut<Run>) {
    if let (Some(start), Some(_)) = (run.remesh_started.take(), run.started) {
        run.remesh_time += start.elapsed();
        run.remeshes += 1;
    }
}

/// Counts frames, and prints the results and exits when the run is over.
fn count_frame(mut run: ResMut<Run>, mut exit: MessageWriter<AppExit>) {
    let Some(started) = run.started else {
        return;
    };
    run.frames += 1;
    let elapsed = started.elapsed();
    if elapsed < run.length {
        return;
    }
    let seconds = elapsed.as_secs_f64();
    let mesher = run.remesh_time.as_secs_f64() * 1000.0 / run.remeshes.max(1) as f64;
    println!(
        "composite_stress cache={} seeds={} frames={} seconds={seconds:.1} avg_fps={:.2} \
         avg_mesher_ms={mesher:.2}",
        run.mode,
        run.seed,
        run.frames,
        run.frames as f64 / seconds,
    );
    exit.write(AppExit::Success);
}
