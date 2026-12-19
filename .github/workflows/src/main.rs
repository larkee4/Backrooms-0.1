#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// BACKROOMS: Lost Levels — an original backrooms-style horror game (Rust + Bevy 0.14)
//
// Controls: WASD move | Shift run | Mouse look | F flashlight | V third person
//           R restart after death/win | Esc release mouse, click to grab again
//
// Goal: find the green exit door on every level. Avoid the monsters.

use bevy::audio::Volume;
use bevy::input::mouse::MouseMotion;
use bevy::pbr::{FogFalloff, FogSettings};
use bevy::prelude::*;
use bevy::render::render_asset::RenderAssetUsages;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::window::{CursorGrabMode, PrimaryWindow};
use rand::seq::SliceRandom;
use rand::Rng;
use std::collections::VecDeque;

const CELL: f32 = 4.0;
const WALL_H: f32 = 3.6;
const EYE: f32 = 1.65;
const LEVELS: usize = 3;
const DIRS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

// ---------------------------------------------------------------- themes ---

struct Theme {
    name: &'static str,
    wall: [i32; 3],
    floor: [i32; 3],
    ceil: [i32; 3],
    fog: Color,
    fog_end: f32,
    ambient: f32,
    size: usize, // must be odd
    tall: usize,
    crawlers: usize,
    light_step: i32,
    light_rgb: [f32; 3],
    light_power: f32,
    speed: f32,
}

fn theme(level: usize) -> Theme {
    match level {
        0 => Theme {
            name: "LEVEL 0 - The Yellow Halls",
            wall: [201, 184, 92],
            floor: [120, 100, 60],
            ceil: [190, 185, 160],
            fog: Color::srgb(0.40, 0.36, 0.18),
            fog_end: 42.0,
            ambient: 380.0,
            size: 25,
            tall: 1,
            crawlers: 1,
            light_step: 4,
            light_rgb: [1.0, 0.96, 0.8],
            light_power: 220_000.0,
            speed: 1.0,
        },
        1 => Theme {
            name: "LEVEL 1 - Concrete Basement",
            wall: [120, 122, 125],
            floor: [70, 70, 72],
            ceil: [95, 95, 98],
            fog: Color::srgb(0.03, 0.04, 0.05),
            fog_end: 24.0,
            ambient: 130.0,
            size: 29,
            tall: 2,
            crawlers: 1,
            light_step: 8,
            light_rgb: [0.8, 0.9, 1.0],
            light_power: 90_000.0,
            speed: 1.1,
        },
        _ => Theme {
            name: "LEVEL 2 - Rust Tunnels",
            wall: [110, 50, 35],
            floor: [40, 30, 28],
            ceil: [50, 40, 38],
            fog: Color::srgb(0.05, 0.01, 0.01),
            fog_end: 19.0,
            ambient: 70.0,
            size: 33,
            tall: 2,
            crawlers: 3,
            light_step: 6,
            light_rgb: [1.0, 0.2, 0.15],
            light_power: 70_000.0,
            speed: 1.2,
        },
    }
}

// ------------------------------------------------------------- resources ---

#[derive(Resource)]
struct Game {
    level: usize,
    dead: bool,
    won: bool,
    load: bool,
    third: bool,
}

#[derive(Resource, Default)]
struct Level {
    n: usize,
    walls: Vec<bool>,
    start: (i32, i32),
    exit: (i32, i32),
}

#[derive(Resource, Default)]
struct Flow {
    dist: Vec<i32>,
    timer: f32,
}

impl Flow {
    fn at(&self, level: &Level, x: i32, y: i32) -> i32 {
        if x < 0 || y < 0 || x as usize >= level.n || y as usize >= level.n {
            return 9999;
        }
        match self.dist.get(y as usize * level.n + x as usize) {
            Some(&v) if v >= 0 => v,
            _ => 9999,
        }
    }
}

impl Level {
    fn generate(l: usize) -> Self {
        let n = theme(l).size;
        let mut rng = rand::thread_rng();
        let mut walls = vec![true; n * n];

        // Recursive-backtracker maze on odd cells.
        let mut stack = vec![(1usize, 1usize)];
        walls[n + 1] = false;
        while let Some(&(x, y)) = stack.last() {
            let mut nb = vec![];
            for (dx, dy) in [(2i32, 0i32), (-2, 0), (0, 2), (0, -2)] {
                let nx = x as i32 + dx;
                let ny = y as i32 + dy;
                if nx > 0
                    && ny > 0
                    && nx < n as i32 - 1
                    && ny < n as i32 - 1
                    && walls[ny as usize * n + nx as usize]
                {
                    nb.push((nx, ny, dx, dy));
                }
            }
            if nb.is_empty() {
                stack.pop();
                continue;
            }
            let &(nx, ny, dx, dy) = nb.choose(&mut rng).unwrap();
            walls[(y as i32 + dy / 2) as usize * n + (x as i32 + dx / 2) as usize] = false;
            walls[ny as usize * n + nx as usize] = false;
            stack.push((nx as usize, ny as usize));
        }

        // Open some walls to make loops (so you can run in circles).
        for _ in 0..(n * n / 6) {
            let x = rng.gen_range(1..n - 1);
            let y = rng.gen_range(1..n - 1);
            if !walls[y * n + x] {
                continue;
            }
            let h = !walls[y * n + x - 1] && !walls[y * n + x + 1];
            let v = !walls[(y - 1) * n + x] && !walls[(y + 1) * n + x];
            if h || v {
                walls[y * n + x] = false;
            }
        }

        // Carve a few bigger "rooms".
        for _ in 0..(n / 4) {
            let rx = rng.gen_range(1..n - 4);
            let ry = rng.gen_range(1..n - 4);
            let rw = rng.gen_range(2..5);
            let rh = rng.gen_range(2..5);
            for y in ry..(ry + rh).min(n - 1) {
                for x in rx..(rx + rw).min(n - 1) {
                    walls[y * n + x] = false;
                }
            }
        }

        let mut level = Level {
            n,
            walls,
            start: (1, 1),
            exit: (1, 1),
        };
        let d = level.bfs(level.start);
        let mut best = 0;
        for j in 0..n {
            for i in 0..n {
                if d[j * n + i] > best {
                    best = d[j * n + i];
                    level.exit = (i as i32, j as i32);
                }
            }
        }
        level
    }

    fn open(&self, i: i32, j: i32) -> bool {
        i >= 0
            && j >= 0
            && (i as usize) < self.n
            && (j as usize) < self.n
            && !self.walls[j as usize * self.n + i as usize]
    }

    fn center(&self, i: i32, j: i32) -> Vec3 {
        Vec3::new((i as f32 + 0.5) * CELL, 0.0, (j as f32 + 0.5) * CELL)
    }

    fn cell_of(&self, p: Vec3) -> (i32, i32) {
        ((p.x / CELL).floor() as i32, (p.z / CELL).floor() as i32)
    }

    fn blocked(&self, x: f32, z: f32, r: f32) -> bool {
        for (ox, oz) in [(-r, -r), (r, -r), (-r, r), (r, r)] {
            let (i, j) = self.cell_of(Vec3::new(x + ox, 0.0, z + oz));
            if !self.open(i, j) {
                return true;
            }
        }
        false
    }

    fn bfs(&self, from: (i32, i32)) -> Vec<i32> {
        let mut d = vec![-1; self.n * self.n];
        if !self.open(from.0, from.1) {
            return d;
        }
        let mut q = VecDeque::new();
        d[from.1 as usize * self.n + from.0 as usize] = 0;
        q.push_back(from);
        while let Some((x, y)) = q.pop_front() {
            let cd = d[y as usize * self.n + x as usize];
            for (dx, dy) in DIRS {
                let (nx, ny) = (x + dx, y + dy);
                if self.open(nx, ny) {
                    let idx = ny as usize * self.n + nx as usize;
                    if d[idx] < 0 {
                        d[idx] = cd + 1;
                        q.push_back((nx, ny));
                    }
                }
            }
        }
        d
    }
}

// ------------------------------------------------------------ components ---

#[derive(Component)]
struct LevelEntity;

#[derive(Component)]
struct Player {
    pos: Vec3,
    yaw: f32,
    pitch: f32,
    stamina: f32,
    exhausted: bool,
    sprinting: bool,
    moving: bool,
    bob: f32,
    last_step: i32,
}

#[derive(Component)]
struct Torch;
#[derive(Component)]
struct Heartbeat;

#[derive(Resource)]
struct Sounds {
    hum: Handle<AudioSource>,
    step: Handle<AudioSource>,
    heart: Handle<AudioSource>,
    scream: Handle<AudioSource>,
    growl: Handle<AudioSource>,
    chime: Handle<AudioSource>,
}
#[derive(Component)]
struct Body;
#[derive(Component)]
struct Limb(f32);
#[derive(Component)]
struct HudTop;
#[derive(Component)]
struct HudCenter;

#[derive(Component)]
struct Monster {
    target: Vec3,
    prev: (i32, i32),
    chasing: bool,
    walk: f32,
    run: f32,
    detect: f32,
}

// --------------------------------------------------------------- helpers ---

fn make_tex(base: [i32; 3], kind: u8) -> Image {
    let (w, h) = (64u32, 64u32);
    let mut data = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let hash = (x.wrapping_mul(73856093) ^ y.wrapping_mul(19349663)).wrapping_mul(2654435761) >> 28;
            let noise = hash as i32 - 8;
            let mut off = noise;
            match kind {
                0 => {
                    // wallpaper stripes
                    if (x / 8) % 2 == 0 {
                        off -= 14;
                    }
                    if y % 32 < 2 {
                        off -= 6;
                    }
                }
                1 => off = noise * 2, // carpet / concrete grain
                2 => {
                    // ceiling tile edges
                    if x < 2 || y < 2 || x > 61 || y > 61 {
                        off -= 40;
                    }
                }
                _ => {}
            }
            for c in 0..3 {
                data.push((base[c] + off).clamp(0, 255) as u8);
            }
            data.push(255);
        }
    }
    Image::new(
        Extent3d {
            width: w,
            height: h,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        data,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::default(),
    )
}

fn textured(
    mats: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    base: [i32; 3],
    kind: u8,
) -> Handle<StandardMaterial> {
    mats.add(StandardMaterial {
        base_color_texture: Some(images.add(make_tex(base, kind))),
        perceptual_roughness: 0.95,
        ..default()
    })
}

fn color_mat(mats: &mut Assets<StandardMaterial>, c: Color) -> Handle<StandardMaterial> {
    mats.add(StandardMaterial {
        base_color: c,
        perceptual_roughness: 0.9,
        ..default()
    })
}

fn part(c: &mut ChildBuilder, mesh: Handle<Mesh>, mat: &Handle<StandardMaterial>, pos: Vec3) {
    c.spawn(PbrBundle {
        mesh,
        material: mat.clone(),
        transform: Transform::from_translation(pos),
        ..default()
    });
}

fn solid(commands: &mut Commands, mesh: &Handle<Mesh>, mat: &Handle<StandardMaterial>, pos: Vec3) {
    commands.spawn((
        PbrBundle {
            mesh: mesh.clone(),
            material: mat.clone(),
            transform: Transform::from_translation(pos),
            ..default()
        },
        LevelEntity,
    ));
}

// ----------------------------------------------------------------- setup ---

fn main() {
    App::new()
        .add_plugins(DefaultPlugins.set(WindowPlugin {
            primary_window: Some(Window {
                title: "BACKROOMS: Lost Levels".into(),
                ..default()
            }),
            ..default()
        }))
        .insert_resource(ClearColor(Color::BLACK))
        .insert_resource(AmbientLight {
            color: Color::WHITE,
            brightness: 300.0,
        })
        .insert_resource(Game {
            level: 0,
            dead: false,
            won: false,
            load: true,
            third: false,
        })
        .init_resource::<Level>()
        .init_resource::<Flow>()
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                load_level,
                cursor_and_keys,
                mouse_look,
                player_move,
                camera_update,
                body_update,
                flow_update,
                monster_ai,
                sound_events,
                hud,
            )
                .chain(),
        )
        .run();
}

fn setup(
    mut commands: Commands,
    mut meshes: ResMut<Assets<Mesh>>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    mut audio: ResMut<Assets<AudioSource>>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
) {
    // Procedurally generated sounds (no audio files needed)
    let sounds = make_sounds(&mut audio);
    commands.spawn(AudioBundle {
        source: sounds.hum.clone(),
        settings: PlaybackSettings::LOOP.with_volume(Volume::new(0.35)),
    });
    commands.spawn((
        AudioBundle {
            source: sounds.heart.clone(),
            settings: PlaybackSettings::LOOP.paused(),
        },
        Heartbeat,
    ));
    commands.insert_resource(sounds);

    if let Ok(mut w) = windows.get_single_mut() {
        w.cursor.grab_mode = CursorGrabMode::Locked;
        w.cursor.visible = false;
    }

    // Player camera + flashlight
    commands
        .spawn((
            Camera3dBundle {
                projection: Projection::Perspective(PerspectiveProjection {
                    fov: 1.25,
                    ..default()
                }),
                ..default()
            },
            FogSettings {
                color: Color::BLACK,
                falloff: FogFalloff::Linear {
                    start: 2.0,
                    end: 30.0,
                },
                ..default()
            },
            Player {
                pos: Vec3::ZERO,
                yaw: 0.0,
                pitch: 0.0,
                stamina: 1.0,
                exhausted: false,
                sprinting: false,
                moving: false,
                bob: 0.0,
                last_step: 0,
            },
        ))
        .with_children(|c| {
            c.spawn((
                SpotLightBundle {
                    spot_light: SpotLight {
                        intensity: 900_000.0,
                        range: 35.0,
                        outer_angle: 0.55,
                        inner_angle: 0.25,
                        ..default()
                    },
                    ..default()
                },
                Torch,
            ));
        });

    // ---- Player body model: a man in a black suit (visible in 3rd person) ----
    let suit = color_mat(&mut mats, Color::srgb(0.04, 0.04, 0.06));
    let shirt = color_mat(&mut mats, Color::srgb(0.92, 0.92, 0.9));
    let tie = color_mat(&mut mats, Color::srgb(0.55, 0.04, 0.04));
    let skin = color_mat(&mut mats, Color::srgb(0.85, 0.68, 0.55));
    let hair = color_mat(&mut mats, Color::srgb(0.08, 0.05, 0.03));
    let shoe = color_mat(&mut mats, Color::srgb(0.02, 0.02, 0.02));

    commands
        .spawn((SpatialBundle::from_transform(Transform::default()), Body))
        .with_children(|c| {
            part(c, meshes.add(Cuboid::new(0.5, 0.7, 0.26)), &suit, Vec3::new(0.0, 1.15, 0.0));
            part(c, meshes.add(Cuboid::new(0.16, 0.5, 0.01)), &shirt, Vec3::new(0.0, 1.2, -0.135));
            part(c, meshes.add(Cuboid::new(0.07, 0.42, 0.012)), &tie, Vec3::new(0.0, 1.15, -0.142));
            part(c, meshes.add(Sphere::new(0.14)), &skin, Vec3::new(0.0, 1.7, 0.0));
            part(c, meshes.add(Cuboid::new(0.28, 0.08, 0.26)), &hair, Vec3::new(0.0, 1.82, 0.02));
            for s in [-1.0f32, 1.0] {
                // legs (pivot at hip)
                c.spawn((
                    SpatialBundle::from_transform(Transform::from_xyz(0.12 * s, 0.8, 0.0)),
                    Limb(s),
                ))
                .with_children(|l| {
                    part(l, meshes.add(Cuboid::new(0.2, 0.8, 0.22)), &suit, Vec3::new(0.0, -0.4, 0.0));
                    part(l, meshes.add(Cuboid::new(0.21, 0.08, 0.32)), &shoe, Vec3::new(0.0, -0.78, -0.05));
                });
                // arms (pivot at shoulder)
                c.spawn((
                    SpatialBundle::from_transform(Transform::from_xyz(0.34 * s, 1.45, 0.0)),
                    Limb(-s),
                ))
                .with_children(|l| {
                    part(l, meshes.add(Cuboid::new(0.13, 0.65, 0.15)), &suit, Vec3::new(0.0, -0.3, 0.0));
                    part(l, meshes.add(Sphere::new(0.07)), &skin, Vec3::new(0.0, -0.69, 0.0));
                });
            }
        });

    // ---- HUD ----
    commands.spawn((
        TextBundle::from_section(
            "",
            TextStyle {
                font_size: 20.0,
                color: Color::WHITE,
                ..default()
            },
        )
        .with_style(Style {
            position_type: PositionType::Absolute,
            top: Val::Px(10.0),
            left: Val::Px(12.0),
            ..default()
        }),
        HudTop,
    ));
    commands.spawn((
        TextBundle::from_section(
            "",
            TextStyle {
                font_size: 42.0,
                color: Color::srgb(0.9, 0.1, 0.1),
                ..default()
            },
        )
        .with_text_justify(JustifyText::Center)
        .with_style(Style {
            position_type: PositionType::Absolute,
            top: Val::Percent(40.0),
            width: Val::Percent(100.0),
            ..default()
        }),
        HudCenter,
    ));
}

// ----------------------------------------------------------- level build ---

fn spawn_tall(commands: &mut Commands, meshes: &mut Assets<Mesh>, mats: &mut Assets<StandardMaterial>, pos: Vec3, m: Monster) {
    // The "Stretcher": a very tall, thin, pitch-black humanoid with long arms.
    let black = mats.add(StandardMaterial {
        base_color: Color::srgb(0.015, 0.015, 0.015),
        perceptual_roughness: 1.0,
        ..default()
    });
    let eye = mats.add(StandardMaterial {
        base_color: Color::BLACK,
        emissive: LinearRgba::rgb(6.0, 0.0, 0.0),
        ..default()
    });
    commands
        .spawn((SpatialBundle::from_transform(Transform::from_translation(pos)), m, LevelEntity))
        .with_children(|c| {
            part(c, meshes.add(Cuboid::new(0.34, 1.2, 0.2)), &black, Vec3::new(0.0, 2.0, 0.0));
            part(c, meshes.add(Cuboid::new(0.18, 0.36, 0.18)), &black, Vec3::new(0.0, 2.85, 0.0));
            for s in [-1.0f32, 1.0] {
                part(c, meshes.add(Cuboid::new(0.07, 1.9, 0.07)), &black, Vec3::new(0.26 * s, 1.85, 0.0));
                part(c, meshes.add(Cuboid::new(0.1, 1.4, 0.1)), &black, Vec3::new(0.1 * s, 0.7, 0.0));
                part(c, meshes.add(Cuboid::new(0.04, 0.02, 0.02)), &eye, Vec3::new(0.05 * s, 2.87, -0.095));
            }
        });
}

fn spawn_crawler(commands: &mut Commands, meshes: &mut Assets<Mesh>, mats: &mut Assets<StandardMaterial>, pos: Vec3, m: Monster) {
    // The "Skitter": a low, pale, fast creature.
    let pale = mats.add(StandardMaterial {
        base_color: Color::srgb(0.75, 0.7, 0.6),
        perceptual_roughness: 0.8,
        ..default()
    });
    let eye = mats.add(StandardMaterial {
        base_color: Color::BLACK,
        emissive: LinearRgba::rgb(5.0, 0.0, 0.0),
        ..default()
    });
    commands
        .spawn((SpatialBundle::from_transform(Transform::from_translation(pos)), m, LevelEntity))
        .with_children(|c| {
            part(c, meshes.add(Cuboid::new(0.8, 0.35, 1.2)), &pale, Vec3::new(0.0, 0.5, 0.0));
            part(c, meshes.add(Cuboid::new(0.4, 0.3, 0.35)), &pale, Vec3::new(0.0, 0.55, -0.7));
            for s in [-1.0f32, 1.0] {
                part(c, meshes.add(Cuboid::new(0.06, 0.04, 0.04)), &eye, Vec3::new(0.1 * s, 0.6, -0.89));
                for z in [-0.4f32, 0.4] {
                    part(c, meshes.add(Cuboid::new(0.07, 0.5, 0.07)), &pale, Vec3::new(0.5 * s, 0.25, z));
                }
            }
        });
}

#[allow(clippy::too_many_arguments)]
fn load_level(
    mut commands: Commands,
    mut game: ResMut<Game>,
    mut level: ResMut<Level>,
    mut flow: ResMut<Flow>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut mats: ResMut<Assets<StandardMaterial>>,
    mut images: ResMut<Assets<Image>>,
    old: Query<Entity, With<LevelEntity>>,
    mut player: Query<&mut Player>,
    mut fog: Query<&mut FogSettings>,
    mut ambient: ResMut<AmbientLight>,
) {
    if !game.load {
        return;
    }
    game.load = false;
    game.dead = false;
    for e in &old {
        commands.entity(e).despawn_recursive();
    }
    *level = Level::generate(game.level);
    flow.dist.clear();
    let th = theme(game.level);
    let n = level.n as i32;

    for mut f in &mut fog {
        f.color = th.fog;
        f.falloff = FogFalloff::Linear {
            start: 2.0,
            end: th.fog_end,
        };
    }
    ambient.brightness = th.ambient;

    let wall_mesh = meshes.add(Cuboid::new(CELL, WALL_H, CELL));
    let tile_mesh = meshes.add(Cuboid::new(CELL, 0.2, CELL));
    let wall_mat = textured(&mut mats, &mut images, th.wall, 0);
    let floor_mat = textured(&mut mats, &mut images, th.floor, 1);
    let ceil_mat = textured(&mut mats, &mut images, th.ceil, 2);
    let lr = th.light_rgb;
    let panel_mat = mats.add(StandardMaterial {
        base_color: Color::WHITE,
        emissive: LinearRgba::rgb(lr[0] * 5.0, lr[1] * 5.0, lr[2] * 5.0),
        ..default()
    });
    let panel_mesh = meshes.add(Cuboid::new(1.8, 0.06, 0.6));

    for j in 0..n {
        for i in 0..n {
            let c = level.center(i, j);
            if level.open(i, j) {
                solid(&mut commands, &tile_mesh, &floor_mat, Vec3::new(c.x, -0.1, c.z));
                solid(&mut commands, &tile_mesh, &ceil_mat, Vec3::new(c.x, WALL_H + 0.1, c.z));
                if th.light_step > 0 && i % th.light_step == 1 && j % th.light_step == 1 {
                    solid(&mut commands, &panel_mesh, &panel_mat, Vec3::new(c.x, WALL_H - 0.03, c.z));
                    commands.spawn((
                        PointLightBundle {
                            point_light: PointLight {
                                color: Color::srgb(lr[0], lr[1], lr[2]),
                                intensity: th.light_power,
                                range: 14.0,
                                shadows_enabled: false,
                                ..default()
                            },
                            transform: Transform::from_xyz(c.x, WALL_H - 0.4, c.z),
                            ..default()
                        },
                        LevelEntity,
                    ));
                }
            } else if DIRS.iter().any(|&(dx, dy)| level.open(i + dx, j + dy)) {
                solid(&mut commands, &wall_mesh, &wall_mat, Vec3::new(c.x, WALL_H / 2.0, c.z));
            }
        }
    }

    // Exit door (glowing green)
    let ec = level.center(level.exit.0, level.exit.1);
    let door_mat = mats.add(StandardMaterial {
        base_color: Color::srgb(0.1, 0.6, 0.3),
        emissive: LinearRgba::rgb(0.2, 4.0, 0.6),
        ..default()
    });
    solid(&mut commands, &meshes.add(Cuboid::new(1.4, 2.6, 0.25)), &door_mat, Vec3::new(ec.x, 1.3, ec.z));
    commands.spawn((
        PointLightBundle {
            point_light: PointLight {
                color: Color::srgb(0.2, 1.0, 0.4),
                intensity: 150_000.0,
                range: 10.0,
                shadows_enabled: false,
                ..default()
            },
            transform: Transform::from_xyz(ec.x, 1.8, ec.z + 0.6),
            ..default()
        },
        LevelEntity,
    ));

    // Monsters
    let dist = level.bfs(level.start);
    let mut cands: Vec<(i32, i32)> = vec![];
    for j in 0..n {
        for i in 0..n {
            if dist[j as usize * level.n + i as usize] >= 12 {
                cands.push((i, j));
            }
        }
    }
    let mut rng = rand::thread_rng();
    cands.shuffle(&mut rng);
    for k in 0..(th.tall + th.crawlers) {
        let Some(&(ci, cj)) = cands.get(k) else { break };
        let pos = level.center(ci, cj);
        if k < th.tall {
            let m = Monster {
                target: pos,
                prev: (ci, cj),
                chasing: false,
                walk: 1.4 * th.speed,
                run: 3.6 * th.speed,
                detect: 9.0,
            };
            spawn_tall(&mut commands, &mut meshes, &mut mats, pos, m);
        } else {
            let m = Monster {
                target: pos,
                prev: (ci, cj),
                chasing: false,
                walk: 2.0 * th.speed,
                run: 5.2 * th.speed,
                detect: 6.0,
            };
            spawn_crawler(&mut commands, &mut meshes, &mut mats, pos, m);
        }
    }

    // Place the player
    if let Ok(mut p) = player.get_single_mut() {
        p.pos = level.center(level.start.0, level.start.1);
        p.pitch = 0.0;
        p.stamina = 1.0;
        p.exhausted = false;
        for (dx, dy) in DIRS {
            if level.open(level.start.0 + dx, level.start.1 + dy) {
                p.yaw = f32::atan2(-(dx as f32), -(dy as f32));
                break;
            }
        }
    }
}

// --------------------------------------------------------------- systems ---

fn cursor_and_keys(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    mut game: ResMut<Game>,
    mut torch: Query<&mut Visibility, With<Torch>>,
) {
    if let Ok(mut w) = windows.get_single_mut() {
        if keys.just_pressed(KeyCode::Escape) {
            w.cursor.grab_mode = CursorGrabMode::None;
            w.cursor.visible = true;
        }
        if mouse.just_pressed(MouseButton::Left) {
            w.cursor.grab_mode = CursorGrabMode::Locked;
            w.cursor.visible = false;
        }
    }
    if keys.just_pressed(KeyCode::KeyV) {
        game.third = !game.third;
    }
    if keys.just_pressed(KeyCode::KeyF) {
        for mut v in &mut torch {
            *v = if *v == Visibility::Hidden {
                Visibility::Inherited
            } else {
                Visibility::Hidden
            };
        }
    }
    if keys.just_pressed(KeyCode::KeyR) && (game.dead || game.won) {
        if game.won {
            game.level = 0;
            game.won = false;
        }
        game.load = true;
    }
}

fn mouse_look(
    mut ev: EventReader<MouseMotion>,
    game: Res<Game>,
    windows: Query<&Window, With<PrimaryWindow>>,
    mut q: Query<&mut Player>,
) {
    let mut delta = Vec2::ZERO;
    for e in ev.read() {
        delta += e.delta;
    }
    let locked = windows
        .get_single()
        .map(|w| w.cursor.grab_mode != CursorGrabMode::None)
        .unwrap_or(false);
    if !locked || game.dead || game.won {
        return;
    }
    if let Ok(mut p) = q.get_single_mut() {
        p.yaw -= delta.x * 0.0022;
        p.pitch = (p.pitch - delta.y * 0.0022).clamp(-1.5, 1.5);
    }
}

fn player_move(
    mut commands: Commands,
    sounds: Res<Sounds>,
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    level: Res<Level>,
    mut game: ResMut<Game>,
    mut q: Query<&mut Player>,
) {
    let Ok(mut p) = q.get_single_mut() else { return };
    let dt = time.delta_seconds();
    if game.dead || game.won || level.n == 0 {
        p.moving = false;
        p.sprinting = false;
        return;
    }

    let mut input = Vec2::ZERO;
    if keys.pressed(KeyCode::KeyW) {
        input.y += 1.0;
    }
    if keys.pressed(KeyCode::KeyS) {
        input.y -= 1.0;
    }
    if keys.pressed(KeyCode::KeyA) {
        input.x -= 1.0;
    }
    if keys.pressed(KeyCode::KeyD) {
        input.x += 1.0;
    }
    p.moving = input != Vec2::ZERO;

    let want_run = keys.pressed(KeyCode::ShiftLeft) || keys.pressed(KeyCode::ShiftRight);
    p.sprinting = p.moving && want_run && !p.exhausted && p.stamina > 0.0;
    if p.sprinting {
        p.stamina -= 0.3 * dt;
        if p.stamina <= 0.0 {
            p.stamina = 0.0;
            p.exhausted = true;
        }
    } else {
        p.stamina = (p.stamina + 0.18 * dt).min(1.0);
        if p.exhausted && p.stamina > 0.3 {
            p.exhausted = false;
        }
    }

    if p.moving {
        let speed = if p.sprinting { 6.0 } else { 3.4 };
        let fwd = Vec3::new(-p.yaw.sin(), 0.0, -p.yaw.cos());
        let right = Vec3::new(p.yaw.cos(), 0.0, -p.yaw.sin());
        let dir = (fwd * input.y + right * input.x).normalize_or_zero();
        let step = dir * speed * dt;
        let r = 0.35;
        let nx = p.pos.x + step.x;
        if !level.blocked(nx, p.pos.z, r) {
            p.pos.x = nx;
        }
        let nz = p.pos.z + step.z;
        if !level.blocked(p.pos.x, nz, r) {
            p.pos.z = nz;
        }
        p.bob += dt * if p.sprinting { 13.0 } else { 8.5 };
        let st = (p.bob / std::f32::consts::PI).floor() as i32;
        if st != p.last_step {
            p.last_step = st;
            commands.spawn(AudioBundle {
                source: sounds.step.clone(),
                settings: PlaybackSettings::DESPAWN
                    .with_volume(Volume::new(if p.sprinting { 0.8 } else { 0.45 })),
            });
        }
    }

    if level.cell_of(p.pos) == level.exit {
        commands.spawn(AudioBundle {
            source: sounds.chime.clone(),
            settings: PlaybackSettings::DESPAWN.with_volume(Volume::new(0.7)),
        });
        if game.level + 1 >= LEVELS {
            game.won = true;
        } else {
            game.level += 1;
            game.load = true;
        }
    }
}

fn camera_update(
    game: Res<Game>,
    level: Res<Level>,
    mut q: Query<(&mut Transform, &Player), With<Camera3d>>,
) {
    let Ok((mut tf, p)) = q.get_single_mut() else { return };
    let bob = if p.moving {
        p.bob.sin() * 0.05 * if p.sprinting { 1.6 } else { 1.0 }
    } else {
        0.0
    };
    let eye = if game.dead { 0.5 } else { EYE };
    let head = p.pos + Vec3::Y * (eye + bob);
    tf.rotation = Quat::from_euler(EulerRot::YXZ, p.yaw, p.pitch, 0.0);
    if game.third {
        let back = Vec3::new(p.yaw.sin(), 0.0, p.yaw.cos());
        let mut d = 0.0;
        while d < 2.8
            && !level.blocked(head.x + back.x * (d + 0.2), head.z + back.z * (d + 0.2), 0.25)
        {
            d += 0.2;
        }
        tf.translation = head + back * d + Vec3::Y * 0.5;
    } else {
        tf.translation = head;
    }
}

fn body_update(
    game: Res<Game>,
    players: Query<&Player>,
    mut body: Query<(&mut Transform, &mut Visibility), (With<Body>, Without<Limb>)>,
    mut limbs: Query<(&mut Transform, &Limb), Without<Body>>,
) {
    let Ok(p) = players.get_single() else { return };
    for (mut tf, mut vis) in &mut body {
        tf.translation = Vec3::new(p.pos.x, 0.0, p.pos.z);
        tf.rotation = Quat::from_rotation_y(p.yaw);
        *vis = if game.third {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }
    let swing = if p.moving { p.bob.sin() * 0.7 } else { 0.0 };
    for (mut tf, limb) in &mut limbs {
        tf.rotation = Quat::from_rotation_x(swing * limb.0);
    }
}

fn flow_update(time: Res<Time>, level: Res<Level>, players: Query<&Player>, mut flow: ResMut<Flow>) {
    let Ok(p) = players.get_single() else { return };
    flow.timer += time.delta_seconds();
    if flow.timer < 0.2 && flow.dist.len() == level.n * level.n && !flow.dist.is_empty() {
        return;
    }
    flow.timer = 0.0;
    flow.dist = level.bfs(level.cell_of(p.pos));
}

fn monster_ai(
    time: Res<Time>,
    level: Res<Level>,
    flow: Res<Flow>,
    mut game: ResMut<Game>,
    players: Query<&Player>,
    mut monsters: Query<(&mut Transform, &mut Monster)>,
) {
    let Ok(p) = players.get_single() else { return };
    if game.dead || game.won || level.n == 0 || flow.dist.is_empty() {
        return;
    }
    let dt = time.delta_seconds();
    let ppos = Vec3::new(p.pos.x, 0.0, p.pos.z);
    let mut rng = rand::thread_rng();

    for (mut tf, mut m) in &mut monsters {
        let cell = level.cell_of(tf.translation);
        let d = flow.at(&level, cell.0, cell.1) as f32;
        let detect = if p.sprinting { m.detect * 1.6 } else { m.detect };
        m.chasing = if m.chasing { d < detect * 1.5 } else { d < detect };
        let speed = if m.chasing { m.run } else { m.walk };

        if m.chasing && d <= 1.0 {
            m.target = ppos;
        }

        let mut to = m.target - tf.translation;
        to.y = 0.0;
        if to.length() < 0.15 {
            let options: Vec<(i32, i32)> = DIRS
                .iter()
                .map(|(dx, dy)| (cell.0 + dx, cell.1 + dy))
                .filter(|&(x, y)| level.open(x, y))
                .collect();
            if options.is_empty() {
                continue;
            }
            let next = if m.chasing {
                *options
                    .iter()
                    .min_by_key(|&&(x, y)| flow.at(&level, x, y))
                    .unwrap()
            } else {
                let non_back: Vec<(i32, i32)> =
                    options.iter().cloned().filter(|&c| c != m.prev).collect();
                let pool = if non_back.is_empty() { &options } else { &non_back };
                *pool.choose(&mut rng).unwrap()
            };
            m.prev = cell;
            m.target = level.center(next.0, next.1);
        } else {
            let dir = to.normalize();
            let step = (speed * dt).min(to.length());
            tf.translation += dir * step;
            let want = Quat::from_rotation_y(f32::atan2(-dir.x, -dir.z));
            tf.rotation = tf.rotation.slerp(want, (10.0 * dt).min(1.0));
        }

        let mut diff = tf.translation - ppos;
        diff.y = 0.0;
        if diff.length() < 1.0 {
            game.dead = true;
        }
    }
}

fn hud(
    game: Res<Game>,
    players: Query<&Player>,
    monsters: Query<&Monster>,
    mut top: Query<&mut Text, (With<HudTop>, Without<HudCenter>)>,
    mut center: Query<&mut Text, (With<HudCenter>, Without<HudTop>)>,
) {
    let Ok(p) = players.get_single() else { return };
    let filled = (p.stamina * 20.0) as usize;
    let bar = format!("{}{}", "#".repeat(filled), "-".repeat(20 - filled.min(20)));
    let danger = monsters.iter().any(|m| m.chasing);
    if let Ok(mut t) = top.get_single_mut() {
        t.sections[0].value = format!(
            "{}\nStamina [{}]{}\n[WASD] move  [Shift] run  [F] flashlight  [V] 3rd person  [Esc] mouse\nFind the green door.{}",
            theme(game.level).name,
            bar,
            if p.exhausted { " EXHAUSTED" } else { "" },
            if danger { "\n!!! SOMETHING IS HUNTING YOU !!!" } else { "" },
        );
    }
    if let Ok(mut t) = center.get_single_mut() {
        t.sections[0].value = if game.won {
            "YOU ESCAPED THE BACKROOMS\nPress R to play again".to_string()
        } else if game.dead {
            "YOU WERE CAUGHT\nPress R to try again".to_string()
        } else {
            String::new()
        };
    }
}

// ---------------------------------------------------------------- sounds ---

const SR: u32 = 22050;
const TAU: f32 = std::f32::consts::TAU;

struct Noise(u32);
impl Noise {
    fn next(&mut self) -> f32 {
        self.0 = self.0.wrapping_mul(1664525).wrapping_add(1013904223);
        (self.0 >> 8) as f32 / 8388608.0 - 1.0
    }
}

fn synth(secs: f32, mut f: impl FnMut(f32) -> f32) -> Vec<f32> {
    let n = (secs * SR as f32) as usize;
    (0..n).map(|i| f(i as f32 / SR as f32)).collect()
}

fn wav_bytes(samples: &[f32]) -> Vec<u8> {
    let data_len = samples.len() as u32 * 2;
    let mut b = Vec::with_capacity(44 + data_len as usize);
    b.extend_from_slice(b"RIFF");
    b.extend_from_slice(&(36 + data_len).to_le_bytes());
    b.extend_from_slice(b"WAVEfmt ");
    b.extend_from_slice(&16u32.to_le_bytes());
    b.extend_from_slice(&1u16.to_le_bytes()); // PCM
    b.extend_from_slice(&1u16.to_le_bytes()); // mono
    b.extend_from_slice(&SR.to_le_bytes());
    b.extend_from_slice(&(SR * 2).to_le_bytes());
    b.extend_from_slice(&2u16.to_le_bytes());
    b.extend_from_slice(&16u16.to_le_bytes());
    b.extend_from_slice(b"data");
    b.extend_from_slice(&data_len.to_le_bytes());
    for s in samples {
        b.extend_from_slice(&((s.clamp(-1.0, 1.0) * 32767.0) as i16).to_le_bytes());
    }
    b
}

fn make_sounds(audio: &mut Assets<AudioSource>) -> Sounds {
    let mut add = |samples: Vec<f32>| {
        audio.add(AudioSource {
            bytes: wav_bytes(&samples).into(),
        })
    };

    // Fluorescent-light hum (2s loop, whole number of cycles -> seamless)
    let mut nz = Noise(1);
    let hum = add(synth(2.0, |t| {
        0.30 * (TAU * 60.0 * t).sin()
            + 0.20 * (TAU * 120.0 * t).sin()
            + 0.08 * (TAU * 180.0 * t).sin()
            + 0.025 * (TAU * 7500.0 * t).sin()
            + 0.02 * nz.next()
    }));

    // Footstep on carpet
    let mut nz = Noise(7);
    let mut lp = 0.0f32;
    let step = add(synth(0.25, |t| {
        lp += 0.15 * (nz.next() - lp);
        (lp * 3.0 * (-t * 28.0).exp() + 0.6 * (TAU * 65.0 * t).sin() * (-t * 20.0).exp()) * 0.9
    }));

    // Heartbeat (1s loop)
    let heart = add(synth(1.0, |t| {
        let beat = |t0: f32| {
            if t >= t0 {
                (TAU * 52.0 * (t - t0)).sin() * (-(t - t0) * 16.0).exp()
            } else {
                0.0
            }
        };
        0.9 * beat(0.0) + 0.7 * beat(0.28)
    }));

    // Death scream
    let mut nz = Noise(99);
    let mut ph = 0.0f32;
    let scream = add(synth(1.3, |t| {
        let f = 500.0 + 1400.0 * (t / 1.3) + 120.0 * (TAU * 9.0 * t).sin();
        ph += TAU * f / SR as f32;
        let env = (1.0 - t / 1.3).max(0.0).powf(0.6) * (t * 60.0).min(1.0);
        let saw = ph.sin() + 0.5 * (2.0 * ph).sin() + 0.3 * (3.0 * ph).sin();
        (0.45 * saw + 0.35 * nz.next()) * env
    }));

    // Monster growl (when a monster starts hunting you)
    let mut nz = Noise(5);
    let mut ph = 0.0f32;
    let growl = add(synth(1.1, |t| {
        let f = 85.0 + 15.0 * (TAU * 5.0 * t).sin();
        ph += TAU * f / SR as f32;
        let saw = ph.sin() + 0.6 * (2.0 * ph).sin() + 0.4 * (3.0 * ph).sin();
        let trem = 0.6 + 0.4 * (TAU * 28.0 * t).sin();
        let env = (t * 8.0).min(1.0) * (1.0 - t / 1.1).max(0.0);
        (0.55 * saw * trem + 0.25 * nz.next()) * env
    }));

    // Exit chime
    let chime = add(synth(1.0, |t| {
        0.35 * ((TAU * 660.0 * t).sin() + 0.6 * (TAU * 990.0 * t).sin()) * (-t * 4.0).exp()
    }));

    Sounds {
        hum,
        step,
        heart,
        scream,
        growl,
        chime,
    }
}

fn sound_events(
    mut commands: Commands,
    sounds: Res<Sounds>,
    game: Res<Game>,
    monsters: Query<&Monster>,
    heart: Query<&AudioSink, With<Heartbeat>>,
    mut was_dead: Local<bool>,
    mut was_danger: Local<bool>,
) {
    let danger = !game.dead && !game.won && monsters.iter().any(|m| m.chasing);
    if danger && !*was_danger {
        commands.spawn(AudioBundle {
            source: sounds.growl.clone(),
            settings: PlaybackSettings::DESPAWN.with_volume(Volume::new(0.8)),
        });
    }
    *was_danger = danger;
    for sink in &heart {
        if danger {
            sink.play();
        } else {
            sink.pause();
        }
    }
    if game.dead && !*was_dead {
        commands.spawn(AudioBundle {
            source: sounds.scream.clone(),
            settings: PlaybackSettings::DESPAWN.with_volume(Volume::new(1.0)),
        });
    }
    *was_dead = game.dead;
}
