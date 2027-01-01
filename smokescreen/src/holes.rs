//! Holes punched by bullets and explosions.
//!
//! A hole is an event with a tick, like a pop. Its shape at any later tick is
//! a pure function of the event and that tick, so every machine that is told
//! about the event carves the same hole at the same moment.

use glam::Vec3;

use crate::math::{cbrt, distance_to_segment, slab, smoothstep};

/// Timing and size of holes. Lengths in the caller's units, times in seconds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct HoleSettings {
    /// Radius of a bullet tunnel.
    pub bullet_radius: f32,
    /// Seconds a bullet tunnel stays fully open.
    pub bullet_hold: f32,
    /// Seconds (from the shot) until the tunnel has closed again.
    pub bullet_close: f32,
    /// Default radius of an explosion's cleared sphere.
    pub explosion_radius: f32,
    /// Seconds the explosion hole stays fully clear.
    pub explosion_hold: f32,
    /// Seconds (from the blast) until the smoke has refilled the hole.
    pub explosion_refill: f32,
    /// Fraction of density removed at the centre of an explosion.
    pub explosion_strength: f32,
    /// Whether an explosion also clears clouds behind walls, such as one in
    /// the next room. `true` by default. With `false`, it leaves a cloud
    /// alone unless a straight line from where it went off reaches some of it
    /// within the radius. That's one answer for the whole cloud: one that
    /// hangs on both sides of a wall clears on both. What goes off may be in
    /// the level itself, such as a barrel, but from two voxels deep in
    /// something solid or more it may clear nothing.
    ///
    /// It's worked out once for each cloud near each explosion. Behind a wall
    /// that can take thousands of [`Level::is_blocked`](crate::Level::is_blocked)
    /// queries at once: if yours are slow, voxelise the level first
    /// ([`VoxelObstacles::from_level`](crate::VoxelObstacles::from_level)).
    pub explosion_through_walls: bool,
}

impl HoleSettings {
    /// Defaults, in metres.
    pub fn metric() -> Self {
        Self {
            bullet_radius: 0.38,
            bullet_hold: 0.35,
            bullet_close: 1.8,
            explosion_radius: 3.5,
            explosion_hold: 0.5,
            explosion_refill: 5.0,
            explosion_strength: 0.98,
            explosion_through_walls: true,
        }
    }

    /// The same settings with every length passed through `f` (for unit
    /// conversions).
    pub(crate) fn map_lengths(&self, f: impl Fn(f32) -> f32) -> Self {
        Self {
            bullet_radius: f(self.bullet_radius),
            explosion_radius: f(self.explosion_radius),
            ..*self
        }
    }

    /// Seconds after which no hole has any effect.
    pub(crate) fn max_duration(&self) -> f32 {
        self.bullet_close.max(self.explosion_refill)
    }

    /// Every number, by field name, for [`crate::Config::validate`].
    pub(crate) fn numbers(&self) -> [(&'static str, f32); 7] {
        [
            ("bullet_radius", self.bullet_radius),
            ("bullet_hold", self.bullet_hold),
            ("bullet_close", self.bullet_close),
            ("explosion_radius", self.explosion_radius),
            ("explosion_hold", self.explosion_hold),
            ("explosion_refill", self.explosion_refill),
            ("explosion_strength", self.explosion_strength),
        ]
    }
}

/// A bullet or an explosion with its tick, as given to
/// [`Smokes::bullet`](crate::Smokes::bullet) or
/// [`Smokes::explosion`](crate::Smokes::explosion): positions and lengths in
/// the caller's units. [`Smokes::impacts`](crate::Smokes::impacts) gives back
/// every one a world keeps, and [`Smokes::impact`](crate::Smokes::impact)
/// adds one: how a server brings a late joiner up to date.
///
/// Later versions may add kinds of impact, so a `match` on it needs a `_`
/// arm; `Smokes::impact` takes every kind. Like
/// [`CloudSpec`](crate::CloudSpec), its kinds gain fields only in a new 0.x:
/// every machine must send them.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "serde", derive(serde::Serialize, serde::Deserialize))]
#[non_exhaustive]
pub enum Impact {
    /// A shot: a tunnel along it through any cloud it crosses.
    Bullet {
        /// Where the shot starts.
        start: Vec3,
        /// Where it ends: what it hit, or the end of its range.
        end: Vec3,
        /// The tick it was fired on.
        tick: u64,
    },
    /// An explosion: a cleared sphere that refills.
    Explosion {
        /// Where it went off.
        center: Vec3,
        /// The cleared sphere's radius; `None` for
        /// [`HoleSettings::explosion_radius`].
        radius: Option<f32>,
        /// The tick it went off on.
        tick: u64,
    },
    /// An explosion whose clearing opens right behind its shockwave and has
    /// a crisp edge. Volumetric smoke is cut at four fifths of the radius,
    /// over at most a metre, where the other two styles cut theirs; an
    /// [`Impact::Explosion`] thins it over the outer 55 % of the radius. Then
    /// the smoke closes in from the edge, as thick as it was.
    CrispExplosion {
        /// Where it went off.
        center: Vec3,
        /// The clearing's radius; `None` for
        /// [`HoleSettings::explosion_radius`].
        radius: Option<f32>,
        /// The tick it went off on.
        tick: u64,
    },
}

impl Impact {
    /// The tick it happened on.
    pub fn tick(&self) -> u64 {
        match *self {
            Impact::Bullet { tick, .. } | Impact::Explosion { tick, .. } | Impact::CrispExplosion { tick, .. } => tick,
        }
    }
}

/// What made a hole. Internally in metres, Y up.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum HoleKind {
    /// A tunnel along a shot.
    Bullet { start: Vec3, end: Vec3 },
    /// A cleared sphere, with a soft or a crisp edge.
    Explosion { center: Vec3, radius: f32, crisp: bool },
}

/// Half the width of a crisp explosion's edge at most, metres. Own tuning:
/// narrow enough that the renderers' noise finds hardly any thin smoke to
/// take, and about three voxels wide in all, so it doesn't show them.
const CRISP_EDGE: f32 = 0.5;

/// A hole at one moment: a capsule from `a` to `b` (a sphere when `a == b`).
#[derive(Clone, Copy, Debug, PartialEq)]
#[doc(hidden)]
pub struct HoleShape {
    pub a: Vec3,
    pub b: Vec3,
    pub radius: f32,
    /// 0..1, how much density is removed at the core.
    pub strength: f32,
    /// Volumetric smoke loses all of `strength` as far as `inner` from the
    /// segment, then less and less, and nothing from `outer` on, which is
    /// `radius` at most.
    pub inner: f32,
    pub outer: f32,
    /// Whether that edge is a crisp explosion's ([`Self::drawn_edge`]).
    pub crisp: bool,
}

impl HoleShape {
    /// A hole that does nothing.
    pub(crate) const NONE: Self = Self {
        a: Vec3::ZERO,
        b: Vec3::ZERO,
        radius: 0.0,
        strength: 0.0,
        inner: 0.0,
        outer: 0.0,
        crisp: false,
    };

    /// A hole that thins the smoke over the outer 55 % of its radius.
    pub(crate) fn soft(a: Vec3, b: Vec3, radius: f32, strength: f32) -> Self {
        Self {
            a,
            b,
            radius,
            strength,
            inner: radius * 0.45,
            outer: radius,
            crisp: false,
        }
    }

    /// A blast's hole with a crisp edge, at 0.8 of its radius: where the
    /// faceted and crystal styles cut any blast's.
    fn crisp(center: Vec3, radius: f32, strength: f32) -> Self {
        let (middle, half) = (0.8 * radius, (0.2 * radius).min(CRISP_EDGE));
        Self {
            a: center,
            b: center,
            radius,
            strength,
            inner: middle - half,
            // Rounding could take a small one's a hair past the radius.
            outer: (middle + half).min(radius),
            crisp: true,
        }
    }

    /// `inner` and `outer` for a renderer that cuts smoke voxel by voxel and
    /// has the GPU fill in between. That rounds a narrow edge off: just
    /// outside it the picture would have less smoke than the rule counts, and
    /// some of what the rule blocks would show through. So a crisp edge is
    /// drawn a little further in, by a tenth of a voxel at its full width and
    /// the default voxel size, and the picture errs towards more smoke.
    pub fn drawn_edge(&self, voxel_size: f32) -> (f32, f32) {
        if !self.crisp {
            return (self.inner, self.outer);
        }
        // What the filling in is short of goes with the voxel's square and
        // the edge's slope.
        let inset = voxel_size * voxel_size / (3.0 * (self.outer - self.inner));
        let inset = inset.min(self.inner);
        (self.inner - inset, self.outer - inset)
    }

    /// Could the hole, as a capsule `grow` wider than itself, touch the ray
    /// `ro + t·dir` (`inv` = 1/dir) for `t0 ≤ t ≤ t1`? A box test: `false`
    /// only when it certainly can't.
    #[inline]
    pub(crate) fn near_ray(&self, ro: Vec3, inv: Vec3, t0: f32, t1: f32, grow: f32) -> bool {
        let r = Vec3::splat(self.radius + grow);
        let (near, far) = slab(ro, inv, self.a.min(self.b) - r, self.a.max(self.b) + r);
        near.max(t0) <= far.min(t1)
    }
}

/// Most holes a query filters on the stack; beyond this it uses them all.
pub(crate) const HOLE_BUFFER: usize = 32;

/// Room for them, `None` until a query meets a cloud with holes: setting it
/// up takes long enough to show in the time of a query that doesn't.
pub(crate) type HoleBuffer = Option<[HoleShape; HOLE_BUFFER]>;

/// The holes that could touch a ray (see [`HoleShape::near_ray`]), copied
/// into `buf`; or all of them if there are more than it holds. Order is kept,
/// so results are exactly those of using every hole.
#[inline]
pub(crate) fn holes_near<'a>(
    holes: &'a [HoleShape],
    ro: Vec3,
    inv: Vec3,
    t0: f32,
    t1: f32,
    grow: impl Fn(&HoleShape) -> f32,
    buf: &'a mut HoleBuffer,
) -> &'a [HoleShape] {
    if holes.is_empty() || holes.len() > HOLE_BUFFER {
        return holes;
    }
    let buf = buf.get_or_insert_with(|| [HoleShape::NONE; HOLE_BUFFER]);
    let mut n = 0;
    for h in holes {
        if h.near_ray(ro, inv, t0, t1, grow(h)) {
            buf[n] = *h;
            n += 1;
        }
    }
    &buf[..n]
}

impl HoleKind {
    /// The hole `age` seconds after the event, or `None` once it has closed.
    pub(crate) fn shape(&self, age: f32, s: &HoleSettings) -> Option<HoleShape> {
        let t = age;
        if t < 0.0 {
            return None;
        }
        match *self {
            HoleKind::Bullet { start, end } => {
                if t >= s.bullet_close {
                    return None;
                }
                let open = smoothstep(0.0, 0.05, t);
                let strength = 1.0 - smoothstep(s.bullet_hold, s.bullet_close, t);
                let radius = s.bullet_radius * (0.55 + 0.45 * strength) * (0.5 + 0.5 * open);
                Some(HoleShape::soft(start, end, radius, strength * open))
            }
            HoleKind::Explosion { center, radius, crisp } => {
                if t >= s.explosion_refill {
                    return None;
                }
                let p = smoothstep(s.explosion_hold, s.explosion_refill, t);
                let refill = p * p;
                if crisp {
                    // Own tuning: the edge runs out as a shockwave does, fast
                    // at first and slower the further it gets, and takes a
                    // little longer to get there than the plugin's do. Then
                    // the smoke rolls back in from it.
                    let edge = 0.8 * radius;
                    let through = (t / (0.026 * cbrt(edge * edge))).min(1.0);
                    let radius = radius * cbrt(through * through) * (1.0 - refill);
                    return (radius > 0.0).then(|| HoleShape::crisp(center, radius, s.explosion_strength));
                }
                // Own tuning: the blast opens the hole in about a tenth of a
                // second; after the hold, smoke creeps back in from the rim,
                // slowly at first and faster towards the end (a squared
                // smoothstep), shrinking and thinning the hole together.
                let blast = smoothstep(0.0, 0.12, t);
                let radius = radius * (0.3 + 0.7 * blast) * (1.0 - 0.6 * refill);
                let strength = s.explosion_strength * (1.0 - refill);
                Some(HoleShape::soft(center, center, radius, strength))
            }
        }
    }

    /// How far the smoke has come back in from the edge, `age` seconds after
    /// the event (metres). A bullet's tunnel closes too soon to count.
    pub(crate) fn come_back(&self, age: f32, s: &HoleSettings) -> f32 {
        match *self {
            HoleKind::Bullet { .. } => 0.0,
            HoleKind::Explosion { radius, crisp, .. } => {
                let p = smoothstep(s.explosion_hold, s.explosion_refill, age);
                p * p * radius * if crisp { 0.8 } else { 0.6 }
            }
        }
    }

    /// Bounds of the hole at its largest.
    pub(crate) fn bounds(&self, s: &HoleSettings) -> (Vec3, Vec3) {
        match *self {
            HoleKind::Bullet { start, end } => {
                let r = Vec3::splat(s.bullet_radius);
                (start.min(end) - r, start.max(end) + r)
            }
            HoleKind::Explosion { center, radius, .. } => (center - Vec3::splat(radius), center + Vec3::splat(radius)),
        }
    }
}

/// Multiplier (0..1) on the volumetric style's density at `p`. Renderers
/// mirror this exactly.
pub(crate) fn hole_attenuation(p: Vec3, holes: &[HoleShape]) -> f32 {
    let mut keep = 1.0;
    for h in holes {
        let d = distance_to_segment(p, h.a, h.b);
        if d < h.outer {
            let core = 1.0 - smoothstep(h.inner, h.outer, d);
            keep *= 1.0 - h.strength * core;
        }
    }
    keep
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holes_open_and_close() {
        let s = HoleSettings::metric();
        let bullet = HoleKind::Bullet {
            start: Vec3::new(-5.0, 1.0, 0.0),
            end: Vec3::new(5.0, 1.0, 0.0),
        };
        let shape = bullet.shape(0.1, &s).unwrap();
        assert!(hole_attenuation(Vec3::new(0.0, 1.0, 0.0), &[shape]) < 0.05);
        assert_eq!(hole_attenuation(Vec3::new(0.0, 2.0, 0.0), &[shape]), 1.0);
        assert!(bullet.shape(10.0, &s).is_none());
        assert!(bullet.shape(-0.01, &s).is_none());

        let blast = HoleKind::Explosion {
            center: Vec3::ZERO,
            radius: 3.5,
            crisp: false,
        };
        let shape = blast.shape(0.3, &s).unwrap();
        assert!(hole_attenuation(Vec3::new(1.0, 0.0, 0.0), &[shape]) < 0.1);
        // Refills: smaller and thinner over time, gone at the end.
        let later = blast.shape(3.0, &s).unwrap();
        assert!(later.radius < shape.radius && later.strength < shape.strength);
        assert!(blast.shape(s.explosion_refill, &s).is_none());
    }

    /// A crisp explosion cuts the smoke at four fifths of its radius, over a
    /// metre or less: clear on one side, untouched on the other. It never
    /// reaches past its radius, by which queries find the holes near a line,
    /// and closes by shrinking to nothing.
    #[test]
    fn crisp_explosions_have_a_narrow_edge() {
        let s = HoleSettings::metric();
        for radius in [0.5, 3.5, 4.5, 14.0] {
            let blast = HoleKind::Explosion {
                center: Vec3::ZERO,
                radius,
                crisp: true,
            };
            let keep = |shape: HoleShape, d: f32| hole_attenuation(Vec3::X * d, &[shape]);
            let open = blast.shape(0.4, &s).unwrap();
            assert_eq!((open.radius, open.strength), (radius, s.explosion_strength));
            let (edge, half) = (0.8 * radius, (0.2 * radius).min(0.5));
            assert!((keep(open, edge) - 0.51).abs() < 0.01, "radius {radius}");
            assert!(
                keep(open, edge - half) < 0.021 && keep(open, 0.0) < 0.021,
                "radius {radius}"
            );
            assert_eq!(keep(open, edge + half + 1e-3), 1.0, "radius {radius}");
            // Nothing on the blast's own tick, then wider until it's open,
            // and narrower from the hold's end until it has closed.
            assert!(blast.shape(0.0, &s).is_none());
            let sizes: Vec<f32> = (1..640)
                .map(|tick| {
                    let shape = blast.shape(tick as f32 / 128.0, &s).unwrap();
                    assert!(shape.outer <= shape.radius && shape.inner < shape.outer, "{shape:?}");
                    shape.radius
                })
                .collect();
            let (opening, closing) = sizes.split_at(63);
            assert!(opening.windows(2).all(|w| w[0] <= w[1]), "radius {radius}");
            assert!(closing.windows(2).all(|w| w[0] >= w[1]), "radius {radius}");
            assert!(sizes[638] < 0.01 * radius, "{}", sizes[638]);
            assert!(blast.shape(s.explosion_refill, &s).is_none());
        }
        // Drawn voxel by voxel: a tenth of a voxel further in, more where the
        // edge is narrower, and never past the middle. A soft one stays put.
        let (inner, outer) = HoleShape::crisp(Vec3::ZERO, 4.5, 1.0).drawn_edge(0.3);
        assert!((inner - 3.07).abs() < 1e-3 && (outer - 4.07).abs() < 1e-3);
        for radius in [0.01, 0.1, 1.0] {
            let shape = HoleShape::crisp(Vec3::ZERO, radius, 1.0);
            let (inner, outer) = shape.drawn_edge(0.3);
            assert!(
                inner >= 0.0 && inner < outer && outer < shape.outer - 0.005,
                "{shape:?}"
            );
        }
        let soft = HoleShape::soft(Vec3::ZERO, Vec3::X, 0.4, 1.0);
        assert_eq!(soft.drawn_edge(0.3), (soft.inner, soft.outer));
        // No size, no hole.
        for radius in [0.0, -1.0, f32::NAN] {
            let center = Vec3::ZERO;
            let nothing = HoleKind::Explosion {
                center,
                radius,
                crisp: true,
            };
            assert!(nothing.shape(0.4, &s).is_none(), "radius {radius}");
        }
    }
}
