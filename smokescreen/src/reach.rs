//! Whether an explosion has a straight line to a cloud, for
//! [`HoleSettings::explosion_through_walls`](crate::HoleSettings::explosion_through_walls).
//!
//! The level is asked about its own voxels, exactly as a fill asks, so a
//! [`crate::VoxelObstacles`] gives the same answers as what it was built
//! from. A line runs from the middle of one voxel to the middle of another,
//! which takes integers only to follow.

use glam::{IVec3, Vec3};

use crate::{
    fill::level_center,
    grid::{EMPTY_VOXEL, Grid, occupancy},
    level::Level,
    units::Units,
};

/// It aims at one voxel of the cloud in each block of 2³, or of bigger
/// blocks if there would be more than this many.
const MOST_BLOCKS: u32 = 1024;

/// The longest line it follows, in voxels.
const LONGEST: f32 = 4096.0;

/// How many voxels out of a solid one an explosion, and a grenade's smoke,
/// looks for an open one to start from.
pub(crate) const WAY_OUT: i32 = 3;

/// Whether a straight line from an explosion reaches some of a cloud, within
/// the explosion's radius and with no wall in the way. Where the cloud will
/// spread counts as cloud, whether or not it has yet. Internal frame, but for
/// the voxel size the level goes by.
pub(crate) fn reaches<L: Level + ?Sized>(
    level: &L,
    units: &Units,
    level_voxel: f32,
    grid: &Grid,
    center: Vec3,
    radius: f32,
) -> bool {
    let v = grid.voxel_size;
    let radius = radius.min(LONGEST * v);
    let (lo, hi) = (
        grid.bounds_min.max(center - radius),
        grid.bounds_max.min(center + radius),
    );
    if !lo.cmple(hi).all() {
        return false;
    }
    let blocked = |c: IVec3| level.is_blocked(level_center(c, level_voxel, units), level_voxel * 0.5);
    let inside = |c: IVec3| level.is_inside(level_center(c, level_voxel, units));
    // The grid's first voxel on the lattice: its corner is a whole number of
    // voxels from the origin.
    let first = (grid.min / v + 0.5).floor().as_ivec3();
    let dims = grid.dims.as_ivec3();
    let mut block = 2;
    while grid.filled / (block * block * block) > MOST_BLOCKS {
        block *= 2;
    }
    let block = block as i32;
    let block_at = |p: Vec3| ((p - grid.min) / v).floor().as_ivec3().clamp(IVec3::ZERO, dims - 1) / block;
    // Where the smoke spread to, without the voxels it was padded into
    // (volumetric clouds only): the same in all three looks.
    let aim = |c: IVec3| {
        let i = (c.x + dims.x * (c.y + dims.y * c.z)) as usize;
        let near = || (grid.min + (c.as_vec3() + 0.5) * v - center).length_squared() <= radius * radius;
        grid.distance[i] != EMPTY_VOXEL && grid.occupancy.get(i) != Some(&occupancy::PADDED) && near()
    };
    let reaches_from = |from: IVec3| {
        voxels(block_at(lo), block_at(hi)).any(|b| {
            let corner = b * block;
            voxels(corner, (corner + block - 1).min(dims - 1))
                .find(|&c| aim(c))
                .is_some_and(|c| clear(from, first + c, blocked))
        })
    };
    let at = center / v;
    nearest_voxel(at, |c| !blocked(c))
        .is_some_and(|from| reaches_from(from) || out_of_hollow(at, from, blocked, inside).is_some_and(reaches_from))
}

/// Every voxel from one corner of a box to the other, both included.
pub(crate) fn voxels(lo: IVec3, hi: IVec3) -> impl Iterator<Item = IVec3> {
    (lo.z..=hi.z).flat_map(move |z| (lo.y..=hi.y).flat_map(move |y| (lo.x..=hi.x).map(move |x| IVec3::new(x, y, z))))
}

/// Of the voxels that fit, the one an explosion goes off in (`at`, in
/// voxels), or else the nearest round it, of several as near the uppermost.
/// It looks as far as [`WAY_OUT`], as what goes off may be an obstacle
/// itself, such as a barrel.
///
/// An explosion's lines start from the nearest open one. In a voxel that a
/// wall only reaches into, that's on its own side of the wall, unless the
/// wall is hollow (see [`out_of_hollow`]), or thinner than half a voxel and it
/// goes off right against it.
fn nearest_voxel(at: Vec3, fits: impl Fn(IVec3) -> bool) -> Option<IVec3> {
    let corner = at.floor();
    let (own, within) = (corner.as_ivec3(), at - corner);
    if fits(own) {
        return Some(own);
    }
    (1..=WAY_OUT).find_map(|out| {
        let mut nearest = None;
        for y in (-out..=out).rev() {
            for step in voxels(IVec3::new(-out, y, -out), IVec3::new(out, y, out)) {
                if step.abs().max_element() < out {
                    continue;
                }
                // From the point to the voxel's box.
                let (lo, hi) = (step.as_vec3() - within, step.as_vec3() + 1.0 - within);
                let far = lo.max(-hi).max(Vec3::ZERO).length_squared();
                if nearest.is_none_or(|(least, _)| far < least) && fits(own + step) {
                    nearest = Some((far, own + step));
                }
            }
        }
        nearest.map(|(_, voxel)| voxel)
    })
}

/// Where an explosion's lines start instead if `from`, the open voxel nearest
/// to it, is in the hollow inside of something, which no line leaves: a wall,
/// a floor or the ground made of surfaces, or the barrel that blew up. `None`
/// if it isn't, or there's no better one near.
///
/// First it looks for its own side of the wall. Of the eight voxels whose
/// middles are round the explosion, it takes the nearest whose middle is in
/// open air, and from there goes from voxel to voxel through those that
/// something only reaches into, until one is open.
///
/// Inside a barrel there's none in open air, nor in a room under a terrain,
/// where everything counts as inside. Then it's the nearest open voxel that
/// touches nothing solid. The hollow of a wall is seldom wide enough for one.
///
/// It asks what's inside only of solid voxels and those beside them, as
/// [`crate::VoxelObstacles`] knows it of no others.
fn out_of_hollow(
    at: Vec3,
    from: IVec3,
    blocked: impl Fn(IVec3) -> bool,
    inside: impl Fn(IVec3) -> bool,
) -> Option<IVec3> {
    let touches = |c: IVec3| voxels(c - 1, c + 1).any(&blocked);
    if !touches(from) || !inside(from) {
        return None;
    }
    let own = at.floor().as_ivec3();
    let low = (at - 0.5).floor().as_ivec3();
    let in_air = voxels(low, low + 1).filter(|&c| touches(c) && !inside(c));
    let mut way: Vec<IVec3> = nearest_middle(at, in_air).into_iter().collect();
    // Those reached with the last step, all of them solid but at the end.
    let mut last = 0;
    while last < way.len() {
        let open = nearest_middle(at, way[last..].iter().copied().filter(|&c| !blocked(c)));
        if open.is_some() {
            return open;
        }
        let latest = last..way.len();
        last = way.len();
        for i in latest {
            for c in voxels(way[i] - 1, way[i] + 1) {
                if (c - own).abs().max_element() <= WAY_OUT && !way.contains(&c) && !inside(c) {
                    way.push(c);
                }
            }
        }
    }
    nearest_voxel(at, |c| !touches(c))
}

/// Of some voxels, the one whose middle is nearest to a point (in voxels), of
/// several as near the uppermost.
fn nearest_middle(at: Vec3, of: impl Iterator<Item = IVec3>) -> Option<IVec3> {
    let far = |c: IVec3| (c.as_vec3() + 0.5 - at).length_squared();
    of.reduce(|a, b| {
        if far(b) < far(a) || far(b) == far(a) && b.y > a.y {
            b
        } else {
            a
        }
    })
}

/// Whether the voxels between two are open, along the straight line from the
/// middle of the one to the middle of the other.
fn clear(from: IVec3, to: IVec3, blocked: impl Fn(IVec3) -> bool) -> bool {
    let (far, step) = ((to - from).abs(), (to - from).signum());
    // Across an axis the line meets its first face at 1 / (2 far) of the way,
    // the next at 3 / (2 far), and so on: the numerators of the next ones.
    let mut next = IVec3::ONE;
    let sooner = |next: IVec3, a: usize, b: usize| next[a] as i64 * (far[b] as i64) < next[b] as i64 * far[a] as i64;
    let mut at = from;
    while at != to {
        let mut axis = usize::from(sooner(next, 1, 0));
        if sooner(next, 2, axis) {
            axis = 2;
        }
        at[axis] += step[axis];
        next[axis] += 2;
        if at != to && blocked(at) {
            return false;
        }
    }
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn walked(from: IVec3, to: IVec3) -> Vec<IVec3> {
        let seen = std::cell::RefCell::new(Vec::new());
        assert!(clear(from, to, |c| {
            seen.borrow_mut().push(c);
            false
        }));
        seen.into_inner()
    }

    /// The walk goes from face to face, passes exactly the voxels the line
    /// runs through, and leaves out both ends.
    #[test]
    fn a_line_passes_every_voxel_it_runs_through() {
        assert_eq!(walked(IVec3::ZERO, IVec3::ZERO), []);
        assert_eq!(walked(IVec3::ZERO, IVec3::X), []);
        assert_eq!(walked(IVec3::ZERO, IVec3::NEG_Z * 3), [IVec3::NEG_Z, IVec3::NEG_Z * 2]);
        let mut lines = 0;
        for to in voxels(IVec3::splat(-7), IVec3::splat(7)) {
            let from = IVec3::new(3, -2, 5);
            let path = walked(from, from + to);
            let steps = to.abs().element_sum();
            assert_eq!(path.len() as i32, (steps - 1).max(0), "{to}");
            let mut before = from;
            for c in path {
                assert_eq!((c - before).abs().element_sum(), 1, "{to}: from {before} to {c}");
                before = c;
                // How far the voxel is off the line, on its widest axis: at
                // most half a voxel for the line to touch it.
                let (d, o) = (to.as_dvec3(), (c - from).as_dvec3());
                let (mut t0, mut t1) = (0.0_f64, 1.0_f64);
                for k in 0..3 {
                    if d[k] == 0.0 {
                        assert_eq!(o[k], 0.0, "{to}: {c}");
                    } else {
                        let (a, b) = ((o[k] - 0.5) / d[k], (o[k] + 0.5) / d[k]);
                        t0 = t0.max(a.min(b));
                        t1 = t1.min(a.max(b));
                    }
                }
                assert!(t0 <= t1 + 1e-12, "{to}: the line misses {c}");
                lines += 1;
            }
        }
        assert!(lines > 10_000);
    }

    fn open_voxel(at: Vec3, blocked: impl Fn(IVec3) -> bool) -> Option<IVec3> {
        nearest_voxel(at, |c| !blocked(c))
    }

    #[test]
    fn a_blast_in_a_clipped_voxel_starts_on_its_own_side() {
        // Walls and floors one voxel thick, through voxel 0 of an axis.
        let wall = |c: IVec3| c.x == 0;
        let floor = |c: IVec3| c.y == 0;
        assert_eq!(open_voxel(Vec3::new(2.5, 0.2, 0.7), wall), Some(IVec3::new(2, 0, 0)));
        assert_eq!(open_voxel(Vec3::new(0.2, 0.2, 0.7), wall), Some(IVec3::new(-1, 0, 0)));
        assert_eq!(open_voxel(Vec3::new(0.8, 0.2, 0.7), wall), Some(IVec3::new(1, 0, 0)));
        assert_eq!(open_voxel(Vec3::new(0.8, 0.9, 0.7), floor), Some(IVec3::new(0, 1, 0)));
        assert_eq!(open_voxel(Vec3::new(0.8, 0.1, 0.7), floor), Some(IVec3::new(0, -1, 0)));
        // As near above as below, or beside: above.
        assert_eq!(open_voxel(Vec3::splat(0.5), floor), Some(IVec3::Y));
        assert_eq!(open_voxel(Vec3::splat(0.5), |c| c == IVec3::ZERO), Some(IVec3::Y));
        // In a barrel, three voxels across and four high: out at the side.
        let barrel = |c: IVec3| c.x.abs() <= 1 && c.z.abs() <= 1 && (0..4).contains(&c.y);
        assert_eq!(open_voxel(Vec3::new(0.4, 1.5, 0.5), barrel), Some(IVec3::new(-2, 1, 0)));
        // Deep in the ground there's nowhere to start.
        assert_eq!(open_voxel(Vec3::splat(0.5), |c| c.y < 3), Some(IVec3::Y * 3));
        assert_eq!(open_voxel(Vec3::splat(0.5), |c| c.y < 4), None);
    }

    /// Where the second try starts from among boxes made of surfaces, as
    /// meshes are, their corners in voxels. With `buried`, under a terrain.
    fn second_start(at: Vec3, boxes: &[(Vec3, Vec3)], buried: bool) -> Option<IVec3> {
        let blocked = |c: IVec3| {
            let (lo, hi) = (c.as_vec3(), c.as_vec3() + 1.0);
            boxes.iter().any(|&(a, b)| {
                let within = lo.cmpgt(a).all() && hi.cmplt(b).all();
                hi.cmpgt(a).all() && lo.cmplt(b).all() && !within
            })
        };
        let inside = |c: IVec3| {
            assert!(
                voxels(c - 1, c + 1).any(blocked),
                "asked about {c}, which touches nothing"
            );
            let p = c.as_vec3() + 0.5;
            buried || boxes.iter().any(|&(a, b)| p.cmpgt(a).all() && p.cmplt(b).all())
        };
        out_of_hollow(at, open_voxel(at, blocked)?, blocked, inside)
    }

    /// The voxels between the faces of a wall made of surfaces are open, but
    /// no line gets out of them.
    #[test]
    fn a_blast_by_a_hollow_wall_starts_on_its_own_side() {
        let v = Vec3::new;
        let floor = (v(-9.0, -2.0, -9.0), v(9.0, 0.4, 9.0));
        // Its faces are in voxels 0 and 2, with voxel 1 between them.
        let wall = (v(0.4, -2.0, -9.0), v(2.3, 9.0, 9.0));
        let start = |at, buried| second_start(at, &[floor, wall], buried);
        // At its foot, where the floor reaches into the voxel, and higher up.
        assert_eq!(start(v(2.35, 0.5, 0.5), false), Some(IVec3::new(3, 1, 0)));
        assert_eq!(start(v(2.35, 4.6, 0.5), false), Some(IVec3::new(3, 4, 0)));
        // As near above as below: above.
        assert_eq!(start(v(2.35, 5.0, 0.5), false), Some(IVec3::new(3, 5, 0)));
        // A little inside its face or under the floor's, as a hit may be.
        assert_eq!(start(v(2.25, 4.6, 0.5), false), Some(IVec3::new(3, 4, 0)));
        assert_eq!(start(v(6.5, 0.05, 0.5), false), Some(IVec3::new(6, 1, 0)));
        // In a gap between it and a crate that's as narrow as a voxel, so that
        // none is open: along the gap, and out of it past the crate's side.
        let crate_beside = (v(2.9, 0.4, -1.6), v(6.2, 3.6, 1.7));
        let boxes = [floor, wall, crate_beside];
        assert_eq!(second_start(v(2.6, 0.5, 0.5), &boxes, false), Some(IVec3::new(3, 1, 2)));
        // Under a terrain all of it counts as inside: the nearest voxel that
        // touches neither the wall nor the floor.
        assert_eq!(start(v(2.35, 0.5, 0.5), true), Some(IVec3::new(4, 2, 0)));
        // Those that don't start in a hollow keep their start.
        assert_eq!(start(v(3.4, 0.5, 0.5), false), None);
        assert_eq!(start(v(6.5, 0.5, 0.5), false), None);
        assert_eq!(start(v(6.5, 6.5, 0.5), true), None);
        // From the middle of a barrel, out of it at the side.
        let barrel = (v(0.2, 0.2, 0.2), v(2.9, 3.8, 2.9));
        assert_eq!(
            second_start(v(1.5, 1.9, 1.5), &[barrel], false),
            Some(IVec3::new(1, 1, -2))
        );
        // Of one that's too big, there's no way out, and what's inside mustn't
        // be asked of the voxels in its middle.
        let tank = (v(0.2, 0.2, 0.2), v(7.8, 7.8, 7.8));
        assert_eq!(second_start(v(4.0, 4.0, 4.0), &[tank], false), None);
        assert_eq!(second_start(v(1.9, 1.9, 1.9), &[tank], false), Some(IVec3::splat(2)));
    }
}
