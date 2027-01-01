//! Smoke that grows where the wind takes it.
//!
//! The smoke itself is never moved. Two dozen points in it are (more in a smoke
//! wall or a box): each goes with the air at its own place, and once a second
//! the cloud is filled again. It spreads from where the points are now and from
//! everywhere they have been lately, where there's less and less left of it,
//! and it spreads further downwind than to the sides. So the cloud grows ahead
//! of the points and clears behind them, and it's still a fill: it goes round
//! corners and in at doors, and never through a wall. In between, the cloud goes
//! over from one fill to the next.
//!
//! Where the points have been follows from the grenade, the level and the wind
//! since the pop, and it takes microseconds to work out. So a cloud at a tick
//! needs two fills, and none of those before them: a late joiner, a replay that
//! jumps and a server that rewinds all find the same one.
//!
//! In calm air the points stay where they are, and the cloud is the one its
//! grenade filled, at no more cost.
//!
//! The next fill is worked on a little every tick, points and all, so that it's
//! done before it's needed. Like any fill it comes out the same however that's
//! split.

use std::{cell::Cell, sync::Arc};

use glam::{IVec3, Vec3};

use crate::{
    fill::{CloudShape, Drawn, FillJob, FillSpec, Source, Work, level_center, rim},
    grid::{BRICK, EMPTY_VOXEL, FILLED_MAX, Grid, occupancy},
    holes::{HoleKind, HoleSettings},
    level::Level,
    math::{cbrt, hash_u32, smoothstep, value_noise_corners, value_noise_lerp},
    units::Units,
};

/// How a cloud grows with the wind ([`crate::CloudSpec::wind_growth`]): it
/// reaches further and further downwind, leaves smoke behind, and clears from
/// the windward side.
///
/// It goes by the wind over open ground, which [`crate::Smokes::wind`] tells
/// the world, and by where that gets to in the level ([`crate::Level::air`]).
/// Only volumetric clouds grow: the other styles stay where they popped. Smoke
/// walls and boxes grow as a whole. A cloud that never ends, such as a fog
/// bank, drifts away for good.
///
/// It hides more than a cloud that stays. Seen from the side in the open, with
/// these defaults, it hides 1.3 times as much over its life in a wind of 2 m/s,
/// 1.7 times as much in 4.5 m/s and 1.9 times as much in 8 m/s.
///
/// This is a rule, as a cloud's volume is: every machine in a match must give a
/// cloud the same. Later versions may add fields, so build it with
/// `..WindGrowth::default()`.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
pub struct WindGrowth {
    /// How fast its smoke goes, as a share of how fast the air round it does.
    /// It never goes faster than 3 m/s, whatever the wind.
    pub share: f32,
    /// How far ahead of that smoke the cloud grows: as far as the smoke goes in
    /// this many seconds.
    pub ahead: f32,
    /// How many seconds smoke stays where it has been. There's less and less of
    /// it, so the cloud clears from the windward side.
    pub stays: f32,
}

impl Default for WindGrowth {
    /// In a breeze of 4.5 m/s a cloud is nearly twice as long after eight
    /// seconds, and the place it was thrown at is clear after about thirteen.
    fn default() -> Self {
        Self {
            share: 0.15,
            ahead: 8.0,
            stays: 14.0,
        }
    }
}

// How the points move. Times are in seconds, lengths in metres.

/// How many points carry a grenade's cloud, and from how far out they're
/// taken, as a share of the cloud.
const POINTS: usize = 24;
const WITHIN: f32 = 0.6;
/// One of a smoke wall or a box has more: up to so many for what it was filled
/// from, until nowhere the smoke of those gets there later than it did by more
/// than this share of how far it spread.
const ALONG: usize = 40;
const LATER: f32 = 0.3;
/// Smoke starts ever later towards the sides of a box, so a few points would
/// lose those. There each has smoke this much of the way to the next round it,
/// besides its own.
const BETWEEN: f32 = 0.4;
/// From about how many voxels points are chosen at the most, as it's all done
/// in one tick.
const MANY: usize = 1500;
/// From one fill to the next.
const EVERY: f32 = 1.0;
/// How often between two fills the points are moved.
const PARTS: u32 = 4;
/// How fast smoke goes at the ground and `CLEAR` above it, against the cloud
/// on the whole.
const GROUND: f32 = 0.7;
const ALOFT: f32 = 1.25;
const CLEAR: f32 = 2.5;
/// How much of a point's speed is that of those round it, not its own.
const SHARED: f32 = 0.45;
/// Points keep about this far from each other, against how much smoke there is
/// to each. The closer or the farther, the faster they go apart (`PUSH`, a
/// second) or together (`HOLDS` of that).
const APART: f32 = 1.03;
const PUSH: f32 = 0.6;
const HOLDS: f32 = 0.35;
/// Slow turns of a point's own, as a share of its speed, and how long one
/// lasts.
const EDDIES: f32 = 0.55;
const EDDY: f32 = 3.0;
/// Until all points weigh the same, instead of the grenade's the most.
const EVENS: f32 = 30.0;
/// Smoke in the wind is a little heavier than air: this much a second.
const SINKS: f32 = 0.12;
/// From the pop until a cloud reaches as far ahead as it does.
const GROWN: f32 = 8.0;
/// It reaches ahead with the wind of the last so many seconds, so it turns
/// slowly when that does.
const LAGS: f32 = 4.0;
/// How much longer than others some of the smoke stays behind, as a share.
const UNEVEN: f32 = 0.35;
/// How much further out than others the fills of a cloud on its way end, for
/// its front to come on evenly from one to the next.
const FRINGE: f32 = 1.16;
/// The most a cloud grows to, against what its grenade filled.
const MOST: f32 = 5.0;
/// Slower than this (metres a second) smoke doesn't go at all, and faster
/// than `LOOSE` the points keep their distance, sink and turn as they do.
const CALM: f32 = 0.03;
const LOOSE: f32 = 0.25;
/// Nor does it go any faster than this, whatever the wind: it would jump from
/// one fill to the next.
const FASTEST: f32 = 3.0;
/// The air is asked for at least this high above the floor: a level that knows
/// it only roughly may have it stand still at the ground.
const ASKED: f32 = 0.6;
/// How fast a point goes back that takes the smoke a metre further than the
/// cloud's grid holds, and the least smoke there's taken to be round one.
const LEASH: f32 = 2.0;
const LEAST: f32 = 1.2;

/// A point that a cloud spreads from: where it is (metres, internal frame),
/// and how far the smoke had spread when it came by there (voxels), which it
/// starts with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Carried {
    pub at: Vec3,
    pub start: f32,
}

/// The points of a cloud just filled. First what it was filled from: the
/// grenade's one point, or as many along a smoke wall as it takes. Each of the
/// others is the furthest from all those before it.
fn points(shape: &CloudShape, source: Source) -> Vec<Carried> {
    let g = &shape.grid;
    let d = g.dims.as_ivec3();
    let (mut along, within, between) = match source {
        Source::Point => (1, WITHIN, 0.0),
        Source::Line { .. } => (ALONG, WITHIN, 0.0),
        Source::Box { half } => {
            let rim = rim(half, g.voxel_size) / shape.reach;
            (ALONG, rim.clamp(WITHIN, 1.0), BETWEEN)
        }
    };
    let out_to = (within * FILLED_MAX * 255.0) as u8;
    let near: Vec<(IVec3, u8)> = g
        .distance
        .iter()
        .enumerate()
        .filter(|&(i, &byte)| byte <= out_to && g.occupancy[i] == occupancy::OPEN)
        .map(|(i, &byte)| {
            let i = i as i32;
            (IVec3::new(i % d.x, i / d.x % d.y, i / d.x / d.y), byte)
        })
        .collect();
    let Some(first) = (0..near.len()).min_by_key(|&k| near[k].1) else {
        return Vec::new();
    };
    let apart = cbrt(near.len() as f32);
    // Of a large cloud, one in so many of them will do.
    let one_in = near.len().div_ceil(MANY) as u32;
    let kept = |k: usize| k == first || hash_u32(k as u32).is_multiple_of(one_in);
    let mut next = (0..first).filter(|&k| kept(k)).count();
    let near: Vec<_> = (0..near.len()).filter(|&k| kept(k)).map(|k| near[k]).collect();
    let start = |byte: u8| byte as f32 / (FILLED_MAX * 255.0) * shape.reach;
    // How far each is from the points so far, squared, and how much later their
    // smoke gets there than it did.
    let mut far = vec![(i32::MAX, f32::MAX); near.len()];
    let mut out = Vec::with_capacity(along + POINTS);
    while out.len() < along + POINTS - 1 {
        let (c, byte) = near[next];
        out.push(Carried {
            at: g.min + (c.as_vec3() + 0.5) * g.voxel_size,
            start: start(byte),
        });
        // The first of them, where several are as far or as late.
        let (mut furthest, mut latest) = ((0, 0), (0.0, 0));
        for (k, (gap, late)) in far.iter_mut().enumerate() {
            let (o, byte_there) = near[k];
            let apart = (o - c).length_squared();
            *gap = (*gap).min(apart);
            *late = late.min(start(byte) + (apart as f32).sqrt() - start(byte_there));
            if *gap > furthest.0 {
                furthest = (*gap, k);
            }
            if *late > latest.0 {
                latest = (*late, k);
            }
        }
        if out.len() < along {
            if latest.0 > LATER * shape.reach {
                next = latest.1;
                continue;
            }
            along = out.len();
        }
        if furthest.0 == 0 {
            break;
        }
        next = furthest.1;
    }
    let apart = apart / cbrt(out.len() as f32);
    for p in &mut out {
        p.start = (p.start - between * apart).max(0.0);
    }
    out
}

fn middle(points: &[Carried]) -> Vec3 {
    points.iter().map(|p| p.at).sum::<Vec3>() / points.len().max(1) as f32
}

/// What a cloud's fills need besides the cloud.
pub(crate) struct Around<'a, L> {
    pub level: &'a L,
    pub units: &'a Units,
    /// The wind over open ground from each tick on, in order.
    pub winds: &'a [(u64, Vec3)],
}

impl<L> Clone for Around<'_, L> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<L> Copy for Around<'_, L> {}

impl<L> Around<'_, L> {
    fn wind(&self, tick: u64) -> Vec3 {
        wind_at(self.winds, tick)
    }
}

/// The wind at a tick, of `winds` in order of tick. Still air before the first.
pub(crate) fn wind_at(winds: &[(u64, Vec3)], tick: u64) -> Vec3 {
    let n = winds.partition_point(|(t, _)| *t <= tick);
    n.checked_sub(1).map_or(Vec3::ZERO, |i| winds[i].1)
}

/// How the points of a cloud move.
struct Mover<'a, L> {
    around: Around<'a, L>,
    growth: WindGrowth,
    /// The cloud's first fill, and how far it spread (metres).
    first: &'a FillSpec,
    reach: f32,
    /// How often it has asked the level since this was last taken.
    asked: Cell<i64>,
}

impl<L: Level> Mover<'_, L> {
    fn open(&self, voxel: IVec3) -> bool {
        self.asked.set(self.asked.get() + 1);
        let size = self.first.level_voxel;
        !self
            .around
            .level
            .is_blocked(level_center(voxel, size, self.around.units), size * 0.5)
    }

    fn voxel_of(&self, p: Vec3) -> IVec3 {
        (p / self.first.voxel).floor().as_ivec3()
    }

    /// Metres of open air below a point, up to about `CLEAR`.
    fn height(&self, p: Vec3) -> f32 {
        let v = self.first.voxel;
        let c = self.voxel_of(p);
        let most = (CLEAR / v).ceil() as i32;
        let floor = (1..=most).find(|&k| !self.open(c - IVec3::Y * k)).unwrap_or(most);
        p.y - (c.y + 1 - floor) as f32 * v
    }

    /// How fast the air takes smoke along at a point `high` above the floor.
    fn taken(&self, p: Vec3, high: f32, wind: Vec3) -> Vec3 {
        let Around { level, units, .. } = self.around;
        self.asked.set(self.asked.get() + 1);
        let at = p + Vec3::Y * (ASKED - high).max(0.0);
        let air = units.to_internal(level.air(units.from_internal(at), wind));
        let v = air * (self.growth.share * (GROUND + (ALOFT - GROUND) * (high / CLEAR).clamp(0.0, 1.0).sqrt()));
        let fast = v.length();
        if fast.is_finite() && fast > CALM {
            v * (FASTEST / fast).min(1.0)
        } else {
            Vec3::ZERO
        }
    }

    /// How much smoke there may be round a point, metres.
    fn round(&self, p: &Carried) -> f32 {
        (self.reach - p.start * self.first.voxel).max(LEAST)
    }

    /// The box round the smoke of all the points.
    fn all_round(&self, points: &[Carried]) -> (Vec3, Vec3) {
        points.iter().fold((Vec3::MAX, Vec3::MIN), |(lo, hi), p| {
            let r = self.round(p);
            (lo.min(p.at - r), hi.max(p.at + r))
        })
    }

    /// Where point `i` of those on their way is a little later.
    fn on(&self, i: usize, way: &Way) -> Carried {
        let Way { points, own, .. } = way;
        let p = &points[i];
        let apart = APART * cbrt(self.first.volume / points.len() as f32);
        // With those round it: about as fast as they go, not too close to them
        // and not too far.
        let (mut along, mut weight, mut push) = (own[i], 1.0, Vec3::ZERO);
        for (j, q) in points.iter().enumerate() {
            let to = q.at - p.at;
            let far = to.length();
            let near = 1.0 - far / (2.0 * apart);
            if j == i || near <= 0.0 {
                continue;
            }
            along += own[j] * near;
            weight += near;
            let toward = if far > 1e-3 { to / far } else { Vec3::Y };
            let much = far - apart;
            push += toward * if much < 0.0 { much } else { much * near * HOLDS };
        }
        let along = own[i].lerp(along / weight, SHARED);
        let loose = (along.length() / LOOSE).min(1.0);
        if loose <= CALM / LOOSE {
            return *p;
        }
        let turns = self.eddy(i, way.age + way.dt * way.part as f32) * (own[i].length() * EDDIES);
        let mut v = along + turns + (push * PUSH - Vec3::Y * SINKS) * loose;
        // And not so far off that the cloud's grid can't hold it.
        let half = (self.first.dims.as_vec3() * 0.5 - 2.0) * self.first.voxel;
        let off = p.at - way.center;
        let much = off.abs() + self.round(p) - half;
        for a in [0, 2] {
            if much[a] > 0.0 {
                v[a] -= much[a].min(1.0) * off[a].signum() * LEASH;
            }
        }
        Carried {
            at: self.along(p.at, v * way.dt),
            start: way.start + (p.start - way.start) * (1.0 - loose * (way.dt / EVENS).min(1.0)),
        }
    }

    /// Slow turns of a point's own, each part of it from -1 to 1.
    fn eddy(&self, i: usize, age: f32) -> Vec3 {
        let t = age / EDDY;
        let cell = t.floor();
        let part = |axis: u32| {
            let seed = hash_u32(self.first.seed ^ (i as u32 * 3 + axis).wrapping_mul(0x9e37_79b9));
            let corners = value_noise_corners(IVec3::new(cell as i32, 0, 0), seed);
            2.0 * value_noise_lerp(&corners, Vec3::new(t - cell, 0.0, 0.0)) - 1.0
        };
        Vec3::new(part(0), 0.5 * part(1), part(2))
    }

    /// `by` from `p`, along walls rather than into them.
    fn along(&self, p: Vec3, by: Vec3) -> Vec3 {
        let steps = (by.abs().max_element() / (0.5 * self.first.voxel))
            .ceil()
            .clamp(1.0, 64.0);
        let step = by / steps;
        let mut at = p;
        for _ in 0..steps as u32 {
            // One axis at a time: it only ever goes through the face of a
            // voxel, never between two walls that touch at a corner.
            for axis in [0, 2, 1] {
                let mut to = at;
                to[axis] += step[axis];
                let into = self.voxel_of(to);
                if into == self.voxel_of(at) || self.open(into) {
                    at = to;
                }
            }
        }
        at
    }
}

/// The points of a cloud on their way from one fill to the next, worked out a
/// point at a time.
struct Way {
    points: Vec<Carried>,
    /// The wind over open ground, and how long after the smoke started they set
    /// off in it.
    wind: Vec3,
    age: f32,
    /// How many of the `PARTS` are done, and how long one lasts.
    part: u32,
    dt: f32,
    /// How high the floor is under each. Finding that takes the most, and it's
    /// about as far a moment later.
    floors: Vec<f32>,
    /// Of this part: how fast the air takes each, and where they get to.
    own: Vec<Vec3>,
    next: Vec<Carried>,
    /// The middle of the smoke round them, and their `start` on average.
    center: Vec3,
    start: f32,
}

impl Way {
    fn new(points: &[Carried], wind: Vec3, age: f32, seconds: f32) -> Self {
        Self {
            points: points.to_vec(),
            wind,
            age,
            part: 0,
            dt: seconds / PARTS as f32,
            floors: Vec::new(),
            own: Vec::new(),
            next: Vec::new(),
            center: Vec3::ZERO,
            start: 0.0,
        }
    }

    /// Go on with it. True once they're there.
    fn step<L: Level>(&mut self, mover: &Mover<L>, work: &mut Work) -> bool {
        let n = self.points.len();
        while self.part < PARTS {
            if work.exhausted() {
                return false;
            }
            if let Some(p) = self.points.get(self.floors.len()) {
                self.floors.push(p.at.y - mover.height(p.at));
            } else if let Some(p) = self.points.get(self.own.len()) {
                let high = p.at.y - self.floors[self.own.len()];
                self.own.push(mover.taken(p.at, high, self.wind));
            } else if self.next.len() < n {
                if self.next.is_empty() {
                    let (lo, hi) = mover.all_round(&self.points);
                    self.center = (lo + hi) * 0.5;
                    self.start = self.points.iter().map(|p| p.start).sum::<f32>() / n as f32;
                }
                self.next.push(mover.on(self.next.len(), self));
                work.spend(n as i64);
            } else {
                std::mem::swap(&mut self.points, &mut self.next);
                self.next.clear();
                self.own.clear();
                self.part += 1;
            }
            work.ask(mover.asked.take());
        }
        true
    }
}

/// Where the points of a cloud are at one of its fills.
struct Place {
    points: Arc<[Carried]>,
    middle: Vec3,
    /// The number of the fill it comes out as: its own, or that of the last
    /// one before the cloud stood still.
    fill: usize,
}

/// What's being worked on: how the points get to the next fill, or that fill,
/// with its number.
enum Job {
    Way(Way),
    Fill(usize, Box<FillJob>),
}

/// A cloud that grows with the wind: fill 0 is its grenade's, at the tick its
/// smoke starts, and one more follows every second.
pub(crate) struct Downwind {
    /// How it was filled first. Later fills only spread from elsewhere.
    first: FillSpec,
    growth: WindGrowth,
    start_tick: u64,
    /// From one fill to the next, in ticks and in seconds.
    every: u64,
    seconds: f32,
    /// How far the first fill spread, metres.
    reach: f32,
    /// Where the points are at each fill, as far as it's known.
    path: Vec<Place>,
    /// The fills there are, by number.
    fills: Vec<Option<Arc<CloudShape>>>,
    job: Option<Job>,
}

impl Downwind {
    pub fn new(first: FillSpec, growth: WindGrowth, start_tick: u64, tick_rate: f32) -> Self {
        let every = ((EVERY * tick_rate).round() as u64).max(1);
        Self {
            first,
            growth,
            start_tick,
            every,
            seconds: every as f32 / tick_rate,
            reach: 0.0,
            path: Vec::new(),
            fills: Vec::new(),
            job: None,
        }
    }

    /// The first fill is done.
    pub fn begin(&mut self, shape: Arc<CloudShape>) {
        let points: Arc<[Carried]> = points(&shape, self.first.source).into();
        self.reach = shape.reach * self.first.voxel;
        self.path = vec![Place {
            middle: middle(&points),
            points,
            fill: 0,
        }];
        self.fills = vec![Some(shape)];
        self.job = None;
    }

    /// The first fill is done, and found somewhere to go.
    fn has_begun(&self) -> bool {
        self.path.first().is_some_and(|p| !p.points.is_empty())
    }

    /// The fill before a tick, and how far on from there to the next it is
    /// (of 256).
    fn at(&self, tick: u64) -> (usize, u32) {
        let since = tick.saturating_sub(self.start_tick);
        (
            (since / self.every) as usize,
            (since % self.every * 256 / self.every) as u32,
        )
    }

    /// The tick of a fill.
    fn tick_of(&self, n: usize) -> u64 {
        self.start_tick.saturating_add(n as u64 * self.every)
    }

    /// The wind changed at `tick`: forget what was worked out without knowing.
    pub fn wind_changed(&mut self, tick: u64) {
        // From fill `n` to the next, the points go by the wind there was at
        // fill `n - 1`: so there's time to work on that before it's needed.
        let known = match tick.checked_sub(self.start_tick) {
            None | Some(0) => 1,
            Some(after) => after.div_ceil(self.every) as usize + 2,
        };
        self.path.truncate(known);
        self.fills.truncate(known);
        // On their way to fill `path.len()`, if that isn't past it.
        let past = |job: &mut Job| match job {
            Job::Way(_) => self.path.len() >= known,
            Job::Fill(n, _) => *n >= known,
        };
        self.job.take_if(past);
    }

    /// The level is another one from now on: start over what's being worked on.
    /// Where the points have been stays as it was.
    pub fn level_changed(&mut self) {
        self.job = None;
    }

    fn mover<'a, L: Level>(&'a self, around: Around<'a, L>) -> Mover<'a, L> {
        Mover {
            around,
            growth: self.growth,
            first: &self.first,
            reach: self.reach,
            asked: Cell::new(0),
        }
    }

    /// The points set off from the last fill they're known at.
    fn set_off<L: Level>(&self, around: Around<L>) -> Way {
        let k = self.path.len() - 1;
        let wind = around.wind(self.tick_of(k.saturating_sub(1)));
        let mut way = Way::new(&self.path[k].points, wind, k as f32 * self.seconds, self.seconds);
        if k == 0 {
            // For its first second a cloud only blooms: so a grenade takes no
            // more work when it pops than any other.
            way.part = PARTS;
        }
        way
    }

    /// They've got to the next one.
    fn arrive<L: Level>(&mut self, way: Way, around: Around<L>) {
        let n = self.path.len();
        let before = &self.path[n - 1];
        let place = if way.points[..] == before.points[..] {
            Place {
                points: before.points.clone(),
                middle: before.middle,
                fill: if self.stands_still(n, around) { before.fill } else { n },
            }
        } else {
            Place {
                middle: middle(&way.points),
                points: way.points.into(),
                fill: n,
            }
        };
        self.path.push(place);
    }

    /// Work out where the points are up to fill `n`, now.
    fn follow<L: Level>(&mut self, n: usize, around: Around<L>) {
        while self.path.len() <= n {
            let mut way = match self.job.take_if(|job| matches!(job, Job::Way(_))) {
                Some(Job::Way(way)) => way,
                _ => self.set_off(around),
            };
            way.step(&self.mover(around), &mut Work::unlimited());
            self.arrive(way, around);
        }
    }

    /// The points are at fill `n` where they were at the one before. Is all of
    /// the cloud?
    fn stands_still<L>(&self, n: usize, around: Around<L>) -> bool {
        let points = &self.path[n - 1].points;
        // Nothing has ever moved: it's still the grenade's.
        if Arc::ptr_eq(points, &self.path[0].points) {
            return true;
        }
        let trail = self.longest().max(self.lately());
        let lately = &self.path[n.saturating_sub(trail + 1)..n];
        (n - 1) as f32 * self.seconds >= GROWN
            && lately.iter().all(|p| Arc::ptr_eq(&p.points, points))
            && self.wind_lately(n, around) == self.wind_lately(n - 1, around)
    }

    /// How many fills back the wind still counts for how far ahead a cloud
    /// reaches.
    fn lately(&self) -> usize {
        (LAGS / self.seconds).round().max(1.0) as usize
    }

    /// The wind that draws out fill `n`: that of the last few seconds, as far
    /// as it's known when there's time to work on that.
    fn wind_lately<L>(&self, n: usize, around: Around<L>) -> Vec3 {
        let last = n.saturating_sub(2);
        let fills = self.lately();
        let sum: Vec3 = (0..fills)
            .map(|k| around.wind(self.tick_of(last.saturating_sub(k))))
            .sum();
        sum / fills as f32
    }

    /// How long smoke stays where a point was at fill `n`, in seconds: longer
    /// here than there, so what's left behind comes apart, rather than draws in
    /// its edge.
    fn stays(&self, point: usize, n: usize) -> f32 {
        let which = (n * POINTS + point) as u32 + 1;
        let hash = hash_u32(self.first.seed ^ which.wrapping_mul(0x9e37_79b9));
        let either = hash as f32 / u32::MAX as f32 * 2.0 - 1.0;
        self.growth.stays.max(0.01) / (1.0 + UNEVEN * either)
    }

    /// The longest it stays anywhere, in fills.
    fn longest(&self) -> usize {
        let seconds = self.growth.stays.max(0.01) / (1.0 - UNEVEN).max(0.1);
        (seconds / self.seconds).ceil().min(1e6) as usize
    }

    fn spec<L: Level>(&self, n: usize, around: Around<L>) -> FillSpec {
        let up = self.first.center().y + self.path[n].middle.y - self.path[0].middle.y;
        let v = self.first.voxel;
        let (trail, fringe) = self.trail(n);
        let center = self.center(n, &trail, fringe, around);
        // From the fill before it, the cloud goes over to this one in that
        // one's grid: so it has to fit in there too.
        let before = if Arc::ptr_eq(&self.path[n - 1].points, &self.path[0].points) {
            self.first.center()
        } else {
            let (trail, fringe) = self.trail(n - 1);
            self.center(n - 1, &trail, fringe, around)
        };
        let half = (self.first.dims.x.min(self.first.dims.z).saturating_sub(BRICK)) as f32 * 0.5 - 1.0;
        let gone = (center - before).with_y(0.0).length() / v;
        // It takes the wind a while to draw it out.
        let grown = smoothstep(0.0, GROWN, n as f32 * self.seconds);
        FillSpec {
            origin: center.with_y(up),
            from: trail.into(),
            drawn: Some(Drawn {
                wind: self.wind_lately(n, around),
                further: grown * self.growth.share * self.growth.ahead / self.reach,
                reach: self.reach / v,
                fringe,
                within: (half - gone).max(1.0),
            }),
            volume: self.first.volume * MOST,
            ..self.first.clone()
        }
    }

    /// Everywhere the points of a cloud have been by fill `n`, and how much
    /// further out than others that fill ends.
    fn trail(&self, n: usize) -> (Vec<Carried>, f32) {
        // It has a fringe where its smoke is really going, and from the start,
        // as it's what the cloud grows into.
        let since = n.saturating_sub(self.lately());
        let far = self.path[n].middle.distance(self.path[since].middle);
        let going = far / ((n - since).max(1) as f32 * self.seconds);
        let fringe = 1.0 + (FRINGE - 1.0) * (going * self.growth.ahead / self.reach).min(1.0);
        // The longer ago, the less smoke there still is: at first hardly any
        // less, then ever faster.
        let end = self.reach / self.first.voxel * fringe;
        let mut trail: Vec<Carried> = Vec::new();
        for (ago, place) in self.path[..=n].iter().rev().enumerate().take(self.longest() + 1) {
            let then = place.points.iter().enumerate().map(|(i, p)| {
                let gone = ago as f32 * self.seconds / self.stays(i, n - ago);
                Carried {
                    at: p.at,
                    start: p.start + gone * gone * end,
                }
            });
            trail.extend(then.filter(|p| p.start < end));
        }
        (trail, fringe)
    }

    /// Where the grid of a fill goes: round the middle of all its smoke, or at
    /// least round where the points are now. What it can't hold thins out
    /// towards its sides.
    fn center<L: Level>(&self, n: usize, trail: &[Carried], fringe: f32, around: Around<L>) -> Vec3 {
        let v = self.first.voxel;
        let (lo, hi) = trail.iter().fold((Vec3::MAX, Vec3::MIN), |(lo, hi), p| {
            let left = self.reach * fringe - p.start * v;
            (lo.min(p.at - left), hi.max(p.at + left))
        });
        let (now_lo, now_hi) = self.mover(around).all_round(&self.path[n].points);
        let (now, wide) = ((now_lo + now_hi) * 0.5, (now_hi - now_lo) * 0.5);
        let half = self.first.dims.x.min(self.first.dims.z) as f32 * 0.5 * v;
        let off = ((lo + hi) * 0.5 - now).with_y(0.0);
        now + off.clamp_length_max((half - wide.x.max(wide.z)).max(0.0))
    }

    fn keep(&mut self, n: usize, shape: Arc<CloudShape>) {
        if self.fills.len() <= n {
            self.fills.resize(n + 1, None);
        }
        self.fills[n] = Some(shape);
    }

    /// The fills it has: to light them before they show, say.
    pub fn fills(&self) -> impl Iterator<Item = &Arc<CloudShape>> {
        self.fills.iter().flatten()
    }

    /// Fill number `n`, worked out on the spot if it isn't there.
    fn fill<L: Level>(&mut self, n: usize, around: Around<L>) -> Arc<CloudShape> {
        self.follow(n, around);
        let n = self.path[n].fill;
        if let Some(Some(shape)) = self.fills.get(n) {
            return shape.clone();
        }
        let mut job = match self.job.take_if(|job| matches!(job, Job::Fill(m, _) if *m == n)) {
            Some(Job::Fill(_, job)) => job,
            _ => Box::new(FillJob::new(self.spec(n, around))),
        };
        job.step(around.level, around.units, &mut Work::unlimited());
        let shape = Arc::new(job.into_shape());
        self.keep(n, shape.clone());
        shape
    }

    /// The fills the cloud is between at a tick.
    pub fn between<L: Level>(&mut self, tick: u64, around: Around<L>) -> Between {
        if !self.has_begun() {
            let none = self.fill(0, around);
            return Between {
                from: none.clone(),
                to: none,
                part: 0,
            };
        }
        let (n, part) = self.at(tick);
        Between {
            from: self.fill(n, around),
            to: self.fill(n + 1, around),
            part,
        }
    }

    /// The next fill to work on at `tick`, and the tick it has to be done by, if
    /// there's one to come before `end`.
    pub fn next(&self, tick: u64, end: u64) -> Option<(usize, u64)> {
        if !self.has_begun() {
            return None;
        }
        // As far on as the wind is known.
        let (n, _) = self.at(tick);
        let to_do = |m: &usize| match self.path.get(*m) {
            Some(place) => place.fill == *m && !matches!(self.fills.get(*m), Some(Some(_))),
            None => true,
        };
        let next = (n + 1..=n + 2).find(to_do)?;
        // A little before it starts to show, for renderers to light it.
        let shows = self.tick_of(next - 1);
        (shows < end).then(|| (next, shows - (self.every / 8).min(shows)))
    }

    /// Roughly how many units are left until fill `n` is done.
    pub fn remaining(&self, n: usize, level_query: i64) -> i64 {
        match &self.job {
            Some(Job::Fill(m, job)) if *m == n => job.remaining(level_query),
            _ => self.first.units(self.first.volume * MOST, true, level_query),
        }
    }

    /// Work on fill `n`, if it isn't done: first on where its points are. True
    /// once it is.
    pub fn work<L: Level>(&mut self, n: usize, around: Around<L>, work: &mut Work) -> bool {
        while !work.exhausted() {
            match self.job.take() {
                Some(Job::Way(mut way)) => {
                    if way.step(&self.mover(around), work) {
                        self.arrive(way, around);
                    } else {
                        self.job = Some(Job::Way(way));
                    }
                }
                _ if self.path.len() <= n => self.job = Some(Job::Way(self.set_off(around))),
                _ if self.path[n].fill != n => return true,
                Some(Job::Fill(m, mut job)) if m == n => {
                    if job.step(around.level, around.units, work) {
                        self.keep(n, Arc::new(job.into_shape()));
                        return true;
                    }
                    self.job = Some(Job::Fill(n, job));
                }
                _ => {
                    let spec = self.spec(n, around);
                    work.spend(4 * spec.from.len() as i64);
                    self.job = Some(Job::Fill(n, Box::new(FillJob::new(spec))));
                }
            }
        }
        false
    }

    /// Forget the fills from before `oldest`: if anyone asks after all, they can
    /// be worked out again.
    pub fn forget(&mut self, oldest: u64) {
        let n = self.at(oldest).0.min(self.path.len().saturating_sub(1));
        let n = self.path.get(n).map_or(0, |p| p.fill);
        for fill in self.fills.iter_mut().take(n).skip(1) {
            *fill = None;
        }
    }

    /// How far the cloud has gone by a tick, on the whole.
    pub fn gone<L: Level>(&mut self, tick: u64, around: Around<L>) -> Vec3 {
        if !self.has_begun() {
            return Vec3::ZERO;
        }
        let (n, part) = self.at(tick);
        self.follow(n + 1, around);
        self.path[n].middle.lerp(self.path[n + 1].middle, part as f32 / 256.0) - self.path[0].middle
    }

    /// How fast the air takes its smoke along at `center`, where something
    /// exploded at `tick`.
    pub fn taken<L: Level>(&self, center: Vec3, tick: u64, around: Around<L>) -> Vec3 {
        let mover = self.mover(around);
        mover.taken(center, mover.height(center), around.wind(tick))
    }
}

/// How far a blast's hole has moved in a cloud that grows with the wind, `age`
/// seconds after the blast. `taken` is how fast the air takes the smoke there
/// along.
///
/// The smoke round a hole stays behind, so the hole does too. But the wind
/// closes it: it brings smoke in from the windward side, and the lee side stays
/// where the blast left it.
pub(crate) fn hole_gone(hole: &HoleKind, age: f32, taken: Vec3, settings: &HoleSettings) -> Vec3 {
    let back = hole.come_back(age, settings);
    if back <= 0.0 {
        return Vec3::ZERO;
    }
    let far = taken * (age - settings.explosion_hold);
    far * (back / far.length().max(1e-3)).min(1.0)
}

/// What a cloud that grows with the wind is at one tick: on its way from one
/// fill to the next. They're the same one for a cloud that stands still.
#[derive(Clone)]
#[doc(hidden)]
pub struct Between {
    pub from: Arc<CloudShape>,
    pub to: Arc<CloudShape>,
    /// How far it has got, of 256.
    pub part: u32,
}

impl core::fmt::Debug for Between {
    fn fmt(&self, f: &mut core::fmt::Formatter<'_>) -> core::fmt::Result {
        write!(f, "{} of 256 of the way from one fill to the next", self.part)
    }
}

/// The distance at which a cloud's smoke ends, as its grid has it.
const EDGE: u8 = (FILLED_MAX * 255.0) as u8;

impl Between {
    /// Is it just `shape`, on its way nowhere?
    pub(crate) fn is(&self, shape: &Arc<CloudShape>) -> bool {
        Arc::ptr_eq(&self.from, shape) && Arc::ptr_eq(&self.to, shape)
    }

    /// The box round what either fill holds, in the first one's grid, and the
    /// voxels in it with one more round them. The outermost ones of the grid
    /// stay empty, as in any fill: a sample from past them reads them. If
    /// nothing is in there, as in a level that has closed round the cloud, it's
    /// no voxels at all.
    fn voxels(&self) -> ((Vec3, Vec3), Part) {
        let (a, b) = (&self.from.grid, &self.to.grid);
        let (d, v) = (a.dims.as_ivec3(), a.voxel_size);
        let around = |g: &Grid| {
            if g.is_empty() {
                (Vec3::MAX, Vec3::MIN)
            } else {
                (g.bounds_min, g.bounds_max)
            }
        };
        let (one, other) = (around(a), around(b));
        let bounds = (
            one.0.min(other.0).max(a.min + v),
            one.1.max(other.1).min(a.min + (d - 1).as_vec3() * v),
        );
        let lo = ((bounds.0 - a.min) / v).round().as_ivec3() - 1;
        let hi = ((bounds.1 - a.min) / v).round().as_ivec3();
        let lo = lo.clamp(IVec3::ONE, d - 1);
        let part = Part {
            d,
            lo,
            hi: hi.clamp(lo, d - 1),
            shift: self.shift(),
        };
        (bounds, part)
    }

    /// The cloud: in each voxel, that far from the one fill's distance to the
    /// other's. Smoke that has moved a little from the one to the other is then
    /// that far on its way. It's in the first one's grid.
    pub(crate) fn shape(&self) -> Arc<CloudShape> {
        if Arc::ptr_eq(&self.from, &self.to) {
            return self.from.clone();
        }
        let (a, b, part) = (&*self.from, &*self.to, self.part);
        let (ga, gb) = (&a.grid, &b.grid);
        let (bounds, voxels) = self.voxels();
        let bricks = ga.brick_dims().as_ivec3();
        let bricks = Part {
            d: bricks,
            lo: IVec3::ZERO,
            hi: bricks,
            shift: self.shift() / BRICK as i32,
        };
        // Where only one of them has any smoke, the other is taken to have it
        // end not far from there, or else nothing would show until halfway.
        let near = |d: u8, other: u8| {
            if d == EMPTY_VOXEL {
                other.saturating_add(80).max(EDGE + 9)
            } else {
                d
            }
        };
        let lerp = |a: u8, b: u8| {
            let d = lerp(near(a, b), near(b, a), part);
            // What a cloud on its way has past where others end is there for
            // its front to come on evenly. As smoke it would be so thin that
            // the renderers' noise takes it away while the rule still counts
            // it: so it ends almost where others do.
            d.saturating_add(d.saturating_sub(EDGE).saturating_mul(5))
        };
        let least = |a: u8, b: u8| a.min(b);
        Arc::new(CloudShape {
            grid: Grid {
                min: ga.min,
                voxel_size: ga.voxel_size,
                dims: ga.dims,
                distance: voxels.put_together(&ga.distance, &gb.distance, EMPTY_VOXEL, lerp),
                region: Vec::new(),
                // Known from either; a voxel one of them has padded holds smoke.
                occupancy: voxels.put_together(&ga.occupancy, &gb.occupancy, occupancy::UNKNOWN, |a, b| a.max(b)),
                // None only if there's none in either.
                filled: if voxels.is_empty() { 0 } else { ga.filled.max(gb.filled) },
                bounds_min: bounds.0,
                bounds_max: bounds.1,
                // These say what can be skipped, so they only have to be low
                // enough.
                bricks: bricks.put_together(&ga.bricks, &gb.bricks, EMPTY_VOXEL, least),
                sample_cells: voxels.put_together(&ga.sample_cells, &gb.sample_cells, EMPTY_VOXEL, least),
                front_bounds: (ga.front_bounds.iter().zip(&gb.front_bounds))
                    .map(|(a, b)| match (a, b) {
                        (Some(a), Some(b)) => Some((a.0.min(b.0), a.1.max(b.1))),
                        (a, b) => a.or(*b),
                    })
                    .collect(),
            },
            facets: None,
            reach: a.reach + (b.reach - a.reach) * (part as f32 / 256.0),
        })
    }

    /// The light of the cloud's voxels at this moment, from that of its two
    /// fills (see [`crate::light::visibility_marked`]), as far as it's known.
    /// Where only one of them has any it's that one's, and 255 where neither
    /// has. Voxels away from the cloud, which nothing reads, have 0.
    pub fn light(&self, from: Option<&[[u8; 2]]>, to: Option<&[[u8; 2]]>) -> Vec<[u8; 2]> {
        let unknown = match (from, to) {
            (Some(_), Some(_)) => Vec::new(),
            _ => vec![[0; 2]; self.from.grid.len()],
        };
        let (from, to) = (from.unwrap_or(&unknown), to.unwrap_or(&unknown));
        let both = |a: u8, b: u8| match (a, b) {
            (0, 0) => 255,
            (0, one) | (one, 0) => one,
            _ => lerp(a, b, self.part),
        };
        let (_, voxels) = self.voxels();
        voxels.put_together(from, to, [0; 2], |a, b| [both(a[0], b[0]), both(a[1], b[1])])
    }

    /// How many voxels further on the second one's grid starts. Both lie on the
    /// world's lattice, a whole number of bricks apart.
    fn shift(&self) -> IVec3 {
        let (a, b) = (&self.from.grid, &self.to.grid);
        ((b.min - a.min) / a.voxel_size).round().as_ivec3()
    }
}

/// `part` (of 256) of the way from `a` to `b`.
#[inline]
fn lerp(a: u8, b: u8, part: u32) -> u8 {
    ((a as u16 * (256 - part) as u16 + b as u16 * part as u16 + 128) >> 8) as u8
}

/// The part `lo..hi` of a grid `d` long, and how much further on another one
/// as long starts.
struct Part {
    d: IVec3,
    lo: IVec3,
    hi: IVec3,
    shift: IVec3,
}

impl Part {
    fn is_empty(&self) -> bool {
        self.hi.cmple(self.lo).any()
    }

    /// `a` and `b` voxel by voxel, by `with`. Outside the part, and past the
    /// end of `b`, there's `none`.
    fn put_together<T: Copy>(&self, a: &[T], b: &[T], none: T, with: impl Fn(T, T) -> T) -> Vec<T> {
        let mut out = vec![none; a.len()];
        let at = |x: i32, y: i32, z: i32| (x + self.d.x * (y + self.d.y * z)) as usize;
        let long = self.hi.x - self.lo.x;
        // The stretch of a row where there's something of `b` too.
        let from = (self.shift.x - self.lo.x).clamp(0, long);
        let to = (self.shift.x + self.d.x - self.lo.x).clamp(from, long);
        for z in self.lo.z..self.hi.z {
            for y in self.lo.y..self.hi.y {
                let row = at(self.lo.x, y, z);
                let (out, a) = (&mut out[row..row + long as usize], &a[row..row + long as usize]);
                let (by, bz) = (y - self.shift.y, z - self.shift.z);
                let both = if by >= 0 && bz >= 0 && by < self.d.y && bz < self.d.z && from < to {
                    from as usize..to as usize
                } else {
                    0..0
                };
                for (out, a) in out.iter_mut().zip(a) {
                    *out = with(*a, none);
                }
                if !both.is_empty() {
                    let first = at(self.lo.x + from - self.shift.x, by, bz);
                    let b = &b[first..first + both.len()];
                    for ((out, a), b) in out[both.clone()].iter_mut().zip(&a[both]).zip(b) {
                        *out = with(*a, *b);
                    }
                }
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::{BoxObstacles, ObstacleBox};

    /// Counts what a level is asked.
    struct Counted(BoxObstacles, AtomicU32);

    impl Level for Counted {
        fn is_blocked(&self, center: Vec3, half_extent: f32) -> bool {
            self.1.fetch_add(1, Ordering::Relaxed);
            self.0.is_blocked(center, half_extent)
        }
        fn ray_hit(&self, origin: Vec3, dir: Vec3, max_dist: f32) -> bool {
            self.0.ray_hit(origin, dir, max_dist)
        }
        fn is_inside(&self, point: Vec3) -> bool {
            self.1.fetch_add(1, Ordering::Relaxed);
            self.0.is_inside(point)
        }
        fn air(&self, _: Vec3, wind: Vec3) -> Vec3 {
            self.1.fetch_add(1, Ordering::Relaxed);
            wind
        }
    }

    /// A level may close round a cloud, so that its next fills hold nothing,
    /// and one may lie past the grid of the one before.
    #[test]
    fn fills_that_hold_nothing_or_lie_apart_go_together() {
        let units = Units::METRES_Y_UP;
        let config = crate::Config::new(units, 128.0);
        let spec = crate::CloudSpec::new(Vec3::new(0.0, 0.05, 0.0), 0, 5, crate::Style::Volumetric);
        let spec = crate::world::make_fill_spec(&config.tuning, 0.3, &units, &spec);
        let fill = |x: f32, closed: bool| {
            let all = ObstacleBox {
                min: Vec3::splat(-90.0),
                max: Vec3::splat(90.0),
            };
            let level = BoxObstacles::new(closed.then_some(all).into_iter().collect());
            let spec = FillSpec {
                origin: Vec3::new(x, 0.05, 0.0),
                dims: glam::UVec3::new(20, 12, 24),
                volume: 20.0,
                ..spec.clone()
            };
            Arc::new(crate::fill::fill_now(spec, &level, &units))
        };
        // Of these grids, 6 m long, the first two overlap, and the last one is
        // past both.
        let fills: Vec<_> = [0.0, 2.4, 30.0]
            .into_iter()
            .flat_map(|x| [fill(x, false), fill(x, true)])
            .collect();
        for from in &fills {
            for to in &fills {
                let (from, to) = (from.clone(), to.clone());
                let apart = (from.grid.min.x - to.grid.min.x).abs() > 6.0;
                let some = !from.is_empty() || (!to.is_empty() && !apart);
                for part in [0, 1, 128, 255] {
                    let between = Between {
                        from: from.clone(),
                        to: to.clone(),
                        part,
                    };
                    let now = between.shape();
                    assert_eq!(now.is_empty(), !some);
                    // At first the smoke of the second one doesn't show yet.
                    let there = now.grid.distance.iter().any(|d| *d != EMPTY_VOXEL);
                    assert!(there == some || (some && part < 128), "{part}: {there}, not {some}");
                    assert_eq!(between.light(None, None).len(), now.grid.len());
                }
            }
        }
    }

    /// However little is done at a time, the same fills come out, and no piece
    /// of the work asks the level more than its budget and one small step
    /// allow.
    #[test]
    fn any_budget_gives_the_same_fills() {
        let wall = ObstacleBox {
            min: Vec3::new(3.0, 0.0, -2.0),
            max: Vec3::new(3.3, 2.0, 9.0),
        };
        let level = Counted(BoxObstacles::new(vec![wall]), AtomicU32::new(0));
        let units = Units::METRES_Y_UP;
        let around = Around {
            level: &level,
            units: &units,
            winds: &[(0, Vec3::new(4.0, 0.0, 2.0)), (500, Vec3::new(-3.0, 0.0, 4.0))],
        };
        let config = crate::Config::new(units, 128.0);
        let spec = crate::CloudSpec::new(Vec3::new(0.0, 0.05, 0.0), 0, 5, crate::Style::Volumetric)
            .with_wind_growth(WindGrowth::default());
        let first = crate::world::make_fill_spec(&config.tuning, 0.3, &units, &spec);
        let grenade = Arc::new(crate::fill::fill_now(first.clone(), &level, &units));
        let query = 4;
        let run = |budget: i64| {
            let mut downwind = Downwind::new(first.clone(), WindGrowth::default(), 0, 128.0);
            downwind.begin(grenade.clone());
            let mut most = 0;
            let fills: Vec<_> = (2..=9)
                .map(|n| {
                    loop {
                        level.1.store(0, Ordering::Relaxed);
                        let done = downwind.work(n, around, &mut Work::new(budget, query));
                        most = most.max(level.1.load(Ordering::Relaxed) as i64);
                        if done {
                            break downwind.fills.last().cloned().flatten().expect("the fill");
                        }
                    }
                })
                .collect();
            (fills, most)
        };
        let (whole, _) = run(i64::MAX / 2);
        assert!(whole.windows(2).all(|w| w[0] != w[1]));
        for budget in [1, 400, 5_000] {
            let (fills, most) = run(budget);
            assert!(fills == whole, "budget {budget}");
            assert!(
                most <= budget / query + 30,
                "{most} questions with a budget of {budget}"
            );
        }
    }
}
