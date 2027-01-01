//! Random levels, settings, winds, smokes and explosions.
//!
//! One world plays along, and hears of some events a little late. Others join
//! in the middle, told only what [`Smokes::impacts`]'s docs say a late joiner
//! needs, in any order. They must all find the same, to the bit, and nothing
//! may panic. It tries what nobody thinks of: smoke walls longer than their
//! grid, smoke that never ends, levels that close round a cloud.
//!
//! A scene that fails names its number: `play(number)` plays it alone.

mod common;

use std::{
    ops::Range,
    sync::atomic::{AtomicU64, Ordering::Relaxed},
};

use smokescreen::{
    glam::{UVec3, Vec3},
    *,
};

#[derive(Clone, Copy, Debug)]
enum Event {
    Wind(Vec3, u64),
    Pop(CloudSpec),
    Hit(Impact),
}

fn tell<L: Level>(world: &mut Smokes<L>, event: &Event) {
    match *event {
        Event::Wind(wind, tick) => world.wind(wind, tick),
        Event::Pop(spec) => _ = world.pop(spec),
        Event::Hit(impact) => world.impact(impact),
    }
}

struct Dice(common::Rng);

impl Dice {
    fn upto(&mut self, n: u64) -> u64 {
        u64::from(self.0.next_u32()) % n.max(1)
    }

    fn one_in(&mut self, n: u64) -> bool {
        self.upto(n) == 0
    }

    fn one_of<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.upto(of.len() as u64) as usize]
    }

    fn range(&mut self, lo: f32, hi: f32) -> f32 {
        self.0.range(lo, hi)
    }

    /// Somewhere in the level, metres.
    fn place(&mut self) -> Vec3 {
        self.0.point(Vec3::new(-10.0, 0.0, -10.0), Vec3::new(10.0, 3.0, 10.0))
    }
}

/// The ground, and walls, roofs and crates on it, some of them on the voxels'
/// lattice. Metres.
fn boxes(dice: &mut Dice, voxel: f32) -> Vec<(Vec3, Vec3)> {
    let mut boxes = vec![(Vec3::new(-30.0, -2.0, -30.0), Vec3::new(30.0, 0.0, 30.0))];
    for _ in 0..dice.upto(14) {
        let mut at = dice.place().with_y(0.0) * 1.2;
        if dice.one_in(2) {
            at = (at / voxel).round() * voxel;
        }
        let (long, thick, high) = (dice.range(1.0, 9.0), dice.range(0.1, 0.8), dice.range(0.5, 4.0));
        let size = match dice.upto(4) {
            0 => Vec3::new(long, high, thick),
            1 => Vec3::new(thick, high, long),
            2 => {
                at.y = dice.range(1.5, 3.5);
                Vec3::new(long, thick, long)
            }
            _ => Vec3::splat(dice.range(0.4, 2.5)),
        };
        boxes.push((at, at + size));
    }
    boxes
}

fn growth(dice: &mut Dice) -> Option<WindGrowth> {
    let (share, ahead, stays) = match dice.upto(10) {
        0 | 1 => return None,
        2 => (dice.range(0.0, 1.0), dice.range(0.0, 40.0), dice.range(0.0, 60.0)),
        3 => (0.1, 4.0, 10.0),
        4 => (0.3, 0.0, 1.0),
        _ => return Some(WindGrowth::default()),
    };
    Some(WindGrowth { share, ahead, stays })
}

fn smoke(dice: &mut Dice, units: Units, tick: u64) -> CloudSpec {
    let at = dice.place();
    let style = if dice.one_in(8) {
        dice.one_of(&[Style::Faceted, Style::Crystal])
    } else {
        Style::Volumetric
    };
    let mut spec = CloudSpec::new(units.from_internal(at), tick, dice.0.next_u32(), style);
    spec.wind_growth = growth(dice);
    match dice.upto(8) {
        0 | 1 => {
            let up = if dice.one_in(3) { dice.range(-1.0, 2.0) } else { 0.0 };
            let along = Vec3::new(dice.range(-9.0, 9.0), up, dice.range(-9.0, 9.0));
            let end = units.from_internal(at + along);
            spec.source = CloudSource::Line { end };
        }
        2 => {
            let half = Vec3::new(dice.range(0.3, 5.0), dice.range(0.3, 2.5), dice.range(0.3, 5.0));
            let half_extents = units.from_internal(half).abs();
            spec.source = CloudSource::Box { half_extents };
            spec.volume = Some(units.volume_from_internal(8.0 * half.element_product()));
        }
        _ => {}
    }
    if dice.one_in(5) {
        spec.volume = Some(units.volume_from_internal(dice.range(5.0, 400.0)));
    }
    if dice.one_in(4) {
        let start = dice.range(0.0, 3.0);
        let lasts = start + dice.range(2.0, 25.0);
        spec.timeline = Some(Timeline {
            start,
            lifetime: dice.one_of(&[lasts, lasts, 1e7, f32::MAX]),
            ..Timeline::default()
        });
    }
    spec
}

fn hit(dice: &mut Dice, units: Units, tick: u64) -> Impact {
    let center = units.from_internal(dice.place());
    let radius = dice.one_in(2).then(|| units.length_from_internal(dice.range(1.0, 9.0)));
    match dice.upto(3) {
        0 => Impact::Bullet {
            start: center,
            end: units.from_internal(dice.place()),
            tick,
        },
        1 => Impact::Explosion { center, radius, tick },
        _ => Impact::CrispExplosion { center, radius, tick },
    }
}

/// What happens in a scene of `last` ticks, and when the world that plays along
/// hears of it: up to `late` ticks after.
fn events(dice: &mut Dice, units: Units, last: u64, late: u64) -> Vec<(u64, Event)> {
    let mut events = Vec::new();
    let mut add = |dice: &mut Dice, tick: u64, event: Event| {
        let heard = tick + if dice.one_in(3) { dice.upto(late) } else { 0 };
        events.push((heard, event));
    };
    for i in 0..1 + dice.upto(5) {
        let tick = if i == 0 { 0 } else { dice.upto(last) };
        let way = Vec3::new(
            dice.range(-1.0, 1.0),
            dice.one_of(&[0.0, 0.0, 0.2]),
            dice.range(-1.0, 1.0),
        );
        let wind = way.normalize_or_zero() * dice.one_of(&[0.0, 2.0, 4.5, 8.0, 20.0]);
        add(dice, tick, Event::Wind(units.from_internal(wind), tick));
    }
    for _ in 0..1 + dice.upto(3) {
        let tick = dice.upto(last * 2 / 3);
        let spec = smoke(dice, units, tick);
        add(dice, tick, Event::Pop(spec));
    }
    for _ in 0..dice.upto(6) {
        let tick = dice.upto(last);
        let impact = hit(dice, units, tick);
        add(dice, tick, Event::Hit(impact));
    }
    events.sort_by_key(|(heard, _)| *heard);
    events
}

/// Play a scene. How many lines through smoke were compared.
fn play(number: u64) -> u64 {
    let dice = &mut Dice(common::Rng(number.wrapping_mul(0x9e37_79b9_7f4a_7c15) | 1));
    (0..4).for_each(|_| _ = dice.0.next_u32());
    let units = dice.one_of(&[Units::METRES_Y_UP, Units::METRES_Y_UP, common::z_up_inches()]);
    let voxel = dice.one_of(&[0.4, 0.4, 0.3, 0.5]);
    let size = units.length_from_internal(voxel);
    let rate = dice.one_of(&[128.0, 128.0, 64.0, 60.0, 30.0, 20.0, 144.0]);

    let boxes = boxes(dice, voxel);
    let sheltered = !dice.one_in(4);
    let level = |boxes: &[(Vec3, Vec3)]| {
        let corners = |&(a, b): &(Vec3, Vec3)| {
            let (a, b) = (units.from_internal(a), units.from_internal(b));
            ObstacleBox {
                min: a.min(b),
                max: a.max(b),
            }
        };
        let all = corners(&(Vec3::new(-15.0, -0.9, -15.0), Vec3::new(15.0, 6.3, 15.0)));
        let boxes = BoxObstacles::new(boxes.iter().map(corners).collect());
        let voxels = VoxelObstacles::from_level(all.min, all.max, size, &boxes);
        if sheltered { voxels.with_wind(units) } else { voxels }
    };

    let mut config = Config::new(units, rate);
    config.tuning.voxel_size = size;
    config.tuning.wind_grid_dims = dice.one_of(&[
        UVec3::new(64, 24, 64),
        UVec3::new(64, 24, 64),
        UVec3::new(40, 16, 52),
        UVec3::new(20, 12, 24),
    ]);
    config.fill_budget = dice.one_of(&[20_000, 500, 200_000]);
    config.level_query_units = dice.one_of(&[4, 4, 1, 60]);
    if let Some(holes) = &mut config.tuning.holes {
        holes.explosion_through_walls = dice.one_in(2);
    }

    let ticks = |seconds: f32| (seconds * rate) as u64;
    let last = ticks(if dice.one_in(12) { 90.0 } else { dice.range(8.0, 25.0) });
    let events = events(dice, units, last, ticks(0.9));

    let here = level(&boxes);
    let mut world = Smokes::new(config.clone(), &here);
    let (mut now, mut heard, mut through) = (0, 0, 0);
    let mut next_joins = dice.upto(ticks(3.0));
    while now < last + ticks(3.0) {
        let most = if dice.one_in(20) { ticks(1.5) } else { 3 };
        now += 1 + dice.upto(most);
        while let Some((_, event)) = events.get(heard).filter(|(when, _)| *when <= now) {
            tell(&mut world, event);
            heard += 1;
        }
        world.advance(now);
        if now < next_joins {
            continue;
        }
        next_joins = now + ticks(0.5) + dice.upto(ticks(6.0));

        let mut needs: Vec<Event> = world.winds().map(|(wind, tick)| Event::Wind(wind, tick)).collect();
        let alive = world.clouds().filter(|cloud| cloud.end_tick() > now);
        needs.extend(alive.map(|cloud| Event::Pop(*cloud.spec())));
        needs.extend(world.impacts().map(Event::Hit));
        for i in (1..needs.len()).rev() {
            needs.swap(i, dice.upto(i as u64 + 1) as usize);
        }
        let mut joined = Smokes::new(config.clone(), &here);
        needs.iter().for_each(|event| tell(&mut joined, event));

        // Right away, and a little later if nothing is still to be heard of.
        let later = if heard == events.len() {
            dice.upto(ticks(2.5))
        } else {
            0
        };
        for tick in [now, now + later] {
            if later % 2 == 1 {
                (now..=tick).for_each(|t| joined.advance(t));
            }
            let (theirs, its) = (world.view(tick), joined.view(tick));
            for _ in 0..40 {
                let mut end = || units.from_internal(dice.place() * Vec3::new(1.4, 1.1, 1.4) + Vec3::Y * 0.1);
                let (a, b) = (end(), end());
                let (one, other) = (theirs.occlusion(a, b), its.occlusion(a, b));
                through += u64::from(one > 0.0);
                assert!(
                    one.to_bits() == other.to_bits() && theirs.blocks_sight(a, b) == its.blocks_sight(a, b),
                    "scene {number}: {one}, and {other} for who joined at tick {now}, at tick {tick} from {a} to {b}"
                );
            }
        }
    }

    // While the level changes nobody can join like that, but nothing may break.
    if dice.one_in(3) {
        let mut world = Smokes::new(config, level(&boxes));
        events.iter().for_each(|(_, event)| tell(&mut world, event));
        let mut now = 0;
        while now < last {
            now += 1 + dice.upto(ticks(1.0));
            if dice.one_in(4) {
                let some = 1 + dice.upto(boxes.len() as u64) as usize;
                let mut boxes = boxes[..some].to_vec();
                // Solid all over, now and then.
                if dice.one_in(5) {
                    boxes.push((Vec3::splat(-60.0), Vec3::splat(60.0)));
                }
                world.set_level(level(&boxes));
            }
            if dice.one_in(2) {
                world.advance(now);
            }
            let (z, back) = (dice.range(-9.0, 9.0), dice.upto(ticks(0.9)));
            let (a, b) = (Vec3::new(-14.0, 1.0, z), Vec3::new(14.0, 1.5, -z));
            let (a, b) = (units.from_internal(a), units.from_internal(b));
            let much = world.occlusion(a, b, now.saturating_sub(back));
            assert!(much.is_finite() && much >= 0.0, "scene {number}: {much} at tick {now}");
        }
    }
    through
}

fn play_all(numbers: Range<u64>) {
    let (next, through) = (AtomicU64::new(numbers.start), AtomicU64::new(0));
    std::thread::scope(|scope| {
        for _ in 0..std::thread::available_parallelism().map_or(2, |n| n.get()) {
            scope.spawn(|| {
                while let Some(number) = Some(next.fetch_add(1, Relaxed)).filter(|n| *n < numbers.end) {
                    through.fetch_add(play(number), Relaxed);
                }
            });
        }
    });
    let (scenes, through) = (numbers.end - numbers.start, through.into_inner());
    println!("{scenes} scenes, {through} lines through smoke");
    assert!(through > 20 * scenes, "only {through} lines went through smoke");
}

#[test]
fn whoever_joins_finds_the_same() {
    play_all(0..24);
}

/// A minute's worth of them: `cargo test -p smokescreen --test random -- --ignored`.
/// A debug build panics where a number wraps round.
#[test]
#[ignore = "slow: 1,000 scenes"]
fn whoever_joins_finds_the_same_thoroughly() {
    play_all(24..1024);
}
