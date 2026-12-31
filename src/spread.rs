//! What a blast's fire and its shockwave share: the way out from where it
//! went off, round walls and through doorways, worked out once by a flood fill
//! of its own ([`flood`]).
//!
//! Each voxel keeps how far it is by that way, so it also says *when* what
//! spreads gets there. From then on everything drawn follows from how long
//! ago the blast was, so it costs the CPU next to nothing, and plays the same
//! in a replay, slowed down or from the middle.
//!
//! The core's fill steps from voxel to voxel, which is all smoke needs. This
//! one keeps the last corner the way there turned, and measures straight from
//! that: a shockwave is round, not a ball with flat sides, and comes out of a
//! doorway as if it had gone off there, and what a blast throws through one
//! flies on from there.

use std::{marker::PhantomData, sync::Arc};

use bevy::{
    ecs::component::Mutable,
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use smokescreen::{CloudSpec, Level, Units};

use crate::{
    Fireball, SharedLevel, Shockwave, Smoke, SmokeClock, SmokeConfig, SmokeLevel, SmokeWorld, StandIn,
    obstacles::ObstacleBuild,
    setup::{Mistake, SetupWarnings},
};

/// When a [`Fireball`](crate::Fireball) or a [`Shockwave`](crate::Shockwave)
/// goes off.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Reflect)]
pub enum Fuse {
    /// As soon as it's spawned.
    #[default]
    Now,
    /// On this tick, which may be past: heard late, it keeps step with
    /// everyone else's.
    At(u64),
    /// Not yet. Its way is worked out meanwhile, through the level as it is
    /// when it's spawned, so it goes off without a hitch when you change this:
    /// for a planted bomb, say.
    Waiting,
}

/// How a kind of thing spreads.
#[derive(Clone, Copy)]
pub(crate) struct Manner {
    /// The grid its way is worked out in, in voxels, whatever its size:
    /// something small has small voxels.
    pub grid: UVec3,
    /// How much of the grid's width it takes in the open. The rest is room to
    /// run on along a corridor.
    pub open_share: f32,
    /// How much of the grid is below where it starts.
    pub below: f32,
    /// Whether the way keeps the corners it turns, for the GPU to know which
    /// way what's thrown is flying.
    pub keeps_corners: bool,
}

/// Something that spreads out from a blast.
pub(crate) trait Spreads: Component<Mutability = Mutable> {
    const MANNER: Manner;

    /// How far out it gets in the open, in world units.
    fn reach(&self) -> f32;
    /// How much space it fills, in cubic world units. `None` for what goes as
    /// far as its reach however much that is.
    fn volume(&self) -> Option<f32>;
    /// How much further a corner makes it: 0, nothing; 1, twice as far, once
    /// it's going square to the way it was thrown.
    fn corner_cost(&self) -> f32;
    /// Seconds from when it goes off until nothing of it is left.
    fn lifetime(&self) -> f32;
    fn seed(&self) -> Option<u32>;
    fn fuse(&self) -> Fuse;
    fn despawns(&self) -> bool;
}

/// The way out from a blast, ready for the GPU. In the internal frame
/// (metres, Y up).
pub(crate) struct Way {
    pub min: Vec3,
    pub voxel_size: f32,
    pub dims: UVec3,
    /// Per voxel, x fastest then y then z, as 16-bit floats: how far it is by
    /// the way out, as a share of the longest; [`NEVER`] where it never gets.
    /// Before it, if it [keeps corners](Manner::keeps_corners), three more:
    /// where the way there last turned, as shares of the grid.
    pub texels: Vec<u16>,
    pub keeps_corners: bool,
    /// A box around all of it.
    pub bounds: (Vec3, Vec3),
    pub middle: Vec3,
    /// How far out it gets in the open, in metres.
    pub reach: f32,
    /// How far out it got here.
    pub longest: f32,
}

/// What a voxel nothing gets to holds: well over 1, as the GPU's filtering
/// mixes it with what's beside it through a thin wall.
pub(crate) const NEVER: f32 = 1.95;

/// A 16-bit float's bits, for what's from 0 to 2.
fn half(value: f32) -> u16 {
    let bits = value.to_bits();
    let exponent = (bits >> 23) as i32 - 127 + 15;
    if exponent <= 0 {
        return 0;
    }
    ((exponent as u32) << 10 | (bits >> 13) & 0x3ff) as u16
}

/// One to work out.
#[derive(Clone, Copy)]
struct Blast {
    /// Where it goes off, in world units.
    origin: Vec3,
    /// The rest in metres.
    reach: f32,
    volume: Option<f32>,
    corner_cost: f32,
    manner: Manner,
}

/// What the flood knows of a voxel, in bits: whether the level has been asked
/// about it, and it's open; whether it has been reached; or, being wall,
/// carries on the way of what's beside it.
const ASKED: u8 = 1;
const OPEN: u8 = 2;
const REACHED: u8 = 4;
const CARRIES_ON: u8 = 8;

/// A flood fill from the blast, the nearest voxels first. In metres.
struct Flood<'a> {
    level: &'a SharedLevel,
    units: Units,
    /// The level's own voxels, in world units, and in metres.
    level_voxel: f32,
    look: f32,
    min: Vec3,
    voxel_size: f32,
    dims: IVec3,
    /// Where it starts: exactly, and the voxel.
    origin: Vec3,
    start: usize,
    is: Vec<u8>,
    /// Per voxel, two bits for each axis: whether the level has been asked
    /// about the way to the next voxel along it, and it's clear.
    ways_on: Vec<u8>,
    /// How far each voxel is by the way there.
    far: Vec<f32>,
    /// The voxel where the way to each last turned: the first, for all that's
    /// in plain view of it.
    turned: Vec<u32>,
    /// Those it reached, nearest first or nearly, and those of them beside a
    /// wall.
    reached: Vec<u32>,
    by_walls: Vec<u32>,
}

/// The ways from a voxel to all those around it, and to those it shares a
/// face with.
fn steps() -> impl Iterator<Item = IVec3> {
    (0..27)
        .map(|i| IVec3::new(i % 3, i / 3 % 3, i / 9) - 1)
        .filter(|step| *step != IVec3::ZERO)
}

const FACES: [IVec3; 6] = [IVec3::X, IVec3::NEG_X, IVec3::Y, IVec3::NEG_Y, IVec3::Z, IVec3::NEG_Z];

impl<'a> Flood<'a> {
    fn new(level: &'a SharedLevel, units: Units, level_voxel: f32, blast: Blast) -> Self {
        let dims = blast.manner.grid.as_ivec3();
        let voxel_size = 2.0 * blast.reach / (blast.manner.open_share * dims.x as f32);
        let origin = units.to_internal(blast.origin);
        let count = (dims.x * dims.y * dims.z) as usize;
        let mut flood = Self {
            level,
            units,
            level_voxel,
            look: units.length_to_internal(level_voxel),
            min: Vec3::ZERO,
            voxel_size,
            dims,
            origin,
            start: usize::MAX,
            is: vec![0; count],
            ways_on: vec![0; count],
            far: vec![f32::INFINITY; count],
            turned: vec![0; count],
            reached: Vec::new(),
            by_walls: Vec::new(),
        };
        // The middle of the voxel it starts in is a spot that's open, and on
        // its own side of whatever it lies on.
        let first = (dims.as_vec3() * Vec3::new(0.5, blast.manner.below, 0.5)).as_ivec3();
        let spot = flood.open_spot();
        flood.min = spot.unwrap_or(origin) - (first.as_vec3() + 0.5) * voxel_size;
        if spot.is_some() {
            flood.start = flood.index(first);
            flood.is[flood.start] = ASKED | OPEN;
        }
        flood
    }

    /// Where it can spread from: the [nearest open spot](Self::nearest_open),
    /// unless that's under the ground. Only the surface of a terrain or a mesh
    /// is solid to the level, so right under it the voxels are open too, and
    /// nobody would see a blast in them. From there it starts [right above the
    /// surface](Self::above_ground) instead.
    ///
    /// Under a terrain a cellar's air counts as inside as well, but above it
    /// there's no such spot, unless its roof is thin. And if the nearest open
    /// spot is straight below, that's most likely a ceiling it lies against.
    fn open_spot(&self) -> Option<Vec3> {
        let near = self.nearest_open()?;
        let under_ground = near != IVec3::NEG_Y && self.inside(self.beside(near));
        let above = if under_ground { self.above_ground() } else { None };
        Some(self.beside(above.unwrap_or(near)))
    }

    /// Where it goes off, or if a floor or a wall reaches into the level's
    /// voxel there, an open one near it, as steps from there. The one with the
    /// least wall on the way, so it stays on its own side of what it lies on;
    /// of those the nearest, rather in open air than just inside a wall, and
    /// rather above it than below. By the level's voxels and not its own, which
    /// may be as big as a wall is thick: the next one could be in the room
    /// below.
    fn nearest_open(&self) -> Option<IVec3> {
        if !self.blocked(self.origin) {
            return Some(IVec3::ZERO);
        }
        // It may be deep in the ground, too.
        steps()
            .chain([IVec3::Y * 2, IVec3::Y * 3])
            .filter(|step| !self.blocked(self.beside(*step)))
            .min_by_key(|step| {
                let spot = self.beside(*step);
                (self.wall_to(spot), step.length_squared(), self.inside(spot), -step.y)
            })
    }

    /// The nearest spot in open air two of the level's voxels up, if the one
    /// between is solid: only right beside solid ones can the level say what's
    /// inside.
    fn above_ground(&self) -> Option<IVec3> {
        if !self.blocked(self.beside(IVec3::Y)) {
            return None;
        }
        (0..9)
            .map(|i| IVec3::new(i % 3 - 1, 2, i / 3 - 1))
            .filter(|step| !self.blocked(self.beside(*step)) && !self.inside(self.beside(*step)))
            .min_by_key(|step| step.length_squared())
    }

    /// The spot so many of the level's voxels from where it goes off.
    fn beside(&self, step: IVec3) -> Vec3 {
        self.origin + step.as_vec3() * self.look
    }

    /// How much wall there is on the way from where it goes off to a point, in
    /// twelfths of the level's voxels: as exactly as the level can say.
    fn wall_to(&self, to: Vec3) -> usize {
        let parts = (12.0 * self.origin.distance(to) / self.look).ceil() as u32;
        (0..parts)
            .map(|part| self.origin.lerp(to, part as f32 / parts as f32))
            .filter(|point| self.inside(*point))
            .count()
    }

    fn index(&self, at: IVec3) -> usize {
        ((at.z * self.dims.y + at.y) * self.dims.x + at.x) as usize
    }

    fn at(&self, i: usize) -> IVec3 {
        let i = i as i32;
        IVec3::new(
            i % self.dims.x,
            i / self.dims.x % self.dims.y,
            i / self.dims.x / self.dims.y,
        )
    }

    fn holds(&self, at: IVec3) -> bool {
        at.cmpge(IVec3::ZERO).all() && at.cmplt(self.dims).all()
    }

    fn center_at(&self, at: IVec3) -> Vec3 {
        self.min + (at.as_vec3() + 0.5) * self.voxel_size
    }

    fn center(&self, i: usize) -> Vec3 {
        self.center_at(self.at(i))
    }

    /// Where a way that turned at a voxel goes on from.
    fn corner(&self, i: usize) -> Vec3 {
        if i == self.start { self.origin } else { self.center(i) }
    }

    /// Whether a point is in a wall, as smoke would have it: by the level's
    /// own voxels.
    fn blocked(&self, point: Vec3) -> bool {
        self.level
            .is_blocked(self.units.from_internal(point), 0.5 * self.level_voxel)
    }

    /// Whether a point is inside something: in a wall, or under the surface of
    /// a mesh or a terrain, where the voxels may be open.
    fn inside(&self, point: Vec3) -> bool {
        self.level.is_inside(self.units.from_internal(point))
    }

    /// Whether there's a wall between two points. Asked at every one of the
    /// level's voxels between them, not as a ray: a game may answer those from
    /// its exact collision, and there are a hundred thousand to ask.
    fn hits(&self, from: Vec3, to: Vec3) -> bool {
        let parts = (from.distance(to) / self.look).ceil() as u32;
        (1..parts).any(|part| self.blocked(from.lerp(to, part as f32 / parts as f32)))
    }

    /// Whether the middle of a voxel is open.
    fn open(&mut self, at: IVec3) -> bool {
        let i = self.index(at);
        if self.is[i] & ASKED == 0 {
            let blocked = self.blocked(self.center_at(at));
            self.is[i] |= if blocked { ASKED } else { ASKED | OPEN };
        }
        self.is[i] & OPEN != 0
    }

    /// Whether the way from a voxel to the next, a face away, is clear.
    fn on(&mut self, at: IVec3, face: IVec3) -> bool {
        let axis = if face.x != 0 { 0 } else { 1 + usize::from(face.y == 0) };
        // Kept by the one of the two that comes first.
        let first = at.min(at + face);
        let i = self.index(first);
        let (asked, clear) = (1 << (2 * axis), 2 << (2 * axis));
        if self.ways_on[i] & asked == 0 {
            let next = first + face.abs();
            let on = self.open(first) && self.open(next) && !self.hits(self.center_at(first), self.center_at(next));
            self.ways_on[i] |= if on { asked | clear } else { asked };
        }
        self.ways_on[i] & clear != 0
    }

    /// Whether there's a way from a voxel to one of those around it, face by
    /// face.
    fn passes(&mut self, at: IVec3, step: IVec3) -> bool {
        let faces = [step * IVec3::X, step * IVec3::Y, step * IVec3::Z];
        [[0, 1, 2], [2, 1, 0]].into_iter().any(|order| {
            let mut at = at;
            order.into_iter().all(|axis| {
                let face = faces[axis];
                let on = face == IVec3::ZERO || self.on(at, face);
                at += face;
                on
            })
        })
    }

    /// The voxel before `at` on the straight line from another.
    fn before(from: IVec3, at: IVec3) -> IVec3 {
        let back = from - at;
        let most = back.abs().max_element().max(1);
        // Rounded to the nearest.
        at + (2 * back + back.signum() * most) / (2 * most)
    }

    /// How far it is from a corner straight to a voxel.
    fn straight(&self, corner: usize, to: usize) -> f32 {
        self.corner(corner).distance(self.center(to))
    }

    /// The same, with what going anywhere but away from the blast costs.
    fn costly(&self, corner: usize, to: usize, cost: f32) -> f32 {
        let length = self.straight(corner, to);
        if corner == self.start || cost == 0.0 {
            return length;
        }
        let (from, to) = (self.corner(corner), self.center(to));
        let away = 0.5 * (from + to) - self.origin;
        let straight_on = (to - from).dot(away) / (length * away.length()).max(1e-6);
        length * (1.0 + cost * (1.0 - straight_on))
    }

    /// The best way to a voxel by any of those around it that are reached:
    /// how far, and its last corner.
    fn best_way(&mut self, i: usize, at: IVec3) -> (f32, usize) {
        let mut best = (f32::INFINITY, 0);
        for step in steps() {
            let by = at - step;
            if !self.holds(by) || self.is[self.index(by)] & REACHED == 0 {
                continue;
            }
            // On from its last corner if it's in line with that, else round it.
            let (by_index, last) = (self.index(by), self.turned[self.index(by)] as usize);
            let corner = if Self::before(self.at(last), at) == by {
                last
            } else {
                by_index
            };
            let far = self.far[corner] + self.straight(corner, i);
            if far < best.0 && self.passes(by, step) {
                best = (far, corner);
            }
        }
        best
    }

    /// Fills about `most` voxels, or as far out as `longest`, and says how far
    /// that was.
    fn run(&mut self, most: usize, longest: f32) -> f32 {
        if self.start == usize::MAX {
            return 0.0;
        }
        // Voxels by how far they are, a quarter of a voxel to a bucket: any
        // voxel is over half a voxel further than the one before it.
        let width = 0.25 * self.voxel_size;
        let mut buckets = vec![vec![(0.0, self.start as u32)]];
        // The nearest each has been offered to be so far, and by what corner.
        let mut offers = vec![(f32::INFINITY, 0u32); self.far.len()];
        offers[self.start] = (0.0, self.start as u32);
        self.far[self.start] = 0.0;
        let (mut got, mut now) = (0.0f32, 0);
        while now < buckets.len() && self.reached.len() < most {
            let Some((far, i)) = buckets[now].pop() else {
                now += 1;
                continue;
            };
            let i = i as usize;
            let (offered, corner) = (offers[i].0, offers[i].1 as usize);
            if self.is[i] & REACHED != 0 || far > offered {
                continue;
            }
            let at = self.at(i);
            // In plain view of that corner, if the voxel before it is.
            let before = Self::before(self.at(corner), at);
            let before_index = self.index(before);
            let plain = i == corner
                || self.is[before_index] & REACHED != 0
                    && (before_index == corner || self.turned[before_index] as usize == corner)
                    && self.passes(before, at - before);
            let corner = if plain {
                corner
            } else {
                let (best, corner) = self.best_way(i, at);
                if best > far + width {
                    // Further than it seemed: its turn comes later.
                    offers[i] = (best, corner as u32);
                    let later = ((best / width) as usize).max(now);
                    if best <= longest {
                        buckets.resize_with(buckets.len().max(later + 1), Vec::new);
                        buckets[later].push((best, i as u32));
                    }
                    continue;
                }
                corner
            };
            let (from, to_there) = (self.corner(corner), self.far[corner]);
            if i != self.start {
                self.far[i] = to_there + from.distance(self.center_at(at));
            }
            self.turned[i] = corner as u32;
            self.is[i] |= REACHED;
            self.reached.push(i as u32);
            got = got.max(self.far[i]);
            let mut by_wall = false;
            for face in FACES {
                let next = at + face;
                if !self.holds(next) {
                    continue;
                }
                if !self.on(at, face) {
                    by_wall = true;
                    continue;
                }
                let j = self.index(next);
                if self.is[j] & REACHED != 0 {
                    continue;
                }
                // No nearer than straight from that corner.
                let far = to_there + from.distance(self.center_at(next));
                if far < offers[j].0 && far <= longest {
                    offers[j] = (far, corner as u32);
                    let bucket = ((far / width) as usize).max(now);
                    buckets.resize_with(buckets.len().max(bucket + 1), Vec::new);
                    buckets[bucket].push((far, j as u32));
                }
            }
            if by_wall {
                self.by_walls.push(i as u32);
            }
        }
        got
    }

    /// Makes the ways that turn corners as much longer as that costs. Only
    /// once they're found: a flood that minded would cut every corner round,
    /// and there'd be none to fly on from.
    fn charge(&mut self, cost: f32) {
        // A corner is reached before what's beyond it.
        for i in std::mem::take(&mut self.reached) {
            let (i, corner) = (i as usize, self.turned[i as usize] as usize);
            if i != corner && corner != self.start {
                self.far[i] = self.far[corner] + self.costly(corner, i, cost);
            }
        }
    }

    /// Carries the way on into the walls beside it, so the GPU's filtering
    /// reads right up to a wall instead of thinning out over the last voxel.
    /// The wall itself is in front of what this adds. A wall with both sides
    /// reached gets the later one's: the earlier one's would shine through it.
    fn fill_walls(&mut self, cost: f32) {
        let mut beside = std::mem::take(&mut self.by_walls);
        // Face by face, a room's corners are three voxels off.
        for _ in 0..3 {
            let mut added = Vec::new();
            for i in beside {
                let (at, corner) = (self.at(i as usize), self.turned[i as usize] as usize);
                for face in FACES {
                    let next = at + face;
                    if !self.holds(next) || self.open(next) {
                        continue;
                    }
                    let j = self.index(next);
                    if self.is[j] & CARRIES_ON != 0 {
                        continue;
                    }
                    let far = self.far[corner] + self.costly(corner, j, cost);
                    let first = self.far[j] == f32::INFINITY;
                    if first || far > self.far[j] {
                        (self.far[j], self.turned[j]) = (far, corner as u32);
                    }
                    if first {
                        added.push(j as u32);
                    }
                }
            }
            for &j in &added {
                self.is[j as usize] |= CARRIES_ON;
            }
            beside = added;
        }
    }
}

/// Works out the way out from a blast.
fn work_out(level: &SharedLevel, units: Units, level_voxel: f32, blast: Blast) -> Way {
    let mut flood = Flood::new(level, units, level_voxel, blast);
    let voxel_size = flood.voxel_size;
    let got = match blast.volume {
        Some(volume) => flood.run((volume / voxel_size.powi(3)).ceil() as usize, f32::INFINITY),
        None => flood.run(usize::MAX, blast.reach),
    };
    let (mut lo, mut hi) = (flood.dims, IVec3::ZERO);
    for &i in &flood.reached {
        let at = flood.at(i as usize);
        (lo, hi) = (lo.min(at), hi.max(at + 1));
    }
    // As far as the walls beside it, which may be anywhere in their voxels.
    let (lo, hi) = ((lo - 1).max(IVec3::ZERO), (hi + 1).min(flood.dims));
    flood.charge(blast.corner_cost);
    flood.fill_walls(blast.corner_cost);

    let longest = if blast.volume.is_some() { got } else { blast.reach }.max(voxel_size);
    let extent = flood.dims.as_vec3() * voxel_size;
    let keeps_corners = blast.manner.keeps_corners;
    let texel = |corner: Vec3, far: f32| {
        let at = ((corner - flood.min) / extent).to_array().map(half);
        [at[0], at[1], at[2], half((far / longest).min(NEVER))]
    };
    let never = texel(flood.origin, f32::INFINITY);
    let texels = flood.far.iter().zip(&flood.turned).flat_map(|(&far, &corner)| {
        let texel = match far.is_finite() {
            // The corner is only worked out if it's kept.
            true if keeps_corners => texel(flood.corner(corner as usize), far),
            true => [0, 0, 0, half((far / longest).min(NEVER))],
            false => never,
        };
        texel.into_iter().skip(if keeps_corners { 0 } else { 3 })
    });
    Way {
        min: flood.min,
        voxel_size,
        dims: flood.dims.as_uvec3(),
        texels: texels.collect(),
        keeps_corners,
        bounds: (
            flood.min + lo.min(hi).as_vec3() * voxel_size,
            flood.min + hi.as_vec3() * voxel_size,
        ),
        middle: flood.origin,
        reach: blast.reach,
        longest,
    }
}

/// Where and when something that spreads goes off, and its way.
#[derive(Component)]
pub(crate) struct Spread<T> {
    /// In world units.
    origin: Vec3,
    pub seed: u32,
    /// The tick it goes off on, once that's known.
    pub since: Option<u64>,
    working: Option<Task<Way>>,
    pub way: Option<Arc<Way>>,
    of: PhantomData<fn() -> T>,
}

/// Notes where each new one goes off, and when, as soon as its fuse says so.
/// Like a smoke, one waits for the first level to be built from marked
/// meshes: it would go through walls that are about to be there.
pub(crate) fn set_off<T: Spreads>(
    mut commands: Commands,
    mut blasts: Query<(Entity, &T, &GlobalTransform, Option<&mut Spread<T>>)>,
    clock: Res<SmokeClock>,
    level: Option<Res<SmokeLevel>>,
    obstacles: Res<ObstacleBuild>,
) {
    if level.is_none() && obstacles.pending() {
        return;
    }
    for (entity, blast, place, spread) in &mut blasts {
        let since = match blast.fuse() {
            Fuse::Now => Some(clock.tick),
            Fuse::At(tick) => Some(tick),
            Fuse::Waiting => None,
        };
        if let Some(mut spread) = spread {
            if spread.since.is_none() && since.is_some() {
                spread.since = since;
            }
            continue;
        }
        let origin = place.translation();
        commands.entity(entity).insert(Spread::<T> {
            origin,
            seed: blast.seed().unwrap_or_else(|| CloudSpec::seed_from_origin(origin)),
            since,
            working: None,
            way: None,
            of: PhantomData,
        });
    }
}

/// Works out the way of each new one, on a worker thread (Bevy has none in a
/// browser: there it's done in one go between two frames). Only for drawing.
pub(crate) fn find_ways<T: Spreads>(
    mut blasts: Query<(&T, &mut Spread<T>)>,
    world: Res<SmokeWorld>,
    stand_in: Res<StandIn>,
    warnings: Res<SetupWarnings>,
) {
    for (blast, mut spread) in &mut blasts {
        if spread.way.is_some() {
            continue;
        }
        if let Some(working) = &mut spread.working {
            if let Some(way) = check_ready(working) {
                spread.way = Some(Arc::new(way));
                spread.working = None;
            }
            continue;
        }
        if Arc::ptr_eq(world.level(), &stand_in.0) {
            warnings.warn(Mistake::NoLevel, || {
                "A blast went off with no level: fires and shockwaves only know a flat ground at height 0 and pass through walls. Mark the level's meshes, floor included, with SmokeObstacle, or insert a SmokeLevel before blasts are spawned. For open ground on purpose, insert SmokeLevel::new(FlatGround::new(height, UpAxis::Y))."
                    .into()
            });
        }
        let config = world.config();
        let (units, level_voxel, level) = (config.units, config.tuning.voxel_size, world.level().clone());
        let blast = Blast {
            origin: spread.origin,
            reach: units.length_to_internal(blast.reach()).max(0.01),
            volume: blast.volume().map(|volume| units.volume_to_internal(volume).max(1e-6)),
            corner_cost: blast.corner_cost(),
            manner: T::MANNER,
        };
        let working = async move { work_out(&level, units, level_voxel, blast) };
        spread.working = Some(AsyncComputeTaskPool::get().spawn(working));
    }
}

/// Despawns the entities whose blasts are over, once all of them are: a bomb's
/// shockwave is over before its fire. By the tick drawn, as they are drawn: a
/// client draws a little behind the newest, and a replay far behind it. One
/// that's a [`Smoke`] too goes when the smoke does.
#[allow(clippy::type_complexity)]
pub(crate) fn retire_blasts(
    mut commands: Commands,
    blasts: Query<
        (
            Entity,
            Option<(&Fireball, Option<&Spread<Fireball>>)>,
            Option<(&Shockwave, Option<&Spread<Shockwave>>)>,
        ),
        (Or<(With<Fireball>, With<Shockwave>)>, Without<Smoke>),
    >,
    clock: Res<SmokeClock>,
    config: Res<SmokeConfig>,
) {
    /// Whether it's over, and its entity may go.
    fn over<T: Spreads>((blast, spread): (&T, Option<&Spread<T>>), clock: &SmokeClock, tick_rate: f32) -> bool {
        blast.despawns() && spread.is_some_and(|spread| age(spread.since, clock, tick_rate) >= blast.lifetime())
    }
    for (entity, fire, wave) in &blasts {
        if fire.is_none_or(|fire| over(fire, &clock, config.tick_rate))
            && wave.is_none_or(|wave| over(wave, &clock, config.tick_rate))
        {
            commands.entity(entity).despawn();
        }
    }
}

/// Seconds since `since` on the drawn tick; below 0 before, or not set off.
pub(crate) fn age(since: Option<u64>, clock: &SmokeClock, tick_rate: f32) -> f32 {
    since.map_or(-1.0, |since| {
        (clock.drawn() as f64 - since as f64 + f64::from(clock.draw_fraction)) as f32 / tick_rate
    })
}

#[cfg(test)]
mod tests {
    use bevy::{asset::AssetPlugin, mesh::MeshPlugin};
    use smokescreen::{BoxObstacles, FlatGround, ObstacleBox, UpAxis, VoxelObstacles};

    use super::*;
    use crate::{SmokeObstacle, SmokeSystems, fire::FireFrame, shockwave::WaveFrame};

    fn boxes(boxes: &[([f32; 3], [f32; 3])]) -> SharedLevel {
        let boxes = boxes
            .iter()
            .map(|&(min, max)| ObstacleBox {
                min: min.into(),
                max: max.into(),
            })
            .collect();
        Arc::new(BoxObstacles::new(boxes))
    }

    /// The way out from `origin`, in metres.
    fn way_of<T: Spreads>(blast: &T, level: &SharedLevel, origin: Vec3) -> Way {
        let blast = Blast {
            origin,
            reach: blast.reach(),
            volume: blast.volume(),
            corner_cost: blast.corner_cost(),
            manner: T::MANNER,
        };
        work_out(level, Units::METRES_Y_UP, 0.3, blast)
    }

    /// What a 16-bit float is.
    fn whole(half: u16) -> f32 {
        if half == 0 {
            0.0
        } else {
            f32::from_bits((u32::from(half) << 13) + ((127 - 15) << 23))
        }
    }

    /// The last corner on the way to the voxel at `p`, if it keeps them, and
    /// how far that way is in metres; `None` where it never gets.
    fn found(way: &Way, p: Vec3) -> Option<(Vec3, f32)> {
        let voxel = ((p - way.min) / way.voxel_size).floor().as_ivec3();
        let dims = way.dims.as_ivec3();
        assert!(
            voxel.cmpge(IVec3::ZERO).all() && voxel.cmplt(dims).all(),
            "{p} is outside the grid"
        );
        let i = ((voxel.z * dims.y + voxel.y) * dims.x + voxel.x) as usize;
        let each = if way.keeps_corners { 4 } else { 1 };
        let texel: Vec<f32> = way.texels[i * each..][..each].iter().map(|&half| whole(half)).collect();
        let far = texel[each - 1];
        let corner = if way.keeps_corners {
            Vec3::from_slice(&texel)
        } else {
            Vec3::ZERO
        };
        let corner = way.min + corner * way.dims.as_vec3() * way.voxel_size;
        (far <= 1.0).then_some((corner, far * way.longest))
    }

    /// The middle of the voxel `p` is in.
    fn middle_of(way: &Way, p: Vec3) -> Vec3 {
        way.min + (((p - way.min) / way.voxel_size).floor() + 0.5) * way.voxel_size
    }

    /// The triangles of a box, facing outwards, or inwards as a room's do.
    fn faces(min: Vec3, max: Vec3, outwards: bool) -> Vec<[Vec3; 3]> {
        let corner = |i: usize| Vec3::select(BVec3::new(i & 1 != 0, i & 2 != 0, i & 4 != 0), max, min);
        let sides = [
            [0, 4, 6, 2],
            [1, 3, 7, 5],
            [0, 1, 5, 4],
            [2, 6, 7, 3],
            [0, 2, 3, 1],
            [4, 5, 7, 6],
        ];
        sides
            .into_iter()
            .flat_map(|[a, b, c, d]| [[a, b, c], [a, c, d]])
            .map(|[a, b, c]| if outwards { [a, b, c] } else { [a, c, b] }.map(corner))
            .collect()
    }

    /// A terrain: a single sheet that faces up.
    fn sheet(height: impl Fn(Vec3) -> f32) -> Vec<[Vec3; 3]> {
        let [a, b, c, d] = [(-9.0, -9.0), (-9.0, 9.0), (9.0, 9.0), (9.0, -9.0)].map(|(x, z)| {
            let p = Vec3::new(x, 0.0, z);
            p.with_y(height(p))
        });
        vec![[a, b, c], [a, c, d]]
    }

    /// A level of meshes: only their surfaces are solid.
    fn meshes(triangles: &[[Vec3; 3]]) -> SharedLevel {
        Arc::new(VoxelObstacles::from_triangles(triangles, 0.3, 0.6, UpAxis::Y))
    }

    /// Checks that one set off at `origin` gets to `near`, and to no open spot
    /// that isn't on the right side.
    fn stays_on_its_side<T: Spreads>(
        blast: &T,
        level: &SharedLevel,
        origin: Vec3,
        near: Vec3,
        right: impl Fn(Vec3) -> bool,
    ) {
        let way = way_of(blast, level, origin);
        assert!(found(&way, near).is_some(), "{origin}: nothing at {near}");
        let (dims, each) = (way.dims.as_ivec3(), if way.keeps_corners { 4 } else { 1 });
        for (i, texel) in way.texels.chunks(each).enumerate() {
            let i = i as i32;
            let at = IVec3::new(i % dims.x, i / dims.x % dims.y, i / dims.x / dims.y);
            let p = way.min + (at.as_vec3() + 0.5) * way.voxel_size;
            let there = whole(texel[each - 1]) <= 1.0 && !level.is_blocked(p, 0.15);
            assert!(!there || right(p), "{origin}: it got to {p}");
        }
    }

    #[test]
    fn halves_are_halves() {
        for value in [0.0, 0.001, 0.1, 0.5, 0.74999, 1.0, NEVER, 1.9] {
            assert!((whole(half(value)) - value).abs() <= value / 1024.0, "{value}");
        }
    }

    /// In the open it's a true ball, not one with flat sides, and gets as far
    /// as it says.
    #[test]
    fn in_the_open_it_is_as_far_as_it_is_straight() {
        fn check<T: Spreads>(blast: &T, reach: f32) {
            let way = way_of(blast, &boxes(&[]), Vec3::new(3.0, 0.1, -2.0));
            assert!((way.reach / reach - 1.0).abs() < 0.03, "{}", way.reach);
            assert!((way.longest / reach - 1.0).abs() < 0.06, "{}", way.longest);
            for turn in 0..40 {
                let (across, up) = (turn as f32 * 0.52, (turn % 7) as f32 * 0.2);
                let towards = Quat::from_rotation_y(across) * Quat::from_rotation_z(up) * Vec3::X;
                for share in [0.2, 0.5, 0.85] {
                    let p = way.middle + Vec3::Y * way.voxel_size + towards * share * way.longest;
                    let (corner, far) = found(&way, p).unwrap_or_else(|| panic!("never {share} {towards}"));
                    let straight = middle_of(&way, p).distance(way.middle);
                    assert!(
                        (far - straight).abs() < 0.003 * way.longest,
                        "{far} for {straight}, {share} {towards}"
                    );
                    if way.keeps_corners {
                        assert!(corner.distance(way.middle) < 0.1 * way.voxel_size, "{corner}");
                    }
                }
            }
        }
        check(&Fireball::grenade(), 2.25);
        check(&Fireball::bomb(), 8.95);
        check(&Shockwave::grenade(), Shockwave::grenade().reach);
        check(&Shockwave::bomb(), Shockwave::bomb().reach);
    }

    #[test]
    fn it_is_the_same_in_any_units() {
        let units = Units::INCHES_Z_UP;
        let origin = Vec3::new(1.0, 0.1, 2.0);
        let one = way_of(&Shockwave::grenade(), &boxes(&[]), origin);
        let blast = Blast {
            origin: units.from_internal(origin),
            reach: one.reach,
            volume: None,
            corner_cost: 0.0,
            manner: Shockwave::MANNER,
        };
        let ground: SharedLevel = Arc::new(FlatGround::new(0.0, UpAxis::Z));
        let other = work_out(&ground, units, units.length_from_internal(0.3), blast);
        assert!((one.voxel_size / other.voxel_size - 1.0).abs() < 1e-3);
        assert!(one.middle.distance(other.middle) < 1e-3);
        let apart = one
            .texels
            .iter()
            .zip(&other.texels)
            .filter(|(a, b)| a.abs_diff(**b) > 1)
            .count();
        assert!(apart * 100 < one.texels.len(), "{apart} of {} differ", one.texels.len());
    }

    /// A room 6 m square and 3 m high round the origin, its walls 0.4 m thick,
    /// with a doorway 1.4 m wide in the wall towards +X if it's `open`.
    fn walls(open: bool) -> Vec<([f32; 3], [f32; 3])> {
        let mut walls = vec![
            ([-3.4, 0.0, -3.4], [-3.0, 3.4, 3.4]),
            ([-3.4, 0.0, -3.4], [3.4, 3.4, -3.0]),
            ([-3.4, 0.0, 3.0], [3.4, 3.4, 3.4]),
            ([-3.4, 3.0, -3.4], [3.4, 3.4, 3.4]),
        ];
        if open {
            walls.push(([3.0, 0.0, -3.4], [3.4, 3.4, -0.7]));
            walls.push(([3.0, 0.0, 0.7], [3.4, 3.4, 3.4]));
        } else {
            walls.push(([3.0, 0.0, -3.4], [3.4, 3.4, 3.4]));
        }
        walls
    }

    /// That room as a game gives it: voxelised.
    fn room(open: bool) -> SharedLevel {
        let boxes = boxes(&walls(open));
        let voxels = VoxelObstacles::from_level(Vec3::splat(-16.0), Vec3::splat(16.0), 0.2, &boxes);
        Arc::new(voxels)
    }

    /// In one with walls and a roof of thin panes too, each right between two
    /// of the level's voxels, whether it asks the panes or voxels of them.
    #[test]
    fn it_stays_in_a_closed_room() {
        fn check<T: Spreads>(blast: &T) {
            let panes = boxes(&[
                ([-3.02, 0.0, -3.02], [-2.98, 3.02, 3.02]),
                ([2.98, 0.0, -3.02], [3.02, 3.02, 3.02]),
                ([-3.02, 0.0, -3.02], [3.02, 3.02, -2.98]),
                ([-3.02, 0.0, 2.98], [3.02, 3.02, 3.02]),
                ([-3.02, 2.98, -3.02], [3.02, 3.02, 3.02]),
            ]);
            let voxels = VoxelObstacles::from_level(Vec3::splat(-16.0), Vec3::splat(16.0), 0.3, &panes);
            for room in [room(false), panes, Arc::new(voxels)] {
                stays(blast, &room);
            }
        }
        fn stays<T: Spreads>(blast: &T, room: &SharedLevel) {
            let way = way_of(blast, room, Vec3::new(0.0, 0.3, 0.0));
            assert!(found(&way, Vec3::new(2.0, 1.5, 2.0)).is_some());
            for outside in [
                [4.4, 1.0, 0.0],
                [-4.4, 1.0, 0.0],
                [0.0, 1.0, 4.4],
                [0.0, 4.4, 0.0],
                [3.9, 3.9, 3.9],
            ] {
                assert!(found(&way, outside.into()).is_none(), "{outside:?}");
            }
        }
        check(&Fireball::bomb());
        check(&Shockwave::bomb());
    }

    /// Through a doorway, and on round the wall from the corner of it.
    #[test]
    fn it_comes_out_of_a_doorway_and_flies_on_from_there() {
        let origin = Vec3::new(0.0, 0.3, 0.0);
        let free = Fireball::bomb().with_force(0.0);
        let way = way_of(&free, &room(true), origin);
        // Straight out it's in plain view.
        let ahead = Vec3::new(5.0, 1.0, 0.0);
        let (corner, far) = found(&way, ahead).unwrap();
        assert!(corner.distance(origin) < 0.1, "{corner}");
        assert!((far - middle_of(&way, ahead).distance(origin)).abs() < 0.05);
        // Beside the door it isn't: it turned at the frame.
        let beside = Vec3::new(4.4, 1.0, 3.0);
        let (corner, far) = found(&way, beside).unwrap();
        let frame = Vec3::new(3.4, 1.0, 0.7);
        assert!(
            corner.with_y(0.0).distance(frame.with_y(0.0)) < 1.5 * way.voxel_size,
            "{corner}"
        );
        assert!(far > 1.02 * beside.distance(origin), "{far}");
        // What's thrown harder finds the corner further.
        let thrown = way_of(&Fireball::bomb(), &room(true), origin);
        let same = found(&thrown, ahead).unwrap().1;
        assert!((same - middle_of(&thrown, ahead).distance(origin)).abs() < 0.05);
        assert!(found(&thrown, beside).is_none_or(|(_, harder)| harder > 1.2 * far));
        // And a wave gets there as soon as sound would.
        let wave = way_of(&Shockwave::bomb(), &room(true), origin);
        let (_, sound) = found(&wave, beside).unwrap();
        let round = origin.distance(frame) + frame.distance(middle_of(&wave, beside));
        assert!((sound / round - 1.0).abs() < 0.12, "{sound} for {round}");
    }

    /// The GPU's filtering reads a voxel into the walls: one with the blast on
    /// both sides mustn't show what's on this side to that.
    #[test]
    fn a_wall_takes_the_later_side() {
        let origin = Vec3::new(2.0, 0.3, 2.0);
        let way = way_of(&Shockwave::bomb(), &room(true), origin);
        // In the wall towards +X, well away from the door.
        let (_, inside) = found(&way, Vec3::new(2.6, 1.0, 2.0)).unwrap();
        let (_, outside) = found(&way, Vec3::new(4.2, 1.0, 2.0)).unwrap();
        assert!(outside > inside + 2.0, "{inside} {outside}");
        let walls: Vec<f32> = [3.05, 3.2, 3.35]
            .iter()
            .filter_map(|&x| found(&way, Vec3::new(x, 1.0, 2.0)))
            .map(|(_, far)| far)
            .collect();
        assert!(
            walls.iter().any(|far| (far - outside).abs() < 1.5),
            "{walls:?} {inside} {outside}"
        );
    }

    /// An app that draws nothing, with the systems that make ready what would
    /// be drawn.
    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, TransformPlugin, crate::SmokePlugin::default()))
            .insert_resource(crate::SmokeLevel::new(FlatGround::default()));
        makes_ready(app)
    }

    /// `app`, on tick 1000, with those systems added.
    fn makes_ready(mut app: App) -> App {
        app.insert_resource(SmokeClock {
            auto: false,
            tick: 1000,
            ..default()
        })
        .add_systems(
            PostUpdate,
            (
                find_ways::<Fireball>,
                find_ways::<Shockwave>,
                crate::fire::build_fire_frame,
                crate::shockwave::build_wave_frame,
            )
                .chain()
                .in_set(SmokeSystems::PrepareRender),
        );
        app.finish();
        app.cleanup();
        app
    }

    /// Runs frames until the fire's way is worked out.
    fn until_ready(app: &mut App) {
        for _ in 0..4000 {
            app.update();
            if !app.world().resource::<FireFrame>().0.is_empty() {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(1));
        }
        panic!("never ready");
    }

    fn set_tick(app: &mut App, tick: u64) {
        app.world_mut().resource_mut::<SmokeClock>().tick = tick;
        app.update();
    }

    fn drawn_age(app: &App) -> Option<f32> {
        app.world().resource::<FireFrame>().0.first().map(|fire| fire.age)
    }

    #[test]
    fn a_waiting_one_is_ready_and_unlit_until_its_fuse_changes() {
        let mut app = app();
        let fire = app
            .world_mut()
            .spawn((Fireball::bomb().with_fuse(Fuse::Waiting), Transform::default()))
            .id();
        until_ready(&mut app);
        assert!(drawn_age(&app).is_some_and(|age| age < 0.0));
        app.world_mut().get_mut::<Fireball>(fire).unwrap().fuse = Fuse::Now;
        set_tick(&mut app, 2000);
        assert_eq!(drawn_age(&app), Some(0.0));
        // `Now` is when it was lit, not every tick after.
        set_tick(&mut app, 2064);
        assert_eq!(drawn_age(&app), Some(0.5));
        // Over, it goes.
        set_tick(&mut app, 2000 + 128 * 3);
        assert_eq!(drawn_age(&app), None);
        app.update();
        assert!(app.world().get_entity(fire).is_err());
    }

    #[test]
    fn one_heard_late_is_as_old_as_everyone_elses() {
        let mut app = app();
        app.world_mut()
            .spawn((Fireball::grenade().with_fuse(Fuse::At(968)), Transform::default()));
        until_ready(&mut app);
        assert_eq!(drawn_age(&app), Some(0.25));
    }

    /// A replay draws an earlier tick: the fire is as it was then.
    #[test]
    fn it_goes_backwards_with_the_drawn_tick() {
        let mut app = app();
        app.world_mut()
            .spawn((Fireball::bomb().with_fuse(Fuse::At(1000)), Transform::default()));
        until_ready(&mut app);
        set_tick(&mut app, 1128);
        assert_eq!(drawn_age(&app), Some(1.0));
        app.world_mut().resource_mut::<SmokeClock>().draw_tick = Some(1032);
        app.update();
        assert_eq!(drawn_age(&app), Some(0.25));
    }

    /// Draws `drawn`, `behind` the newest tick.
    fn draw(app: &mut App, drawn: u64, behind: u64) {
        let mut clock = app.world_mut().resource_mut::<SmokeClock>();
        (clock.tick, clock.draw_tick) = (drawn + behind, Some(drawn));
        app.update();
    }

    /// A client draws a little behind the newest tick, and a replay far
    /// behind it: each sees all of it. However long the match has gone on.
    #[test]
    fn it_lasts_as_long_as_it_is_drawn() {
        const DAY: u64 = 86_400 * 128;
        for (behind, lit) in [(0, 1000), (13, 1000), (1280, 1000), (13, 40 * DAY)] {
            let mut app = app();
            draw(&mut app, lit, behind);
            let fire = Fireball::grenade().with_fuse(Fuse::At(lit));
            let fire = app.world_mut().spawn((fire, Transform::default())).id();
            until_ready(&mut app);
            // It lasts 96 ticks.
            draw(&mut app, lit + 95, behind);
            assert_eq!(drawn_age(&app), Some(95.0 / 128.0), "{behind} behind, lit at {lit}");
            draw(&mut app, lit + 96, behind);
            app.update();
            assert_eq!(drawn_age(&app), None);
            assert!(
                app.world().get_entity(fire).is_err(),
                "{behind} behind, lit at {lit}: left over"
            );
        }
    }

    /// One entity can be more than one thing: whichever is over first leaves
    /// it to the others.
    #[test]
    fn an_entity_goes_when_all_of_it_is_over() {
        let mut app = app();
        let both = (Fireball::bomb(), Shockwave::bomb(), Transform::default());
        let both = app.world_mut().spawn(both).id();
        let kept = Shockwave::bomb();
        let kept = (
            Fireball::bomb(),
            Shockwave {
                despawn_when_done: false,
                ..kept
            },
            Transform::default(),
        );
        let kept = app.world_mut().spawn(kept).id();
        let smoking = (Fireball::grenade(), Smoke::grenade(), Transform::default());
        let smoking = app.world_mut().spawn(smoking).id();
        until_ready(&mut app);
        // The bomb's wave is over after 0.42 s, its fire after 1.2 s.
        set_tick(&mut app, 1000 + 64);
        app.update();
        assert!(app.world().get_entity(both).is_ok(), "the wave took the fire with it");
        assert!(app.world().resource::<WaveFrame>().0.is_empty());
        assert!(app.world().resource::<FireFrame>().0.iter().any(|fire| fire.id == both));
        set_tick(&mut app, 1000 + 154);
        app.update();
        assert!(app.world().get_entity(both).is_err(), "nothing took it away");
        assert!(app.world().get_entity(kept).is_ok(), "the wave was to stay");
        assert!(
            app.world().get_entity(smoking).is_ok(),
            "the fire took the smoke with it"
        );
    }

    /// Set off, or planted, while the level is still being made of its marked
    /// meshes, it waits for the walls.
    #[test]
    fn it_waits_for_the_first_level() {
        let mut app = App::new();
        app.add_plugins((
            MinimalPlugins,
            TransformPlugin,
            AssetPlugin::default(),
            MeshPlugin,
            crate::SmokePlugin::default(),
        ));
        let mut app = makes_ready(app);
        let cube = app
            .world_mut()
            .resource_mut::<Assets<Mesh>>()
            .add(Cuboid::from_length(1.0));
        let floor = ([-20.0, -0.5, -20.0], [20.0, 0.0, 20.0]);
        for (min, max) in walls(false).into_iter().chain([floor]) {
            let (min, max) = (Vec3::from(min), Vec3::from(max));
            app.world_mut().spawn((
                Mesh3d(cube.clone()),
                Transform::from_translation((min + max) * 0.5).with_scale(max - min),
                SmokeObstacle,
            ));
        }
        let bomb = Fireball::bomb().with_fuse(Fuse::Waiting);
        app.world_mut().spawn((bomb, Transform::from_xyz(0.0, 0.3, 0.0)));
        until_ready(&mut app);
        let way = app.world().resource::<FireFrame>().0[0].way.clone();
        assert!(found(&way, Vec3::new(2.0, 1.5, 2.0)).is_some());
        for outside in [[4.4, 1.0, 0.0], [0.0, 1.0, 4.4], [0.0, 4.4, 0.0]] {
            assert!(
                found(&way, outside.into()).is_none(),
                "it went through a wall to {outside:?}"
            );
        }
    }

    /// On a floor, under one or against a wall, with the next room as near as
    /// this one's middle, it goes off in this one.
    #[test]
    fn it_goes_off_on_its_own_side() {
        fn check<T: Spreads>(blast: &T, level: &SharedLevel, origin: Vec3, sides: [Vec3; 2]) {
            let way = way_of(blast, level, origin);
            assert!(found(&way, sides[0]).is_some(), "nothing on its own side of {origin}");
            assert!(
                found(&way, sides[1]).is_none(),
                "it came out on the other side of {origin}"
            );
        }
        let voxels = |level: &SharedLevel| -> SharedLevel {
            let (min, max) = (Vec3::new(-18.0, -3.0, -18.0), Vec3::new(18.0, 12.0, 18.0));
            Arc::new(VoxelObstacles::from_level(min, max, 0.3, level))
        };
        // How thick the floor and the wall are, and three ways for them to lie
        // on the level's voxels.
        for (thick, tenths) in [(0.1, 0), (0.1, 1), (0.1, 2), (0.3, 0), (0.3, 1), (0.3, 2)] {
            let shift = tenths as f32 * 0.1;
            let floor = boxes(&[([-15.0, 3.0 + shift, -15.0], [15.0, 3.0 + shift + thick, 15.0])]);
            let wall = boxes(&[
                ([-15.0, -1.0, -15.0], [15.0, 0.0, 15.0]),
                ([shift, 0.0, -15.0], [shift + thick, 8.0, 15.0]),
            ]);
            // On its surface, just off it and further off.
            for off in [0.0, 0.02, 0.1] {
                let (above, below) = (Vec3::new(0.4, 4.8 + shift, 0.7), Vec3::new(0.4, 1.4 + shift, 0.7));
                let (left, right) = (Vec3::new(shift - 1.5, 1.2, 0.7), Vec3::new(shift + 1.8, 1.2, 0.7));
                let lying = [
                    (&floor, above.with_y(3.0 + shift + thick + off), [above, below]),
                    (&floor, below.with_y(3.0 + shift - off), [below, above]),
                    (&wall, Vec3::new(shift - off, 0.05, 0.7), [left, right]),
                    (&wall, Vec3::new(shift + thick + off, 0.05, 0.7), [right, left]),
                ];
                for (level, origin, sides) in lying {
                    check(&Fireball::bomb(), level, origin, sides);
                    check(&Fireball::fuel(), level, origin, sides);
                    check(&Shockwave::bomb().with_reach(10.0, 0.4), level, origin, sides);
                    // What's thinner than a voxel is all in one, which can't
                    // say which side of it is which.
                    if thick > 0.2 {
                        check(&Fireball::bomb(), &voxels(level), origin, sides);
                    }
                }
            }
        }
    }

    /// Only the surface of a terrain is solid, or of a floor or a crate made of
    /// a mesh. One set off a little under it shows all the same, as it does on
    /// it: also on slopes, and right beside a wall that goes on down.
    #[test]
    fn a_little_under_the_ground_it_comes_up() {
        // Three ways for the ground to lie on the level's voxels, and for the
        // blast.
        for i in 0..9 {
            let height = 0.02 + 0.1 * (i % 3) as f32;
            let at = Vec3::new(0.05 + 0.1 * (i / 3) as f32, 0.0, 0.25 - 0.1 * (i / 3) as f32);
            for deep in [0.0, 0.07, 0.14, 0.2] {
                let check = |level: &SharedLevel, ground: &dyn Fn(Vec3) -> f32, right: &dyn Fn(Vec3) -> bool| {
                    let origin = at.with_y(ground(at) - deep);
                    let near = origin + Vec3::Y;
                    stays_on_its_side(&Fireball::grenade(), level, origin, near, right);
                    stays_on_its_side(&Shockwave::grenade(), level, origin, near, right);
                };
                for slope in [Vec3::ZERO, Vec3::X * 0.3, Vec3::Z * -0.8] {
                    let ground = |p: Vec3| height + p.dot(slope);
                    let above = |p: Vec3| p.y > ground(p);
                    let terrain = sheet(ground);
                    check(&meshes(&terrain), &ground, &above);
                    // A wall 10 cm beside it, on either side.
                    for side in [-1.0, 1.0] {
                        let face = at.x + 0.1 * side;
                        let (near, far) = (Vec3::new(face, -9.0, -9.0), Vec3::new(face + 0.4 * side, 9.0, 9.0));
                        let wall = faces(near.min(far), near.max(far), true);
                        let right = |p: Vec3| above(p) && (p.x - face) * side < 0.0;
                        check(&meshes(&[terrain.clone(), wall].concat()), &ground, &right);
                    }
                }
                // A floor, and a crate on one.
                let (level, corner) = (|_: Vec3| height, Vec3::new(9.0, height, 9.0));
                let floor = meshes(&faces(-corner.with_y(0.7 - height), corner, true));
                check(&floor, &level, &|p| p.y > height);
                // Straight up: that's where the middle of its grid is.
                let way = way_of(&Fireball::grenade(), &floor, at.with_y(height - deep));
                let middle = way.min + ((way.dims / 2).as_vec3() + 0.5) * way.voxel_size;
                assert!(middle.xz().distance(at.xz()) < 1e-3, "{at}, {deep} deep: {middle}");
                let (lo, hi) = (Vec3::new(-0.4, height - 0.9, -0.3), Vec3::new(0.6, height, 0.7));
                let crated = [
                    faces(-corner.with_y(2.0), corner.with_y(lo.y), true),
                    faces(lo, hi, true),
                ];
                let beside = |p: Vec3| p.y > lo.y && !(p.cmpgt(lo).all() && p.cmplt(hi).all());
                check(&meshes(&crated.concat()), &level, &beside);
            }
        }
    }

    /// Under the ceiling of a house it stays in the room, however thin the
    /// roof; in a cellar too, though under a terrain all of it counts as
    /// inside, if its roof with the soil on it is thicker than a voxel.
    #[test]
    fn under_a_low_ceiling_it_stays_there() {
        for i in 0..12 {
            // How far the ceiling is into its voxel, and the blast below that.
            let (into, deep) = ([0.02, 0.1, 0.2, 0.28][i % 4], [0.01, 0.15, 0.29][i / 4]);
            let (lo, hi) = (Vec3::new(-2.4, 0.1, -2.3), Vec3::new(2.5, 2.4 + into, 2.6));
            let origin = Vec3::new(0.05 + 0.1 * (i % 3) as f32, 2.4 - deep, 0.1);
            let near = origin - Vec3::Y * 0.8;
            let right = |p: Vec3| p.cmpgt(lo).all() && p.cmplt(hi).all();
            let check = |level: &SharedLevel, origin: Vec3| {
                stays_on_its_side(&Fireball::grenade(), level, origin, near, right);
            };
            let room = |roof: f32| {
                let (min, max) = (lo - 0.4, (hi + 0.4).with_y(hi.y + roof));
                [faces(min, max, true), faces(lo, hi, false)].concat()
            };
            for roof in [0.1, 0.25, 0.4, 0.7] {
                check(&meshes(&room(roof)), origin);
                let (min, max) = ((lo - 0.4).with_y(hi.y), (hi + 0.4).with_y(hi.y + roof));
                let mut house = vec![(min.to_array(), max.to_array())];
                for (from, to) in [
                    (lo - 0.4, (hi + 0.4).with_y(lo.y)),
                    (lo - 0.4, (hi + 0.4).with_x(lo.x)),
                    ((lo - 0.4).with_x(hi.x), hi + 0.4),
                    (lo - 0.4, (hi + 0.4).with_z(lo.z)),
                    ((lo - 0.4).with_z(hi.z), hi + 0.4),
                ] {
                    house.push((from.to_array(), to.with_y(to.y.min(hi.y)).to_array()));
                }
                check(&boxes(&house), origin);
            }
            for (roof, soil) in [(0.1, 0.25), (0.3, 0.05), (0.3, 1.0), (0.7, 0.0)] {
                let cellar = [room(roof), sheet(|_| hi.y + roof + soil)].concat();
                check(&meshes(&cellar), origin);
                // Low in the ceiling's own voxel too, from where the way out
                // through that roof has no more wall on it than the room.
                if roof == 0.3 {
                    check(&meshes(&cellar), origin.with_y(2.41));
                }
            }
        }
    }

    /// On a cellar's floor it's the same as if no ground lay over the room.
    #[test]
    fn on_a_cellars_floor_it_is_as_in_any_room() {
        let (lo, hi) = (Vec3::new(-2.4, 0.05, -2.3), Vec3::new(2.5, 2.5, 2.6));
        let room = [faces(lo - 0.4, hi + 0.4, true), faces(lo, hi, false)].concat();
        let cellar = [room.clone(), sheet(|_| 4.0)].concat();
        for off in [0.02, 0.1, 0.2, 0.3, 0.5] {
            let origin = Vec3::new(0.1, lo.y + off, 0.1);
            let [one, other] = [&room, &cellar].map(|level| way_of(&Fireball::grenade(), &meshes(level), origin));
            assert_eq!(one.min, other.min, "{off} above the floor");
            assert!(one.texels == other.texels, "{off} above the floor");
        }
    }

    /// Beside a mesh, on it or under it, it goes off in the open and not in the
    /// hollow inside: also from the far end of the voxel the mesh reaches into,
    /// from where the hollow is no further than the open air.
    #[test]
    fn beside_a_mesh_it_goes_off_in_the_open() {
        for into in [0.0, 0.02, 0.1, 0.2] {
            // A block 3 m wide, all of its faces so far into their voxels. Or
            // right between two, where one that goes off on them is as well.
            let (lo, hi) = (Vec3::splat(-1.5 - into), Vec3::splat(1.5 + into));
            let block = meshes(&faces(lo, hi, true));
            for off in [0.0, 0.05, 0.15, 0.29 - into] {
                for face in FACES {
                    let face = face.as_vec3();
                    let across = Vec3::new(0.13, 0.22, 0.07) * (1.0 - face.abs());
                    let origin = face * (hi + off) + across;
                    let outside = |p: Vec3| !(p.cmpgt(lo).all() && p.cmplt(hi).all());
                    stays_on_its_side(&Fireball::grenade(), &block, origin, origin + 0.8 * face, outside);
                }
            }
        }
    }
}
