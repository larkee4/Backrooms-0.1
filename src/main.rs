#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

// BACKROOMS: Lost Levels - an original backrooms-style horror game (Rust + Bevy 0.14)
//
// Controls: WASD move | Shift run | Mouse look | F flashlight | V third person
//           R restart after death/win | Esc release mouse, click to grab again
// Menu:     1 = single player, 2 = host co-op, 3 = join a friend (type host IP)
//
// Goal: find the green exit door on every level. Avoid the monsters.

use bevy::audio::Volume;
use bevy::core_pipeline::bloom::BloomSettings;
use bevy::core_pipeline::tonemapping::Tonemapping;
use bevy::input::keyboard::{Key, KeyboardInput};
use bevy::input::mouse::MouseMotion;
use bevy::input::ButtonState;
use bevy::pbr::{FogFalloff, FogSettings};
use bevy::prelude::*;
use bevy::render::render_asset::RenderAssetUsages;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use bevy::render::texture::{ImageSampler, ImageSamplerDescriptor};
use bevy::window::{CursorGrabMode, PrimaryWindow};
use rand::rngs::StdRng;
use rand::seq::SliceRandom;
use rand::{Rng, SeedableRng};
use std::collections::VecDeque;
use std::net::{SocketAddr, UdpSocket};

const CELL: f32 = 4.0;
const WALL_H: f32 = 3.6;
const EYE: f32 = 1.65;
const LEVELS: usize = 3;
const PORT: u16 = 7777;
const TS: usize = 256;
const TAU: f32 = std::f32::consts::TAU;
const DIRS: [(i32, i32); 4] = [(1, 0), (-1, 0), (0, 1), (0, -1)];

// ---------------------------------------------------------------- themes ---

struct Theme {
    name: &'static str,
    wall: [i32; 3],
    floor: [i32; 3],
    ceil: [i32; 3],
    wall_kind: u8,
    floor_kind: u8,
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
    flicker: f32,
}

fn theme(level: usize) -> Theme {
    match level {
        0 => Theme {
            name: "LEVEL 0 - The Yellow Halls",
            wall: [201, 184, 92],
            floor: [128, 104, 62],
            ceil: [196, 190, 165],
            wall_kind: 0,
            floor_kind: 1,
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
            flicker: 0.05,
        },
        1 => Theme {
            name: "LEVEL 1 - Concrete Basement",
            wall: [128, 130, 133],
            floor: [86, 86, 90],
            ceil: [105, 105, 108],
            wall_kind: 3,
            floor_kind: 3,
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
            flicker: 0.25,
        },
        _ => Theme {
            name: "LEVEL 2 - Rust Tunnels",
            wall: [92, 52, 38],
            floor: [60, 50, 46],
            ceil: [60, 50, 46],
            wall_kind: 4,
            floor_kind: 3,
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
            flicker: 0.5,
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
    started: bool,
    seed: u64,
}

fn restart(g: &mut Game) {
    if g.won {
        g.level = 0;
        g.won = false;
    }
    g.load = true;
}

fn advance(g: &mut Game) {
    if g.level + 1 >= LEVELS {
        g.won = true;
    } else {
        g.level += 1;
        g.load = true;
    }
}

fn started(g: Res<Game>) -> bool {
    g.started
}

fn not_started(g: Res<Game>) -> bool {
    !g.started
}

#[derive(Default, Clone, Copy, PartialEq)]
enum NetMode {
    #[default]
    Single,
    Host,
    Client,
}

#[derive(Default)]
struct Remote {
    pos: Vec3,
    yaw: f32,
    moving: bool,
    bob: f32,
    last_seen: f32,
    seen: bool,
    snap: bool,
    restart: bool,
}

struct MonSnap {
    id: usize,
    x: f32,
    z: f32,
    yaw: f32,
    chase: bool,
}

#[derive(Resource, Default)]
struct Net {
    mode: NetMode,
    socket: Option<UdpSocket>,
    peer: Option<SocketAddr>,
    timer: f32,
    grace: f32,
    restart_hold: f32,
    remote: Remote,
    mons: Vec<MonSnap>,
    loaded: (usize, u64),
    error: String,
}

fn remote_active(net: &Net, now: f32) -> bool {
    net.remote.seen && now - net.remote.last_seen < 3.0
}

#[derive(Default, PartialEq, Clone, Copy)]
enum MenuStage {
    #[default]
    Main,
    EnterIp,
    Connecting,
}

#[derive(Resource, Default)]
struct Menu {
    stage: MenuStage,
    ip: String,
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
    dist2: Vec<i32>,
    timer: f32,
}

impl Flow {
    // distance to the nearest player
    fn at(&self, level: &Level, x: i32, y: i32) -> i32 {
        if x < 0 || y < 0 || x as usize >= level.n || y as usize >= level.n {
            return 9999;
        }
        let idx = y as usize * level.n + x as usize;
        let a = self.dist.get(idx).copied().unwrap_or(-1);
        let b = self.dist2.get(idx).copied().unwrap_or(-1);
        let mut best = 9999;
        for v in [a, b] {
            if v >= 0 && v < best {
                best = v;
            }
        }
        best
    }
}

impl Level {
    fn generate(l: usize, seed: u64) -> Self {
        let n = theme(l).size;
        let mut rng = StdRng::seed_from_u64(seed ^ ((l as u64 + 1) * 0x9E37_79B9));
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

        // Open some walls to make loops.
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

        // Carve a few bigger rooms.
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
#[derive(Component)]
struct Body;
#[derive(Component)]
struct RemoteBody;
#[derive(Component)]
struct Limb(f32);
#[derive(Component, Default)]
struct Walk {
    phase: f32,
    moving: bool,
}
#[derive(Component)]
struct HudTop;
#[derive(Component)]
struct HudCenter;
#[derive(Component)]
struct Flicker {
    base: f32,
    seed: f32,
    amount: f32,
}

#[derive(Component)]
struct Monster {
    id: usize,
    target: Vec3,
    prev: (i32, i32),
    chasing: bool,
    walk: f32,
    run: f32,
    detect: f32,
}

#[derive(Resource)]
struct Sounds {
    hum: Handle<AudioSource>,
    step: Vec<Handle<AudioSource>>,
    heart: Handle<AudioSource>,
    scream: Handle<AudioSource>,
    growl: Handle<AudioSource>,
    chime: Handle<AudioSource>,
}

// -------------------------------------------------------------- textures ---

fn lerp(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

fn hash2(x: i32, y: i32, seed: u32) -> f32 {
    let mut h = (x as u32)
        .wrapping_mul(374761393)
        .wrapping_add((y as u32).wrapping_mul(668265263))
        .wrapping_add(seed.wrapping_mul(2246822519));
    h = (h ^ (h >> 13)).wrapping_mul(1274126177);
    h ^= h >> 16;
    (h & 0xffff) as f32 / 65535.0
}

// Tileable value noise: lattice wraps every `period` cells.
fn vnoise(x: f32, y: f32, period: i32, seed: u32) -> f32 {
    let xf = x.floor();
    let yf = y.floor();
    let fx = x - xf;
    let fy = y - yf;
    let sx = fx * fx * (3.0 - 2.0 * fx);
    let sy = fy * fy * (3.0 - 2.0 * fy);
    let (xi, yi) = (xf as i32, yf as i32);
    let g = |ix: i32, iy: i32| hash2(ix.rem_euclid(period), iy.rem_euclid(period), seed);
    lerp(
        lerp(g(xi, yi), g(xi + 1, yi), sx),
        lerp(g(xi, yi + 1), g(xi + 1, yi + 1), sx),
        sy,
    )
}

fn fbm(u: f32, v: f32, seed: u32) -> f32 {
    let mut sum = 0.0;
    let mut amp = 0.5;
    let mut per = 4;
    for o in 0..4u32 {
        sum += amp * vnoise(u * per as f32, v * per as f32, per, seed + o);
        per *= 2;
        amp *= 0.5;
    }
    sum / 0.9375
}

fn scale(c: &mut [f32; 3], s: f32) {
    c[0] *= s;
    c[1] *= s;
    c[2] *= s;
}

fn sstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

// Returns (colour 0..255, height 0..1) for one texel.
fn texel(kind: u8, x: i32, y: i32, base: [i32; 3]) -> ([f32; 3], f32) {
    let u = x as f32 / TS as f32;
    let v = y as f32 / TS as f32;
    let mut c = [base[0] as f32, base[1] as f32, base[2] as f32];
    let grain = hash2(x, y, 11);
    let stain = fbm(u, v, 3);
    let mut h = 0.5f32;
    match kind {
        0 => {
            // Wallpaper: stripes, diamond motif, water stains, baseboard.
            let sx = x % 32;
            if sx >= 16 {
                scale(&mut c, 0.92);
            }
            if sx == 0 || sx == 16 {
                scale(&mut c, 0.78);
            }
            let vy = (y % 64) as f32;
            let dx = (sx as f32 - 8.0).abs();
            let d = (dx + (vy - 16.0).abs() * 0.5).min(dx + (vy - 48.0).abs() * 0.5);
            if sx < 16 {
                if d < 5.0 {
                    scale(&mut c, 0.80);
                    h = 0.8;
                } else if d < 6.5 {
                    scale(&mut c, 0.90);
                    h = 0.65;
                }
            }
            scale(&mut c, (0.72 + 0.5 * stain).min(1.1));
            let st = vnoise(u * 24.0, v * 2.0, 24, 5);
            let streak = ((st - 0.5) * 2.0).max(0.0) * (1.0 - v) * 0.45;
            scale(&mut c, 1.0 - streak);
            if y >= 244 {
                c = [60.0, 40.0, 26.0];
                scale(&mut c, 0.8 + 0.4 * grain);
                h = 0.9;
            } else if y >= 240 {
                scale(&mut c, 0.65);
            }
            scale(&mut c, 0.96 + 0.08 * grain);
            h += (grain - 0.5) * 0.08;
        }
        1 => {
            // Damp carpet.
            let f = hash2(x, y, 21);
            let f2 = hash2(x / 2, y, 22);
            scale(&mut c, 0.74 + 0.28 * f + 0.2 * f2);
            scale(&mut c, 0.66 + 0.6 * stain);
            if fbm(u, v, 9) > 0.68 {
                scale(&mut c, 0.72);
            }
            h = 0.25 + 0.6 * f;
        }
        2 => {
            // Perforated ceiling tile.
            if x < 5 || y < 5 || x > 250 || y > 250 {
                scale(&mut c, 0.5);
                h = 0.1;
            } else {
                let hole = hash2(x / 8, y / 8, 31) > 0.5
                    && ((x % 8) - 4).abs() <= 1
                    && ((y % 8) - 4).abs() <= 1;
                if hole {
                    scale(&mut c, 0.45);
                    h = 0.1;
                } else {
                    h = 0.55 + 0.1 * grain;
                }
                scale(&mut c, 0.7 + 0.5 * stain);
                if fbm(u, v, 17) > 0.7 {
                    c = [c[0] * 0.85, c[1] * 0.75, c[2] * 0.55];
                }
            }
        }
        3 => {
            // Concrete: stains, cracks, slab seams, tie holes.
            scale(&mut c, 0.72 + 0.5 * stain);
            scale(&mut c, 0.93 + 0.14 * grain);
            let r = (fbm(u, v, 41) - 0.5).abs();
            if r < 0.012 {
                scale(&mut c, 0.4);
                h = 0.05;
            } else {
                h = 0.5 + 0.3 * stain + 0.1 * grain;
            }
            if x % 128 < 2 || y % 128 < 2 {
                scale(&mut c, 0.65);
                h = 0.2;
            }
            let dx = ((x % 128) - 64) as f32;
            let dy = ((y % 128) - 64) as f32;
            if dx * dx + dy * dy < 9.0 {
                scale(&mut c, 0.5);
                h = 0.1;
            }
        }
        _ => {
            // Rusty riveted metal panels.
            let n = fbm(u, v, 51);
            let t = sstep(0.45, 0.75, n);
            let rust = [175.0, 85.0, 40.0];
            let dark = [c[0] * 0.7, c[1] * 0.7, c[2] * 0.7];
            c = [
                lerp(dark[0], rust[0], t),
                lerp(dark[1], rust[1], t),
                lerp(dark[2], rust[2], t),
            ];
            scale(&mut c, 0.7 + 0.5 * fbm(u, v, 52));
            scale(&mut c, 0.94 + 0.12 * grain);
            h = 0.5 + 0.2 * n;
            if x % 128 < 3 || y % 128 < 3 {
                scale(&mut c, 0.5);
                h = 0.1;
            }
            let rivet = |cx: i32, cy: i32| {
                let dx = (x % 128) - cx;
                let dy = (y % 128) - cy;
                dx * dx + dy * dy <= 9
            };
            if rivet(12, 12) || rivet(116, 12) || rivet(12, 116) || rivet(116, 116) {
                scale(&mut c, 1.4);
                h = 1.0;
            }
        }
    }
    (c, h)
}

fn with_mips(base: Vec<u8>, fmt: TextureFormat) -> Image {
    let mut data = base.clone();
    let mut cur = base.clone();
    let mut size = TS;
    let mut levels = 1;
    while size > 1 {
        let ns = size / 2;
        let mut next = vec![0u8; ns * ns * 4];
        for y in 0..ns {
            for x in 0..ns {
                for c in 0..4 {
                    let mut s = 0u32;
                    for (dx, dy) in [(0usize, 0usize), (1, 0), (0, 1), (1, 1)] {
                        s += cur[((2 * y + dy) * size + 2 * x + dx) * 4 + c] as u32;
                    }
                    next[(y * ns + x) * 4 + c] = (s / 4) as u8;
                }
            }
        }
        data.extend_from_slice(&next);
        cur = next;
        size = ns;
        levels += 1;
    }
    let mut img = Image::new(
        Extent3d {
            width: TS as u32,
            height: TS as u32,
            depth_or_array_layers: 1,
        },
        TextureDimension::D2,
        base,
        fmt,
        RenderAssetUsages::default(),
    );
    img.data = data;
    img.texture_descriptor.mip_level_count = levels;
    img.sampler = ImageSampler::Descriptor(ImageSamplerDescriptor {
        anisotropy_clamp: 16,
        ..ImageSamplerDescriptor::linear()
    });
    img
}

fn build_images(base: [i32; 3], kind: u8) -> (Image, Image) {
    let n = TS;
    let mut hgt = vec![0f32; n * n];
    let mut col = vec![0u8; n * n * 4];
    for y in 0..n {
        for x in 0..n {
            let (c, h) = texel(kind, x as i32, y as i32, base);
            let i = (y * n + x) * 4;
            col[i] = c[0].clamp(0.0, 255.0) as u8;
            col[i + 1] = c[1].clamp(0.0, 255.0) as u8;
            col[i + 2] = c[2].clamp(0.0, 255.0) as u8;
            col[i + 3] = 255;
            hgt[y * n + x] = h;
        }
    }
    let mut nrm = vec![0u8; n * n * 4];
    let strength = 2.0;
    for y in 0..n {
        for x in 0..n {
            let l = hgt[y * n + (x + n - 1) % n];
            let r = hgt[y * n + (x + 1) % n];
            let up = hgt[((y + n - 1) % n) * n + x];
            let dn = hgt[((y + 1) % n) * n + x];
            let v = Vec3::new((l - r) * strength, (dn - up) * strength, 1.0).normalize();
            let i = (y * n + x) * 4;
            nrm[i] = ((v.x * 0.5 + 0.5) * 255.0) as u8;
            nrm[i + 1] = ((v.y * 0.5 + 0.5) * 255.0) as u8;
            nrm[i + 2] = ((v.z * 0.5 + 0.5) * 255.0) as u8;
            nrm[i + 3] = 255;
        }
    }
    (
        with_mips(col, TextureFormat::Rgba8UnormSrgb),
        with_mips(nrm, TextureFormat::Rgba8Unorm),
    )
}

fn textured(
    mats: &mut Assets<StandardMaterial>,
    images: &mut Assets<Image>,
    base: [i32; 3],
    kind: u8,
) -> Handle<StandardMaterial> {
    let (c, n) = build_images(base, kind);
    let rough = match kind {
        0 => 0.92,
        1 => 1.0,
        2 => 0.95,
        3 => 0.85,
        _ => 0.55,
    };
    mats.add(StandardMaterial {
        base_color_texture: Some(images.add(c)),
        normal_map_texture: Some(images.add(n)),
        perceptual_roughness: rough,
        reflectance: 0.25,
        ..default()
    })
}

fn cuboid_mesh(meshes: &mut Assets<Mesh>, x: f32, y: f32, z: f32) -> Handle<Mesh> {
    let mut m = Mesh::from(Cuboid::new(x, y, z));
    let _ = m.generate_tangents(); // needed for normal maps
    meshes.add(m)
}

fn color_mat(mats: &mut Assets<StandardMaterial>, c: Color, rough: f32) -> Handle<StandardMaterial> {
    mats.add(StandardMaterial {
        base_color: c,
        perceptual_roughness: rough,
        ..default()
    })
}

fn part_t(c: &mut ChildBuilder, mesh: Handle<Mesh>, mat: &Handle<StandardMaterial>, t: Transform) {
    c.spawn(PbrBundle {
        mesh,
        material: mat.clone(),
        transform: t,
        ..default()
    });
}

fn part(c: &mut ChildBuilder, mesh: Handle<Mesh>, mat: &Handle<StandardMaterial>, pos: Vec3) {
    part_t(c, mesh, mat, Transform::from_translation(pos));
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

fn v3(x: f32, y: f32, z: f32) -> Vec3 {
    Vec3::new(x, y, z)
}

// ---------------------------------------------------------------- models ---

// A man in a black suit, white shirt and tie. Faces -Z, origin at his feet.
fn spawn_suit(
    commands: &mut Commands,
    meshes: &mut Assets<Mesh>,
    mats: &mut Assets<StandardMaterial>,
    tie_col: Color,
    marker: impl Bundle,
) -> Entity {
    let suit = color_mat(mats, Color::srgb(0.045, 0.045, 0.06), 0.6);
    let lapel = color_mat(mats, Color::srgb(0.02, 0.02, 0.03), 0.25);
    let trousers = color_mat(mats, Color::srgb(0.06, 0.06, 0.075), 0.7);
    let shirt = color_mat(mats, Color::srgb(0.93, 0.93, 0.9), 0.8);
    let tie = color_mat(mats, tie_col, 0.4);
    let skin = color_mat(mats, Color::srgb(0.84, 0.66, 0.54), 0.7);
    let hair = color_mat(mats, Color::srgb(0.07, 0.045, 0.03), 0.6);
    let belt = color_mat(mats, Color::srgb(0.03, 0.02, 0.015), 0.4);
    let silver = mats.add(StandardMaterial {
        base_color: Color::srgb(0.75, 0.75, 0.78),
        metallic: 0.9,
        perceptual_roughness: 0.3,
        ..default()
    });
    let shoe = color_mat(mats, Color::srgb(0.015, 0.015, 0.015), 0.22);
    let dark = color_mat(mats, Color::srgb(0.02, 0.015, 0.015), 0.5);
    let mouth = color_mat(mats, Color::srgb(0.4, 0.17, 0.17), 0.6);

    commands
        .spawn((SpatialBundle::default(), Walk::default(), marker))
        .with_children(|c| {
            // jacket: chest, waist, hem, shoulders
            part(c, meshes.add(Cuboid::new(0.52, 0.36, 0.27)), &suit, v3(0.0, 1.34, 0.0));
            part(c, meshes.add(Cuboid::new(0.44, 0.32, 0.25)), &suit, v3(0.0, 1.03, 0.0));
            part(c, meshes.add(Cuboid::new(0.46, 0.1, 0.27)), &suit, v3(0.0, 0.84, 0.0));
            for s in [-1.0f32, 1.0] {
                part(c, meshes.add(Sphere::new(0.095)), &suit, v3(0.3 * s, 1.47, 0.0));
            }
            // neck, shirt, collar
            part(c, meshes.add(Cylinder::new(0.055, 0.12)), &skin, v3(0.0, 1.57, 0.0));
            part(c, meshes.add(Cuboid::new(0.15, 0.3, 0.012)), &shirt, v3(0.0, 1.33, -0.136));
            part(c, meshes.add(Cylinder::new(0.075, 0.045)), &shirt, v3(0.0, 1.525, 0.0));
            // lapels
            for s in [-1.0f32, 1.0] {
                part_t(
                    c,
                    meshes.add(Cuboid::new(0.07, 0.32, 0.014)),
                    &lapel,
                    Transform::from_xyz(0.1 * s, 1.33, -0.139)
                        .with_rotation(Quat::from_rotation_z(-0.18 * s)),
                );
                part(c, meshes.add(Sphere::new(0.012)), &dark, v3(0.0, 1.12 - 0.08 * (s + 1.0) * 0.5, -0.128));
            }
            // tie
            part(c, meshes.add(Cuboid::new(0.05, 0.05, 0.025)), &tie, v3(0.0, 1.47, -0.14));
            part(c, meshes.add(Cuboid::new(0.058, 0.36, 0.014)), &tie, v3(0.0, 1.27, -0.145));
            // belt
            part(c, meshes.add(Cuboid::new(0.45, 0.045, 0.255)), &belt, v3(0.0, 0.9, 0.0));
            part(c, meshes.add(Cuboid::new(0.05, 0.04, 0.01)), &silver, v3(0.0, 0.9, -0.13));
            // head, hair, face
            part_t(
                c,
                meshes.add(Sphere::new(0.12)),
                &skin,
                Transform::from_xyz(0.0, 1.73, 0.0).with_scale(v3(0.95, 1.12, 1.0)),
            );
            part_t(
                c,
                meshes.add(Sphere::new(0.127)),
                &hair,
                Transform::from_xyz(0.0, 1.785, 0.015).with_scale(v3(0.98, 0.72, 1.0)),
            );
            part(c, meshes.add(Cuboid::new(0.2, 0.12, 0.05)), &hair, v3(0.0, 1.74, 0.1));
            part(c, meshes.add(Cuboid::new(0.022, 0.045, 0.03)), &skin, v3(0.0, 1.715, -0.122));
            part(c, meshes.add(Cuboid::new(0.05, 0.008, 0.008)), &mouth, v3(0.0, 1.665, -0.113));
            for s in [-1.0f32, 1.0] {
                part(c, meshes.add(Sphere::new(0.012)), &dark, v3(0.04 * s, 1.745, -0.112));
                part(c, meshes.add(Cuboid::new(0.05, 0.01, 0.01)), &hair, v3(0.04 * s, 1.775, -0.113));
                part_t(
                    c,
                    meshes.add(Sphere::new(0.025)),
                    &skin,
                    Transform::from_xyz(0.118 * s, 1.73, 0.0).with_scale(v3(0.5, 1.0, 0.8)),
                );
                part(c, meshes.add(Cuboid::new(0.012, 0.05, 0.04)), &hair, v3(0.118 * s, 1.72, -0.03));
            }
            // legs and arms hang from pivots so they can swing
            for s in [-1.0f32, 1.0] {
                c.spawn((
                    SpatialBundle::from_transform(Transform::from_xyz(0.11 * s, 0.88, 0.0)),
                    Limb(s),
                ))
                .with_children(|l| {
                    part(l, meshes.add(Capsule3d::new(0.085, 0.56)), &trousers, v3(0.0, -0.44, 0.0));
                    part(l, meshes.add(Cuboid::new(0.14, 0.1, 0.3)), &shoe, v3(0.0, -0.83, -0.05));
                });
                c.spawn((
                    SpatialBundle::from_transform(Transform::from_xyz(0.31 * s, 1.45, 0.0)),
                    Limb(-s),
                ))
                .with_children(|l| {
                    part(l, meshes.add(Capsule3d::new(0.055, 0.42)), &suit, v3(0.0, -0.3, 0.0));
                    part(l, meshes.add(Cylinder::new(0.062, 0.03)), &shirt, v3(0.0, -0.575, 0.0));
                    part(l, meshes.add(Sphere::new(0.05)), &skin, v3(0.0, -0.64, 0.0));
                });
            }
        })
        .id()
}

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

// ------------------------------------------------------------------ main ---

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
            load: false,
            third: false,
            started: false,
            seed: 0,
        })
        .init_resource::<Level>()
        .init_resource::<Flow>()
        .init_resource::<Net>()
        .init_resource::<Menu>()
        .add_systems(Startup, setup)
        .add_systems(
            Update,
            (
                menu_system.run_if(not_started),
                net_io,
                (
                    load_level,
                    cursor_and_keys,
                    mouse_look,
                    player_move,
                    camera_update,
                    body_update,
                    limb_anim,
                    flow_update,
                    monster_ai,
                    net_apply,
                    sound_events,
                    flicker,
                    hud,
                )
                    .chain()
                    .run_if(started),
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

    // Player camera (HDR + bloom) + flashlight
    commands
        .spawn((
            Camera3dBundle {
                camera: Camera {
                    hdr: true,
                    ..default()
                },
                tonemapping: Tonemapping::TonyMcMapface,
                projection: Projection::Perspective(PerspectiveProjection {
                    fov: 1.25,
                    ..default()
                }),
                ..default()
            },
            BloomSettings::NATURAL,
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

    // Your body (red tie) and your friend's body (blue tie, with a flashlight)
    spawn_suit(&mut commands, &mut meshes, &mut mats, Color::srgb(0.55, 0.04, 0.04), Body);
    let friend = spawn_suit(&mut commands, &mut meshes, &mut mats, Color::srgb(0.1, 0.2, 0.65), RemoteBody);
    commands
        .entity(friend)
        .insert(Visibility::Hidden)
        .with_children(|c| {
            c.spawn(SpotLightBundle {
                spot_light: SpotLight {
                    intensity: 500_000.0,
                    range: 25.0,
                    outer_angle: 0.5,
                    inner_angle: 0.2,
                    ..default()
                },
                transform: Transform::from_xyz(0.0, 1.5, -0.2),
                ..default()
            });
        });

    // HUD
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
                font_size: 36.0,
                color: Color::srgb(0.9, 0.1, 0.1),
                ..default()
            },
        )
        .with_text_justify(JustifyText::Center)
        .with_style(Style {
            position_type: PositionType::Absolute,
            top: Val::Percent(25.0),
            width: Val::Percent(100.0),
            ..default()
        }),
        HudCenter,
    ));
}

// ----------------------------------------------------------- level build ---

#[allow(clippy::too_many_arguments)]
fn load_level(
    mut commands: Commands,
    mut game: ResMut<Game>,
    mut level: ResMut<Level>,
    mut flow: ResMut<Flow>,
    mut net: ResMut<Net>,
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
    let mut rng = rand::thread_rng();
    if net.mode != NetMode::Client {
        game.seed = rng.gen();
    }
    net.loaded = (game.level, game.seed);
    net.grace = 1.5;
    *level = Level::generate(game.level, game.seed);
    flow.dist.clear();
    flow.dist2.clear();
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

    let wall_mesh = cuboid_mesh(&mut meshes, CELL, WALL_H, CELL);
    let tile_mesh = cuboid_mesh(&mut meshes, CELL, 0.2, CELL);
    let wall_mat = textured(&mut mats, &mut images, th.wall, th.wall_kind);
    let floor_mat = textured(&mut mats, &mut images, th.floor, th.floor_kind);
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
                        Flicker {
                            base: th.light_power,
                            seed: rng.gen_range(0.0..100.0),
                            amount: th.flicker,
                        },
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

    // Monsters (on a client they are only mirrors of the host's monsters)
    let dist = level.bfs(level.start);
    let mut cands: Vec<(i32, i32)> = vec![];
    for j in 0..n {
        for i in 0..n {
            if dist[j as usize * level.n + i as usize] >= 12 {
                cands.push((i, j));
            }
        }
    }
    cands.shuffle(&mut rng);
    for k in 0..(th.tall + th.crawlers) {
        let Some(&(ci, cj)) = cands.get(k) else { break };
        let pos = level.center(ci, cj);
        if k < th.tall {
            let m = Monster {
                id: k,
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
                id: k,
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

    // Place the player (the joining friend starts a bit to the side)
    if let Ok(mut p) = player.get_single_mut() {
        p.pos = level.center(level.start.0, level.start.1);
        if net.mode == NetMode::Client {
            p.pos.x += 0.7;
        }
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

// ------------------------------------------------------------------ menu ---

fn menu_system(
    mut menu: ResMut<Menu>,
    mut game: ResMut<Game>,
    mut net: ResMut<Net>,
    mut ev: EventReader<KeyboardInput>,
    mut center: Query<&mut Text, (With<HudCenter>, Without<HudTop>)>,
) {
    for e in ev.read() {
        if e.state != ButtonState::Pressed {
            continue;
        }
        let stage = menu.stage;
        match stage {
            MenuStage::Main => {
                if let Key::Character(s) = &e.logical_key {
                    match s.as_str() {
                        "1" => {
                            net.mode = NetMode::Single;
                            game.started = true;
                            game.load = true;
                        }
                        "2" => match UdpSocket::bind(("0.0.0.0", PORT)) {
                            Ok(sock) => {
                                sock.set_nonblocking(true).ok();
                                net.socket = Some(sock);
                                net.mode = NetMode::Host;
                                game.started = true;
                                game.load = true;
                            }
                            Err(err) => {
                                net.error = format!("Cannot open UDP port {}: {}", PORT, err);
                            }
                        },
                        "3" => {
                            menu.stage = MenuStage::EnterIp;
                            net.error.clear();
                        }
                        _ => {}
                    }
                }
            }
            MenuStage::EnterIp => match &e.logical_key {
                Key::Character(s) => {
                    for ch in s.chars() {
                        if (ch.is_ascii_digit() || ch == '.' || ch == ':') && menu.ip.len() < 21 {
                            menu.ip.push(ch);
                        }
                    }
                }
                Key::Backspace => {
                    menu.ip.pop();
                }
                Key::Escape => {
                    menu.stage = MenuStage::Main;
                }
                Key::Enter => {
                    let text = menu.ip.trim().to_string();
                    let addr_str = if text.contains(':') {
                        text
                    } else {
                        format!("{}:{}", text, PORT)
                    };
                    match addr_str.parse::<SocketAddr>() {
                        Ok(addr) => match UdpSocket::bind("0.0.0.0:0") {
                            Ok(sock) => {
                                sock.set_nonblocking(true).ok();
                                net.socket = Some(sock);
                                net.peer = Some(addr);
                                net.mode = NetMode::Client;
                                net.error.clear();
                                menu.stage = MenuStage::Connecting;
                            }
                            Err(err) => net.error = format!("Network error: {}", err),
                        },
                        Err(_) => net.error = "That is not a valid IP address".to_string(),
                    }
                }
                _ => {}
            },
            MenuStage::Connecting => {
                if matches!(e.logical_key, Key::Escape) {
                    net.socket = None;
                    net.peer = None;
                    net.mode = NetMode::Single;
                    menu.stage = MenuStage::Main;
                }
            }
        }
    }

    let mut msg = match menu.stage {
        MenuStage::Main => format!(
            "BACKROOMS: Lost Levels\n\n[1] Single player\n[2] Host co-op (friend joins you, UDP port {})\n[3] Join a friend",
            PORT
        ),
        MenuStage::EnterIp => format!(
            "Enter the host's IP (Radmin VPN address)\nthen press Enter:\n\n{}_\n\nEsc = back",
            menu.ip
        ),
        MenuStage::Connecting => format!(
            "Connecting to {} ...\n\nIs the host already in the game?\nEsc = cancel",
            menu.ip
        ),
    };
    if !net.error.is_empty() {
        msg.push_str(&format!("\n\n{}", net.error));
    }
    if let Ok(mut t) = center.get_single_mut() {
        t.sections[0].value = msg;
    }
}

// --------------------------------------------------------------- systems ---

fn cursor_and_keys(
    keys: Res<ButtonInput<KeyCode>>,
    mouse: Res<ButtonInput<MouseButton>>,
    mut windows: Query<&mut Window, With<PrimaryWindow>>,
    mut game: ResMut<Game>,
    mut net: ResMut<Net>,
    mut torch: Query<&mut Visibility, With<Torch>>,
    mut locked: Local<bool>,
) {
    if let Ok(mut w) = windows.get_single_mut() {
        if !*locked {
            *locked = true;
            w.cursor.grab_mode = CursorGrabMode::Locked;
            w.cursor.visible = false;
        }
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
        if net.mode == NetMode::Client {
            net.restart_hold = 0.6; // ask the host to restart
        } else {
            restart(&mut game);
        }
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

#[allow(clippy::too_many_arguments)]
fn player_move(
    mut commands: Commands,
    sounds: Res<Sounds>,
    time: Res<Time>,
    keys: Res<ButtonInput<KeyCode>>,
    level: Res<Level>,
    net: Res<Net>,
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
            // soft carpet footsteps, 3 slightly different variants
            let idx = st.rem_euclid(sounds.step.len() as i32) as usize;
            commands.spawn(AudioBundle {
                source: sounds.step[idx].clone(),
                settings: PlaybackSettings::DESPAWN
                    .with_volume(Volume::new(if p.sprinting { 0.45 } else { 0.28 })),
            });
        }
    }

    // On a client the host decides when the level changes.
    if net.mode != NetMode::Client && level.cell_of(p.pos) == level.exit {
        commands.spawn(AudioBundle {
            source: sounds.chime.clone(),
            settings: PlaybackSettings::DESPAWN.with_volume(Volume::new(0.7)),
        });
        advance(&mut game);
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
    mut body: Query<(&mut Transform, &mut Visibility, &mut Walk), With<Body>>,
) {
    let Ok(p) = players.get_single() else { return };
    for (mut tf, mut vis, mut walk) in &mut body {
        tf.translation = Vec3::new(p.pos.x, 0.0, p.pos.z);
        tf.rotation = Quat::from_rotation_y(p.yaw);
        if game.dead {
            tf.rotation = tf.rotation * Quat::from_rotation_x(-1.45);
            tf.translation.y = 0.15;
        }
        walk.phase = p.bob;
        walk.moving = p.moving;
        *vis = if game.third {
            Visibility::Visible
        } else {
            Visibility::Hidden
        };
    }
}

fn limb_anim(mut limbs: Query<(&mut Transform, &Limb, &Parent)>, walks: Query<&Walk>) {
    for (mut tf, limb, parent) in &mut limbs {
        if let Ok(w) = walks.get(parent.get()) {
            let swing = if w.moving { w.phase.sin() * 0.7 } else { 0.0 };
            tf.rotation = Quat::from_rotation_x(swing * limb.0);
        }
    }
}

fn flow_update(
    time: Res<Time>,
    level: Res<Level>,
    net: Res<Net>,
    players: Query<&Player>,
    mut flow: ResMut<Flow>,
) {
    let Ok(p) = players.get_single() else { return };
    flow.timer += time.delta_seconds();
    if flow.timer < 0.2 && flow.dist.len() == level.n * level.n && !flow.dist.is_empty() {
        return;
    }
    flow.timer = 0.0;
    flow.dist = level.bfs(level.cell_of(p.pos));
    flow.dist2 = if net.mode == NetMode::Host && remote_active(&net, time.elapsed_seconds()) {
        level.bfs(level.cell_of(net.remote.pos))
    } else {
        vec![]
    };
}

#[allow(clippy::too_many_arguments)]
fn monster_ai(
    time: Res<Time>,
    level: Res<Level>,
    flow: Res<Flow>,
    net: Res<Net>,
    mut game: ResMut<Game>,
    players: Query<&Player>,
    mut monsters: Query<(&mut Transform, &mut Monster)>,
) {
    // On a client the monsters just mirror the host (see net_apply).
    if net.mode == NetMode::Client {
        return;
    }
    let Ok(p) = players.get_single() else { return };
    if game.dead || game.won || level.n == 0 || flow.dist.is_empty() {
        return;
    }
    let dt = time.delta_seconds();
    let ppos = Vec3::new(p.pos.x, 0.0, p.pos.z);
    let rem_active = net.mode == NetMode::Host && remote_active(&net, time.elapsed_seconds());
    let rpos = Vec3::new(net.remote.pos.x, 0.0, net.remote.pos.z);
    let mut rng = rand::thread_rng();

    for (mut tf, mut m) in &mut monsters {
        let cell = level.cell_of(tf.translation);
        let d = flow.at(&level, cell.0, cell.1) as f32;
        let detect = if p.sprinting { m.detect * 1.6 } else { m.detect };
        m.chasing = if m.chasing { d < detect * 1.5 } else { d < detect };
        let speed = if m.chasing { m.run } else { m.walk };

        if m.chasing && d <= 1.0 {
            let near = if rem_active
                && (tf.translation - rpos).length() < (tf.translation - ppos).length()
            {
                rpos
            } else {
                ppos
            };
            m.target = near;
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
        let mut caught = diff.length() < 1.0;
        if rem_active {
            let mut dr = tf.translation - rpos;
            dr.y = 0.0;
            if dr.length() < 1.0 {
                caught = true;
            }
        }
        if caught {
            game.dead = true;
        }
    }
}

// ------------------------------------------------------------- networking ---

#[allow(clippy::too_many_arguments)]
fn net_io(
    time: Res<Time>,
    mut net: ResMut<Net>,
    mut game: ResMut<Game>,
    level: Res<Level>,
    players: Query<&Player>,
    monsters: Query<(&Transform, &Monster)>,
) {
    if net.mode == NetMode::Single || net.socket.is_none() {
        return;
    }
    let now = time.elapsed_seconds();
    let dt = time.delta_seconds();
    net.grace = (net.grace - dt).max(0.0);
    net.restart_hold = (net.restart_hold - dt).max(0.0);

    // ---- receive ----
    let mut incoming: Vec<(String, SocketAddr)> = vec![];
    if let Some(sock) = net.socket.as_ref() {
        let mut buf = [0u8; 2048];
        for _ in 0..64 {
            match sock.recv_from(&mut buf) {
                Ok((n, addr)) => {
                    incoming.push((String::from_utf8_lossy(&buf[..n]).to_string(), addr))
                }
                Err(_) => break,
            }
        }
    }
    let mode = net.mode;
    for (msg, addr) in incoming {
        let parts: Vec<&str> = msg.split('|').collect();
        let f = |i: usize| -> f32 {
            parts
                .get(i)
                .and_then(|s| s.parse::<f32>().ok())
                .unwrap_or(0.0)
        };
        match (mode, parts[0]) {
            (NetMode::Host, "HELLO") => {
                if net.peer.is_none() {
                    net.peer = Some(addr);
                }
            }
            (NetMode::Host, "POS") if parts.len() >= 7 => {
                if net.peer.is_none() {
                    net.peer = Some(addr);
                }
                if net.peer == Some(addr) {
                    net.remote.pos = Vec3::new(f(1), 0.0, f(2));
                    net.remote.yaw = f(3);
                    net.remote.moving = f(4) > 0.5;
                    net.remote.bob = f(5);
                    net.remote.restart = f(6) > 0.5;
                    if !net.remote.seen {
                        net.remote.snap = true;
                    }
                    net.remote.seen = true;
                    net.remote.last_seen = now;
                }
            }
            (NetMode::Client, "S") if parts.len() >= 12 => {
                let lvl = parts[1].parse::<usize>().unwrap_or(0).min(LEVELS - 1);
                let seed = parts[2].parse::<u64>().unwrap_or(0);
                game.started = true;
                if net.loaded != (lvl, seed) {
                    game.level = lvl;
                    game.seed = seed;
                    game.load = true;
                    net.loaded = (lvl, seed);
                }
                game.dead = parts[3] == "1";
                game.won = parts[4] == "1";
                net.remote.pos = Vec3::new(f(5), 0.0, f(6));
                net.remote.yaw = f(7);
                net.remote.moving = f(8) > 0.5;
                net.remote.bob = f(9);
                if !net.remote.seen {
                    net.remote.snap = true;
                }
                net.remote.seen = true;
                net.remote.last_seen = now;
                net.mons.clear();
                for chunk in parts[11].split(';') {
                    let v: Vec<&str> = chunk.split(',').collect();
                    if v.len() >= 5 {
                        net.mons.push(MonSnap {
                            id: v[0].parse::<usize>().unwrap_or(0),
                            x: v[1].parse::<f32>().unwrap_or(0.0),
                            z: v[2].parse::<f32>().unwrap_or(0.0),
                            yaw: v[3].parse::<f32>().unwrap_or(0.0),
                            chase: v[4] == "1",
                        });
                    }
                }
            }
            _ => {}
        }
    }

    // ---- host: friend restarts / reaches the exit ----
    if net.mode == NetMode::Host && remote_active(&net, now) {
        if net.remote.restart && (game.dead || game.won) {
            net.remote.restart = false;
            restart(&mut game);
        }
        if net.grace == 0.0
            && !game.dead
            && !game.won
            && level.n > 0
            && level.cell_of(net.remote.pos) == level.exit
        {
            advance(&mut game);
        }
    }

    // ---- send (30 times per second) ----
    net.timer += dt;
    if net.timer < 1.0 / 30.0 {
        return;
    }
    net.timer = 0.0;
    let Ok(p) = players.get_single() else { return };
    let Some(peer) = net.peer else { return };
    let text = match net.mode {
        NetMode::Host => {
            let mut ms = String::new();
            let mut count = 0;
            for (tf, m) in &monsters {
                let yaw = tf.rotation.to_euler(EulerRot::YXZ).0;
                ms.push_str(&format!(
                    "{},{:.2},{:.2},{:.2},{};",
                    m.id, tf.translation.x, tf.translation.z, yaw, m.chasing as u8
                ));
                count += 1;
            }
            format!(
                "S|{}|{}|{}|{}|{:.2}|{:.2}|{:.3}|{}|{:.2}|{}|{}",
                game.level,
                game.seed,
                game.dead as u8,
                game.won as u8,
                p.pos.x,
                p.pos.z,
                p.yaw,
                p.moving as u8,
                p.bob,
                count,
                ms
            )
        }
        _ => {
            if game.started {
                format!(
                    "POS|{:.2}|{:.2}|{:.3}|{}|{:.2}|{}",
                    p.pos.x,
                    p.pos.z,
                    p.yaw,
                    p.moving as u8,
                    p.bob,
                    (net.restart_hold > 0.0) as u8
                )
            } else {
                "HELLO".to_string()
            }
        }
    };
    if let Some(sock) = net.socket.as_ref() {
        let _ = sock.send_to(text.as_bytes(), peer);
    }
}

#[allow(clippy::too_many_arguments)]
fn net_apply(
    time: Res<Time>,
    game: Res<Game>,
    mut net: ResMut<Net>,
    mut monsters: Query<(&mut Transform, &mut Monster), Without<RemoteBody>>,
    mut remote_body: Query<
        (&mut Transform, &mut Visibility, &mut Walk),
        (With<RemoteBody>, Without<Monster>),
    >,
) {
    let dt = time.delta_seconds();
    let now = time.elapsed_seconds();
    let k = 1.0 - (-14.0 * dt).exp();

    // friend's body
    let active = net.mode != NetMode::Single && remote_active(&net, now);
    let snap = net.remote.snap;
    for (mut tf, mut vis, mut walk) in &mut remote_body {
        if !active {
            *vis = Visibility::Hidden;
            continue;
        }
        *vis = Visibility::Visible;
        let target = Vec3::new(net.remote.pos.x, 0.0, net.remote.pos.z);
        let mut rot = Quat::from_rotation_y(net.remote.yaw);
        if snap || (tf.translation - target).length() > 8.0 {
            tf.translation = target;
        } else {
            tf.translation = tf.translation.lerp(target, k);
        }
        if game.dead {
            rot = rot * Quat::from_rotation_x(-1.45);
            tf.translation.y = 0.15;
        }
        tf.rotation = tf.rotation.slerp(rot, k);
        walk.phase = net.remote.bob;
        walk.moving = net.remote.moving;
    }
    if snap {
        net.remote.snap = false;
    }

    // client: mirror the host's monsters
    if net.mode == NetMode::Client {
        for (mut tf, mut m) in &mut monsters {
            if let Some(s) = net.mons.iter().find(|s| s.id == m.id) {
                let target = Vec3::new(s.x, 0.0, s.z);
                if (tf.translation - target).length() > 6.0 {
                    tf.translation = target;
                } else {
                    tf.translation = tf.translation.lerp(target, k);
                }
                tf.rotation = tf.rotation.slerp(Quat::from_rotation_y(s.yaw), k);
                m.chasing = s.chase;
            }
        }
    }
}

// ----------------------------------------------------------------- misc ---

fn flicker(time: Res<Time>, mut q: Query<(&mut PointLight, &Flicker)>) {
    let t = time.elapsed_seconds();
    for (mut l, f) in &mut q {
        let a = (t * 23.0 + f.seed).sin() * (t * 7.3 + f.seed * 1.7).sin();
        let thr = 0.975 - f.amount * 0.12;
        let mut k = 1.0 + 0.03 * (t * 120.0 + f.seed).sin();
        if a > thr {
            k = 0.12;
        } else if f.amount > 0.0 && a > thr - 0.12 {
            k = 1.0 - f.amount * 0.6;
        }
        l.intensity = f.base * k;
    }
}

fn hud(
    game: Res<Game>,
    net: Res<Net>,
    time: Res<Time>,
    players: Query<&Player>,
    monsters: Query<&Monster>,
    mut top: Query<&mut Text, (With<HudTop>, Without<HudCenter>)>,
    mut center: Query<&mut Text, (With<HudCenter>, Without<HudTop>)>,
) {
    let Ok(p) = players.get_single() else { return };
    let filled = (p.stamina * 20.0) as usize;
    let bar = format!("{}{}", "#".repeat(filled), "-".repeat(20 - filled.min(20)));
    let danger = monsters.iter().any(|m| m.chasing);
    let coop = match net.mode {
        NetMode::Single => String::new(),
        NetMode::Host => {
            if remote_active(&net, time.elapsed_seconds()) {
                "\nCO-OP: friend connected".to_string()
            } else {
                format!("\nCO-OP: waiting for your friend (UDP port {})...", PORT)
            }
        }
        NetMode::Client => "\nCO-OP: connected to host".to_string(),
    };
    if let Ok(mut t) = top.get_single_mut() {
        t.sections[0].value = format!(
            "{}\nStamina [{}]{}{}\n[WASD] move  [Shift] run  [F] flashlight  [V] 3rd person  [Esc] mouse\nFind the green door.{}",
            theme(game.level).name,
            bar,
            if p.exhausted { " EXHAUSTED" } else { "" },
            coop,
            if danger { "\n!!! SOMETHING IS HUNTING YOU !!!" } else { "" },
        );
    }
    if let Ok(mut t) = center.get_single_mut() {
        let can_restart = if net.mode == NetMode::Client {
            "Press R to ask the host to restart"
        } else {
            "Press R to try again"
        };
        t.sections[0].value = if game.won {
            format!("YOU ESCAPED THE BACKROOMS\n{}", can_restart)
        } else if game.dead {
            format!("YOU WERE CAUGHT\n{}", can_restart)
        } else {
            String::new()
        };
    }
}

// ---------------------------------------------------------------- sounds ---

const SR: u32 = 22050;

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

    // Soft muffled carpet footsteps: slow attack (no click), low-passed noise
    // plus a low thump. Three variants so it never sounds repetitive.
    let mut step = vec![];
    for (seed, alpha, thump) in [(7u32, 0.05f32, 52.0f32), (13, 0.07, 60.0), (29, 0.09, 68.0)] {
        let mut nz = Noise(seed);
        let mut lp = 0.0f32;
        step.push(add(synth(0.3, |t| {
            lp += alpha * (nz.next() - lp);
            let attack = (t / 0.012).min(1.0);
            let env = (-t * 15.0).exp();
            (lp * 5.0 + 0.5 * (TAU * thump * t).sin() * (-t * 20.0).exp()) * attack * env * 0.8
        })));
    }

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
