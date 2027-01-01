//! The brief's determinism test: fill 8 clouds in a fixed test level (all
//! three styles, a smoke wall and a filled box among them), run 10,000 seeded
//! segment queries over their lifetimes (with bullets and explosions along
//! the way) and hash every result; in metres, in Z-up inches, and once more
//! with the faceted core rule and volumetric samples half a voxel apart; and
//! apart from those, with the faceted chord rule, with explosions that walls
//! stop, and with crisp ones. And hash levels voxelised from meshes and from
//! thin boxes, with clouds filled in them, and clouds and smoke walls popped
//! right against walls and a little under the ground, and which clouds
//! explosions right against walls reach. And how wind goes through levels, and
//! clouds that grow with it.
//! The hashes must be the same on every platform the game ships on: run this
//! in CI on each.

mod common;

use smokescreen::glam::Vec3;
use smokescreen::*;

/// Recorded on aarch64-apple-darwin; CI checks it on x86-64 Linux and Windows
/// too. Any platform (or optimisation level, or CPU feature set) that differs
/// breaks lockstep.
const EXPECTED: u64 = 0x9fe6_c015_d40a_21a0;

struct Fnv(u64);

impl Fnv {
    fn word(&mut self, w: u32) {
        for b in w.to_le_bytes() {
            self.0 ^= b as u64;
            self.0 = self.0.wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
    fn vec(&mut self, v: Vec3) {
        self.word(v.x.to_bits());
        self.word(v.y.to_bits());
        self.word(v.z.to_bits());
    }
}

fn run(units: Units, rule: FacetRule, steps: VolumeSteps, hash: &mut Fnv) -> u32 {
    let mut config = Config::new(units, 128.0);
    config.tuning.facet_rule = rule;
    config.tuning.volume_steps = steps;
    run_with(config, false, hash)
}

/// With `crisp`, its explosions are crisp ones.
fn run_with(config: Config, crisp: bool, hash: &mut Fnv) -> u32 {
    let units = config.units;
    let mut smokes = Smokes::new(config, common::level_in(units));
    let pops = common::pops();
    let mut ids = Vec::new();
    for (i, (origin, seed)) in pops.iter().enumerate() {
        let style = [Style::Faceted, Style::Volumetric, Style::Crystal][i % 3];
        let mut spec = CloudSpec::new(units.from_internal(*origin), 37 * i as u64, *seed, style);
        // A smoke wall and a filled box among the grenades.
        if i == 4 {
            spec.source = CloudSource::Line {
                end: units.from_internal(*origin + Vec3::new(6.0, 0.5, 2.0)),
            };
        }
        if i == 6 {
            let half = units.dir_from_internal(Vec3::new(2.5, 1.0, 1.5)) / units.metres_per_unit;
            spec.source = CloudSource::Box { half_extents: half };
        }
        ids.push(smokes.pop(spec));
    }
    let mut rng = common::Rng(0x5eed_1234_abcd_ef01);
    let lo = Vec3::new(-18.0, 0.0, -12.0);
    let hi = Vec3::new(18.0, 4.5, 16.0);
    let mut queries = 0;
    let end = 21 * 128;
    for tick in 0..end {
        smokes.advance(tick);
        if tick % 61 == 0 {
            let a = units.from_internal(rng.point(lo, hi));
            let b = units.from_internal(rng.point(lo, hi));
            smokes.bullet(a, b, tick);
        }
        if tick % 397 == 100 {
            let c = units.from_internal(rng.point(lo, hi));
            if crisp {
                smokes.crisp_explosion(c, None, tick);
            } else {
                smokes.explosion(c, None, tick);
            }
        }
        if tick % 8 == 0 {
            // 10,000 queries over the run: about 30 every 8 ticks.
            for _ in 0..30 {
                if queries == 10_000 {
                    break;
                }
                let a = units.from_internal(rng.point(lo, hi));
                let b = units.from_internal(rng.point(lo, hi));
                hash.word(smokes.occlusion(a, b, tick).to_bits());
                hash.word(smokes.blocks_sight(a, b, tick) as u32);
                hash.word(smokes.density_at(a, tick).to_bits());
                queries += 1;
            }
        }
    }
    // The clouds themselves.
    for id in ids {
        let Some(cloud) = smokes.cloud(id) else {
            continue;
        };
        let Some(shape) = cloud.shape() else {
            continue;
        };
        for &b in shape.grid.distance.iter().chain(&shape.grid.region) {
            hash.word(b as u32);
        }
        if let Some(f) = &shape.facets {
            for p in &f.puffs {
                hash.vec(p.center);
                hash.vec(p.axis);
                hash.word(p.radius.to_bits());
                hash.word(p.room.to_bits());
                hash.word(p.spin.to_bits());
                hash.word(p.phase.to_bits());
                hash.word(p.shape as u32);
            }
        }
    }
    queries
}

#[test]
fn determinism_hash() {
    let mut hash = Fnv(0xcbf2_9ce4_8422_2325);
    let n = run(Units::METRES_Y_UP, FacetRule::Exact, VolumeSteps::Voxel, &mut hash);
    let m = run(common::z_up_inches(), FacetRule::Exact, VolumeSteps::Voxel, &mut hash);
    let c = run(Units::METRES_Y_UP, FacetRule::Core, VolumeSteps::HalfVoxel, &mut hash);
    assert_eq!((n, m, c), (10_000, 10_000, 10_000));
    println!("determinism hash: {:#018x}", hash.0);
    if EXPECTED != 0 {
        assert_eq!(hash.0, EXPECTED, "results differ from the recorded platform");
    }
}

/// Recorded on aarch64-apple-darwin, like `EXPECTED`. The faceted chord
/// rule's runs have a hash of their own, so that adding the rule left
/// `EXPECTED` as it was.
const EXPECTED_CHORDS: u64 = 0x82fe_2063_330b_c7e5;

#[test]
fn determinism_hash_chords() {
    let mut hash = Fnv(0xcbf2_9ce4_8422_2325);
    let n = run(Units::METRES_Y_UP, FacetRule::Chords, VolumeSteps::Voxel, &mut hash);
    let m = run(common::z_up_inches(), FacetRule::Chords, VolumeSteps::Voxel, &mut hash);
    assert_eq!((n, m), (10_000, 10_000));
    println!("chord rule determinism hash: {:#018x}", hash.0);
    if EXPECTED_CHORDS != 0 {
        assert_eq!(hash.0, EXPECTED_CHORDS, "results differ from the recorded platform");
    }
}

/// Recorded on aarch64-apple-darwin, like `EXPECTED`. The runs whose
/// explosions walls stop have a hash of their own too.
const EXPECTED_WALLS: u64 = 0x3b5a_a798_dd46_b0ab;

/// Explosions that walls stop (`HoleSettings::explosion_through_walls` off),
/// wide enough that each is near several clouds.
#[test]
fn determinism_hash_walls() {
    let mut hash = Fnv(0xcbf2_9ce4_8422_2325);
    for units in [Units::METRES_Y_UP, common::z_up_inches()] {
        let mut config = Config::new(units, 128.0);
        let holes = config.tuning.holes.as_mut().unwrap();
        holes.explosion_radius *= 3.0;
        holes.explosion_through_walls = false;
        assert_eq!(run_with(config, false, &mut hash), 10_000);
    }
    println!("determinism hash with walls that stop explosions: {:#018x}", hash.0);
    if EXPECTED_WALLS != 0 {
        assert_eq!(hash.0, EXPECTED_WALLS, "results differ from the recorded platform");
    }
}

/// Recorded on aarch64-apple-darwin, like `EXPECTED`. The runs with crisp
/// explosions have a hash of their own too.
const EXPECTED_CRISP: u64 = 0x0862_717f_5d43_d279;

/// Crisp explosions (`Smokes::crisp_explosion`), a grenade's size and up.
#[test]
fn determinism_hash_crisp_explosions() {
    let mut hash = Fnv(0xcbf2_9ce4_8422_2325);
    for (units, wider) in [(Units::METRES_Y_UP, 1.3), (common::z_up_inches(), 3.0)] {
        let mut config = Config::new(units, 128.0);
        config.tuning.holes.as_mut().unwrap().explosion_radius *= wider;
        assert_eq!(run_with(config, true, &mut hash), 10_000);
    }
    println!("determinism hash with crisp explosions: {:#018x}", hash.0);
    if EXPECTED_CRISP != 0 {
        assert_eq!(hash.0, EXPECTED_CRISP, "results differ from the recorded platform");
    }
}

/// Recorded on aarch64-apple-darwin, like `EXPECTED`.
const EXPECTED_MESHES: u64 = 0xbc6c_46b4_1ab5_4b9b;

/// Hash a voxelised level, and the test clouds filled in it. How many of their
/// voxels are padded?
fn hash_level(units: Units, voxels: &VoxelObstacles, hash: &mut Fnv) -> u32 {
    for chunk in voxels.to_bytes().chunks(4) {
        let mut w = [0u8; 4];
        w[..chunk.len()].copy_from_slice(chunk);
        hash.word(u32::from_le_bytes(w));
    }
    let config = Config::new(units, 128.0);
    let mut padded = 0;
    for (origin, seed) in common::pops() {
        let spec = CloudSpec::new(units.from_internal(origin), 0, seed, Style::Volumetric);
        let shape = fill_cloud(&config, &spec, voxels);
        for (&d, &o) in shape.grid.distance.iter().zip(&shape.grid.occupancy) {
            hash.word(d as u32 | (o as u32) << 8);
            padded += (o == grid::occupancy::PADDED) as u32;
        }
    }
    padded
}

/// The test level's boxes as meshes facing outwards, a few of them turned to
/// an angle, on a floor.
fn meshes() -> Vec<[Vec3; 3]> {
    let mut triangles = Vec::new();
    // Turned about y by an angle with an exact cosine (0.8) and sine (0.6).
    let turn = |v: Vec3| Vec3::new(0.8 * v.x - 0.6 * v.z, v.y, 0.6 * v.x + 0.8 * v.z);
    for (k, (lo, hi)) in common::boxes().into_iter().enumerate() {
        let p = |i: usize| {
            let v = Vec3::new(
                if i & 1 == 0 { lo.x } else { hi.x },
                if i & 2 == 0 { lo.y } else { hi.y },
                if i & 4 == 0 { lo.z } else { hi.z },
            );
            if k % 4 == 3 { turn(v) } else { v }
        };
        // Faces as corner indices, counter-clockwise seen from outside.
        for f in [
            [0, 4, 6, 2],
            [1, 3, 7, 5],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 2, 3, 1],
            [4, 5, 7, 6],
        ] {
            triangles.push([p(f[0]), p(f[1]), p(f[2])]);
            triangles.push([p(f[0]), p(f[2]), p(f[3])]);
        }
    }
    // A floor 3 cm above the voxel lattice.
    for t in [
        [
            Vec3::new(-30.0, 0.03, -30.0),
            Vec3::new(-30.0, 0.03, 30.0),
            Vec3::new(30.0, 0.03, 30.0),
        ],
        [
            Vec3::new(-30.0, 0.03, -30.0),
            Vec3::new(30.0, 0.03, 30.0),
            Vec3::new(30.0, 0.03, -30.0),
        ],
    ] {
        triangles.push(t);
    }
    triangles
}

/// Voxelising triangles (what `SmokeObstacle` does on every machine that
/// doesn't load shipped bytes) gives the same voxels everywhere, and so the
/// same clouds: the test level's meshes, voxelised and filled.
#[test]
fn voxelised_meshes_are_the_same_everywhere() {
    let voxels = VoxelObstacles::from_triangles(&meshes(), 0.3, 1.2, UpAxis::Y);
    let mut hash = Fnv(0xcbf2_9ce4_8422_2325);
    let padded = hash_level(Units::METRES_Y_UP, &voxels, &mut hash);
    println!("mesh determinism hash: {:#018x} ({padded} padded voxels)", hash.0);
    assert!(padded > 100, "only {padded} padded voxels");
    if EXPECTED_MESHES != 0 {
        assert_eq!(
            hash.0, EXPECTED_MESHES,
            "voxels or clouds differ from the recorded platform"
        );
    }
}

/// Recorded on aarch64-apple-darwin, like `EXPECTED`.
const EXPECTED_THIN: u64 = 0x0f5a_8e01_dc35_9fc9;

/// Boxes too thin to reach far into any voxel, which the levels above have
/// none of: panes and floors up to 6 cm thick around the test clouds, every
/// other one right on a voxel boundary, in metres and in Z-up inches.
#[test]
fn thin_boxes_are_the_same_everywhere() {
    let mut hash = Fnv(0xcbf2_9ce4_8422_2325);
    for units in [Units::METRES_Y_UP, common::z_up_inches()] {
        let voxel_size = Config::new(units, 128.0).tuning.voxel_size;
        let mut rng = common::Rng(0x0714_b0c5_0000_0001);
        let boxes = (0..48).map(|i| {
            let (near, _) = common::pops()[i % 8];
            let axis = i / 8 % 3;
            let mut middle = near + rng.point(Vec3::new(-4.0, 0.3, -4.0), Vec3::new(4.0, 3.5, 4.0));
            let mut size = rng.point(Vec3::splat(1.0), Vec3::splat(4.0));
            size[axis] = rng.range(0.0, 0.06);
            if i % 2 == 0 {
                middle[axis] = (middle[axis] / 0.3).round() * 0.3;
            }
            let (a, b) = (
                units.from_internal(middle - 0.5 * size),
                units.from_internal(middle + 0.5 * size),
            );
            ObstacleBox {
                min: a.min(b),
                max: a.max(b),
            }
        });
        let level = BoxObstacles {
            boxes: boxes.collect(),
            ground: Some(FlatGround::new(0.0, units.up)),
        };
        let (a, b) = (
            units.from_internal(Vec3::new(-22.0, -1.0, -17.0)),
            units.from_internal(Vec3::new(22.0, 6.0, 17.0)),
        );
        let voxels = VoxelObstacles::from_level(a.min(b), a.max(b), voxel_size, &level);
        hash_level(units, &voxels, &mut hash);
    }
    println!("thin box determinism hash: {:#018x}", hash.0);
    if EXPECTED_THIN != 0 {
        assert_eq!(
            hash.0, EXPECTED_THIN,
            "voxels or clouds differ from the recorded platform"
        );
    }
}

/// Recorded on aarch64-apple-darwin, like `EXPECTED`.
const EXPECTED_STARTS: u64 = 0x4c43_4d7d_6514_1109;

/// Recorded on aarch64-apple-darwin, like `EXPECTED`. The same with smoke
/// walls, apart, so that adding them left `EXPECTED_STARTS` as it was.
const EXPECTED_LINES: u64 = 0xc4e3_4d95_34e0_a154;

/// Smoke popped right against the walls of the test level, where a rule of
/// its own decides which voxel it starts from: against every side of every
/// box, as boxes in metres and in Z-up inches, and as meshes.
#[test]
fn pops_against_walls_are_the_same_everywhere() {
    let hash = pops_against_walls(false);
    println!("determinism hash of pops against walls: {hash:#018x}");
    if EXPECTED_STARTS != 0 {
        assert_eq!(hash, EXPECTED_STARTS, "the clouds differ from the recorded platform");
    }
}

/// Smoke walls along the same sides and over the tops of the same boxes,
/// which reach into the voxels they lie in.
#[test]
fn smoke_walls_against_walls_are_the_same_everywhere() {
    let hash = pops_against_walls(true);
    println!("determinism hash of smoke walls against walls: {hash:#018x}");
    if EXPECTED_LINES != 0 {
        assert_eq!(hash, EXPECTED_LINES, "the clouds differ from the recorded platform");
    }
}

/// Recorded on aarch64-apple-darwin, like `EXPECTED`.
const EXPECTED_BLASTS: u64 = 0x75ca_85f5_9a02_2cc8;

/// Explosions right against the same sides and tops, where a rule of its own
/// decides which voxels their lines start from: which clouds they reach.
#[test]
fn blasts_against_walls_are_the_same_everywhere() {
    let mut hash = Fnv(0xcbf2_9ce4_8422_2325);
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0006);
    let voxels = VoxelObstacles::from_triangles(&meshes(), 0.3, 1.2, UpAxis::Y);
    let metres = Units::METRES_Y_UP;
    let mut reached = 0;
    // Mostly the meshes, as only they are hollow.
    for (units, level) in [
        (metres, &common::level_in(metres) as &dyn Level),
        (common::z_up_inches(), &common::level_in(common::z_up_inches())),
        (metres, &voxels),
        (metres, &voxels),
        (metres, &voxels),
    ] {
        let mut config = Config::new(units, 128.0);
        config.tuning.max_holes_per_cloud = 128;
        config.tuning.holes.as_mut().unwrap().explosion_through_walls = false;
        let mut smokes = Smokes::new(config, level);
        for (i, (origin, seed)) in common::pops().into_iter().enumerate() {
            let style = [Style::Volumetric, Style::Faceted, Style::Crystal][i % 3];
            smokes.pop(CloudSpec::new(units.from_internal(origin), 0, seed, style));
        }
        for (lo, hi) in common::boxes() {
            for side in 0..5 {
                let mut at = rng.point(lo, hi);
                // At its foot or higher up, and as much as 2 cm inside it.
                at.y = lo.y + rng.range(0.03, 1.5);
                let away = rng.range(-0.02, 0.3);
                match side {
                    0 => at.x = lo.x - away,
                    1 => at.x = hi.x + away,
                    2 => at.z = lo.z - away,
                    3 => at.z = hi.z + away,
                    _ => at.y = hi.y + 0.1 * away,
                }
                smokes.explosion(units.from_internal(at), Some(units.length_from_internal(8.0)), 500);
            }
        }
        for cloud in smokes.view(520).clouds() {
            reached += cloud.state.holes.len();
            hash.word(cloud.state.holes.len() as u32);
            for hole in &cloud.state.holes {
                hash.vec(hole.a);
            }
        }
    }
    println!(
        "determinism hash of blasts against walls: {:#018x}, {reached} reached",
        hash.0
    );
    if EXPECTED_BLASTS != 0 {
        assert_eq!(
            hash.0, EXPECTED_BLASTS,
            "the explosions reach other clouds than on the recorded platform"
        );
    }
}

/// Recorded on aarch64-apple-darwin, like `EXPECTED`.
const EXPECTED_SUNK: u64 = 0x06cc_4e27_14bb_08ca;

/// Smoke popped a little under the ground, where a rule of its own decides
/// which voxel above it starts from: grenades and smoke walls, under a terrain
/// with hills, in metres and in Z-up inches.
#[test]
fn pops_under_the_ground_are_the_same_everywhere() {
    let mut hash = Fnv(0xcbf2_9ce4_8422_2325);
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0007);
    // A height every metre, and two triangles in each square between them.
    let heights: Vec<f32> = (0..21 * 21).map(|_| rng.range(0.0, 0.8)).collect();
    let at = |x: usize, z: usize| Vec3::new(x as f32 - 10.0, heights[21 * z + x], z as f32 - 10.0);
    let mut terrain = Vec::new();
    for (x, z) in (0..400).map(|i| (i % 20, i / 20)) {
        let [a, b, c, d] = [at(x, z), at(x, z + 1), at(x + 1, z + 1), at(x + 1, z)];
        terrain.extend([[a, b, c], [a, c, d]]);
    }
    for units in [Units::METRES_Y_UP, common::z_up_inches()] {
        let config = Config::new(units, 128.0);
        let v = config.tuning.voxel_size;
        let triangles: Vec<_> = terrain.iter().map(|t| t.map(|p| units.from_internal(p))).collect();
        let level = VoxelObstacles::from_triangles(&triangles, v, v, units.up);
        for i in 0..60 {
            // Under the middle of a triangle near the terrain's.
            let mut under = || {
                let [x, z] = [0, 1].map(|_| rng.range(5.0, 15.0) as usize);
                let [a, b, c] = terrain[2 * (20 * z + x)];
                (a + b + c) / 3.0 - rng.range(0.0, 0.4) * Vec3::Y
            };
            let style = [Style::Volumetric, Style::Faceted, Style::Crystal][i % 3];
            let m = units.metres_per_unit;
            let mut spec =
                CloudSpec::new(units.from_internal(under()), 0, i as u32, style).with_volume(10.0 / (m * m * m));
            if i % 4 == 3 {
                spec.source = CloudSource::Line {
                    end: units.from_internal(under()),
                };
            }
            let grid = fill_cloud(&config, &spec, &level).grid;
            for (&d, &o) in grid.distance.iter().zip(&grid.occupancy) {
                hash.word(d as u32 | (o as u32) << 8);
            }
        }
    }
    println!("determinism hash of pops under the ground: {:#018x}", hash.0);
    if EXPECTED_SUNK != 0 {
        assert_eq!(hash.0, EXPECTED_SUNK, "the clouds differ from the recorded platform");
    }
}

/// Recorded on aarch64-apple-darwin, like `EXPECTED`.
const EXPECTED_WIND: u64 = 0xd570_3d2a_e1b6_7e9f;

/// How wind goes through the test level, in metres, in Z-up inches and made of
/// meshes: in the middle of each cell it's kept for, which gives back what's
/// kept, and at points between them.
#[test]
fn wind_is_the_same_everywhere() {
    let mut hash = Fnv(0xcbf2_9ce4_8422_2325);
    let mut rng = common::Rng(0x0b1e_5e00_0000_0007);
    let (lo, hi) = (Vec3::new(-15.0, -0.6, -16.2), Vec3::new(20.4, 7.8, 21.0));
    let metres = Units::METRES_Y_UP;
    for (units, source) in [
        (metres, Some(common::level_in(metres))),
        (common::z_up_inches(), Some(common::level_in(common::z_up_inches()))),
        (metres, None),
    ] {
        let size = Config::new(units, 128.0).tuning.voxel_size;
        let (a, b) = (units.from_internal(lo), units.from_internal(hi));
        let voxels = match source {
            Some(level) => VoxelObstacles::from_level(a.min(b), a.max(b), size, &level),
            None => VoxelObstacles::from_triangles(&meshes(), size, 1.2, UpAxis::Y),
        };
        // Before it's worked out, it's the same everywhere.
        let wind = units.from_internal(Vec3::new(3.0, 0.0, -2.0));
        assert_eq!(voxels.air(Vec3::ZERO, wind), wind);
        let level = voxels.with_wind(units);
        let mut slowed = 0;
        let mut ask = |p: Vec3, wind: Vec3| {
            let air = level.air(units.from_internal(p), units.from_internal(wind));
            slowed += (units.to_internal(air).length() < 0.5 * wind.length()) as u32;
            hash.vec(air);
        };
        let cells = ((hi - lo) / 0.6).round().as_ivec3();
        for i in 0..cells.x * cells.y * cells.z {
            let cell = glam::IVec3::new(i % cells.x, i / cells.x % cells.y, i / cells.x / cells.y);
            let middle = lo + (cell.as_vec3() + 0.5) * 0.6;
            ask(middle, Vec3::X);
            ask(middle, Vec3::Z);
        }
        for _ in 0..5_000 {
            let wind = rng.point(Vec3::splat(-9.0), Vec3::splat(9.0));
            ask(rng.point(lo - 3.0, hi + 3.0), wind);
        }
        // Behind walls, indoors and in the ground.
        assert!(slowed > 5_000, "the level slowed only {slowed}");
    }
    println!("wind determinism hash: {:#018x}", hash.0);
    if EXPECTED_WIND != 0 {
        assert_eq!(hash.0, EXPECTED_WIND, "the wind differs from the recorded platform");
    }
}

/// Recorded on aarch64-apple-darwin, like `EXPECTED`.
const EXPECTED_GROWTH: u64 = 0xbcf4_2825_992d_4cc9;

/// Clouds that grow with the wind in the test level, in metres and in Z-up
/// inches, while the wind turns, picks up and drops, with bullets, and with
/// explosions that go through walls and ones that don't.
#[test]
fn clouds_that_grow_with_the_wind_are_the_same_everywhere() {
    let mut hash = Fnv(0xcbf2_9ce4_8422_2325);
    let growths = [
        WindGrowth::default(),
        WindGrowth {
            share: 0.2,
            ahead: 0.0,
            stays: 2.0,
        },
        WindGrowth {
            share: 0.25,
            ahead: 5.0,
            stays: 6.0,
        },
    ];
    let mut blocked = 0;
    for units in [Units::METRES_Y_UP, common::z_up_inches()] {
        let mut config = Config::new(units, 128.0);
        config.tuning.holes.as_mut().unwrap().explosion_through_walls = units.up == UpAxis::Y;
        let (a, b) = (Vec3::new(-24.0, -0.6, -18.0), Vec3::new(24.0, 7.8, 21.0));
        let (a, b) = (units.from_internal(a), units.from_internal(b));
        let size = config.tuning.voxel_size;
        let level = VoxelObstacles::from_level(a.min(b), a.max(b), size, &common::level_in(units)).with_wind(units);
        let mut smokes = Smokes::new(config, level);
        for (wind, tick) in [
            (Vec3::new(3.0, 0.0, 4.0), 0),
            (Vec3::new(6.0, 0.0, 1.0), 422),
            (Vec3::new(5.0, 0.3, 4.0), 460),
            (Vec3::new(-2.0, 0.0, 5.0), 1164),
            (Vec3::ZERO, 1900),
        ] {
            smokes.wind(units.from_internal(wind), tick);
        }
        for (i, (origin, seed)) in common::pops().into_iter().enumerate() {
            let spec = CloudSpec::new(units.from_internal(origin), 37 * i as u64, seed, Style::Volumetric);
            // One of them stays as it is.
            smokes.pop(CloudSpec {
                wind_growth: (i != 5).then_some(growths[i % 3]),
                ..spec
            });
        }
        // And a smoke wall and a box.
        let half_extents = units.from_internal(Vec3::new(3.0, 1.5, 2.0)).abs();
        let end = units.from_internal(Vec3::new(4.0, 0.05, -9.0));
        for (source, origin) in [
            (CloudSource::Line { end }, Vec3::new(-5.0, 0.05, -5.0)),
            (CloudSource::Box { half_extents }, Vec3::new(-14.0, 1.5, 2.0)),
        ] {
            let spec = CloudSpec::new(units.from_internal(origin), 300, 77, Style::Volumetric);
            smokes.pop(CloudSpec {
                source,
                wind_growth: Some(growths[0]),
                ..spec
            });
        }
        let mut rng = common::Rng(0x0006_0a7d_0000_0003);
        let (lo, hi) = (Vec3::new(-22.0, 0.1, -16.0), Vec3::new(22.0, 4.0, 18.0));
        for tick in (20..2500).step_by(31) {
            let mut point = || units.from_internal(rng.point(lo, hi));
            if tick % 7 == 0 {
                smokes.bullet(point(), point(), tick);
            }
            if tick % 5 == 0 {
                smokes.explosion(point(), None, tick);
            }
            smokes.advance(tick);
            let view = smokes.view(tick);
            for _ in 0..60 {
                let (a, b) = (point(), point());
                let blocks = view.blocks_sight(a, b);
                blocked += blocks as u32;
                hash.word(view.occlusion(a, b).to_bits());
                hash.word(blocks as u32);
            }
        }
    }
    println!(
        "determinism hash of clouds that grow with the wind: {:#018x}, {blocked} blocked",
        hash.0
    );
    // Enough of the lines go through smoke for the hash to mean something.
    assert!(blocked > 3_000, "only {blocked} lines were blocked");
    if EXPECTED_GROWTH != 0 {
        assert_eq!(hash.0, EXPECTED_GROWTH, "the clouds differ from the recorded platform");
    }
}

/// Hash the clouds popped against every side of every box of the test level:
/// grenades, or with `lines` smoke walls, on top of the boxes too.
fn pops_against_walls(lines: bool) -> u64 {
    let mut hash = Fnv(0xcbf2_9ce4_8422_2325);
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0005);
    let voxels = VoxelObstacles::from_triangles(&meshes(), 0.3, 1.2, UpAxis::Y);
    let metres = Units::METRES_Y_UP;
    for (units, level) in [
        (metres, &common::level_in(metres) as &dyn Level),
        (common::z_up_inches(), &common::level_in(common::z_up_inches())),
        (metres, &voxels),
    ] {
        let config = Config::new(units, 128.0);
        for (i, (lo, hi)) in common::boxes().into_iter().enumerate() {
            for side in 0..if lines { 5 } else { 4 } {
                let away = rng.range(0.0, 0.3);
                let mut pop = Vec3::new(
                    rng.range(lo.x, hi.x),
                    lo.y + rng.range(0.03, 0.1),
                    rng.range(lo.z, hi.z),
                );
                match side {
                    0 => pop.x = lo.x - away,
                    1 => pop.x = hi.x + away,
                    2 => pop.z = lo.z - away,
                    3 => pop.z = hi.z + away,
                    _ => pop.y = hi.y + 0.1 * away,
                }
                let style = [Style::Volumetric, Style::Faceted, Style::Crystal][(i + side) % 3];
                let m = units.metres_per_unit;
                let mut spec = CloudSpec::new(units.from_internal(pop), 0, (4 * i + side) as u32, style)
                    .with_volume(10.0 / (m * m * m));
                if lines {
                    let along = if side < 2 { Vec3::Z } else { Vec3::X };
                    spec.source = CloudSource::Line {
                        end: units.from_internal(pop + along * 3.0),
                    };
                }
                let grid = fill_cloud(&config, &spec, level).grid;
                for (&d, &o) in grid.distance.iter().zip(&grid.occupancy) {
                    hash.word(d as u32 | (o as u32) << 8);
                }
            }
        }
    }
    hash.0
}
