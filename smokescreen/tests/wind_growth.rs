//! Clouds that grow with the wind ([`CloudSpec::wind_growth`], [`Smokes::wind`]).

mod common;

use std::{
    collections::BTreeMap,
    sync::atomic::{AtomicU32, Ordering},
};

use smokescreen::{
    glam::{IVec3, UVec3, Vec3},
    light::{LightRays, visibility, visibility_marked},
    *,
};

const RATE: f32 = 128.0;
/// A breeze along x, in metres a second.
const BREEZE: Vec3 = Vec3::new(4.5, 0.0, 0.0);

fn config() -> Config {
    Config::new(Units::METRES_Y_UP, RATE)
}

fn tick(seconds: f32) -> u64 {
    (seconds * RATE) as u64
}

fn spec(origin: Vec3) -> CloudSpec {
    CloudSpec::new(origin, 0, 13, Style::Volumetric)
}

/// Every voxel that holds smoke at a tick, on the world's lattice, and its
/// distance.
fn voxels<L: Level>(smokes: &mut Smokes<L>, tick: u64) -> BTreeMap<[i32; 3], u8> {
    let view = smokes.view(tick);
    let cloud = view.clouds().next().expect("a cloud");
    let g = &cloud.shape.grid;
    let first = (g.min / g.voxel_size).round().as_ivec3();
    let d = g.dims.as_ivec3();
    let all = g.distance.iter().enumerate().filter(|(_, byte)| **byte != 255);
    all.map(|(i, &byte)| {
        let i = i as i32;
        let c = first + IVec3::new(i % d.x, i / d.x % d.y, i / d.x / d.y);
        (c.to_array(), byte)
    })
    .collect()
}

/// Where the smoke is on average, metres.
fn middle<L: Level>(smokes: &mut Smokes<L>, tick: u64) -> Vec3 {
    let there = voxels(smokes, tick);
    there.keys().map(centre).sum::<Vec3>() / there.len() as f32
}

/// The middle of a voxel of the world's lattice, metres.
fn centre(voxel: &[i32; 3]) -> Vec3 {
    (IVec3::from(*voxel).as_vec3() + 0.5) * 0.3
}

fn open_ground(wind_growth: Option<WindGrowth>, seed: u32) -> Smokes<FlatGround> {
    let mut smokes = Smokes::new(config(), FlatGround::default());
    smokes.wind(BREEZE, 0);
    smokes.pop(CloudSpec {
        wind_growth,
        seed,
        ..spec(Vec3::ZERO)
    });
    smokes
}

/// How far the smoke at chest height goes back and on along the wind.
fn length(smokes: &mut Smokes<FlatGround>, age: f32) -> (f32, f32) {
    let across = |x: f32| (Vec3::new(x, 1.5, -15.0), Vec3::new(x, 1.5, 15.0));
    let view = smokes.view(tick(age));
    let hidden = (-60..180).map(|i| i as f32 * 0.1).filter(|&x| {
        let (a, b) = across(x);
        view.blocks_sight(a, b)
    });
    hidden.fold((f32::MAX, f32::MIN), |(lo, hi), x| (lo.min(x), hi.max(x)))
}

/// It gets ever longer downwind, and the place it was thrown at stays hidden for
/// long.
#[test]
fn it_grows_downwind_and_leaves_smoke_behind() {
    let today = voxels(&mut open_ground(None, 13), tick(2.0)).len();
    for seed in 0..6 {
        let mut smokes = open_ground(Some(WindGrowth::default()), seed);
        let (back, on) = length(&mut open_ground(None, seed), 2.0);
        let ages = [2.0, 4.0, 6.0, 8.0, 10.0];
        let there = ages.map(|age| length(&mut smokes, age));
        println!("seed {seed}: today's from {back:.1} to {on:.1} m; it from {there:.1?}");
        assert!(
            there.windows(2).all(|w| w[1].1 > w[0].1 && w[1].0 >= w[0].0 - 0.11),
            "{there:.1?}"
        );
        assert!(there[3].1 > on + 4.0, "it grew from {on} to {}", there[3].1);
        let spot = (Vec3::new(0.0, 1.6, -12.0), Vec3::new(0.0, 1.3, 12.0));
        for age in ages.into_iter().filter(|age| *age < 9.0) {
            assert!(smokes.blocks_sight(spot.0, spot.1, tick(age)), "seed {seed}, {age} s");
        }
        for age in 2..17 {
            let much = voxels(&mut smokes, tick(age as f32)).len() as f32 / today as f32;
            assert!((1.0..=5.01).contains(&much), "{much} times as much at {age} s");
        }
    }
}

/// It's filled once a second, but it comes on all the time: never far at once,
/// and never back.
#[test]
fn its_front_comes_on_evenly() {
    for (wind, seed) in [(4.5, 5), (8.0, 82), (8.0, 159)] {
        let mut smokes = Smokes::new(config(), FlatGround::default());
        smokes.wind(Vec3::X * wind, 0);
        smokes.pop(CloudSpec {
            seed,
            ..spec(Vec3::ZERO).with_wind_growth(WindGrowth::default())
        });
        let mut front = |eighths: u64| {
            let view = smokes.view(eighths * 16);
            let hides = |x: f32| view.blocks_sight(Vec3::new(x, 1.5, -15.0), Vec3::new(x, 1.5, 15.0));
            (0..500).rev().map(|i| i as f32 * 0.05).find(|&x| hides(x)).unwrap()
        };
        let mut before = front(16);
        for eighths in 17..14 * 8 {
            let now = front(eighths);
            let step = now - before;
            assert!(
                (-0.06..0.5).contains(&step),
                "{step} m at {} s in {wind} m/s",
                eighths as f32 / 8.0
            );
            before = now;
        }
    }
}

#[test]
fn it_turns_when_the_wind_does() {
    let mut smokes = open_ground(Some(WindGrowth::default()), 13);
    smokes.wind(Vec3::new(0.0, 0.0, -4.5), tick(5.0));
    let at = [5.0, 7.0, 12.0].map(|age| middle(&mut smokes, tick(age)));
    let turned = at[2] - at[1];
    println!("{at:.1?}");
    assert!(at[0].x > 1.8 && turned.x < 1.2 && turned.z < -2.0, "{at:?}");
}

/// Once the wind has dropped and what was left behind is gone, there's nothing
/// more to work on.
#[test]
fn it_comes_to_rest_when_the_wind_drops() {
    let growth = WindGrowth {
        stays: 3.0,
        ..WindGrowth::default()
    };
    let mut smokes = open_ground(Some(growth), 13);
    smokes.wind(Vec3::ZERO, tick(4.0));
    let mut at = |age: f32| smokes.view(tick(age)).clouds().next().unwrap().shape.clone();
    assert!(!std::sync::Arc::ptr_eq(&at(3.0), &at(4.0)));
    assert!(std::sync::Arc::ptr_eq(&at(13.0), &at(14.5)));
}

/// With no wind it's the cloud it would be without any of this.
#[test]
fn calm_air_leaves_it_alone() {
    let mut stays = Smokes::new(config(), FlatGround::default());
    let mut grows = Smokes::new(config(), FlatGround::default());
    stays.pop(spec(Vec3::ZERO));
    grows.pop(spec(Vec3::ZERO).with_wind_growth(WindGrowth::default()));
    for age in [0.6, 3.0, 9.9, 16.0] {
        let same = voxels(&mut stays, tick(age)) == voxels(&mut grows, tick(age));
        assert!(same, "at {age} s");
    }
    // Nor is there anything to work on.
    for t in 0..1000 {
        grows.advance(t);
    }
    let first = grows.view(1000).clouds().next().unwrap().shape.clone();
    let later = grows.view(1500).clouds().next().unwrap().shape.clone();
    assert!(std::sync::Arc::ptr_eq(&first, &later));
}

/// A grenade that lies there for a while before it smokes does the same as any
/// other, only later: its smoke starts where it lies.
#[test]
fn a_fuse_makes_no_difference() {
    let run = |start: f32| {
        let mut smokes = Smokes::new(config(), FlatGround::default());
        smokes.wind(BREEZE, 0);
        let timeline = Timeline {
            start,
            lifetime: start + 18.0,
            ..Timeline::default()
        };
        let id = smokes.pop(
            spec(Vec3::ZERO)
                .with_timeline(timeline)
                .with_wind_growth(WindGrowth::default()),
        );
        let from = smokes.cloud(id).unwrap().start_tick();
        [1, 64, 700, 1500].map(|t| voxels(&mut smokes, from + t))
    };
    assert!(run(0.1) == run(5.0));
}

/// A room without a way out, in a wind that a careless level says blows right
/// through it.
#[test]
fn it_never_goes_through_a_wall() {
    let wall = |min: [f32; 3], max: [f32; 3]| ObstacleBox {
        min: min.into(),
        max: max.into(),
    };
    let level = BoxObstacles::new(vec![
        wall([-20.0, -1.0, -20.0], [20.0, 0.0, 20.0]),
        wall([-5.0, 0.0, -5.0], [-4.6, 4.0, 5.0]),
        wall([4.6, 0.0, -5.0], [5.0, 4.0, 5.0]),
        wall([-5.0, 0.0, -5.0], [5.0, 4.0, -4.6]),
        wall([-5.0, 0.0, 4.6], [5.0, 4.0, 5.0]),
        wall([-5.0, 4.0, -5.0], [5.0, 4.3, 5.0]),
    ]);
    let grows = WindGrowth {
        share: 0.3,
        ..WindGrowth::default()
    };
    for (way, seed, stays) in [(0.0f32, 3, 14.0), (0.8, 4, 0.0), (2.2, 5, 14.0), (4.0, 6, 14.0)] {
        let growth = WindGrowth { stays, ..grows };
        let mut smokes = Smokes::new(config(), level.clone());
        smokes.wind(Vec3::new(libm::cosf(way), 0.3, libm::sinf(way)) * 12.0, 0);
        smokes.pop(
            CloudSpec {
                seed,
                ..spec(Vec3::new(0.5, 0.05, -0.5))
            }
            .with_wind_growth(growth),
        );
        for k in 1..36 {
            for p in voxels(&mut smokes, k * 61).keys().map(centre) {
                assert!(p.x.abs() < 4.8 && p.z.abs() < 4.8 && p.y < 4.2, "{p} at {}", k * 61);
            }
        }
    }
}

/// A wall across the wind's way, with a door in it or without.
fn wall_with_door(open: bool) -> BoxObstacles {
    let wall = |z: (f32, f32)| ObstacleBox {
        min: Vec3::new(4.0, 0.0, z.0),
        max: Vec3::new(4.4, 6.0, z.1),
    };
    let sides = [wall((-20.0, -1.2)), wall((1.2, 20.0))];
    BoxObstacles::new(sides.into_iter().chain((!open).then(|| wall((-1.2, 1.2)))).collect())
}

/// It goes by the level as it is now: through a door once that has opened, and
/// no longer through one that has shut. The smoke past that is left to itself.
#[test]
fn doors_let_it_through_while_they_are_open() {
    let run = |before: bool, after: bool| {
        let mut smokes = Smokes::new(config(), wall_with_door(before));
        smokes.wind(BREEZE, 0);
        smokes.pop(spec(Vec3::new(0.0, 0.05, 0.0)).with_wind_growth(WindGrowth::default()));
        let mut past = Vec::new();
        for t in 0..=tick(14.0) {
            if t == tick(5.0) {
                smokes.set_level(wall_with_door(after));
            }
            smokes.advance(t);
            if t % 256 == 128 {
                past.push(voxels(&mut smokes, t).keys().map(centre).filter(|p| p.x > 4.4).count());
            }
        }
        past // after 1, 3, 5, ... seconds
    };
    let (open, shut) = (run(true, true), run(false, false));
    let (opens, shuts) = (run(false, true), run(true, false));
    println!("past a door that's open {open:?}, opens {opens:?}, shuts {shuts:?}");
    assert!(shut.iter().all(|n| *n == 0), "{shut:?}");
    assert!(opens[..3] == shut[..3] && opens[6] > open[6] / 2, "{opens:?}");
    assert!(
        shuts[..3] == open[..3] && shuts[2] > 100 && shuts[6] < open[6] * 3 / 4,
        "{shuts:?}"
    );
}

/// A level that fills up over all of it leaves nothing to grow, and does no
/// harm; nor does one that opens again.
#[test]
fn a_level_may_fill_up() {
    let solid = |on: bool| {
        BoxObstacles::new(
            on.then(|| ObstacleBox {
                min: Vec3::splat(-60.0),
                max: Vec3::splat(60.0),
            })
            .into_iter()
            .collect(),
        )
    };
    let mut smokes = Smokes::new(config(), solid(false));
    smokes.wind(BREEZE, 0);
    smokes.pop(spec(Vec3::new(0.0, 0.05, 0.0)).with_wind_growth(WindGrowth::default()));
    let mut much = Vec::new();
    for t in 0..=tick(12.0) {
        if t == tick(4.0) || t == tick(8.0) {
            smokes.set_level(solid(t == tick(4.0)));
        }
        smokes.advance(t);
        let view = smokes.view(t);
        let blocks = view.blocks_sight(Vec3::new(-20.0, 1.0, 0.0), Vec3::new(20.0, 1.0, 0.0));
        if t % 128 == 64 {
            much.push((view.clouds().count(), blocks));
        }
    }
    assert!(much[..4].iter().all(|m| *m == (1, true)), "{much:?}");
    assert!(much[6] == (0, false) && much[11] == (1, true), "{much:?}");
}

/// A smoke wall, and a box of smoke, each `long` across the wind: what of the
/// line from its middle to either end hides what's behind it, in metres, at one
/// age.
fn hides_across(source: CloudSource, long: f32, wind_growth: Option<WindGrowth>, seed: u32, age: f32) -> f32 {
    let mut smokes = Smokes::new(config(), FlatGround::default());
    smokes.wind(BREEZE, 0);
    let (at, volume) = match source {
        CloudSource::Box { half_extents } => (Vec3::Y * half_extents.y, Some(8.0 * half_extents.element_product())),
        _ => (Vec3::new(0.0, 0.05, -0.5 * long), None),
    };
    smokes.pop(CloudSpec {
        source,
        wind_growth,
        volume,
        seed,
        ..spec(at)
    });
    let view = smokes.view(tick(age));
    let hidden = |z: f32| view.blocks_sight(Vec3::new(-20.0, 1.0, z), Vec3::new(30.0, 1.0, z));
    let to = |way: f32| (0..100).map(|i| i as f32 * 0.1).take_while(|z| hidden(way * z)).count() as f32 * 0.1;
    to(1.0).min(to(-1.0))
}

/// A smoke wall and a box grow as a whole: no gaps open in them, and they get
/// little shorter than ones that stay.
#[test]
fn walls_and_boxes_stay_in_one_piece() {
    let half_extents = Vec3::new(2.0, 1.5, 4.0);
    let sources = [
        (
            CloudSource::Line {
                end: Vec3::new(0.0, 0.05, 3.0),
            },
            6.0,
        ),
        (
            CloudSource::Line {
                end: Vec3::new(0.0, 0.05, 5.5),
            },
            11.0,
        ),
        (CloudSource::Box { half_extents }, 8.0),
    ];
    for (source, long) in sources {
        for seed in [1, 2, 3] {
            let stays = hides_across(source, long, None, seed, 6.0);
            for age in [1.5, 2.0, 2.5, 3.0, 4.0, 6.0, 8.0, 11.0] {
                let grows = hides_across(source, long, Some(WindGrowth::default()), seed, age);
                assert!(
                    grows > stays - 0.9,
                    "{source:?}, seed {seed}, {age} s: {grows:.1} m, not {stays:.1}"
                );
            }
        }
    }
}

/// A grid that's too small for a smoke wall leaves some of it out, and does no
/// harm.
#[test]
fn a_wall_may_be_longer_than_its_grid() {
    let mut config = config();
    config.tuning.wind_grid_dims = UVec3::new(20, 12, 24);
    for end in [Vec3::new(9.0, 0.0, 9.0), Vec3::new(-14.0, 1.0, 2.0)] {
        let mut smokes = Smokes::new(config.clone(), FlatGround::default());
        smokes.wind(BREEZE, 0);
        smokes.pop(CloudSpec {
            source: CloudSource::Line { end },
            wind_growth: Some(WindGrowth::default()),
            ..spec(Vec3::ZERO)
        });
        for t in (0..tick(18.0)).step_by(16) {
            smokes.advance(t);
            let there = smokes.view(t).clouds().count();
            assert!(there == 1 || t < tick(0.5), "{end} at tick {t}");
        }
    }
}

/// Counts what a level is asked.
struct Counted<L>(L, AtomicU32);

impl<L: Level> Level for Counted<L> {
    fn is_blocked(&self, center: Vec3, half_extent: f32) -> bool {
        self.1.fetch_add(1, Ordering::Relaxed);
        self.0.is_blocked(center, half_extent)
    }
    fn is_inside(&self, point: Vec3) -> bool {
        self.1.fetch_add(1, Ordering::Relaxed);
        self.0.is_inside(point)
    }
    fn ray_hit(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> bool {
        self.0.ray_hit(origin, dir, max_dist)
    }
    fn air(&self, point: Vec3, wind: Vec3) -> Vec3 {
        self.1.fetch_add(1, Ordering::Relaxed);
        self.0.air(point, wind)
    }
}

/// It's filled again every second, but no tick has more to do than others, not
/// even as it pops. A cloud's last fill is as even as its first.
#[test]
fn the_work_is_spread_over_all_ticks() {
    let most = |wind_growth: Option<WindGrowth>| {
        let level = Counted(common::level(), AtomicU32::new(0));
        let mut smokes = Smokes::new(config(), &level);
        smokes.wind(BREEZE, 0);
        for (i, (origin, seed)) in common::pops().into_iter().enumerate() {
            smokes.pop(CloudSpec {
                wind_growth,
                ..CloudSpec::new(origin, 300 * i as u64, seed, Style::Volumetric)
            });
        }
        let ask = |t: u64| {
            level.1.store(0, Ordering::Relaxed);
            smokes.advance(t);
            smokes.view(t);
            level.1.load(Ordering::Relaxed)
        };
        (0..4500).map(ask).max().unwrap()
    };
    let (stay, grow) = (most(None), most(Some(WindGrowth::default())));
    println!("at most {stay} questions in a tick, or {grow} if they grow");
    // All of them are there at once, and each is at another point of its second.
    assert!(grow < 6_000, "{grow} questions in one tick");
}

/// The level of the other tests, where the wind only gets to the open.
struct Sheltered(BoxObstacles);

impl Level for Sheltered {
    fn is_blocked(&self, center: Vec3, half_extent: f32) -> bool {
        self.0.is_blocked(center, half_extent)
    }
    fn ray_hit(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> bool {
        self.0.ray_hit(origin, dir, max_dist)
    }
    fn air(&self, point: Vec3, wind: Vec3) -> Vec3 {
        let indoors = point.x.abs() < 9.0 && point.z > 6.0 && point.z < 15.0;
        if indoors { Vec3::ZERO } else { wind }
    }
}

const WINDS: [(Vec3, f32); 4] = [
    (Vec3::new(3.0, 0.0, 4.0), 0.0),
    (Vec3::new(6.0, 0.0, 1.0), 3.3),
    (Vec3::new(5.0, 0.0, 4.0), 3.6),
    (Vec3::new(-2.0, 0.0, 5.0), 9.1),
];

fn pops() -> Vec<CloudSpec> {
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
    let all = common::pops().into_iter().enumerate();
    all.map(|(i, (origin, seed))| {
        let spec = CloudSpec::new(origin, 37 * i as u64, seed, Style::Volumetric);
        // One of them stays as it is.
        if i == 5 {
            spec
        } else {
            spec.with_wind_growth(growths[i % 3])
        }
    })
    .collect()
}

/// What lines through all of it find, at one tick.
fn seen(smokes: &mut Smokes<Sheltered>, tick: u64, hash: &mut u64) {
    let view = smokes.view(tick);
    let mut dice = tick as u32 * 7919 + 1;
    let mut roll = |lo: f32, hi: f32| {
        dice = smokescreen::math::hash_u32(dice);
        lo + (hi - lo) * ((dice >> 8) as f32 / (1u32 << 24) as f32)
    };
    for _ in 0..60 {
        let a = Vec3::new(roll(-20.0, 20.0), roll(0.2, 3.0), roll(-14.0, 16.0));
        let b = Vec3::new(roll(-20.0, 20.0), roll(0.2, 3.0), roll(-14.0, 16.0));
        for word in [view.occlusion(a, b).to_bits(), view.blocks_sight(a, b) as u32] {
            *hash = (*hash ^ word as u64).wrapping_mul(0x0000_0100_0000_01b3);
        }
    }
}

const TICKS: [u64; 7] = [140, 400, 640, 1000, 1001, 1500, 2100];

/// Whoever works it out, and whenever: a server that hears of everything in
/// time, one with next to no time for it, a player who joins late, and one who
/// hears of the wind after everyone else has moved on.
#[test]
fn everyone_finds_the_same_cloud() {
    let world = |change: &dyn Fn(&mut Config)| {
        let mut config = config();
        // Long enough to look back over all of it.
        config.history_ticks = 4000;
        change(&mut config);
        Smokes::new(config, Sheltered(common::level()))
    };
    let shot = |smokes: &mut Smokes<Sheltered>| {
        smokes.bullet(Vec3::new(-16.0, 1.4, -9.0), Vec3::new(4.0, 1.2, -7.0), 940);
        smokes.explosion(Vec3::new(-12.0, 0.5, -7.0), None, 980);
    };
    let hashes = |smokes: &mut Smokes<Sheltered>, ticks: &[u64]| {
        let mut found: Vec<(u64, u64)> = Vec::new();
        for &tick in ticks {
            let mut hash = 0xcbf2_9ce4_8422_2325;
            seen(smokes, tick, &mut hash);
            found.push((tick, hash));
        }
        found.sort_unstable();
        found
    };
    // In time, tick by tick.
    let in_time = |smokes: &mut Smokes<Sheltered>| {
        let mut found = Vec::new();
        for t in 0..=2100 {
            for (wind, at) in WINDS.iter().filter(|(_, at)| tick(*at) == t) {
                smokes.wind(*wind, tick(*at));
            }
            for spec in pops().into_iter().filter(|s| s.pop_tick == t) {
                smokes.pop(spec);
            }
            if t == 980 {
                shot(smokes);
            }
            smokes.advance(t);
            if TICKS.contains(&t) {
                found.extend(hashes(smokes, &[t]));
            }
        }
        found
    };
    let server = in_time(&mut world(&|_| ()));
    let hurried = in_time(&mut world(&|c| c.fill_budget = 300));
    assert_eq!(server, hurried);
    // Late: everything at once, the other way round, and asked back and forth.
    let mut late = world(&|_| ());
    shot(&mut late);
    for spec in pops().into_iter().rev() {
        late.pop(spec);
    }
    for (wind, at) in WINDS.into_iter().rev() {
        late.wind(wind, tick(at));
    }
    assert_eq!(server, hashes(&mut late, &[1500, 140, 1001, 2100, 400, 1000, 640]));
    // From what another one that heard of it all still knows.
    let mut joiner = world(&|_| ());
    late.clouds().for_each(|c| {
        joiner.pop(*c.spec());
    });
    late.impacts().for_each(|i| joiner.impact(i));
    late.winds().for_each(|(wind, tick)| joiner.wind(wind, tick));
    assert_eq!(server[3..], hashes(&mut joiner, &[1000, 1001, 1500, 2100]));
    // One wind heard of long after; and the same where walls stop explosions.
    let walls: &dyn Fn(&mut Config) = &|c| c.tuning.holes.as_mut().unwrap().explosion_through_walls = false;
    for (change, server) in [
        (&(|_: &mut Config| ()) as _, server),
        (walls, in_time(&mut world(walls))),
    ] {
        let mut unaware = world(change);
        for (wind, at) in [WINDS[0], WINDS[1], WINDS[3]] {
            unaware.wind(wind, tick(at));
        }
        for spec in pops() {
            unaware.pop(spec);
        }
        shot(&mut unaware);
        for t in 0..=2100 {
            unaware.advance(t);
        }
        assert_ne!(server, hashes(&mut unaware, &TICKS));
        unaware.wind(WINDS[2].0, tick(WINDS[2].1));
        assert_eq!(server, hashes(&mut unaware, &TICKS));
    }
}

/// The world keeps the winds its clouds grew in, and the one that's blowing,
/// each once.
#[test]
fn it_keeps_the_winds_that_matter() {
    let mut smokes = open_ground(Some(WindGrowth::default()), 13);
    let winds = [(BREEZE, 0), (Vec3::Z, 700), (Vec3::X, 900), (-Vec3::X, 4000)];
    for (wind, tick) in winds.into_iter().chain(winds) {
        smokes.wind(wind, tick);
    }
    assert!(smokes.winds().eq(winds));
    smokes.advance(1500);
    assert!(smokes.winds().eq(winds), "its cloud is still there");
    smokes.advance(3000);
    assert!(smokes.winds().eq(winds[2..].iter().copied()), "no cloud is left");
    // A new round, whose ticks start again.
    smokes.clear();
    assert!(smokes.winds().eq([(-Vec3::X, 0)]));
    smokes.pop(spec(Vec3::ZERO).with_wind_growth(WindGrowth::default()));
    assert!(middle(&mut smokes, tick(8.0)).x < -0.3);
}

/// In smoke that stays behind so does a blast's hole. The wind closes it, from
/// the windward side: to lee it's never wider than the blast made it.
#[test]
fn the_wind_closes_a_hole() {
    let mut smokes = open_ground(Some(WindGrowth::default()), 13);
    let at = Vec3::new(2.0, 1.0, 0.0);
    smokes.crisp_explosion(at, Some(3.5), tick(5.0));
    let mut sides = |after: f32| {
        let view = smokes.view(tick(5.0 + after));
        let hole = view.clouds().next().unwrap().state.holes[0];
        (hole.a.x - hole.outer, hole.a.x + hole.outer)
    };
    let (first, half, late) = (sides(0.4), sides(3.0), sides(4.2));
    println!("from {first:.1?} by {half:.1?} to {late:.1?}");
    assert!((first.0 + first.1 - 2.0 * at.x).abs() < 0.01, "{first:?}");
    let wide = first.1 - first.0;
    for next in [half, late] {
        assert!(next.1 <= first.1 + 0.01, "{next:?}");
        // Most of the way it has come is from the windward side.
        let come = (next.0 - first.0, first.1 - next.1);
        assert!(come.0 > 2.0 * come.1 && come.0 > 0.2 * wide, "{come:?} of {wide}");
    }
}

/// It clears smoke that was there, not what comes there later.
#[test]
fn a_blast_leaves_later_smoke_alone() {
    let mut smokes = open_ground(Some(WindGrowth::default()), 13);
    let front = |smokes: &mut Smokes<FlatGround>, age: f32| {
        let view = smokes.view(tick(age));
        let cloud = view.clouds().next().unwrap();
        (cloud.state.bounds.1.x, cloud.state.holes.len())
    };
    let (then, _) = front(&mut smokes, 2.0);
    smokes.explosion(Vec3::new(then + 2.1, 1.0, 0.0), Some(2.0), tick(2.0));
    let (now, holes) = front(&mut smokes, 5.0);
    println!("the front was at {then:.1} m, and is at {now:.1} m");
    assert!(now > then + 1.0 && holes == 0, "{holes} holes");
}

/// In Z-up inches the same cloud comes out.
#[test]
fn it_goes_by_the_callers_units() {
    let units = common::z_up_inches();
    let run = |units: Units| {
        let mut smokes = Smokes::new(Config::new(units, RATE), common::level_in(units));
        smokes.wind(units.from_internal(Vec3::new(4.0, 0.0, 2.0)), 0);
        let origin = units.from_internal(Vec3::new(-14.0, 0.05, -8.0));
        smokes.pop(spec(origin).with_wind_growth(WindGrowth::default()));
        middle(&mut smokes, tick(9.0))
    };
    let (metres, inches) = (run(Units::METRES_Y_UP), run(units));
    assert!(metres.distance(inches) < 0.15, "{metres} {inches}");
}

/// Nonsense leaves it where it is, or at least in one piece.
#[test]
fn odd_settings_do_no_harm() {
    let still = voxels(&mut open_ground(None, 13), tick(9.0));
    let run = |growth: WindGrowth, wind: Vec3| {
        let mut smokes = Smokes::new(config(), FlatGround::default());
        smokes.wind(wind, 0);
        smokes.pop(spec(Vec3::ZERO).with_wind_growth(growth));
        voxels(&mut smokes, tick(9.0))
    };
    let grows = |share: f32| WindGrowth {
        share,
        ..WindGrowth::default()
    };
    for (growth, wind) in [
        (grows(f32::NAN), BREEZE),
        (grows(f32::INFINITY), BREEZE),
        (grows(0.15), Vec3::splat(f32::NAN)),
        (grows(0.15), Vec3::splat(f32::INFINITY)),
        (grows(0.0), BREEZE),
    ] {
        assert!(run(growth, wind) == still, "{growth:?} {wind}");
    }
    // A gale can't tear it up, nor take it out of its grid.
    for (ahead, stays) in [
        (8.0, 14.0),
        (f32::NAN, f32::NAN),
        (f32::INFINITY, f32::INFINITY),
        (1e6, 0.0),
        (0.0, 1e6),
    ] {
        for wind in [BREEZE, BREEZE * 20.0] {
            let growth = WindGrowth {
                share: 0.3,
                ahead,
                stays,
            };
            let much = run(growth, wind).len() as f32 / still.len() as f32;
            assert!((0.5..=5.01).contains(&much), "{growth:?} {wind}: {much}");
        }
    }
    // The other styles stay where they are, in the grid they always had.
    for style in [Style::Faceted, Style::Crystal] {
        let run = |wind_growth: Option<WindGrowth>| {
            let mut smokes = Smokes::new(config(), FlatGround::default());
            smokes.wind(BREEZE, 0);
            let id = smokes.pop(CloudSpec {
                style,
                wind_growth,
                ..spec(Vec3::ZERO)
            });
            smokes.view(tick(9.0));
            smokes.cloud(id).unwrap().shape().unwrap().clone()
        };
        assert!(run(Some(WindGrowth::default())) == run(None), "{style:?}");
    }
}

/// A grid of its own, and it must be one that can be.
#[test]
fn its_grid_has_a_size_of_its_own() {
    let dims = |change: &dyn Fn(&mut Tuning)| {
        let mut config = config();
        change(&mut config.tuning);
        [None, Some(WindGrowth::default())].map(|wind_growth| {
            let spec = CloudSpec {
                wind_growth,
                ..spec(Vec3::ZERO)
            };
            fill_cloud(&config, &spec, &FlatGround::default()).grid.dims.to_array()
        })
    };
    assert_eq!(dims(&|_| ()), [[48, 24, 48], [64, 24, 64]]);
    assert_eq!(
        dims(&|t| t.wind_grid_dims = UVec3::new(50, 30, 1)),
        [[48, 24, 48], [52, 32, 8]]
    );
    let mut config = config();
    config.tuning.wind_grid_dims = UVec3::new(1024, 1024, 1024);
    let error = config.validate().unwrap_err();
    assert_eq!(error.field(), "tuning.wind_grid_dims");
}

/// Explosions that walls stop spare a cloud by where it was then.
#[test]
fn walls_shield_it_where_it_was() {
    let level = || {
        BoxObstacles::new(vec![ObstacleBox {
            min: Vec3::new(5.0, 0.0, -9.0),
            max: Vec3::new(5.4, 6.0, 9.0),
        }])
    };
    let holes = |at: Vec3, when: f32| {
        let mut config = config();
        config.tuning.holes.as_mut().unwrap().explosion_through_walls = false;
        let mut smokes = Smokes::new(config, level());
        smokes.wind(BREEZE, 0);
        smokes.pop(spec(Vec3::new(-6.0, 0.05, 0.0)).with_wind_growth(WindGrowth::default()));
        smokes.explosion(at, Some(3.0), tick(when));
        let view = smokes.view(tick(when + 0.4));
        view.clouds().next().unwrap().state.holes.len()
    };
    // In the open beside it, and past the wall it has come up to.
    assert_eq!(holes(Vec3::new(-2.5, 1.0, 0.0), 2.0), 1);
    assert_eq!(holes(Vec3::new(6.4, 1.0, 0.0), 13.0), 0);
    assert_eq!(holes(Vec3::new(4.0, 1.0, 0.0), 13.0), 1);
    // Or where it turns out to have been, once the wind is heard of.
    let mut config = config();
    config.tuning.holes.as_mut().unwrap().explosion_through_walls = false;
    let mut smokes = Smokes::new(config, level());
    smokes.pop(spec(Vec3::new(-6.0, 0.05, 0.0)).with_wind_growth(WindGrowth::default()));
    smokes.explosion(Vec3::new(4.0, 1.0, 0.0), Some(3.0), tick(13.0));
    let mut holes = || {
        let view = smokes.view(tick(13.4));
        let n = view.clouds().next().unwrap().state.holes.len();
        smokes.wind(BREEZE, 0);
        n
    };
    assert_eq!((holes(), holes()), (0, 1));
}

/// Renderers light each fill once. Put together, that's the light the cloud in
/// between would see itself, also where a roof keeps the sun and the sky off.
#[test]
fn its_light_comes_from_its_two_fills() {
    let roof = ObstacleBox::from_center_size(Vec3::new(7.0, 3.0, 0.0), Vec3::new(6.0, 0.3, 12.0));
    let mut level = BoxObstacles::new(vec![roof]);
    level.ground = Some(FlatGround::default());
    let rays = LightRays {
        sun: Some(Vec3::new(0.3, 0.9, 0.2)),
        sun_length: 60.0,
        sky_length: 20.0,
    };
    let units = Units::METRES_Y_UP;
    let mut smokes = Smokes::new(config(), level.clone());
    smokes.wind(BREEZE, 0);
    smokes.pop(spec(Vec3::ZERO).with_wind_growth(WindGrowth::default()));

    let mut shaded = 0;
    for age in [0.5, 1.0, 3.3, 6.7, 9.5, 13.8] {
        let view = smokes.view(tick(age));
        let cloud = view.clouds().next().expect("a cloud");
        let between = cloud.state.between.as_ref().expect("one that grows");
        let [from, to] = [&between.from, &between.to].map(|fill| {
            let light = visibility_marked(&fill.grid, &level, &units, &rays);
            // 0 marks the voxels nothing reads.
            for (marked, plain) in light.iter().zip(visibility(&fill.grid, &level, &units, &rays)) {
                for (marked, plain) in marked.iter().zip(plain) {
                    assert!(*marked == plain.max(1) || (*marked == 0 && plain == 255));
                }
            }
            light
        });
        let light = between.light(Some(&from), Some(&to));
        let own = visibility(&cloud.shape.grid, &level, &units, &rays);
        let (mut off, mut smoke) = (0, 0);
        for (i, _) in (cloud.shape.grid.distance.iter().enumerate()).filter(|(_, d)| **d != 255) {
            for (a, b) in light[i].iter().zip(own[i]) {
                off += a.abs_diff(b) as usize;
                smoke += 1;
            }
            shaded += (light[i][0] < 60) as usize;
        }
        assert!(
            off as f32 / (smoke as f32) < 2.0,
            "{age} s: {} of 255 off",
            off as f32 / smoke as f32
        );

        // Until the second one's light is ready, the first one's has to do, and
        // what only the second one holds is in full light.
        let early = between.light(Some(&from), None);
        assert!(
            early
                .iter()
                .zip(&light)
                .all(|(early, light)| (early[0] == 0) == (light[0] == 0))
        );
        assert!(between.light(None, None).iter().all(|l| *l == [0; 2] || *l == [255; 2]));
    }
    assert!(shaded > 1000, "only {shaded} voxels lay in the roof's shadow");
}
