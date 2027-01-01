//! Optional lighting data for renderers: how much of the sun and of the sky
//! each voxel of a cloud can see past level geometry.
//!
//! Not part of the simulation (nothing here changes what hides what), so a
//! server never needs it and a client can compute it whenever it likes, for
//! example on a background thread.

use glam::{IVec3, Vec3};

use crate::{
    grid::{EMPTY_VOXEL, Grid, decode_region, occupancy},
    level::Level,
    math::{BYTE_TO_UNIT, sin_cos},
    units::Units,
};

/// How far visibility rays travel, in the caller's units.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LightRays {
    /// Direction towards the sun in the caller's frame, or `None` for no sun.
    pub sun: Option<Vec3>,
    pub sun_length: f32,
    /// 0 disables the sky rays.
    pub sky_length: f32,
}

/// Per voxel `[sun, sky]` visibility, 0..255 each: smoke under a roof or deep
/// in an alley sees less sky; smoke in the shadow of a wall no sun.
///
/// Rays are cast from every second voxel along each axis (an 8× saving), and
/// from those that have none of these beside them, in a gap a voxel wide, say.
/// A 3×3×3 average fills the voxels in between, which also softens shadow
/// edges inside the cloud.
///
/// 255 for the voxels nothing reads.
pub fn visibility<L: Level + ?Sized>(grid: &Grid, level: &L, units: &Units, rays: &LightRays) -> Vec<[u8; 2]> {
    seen(grid, level, units, rays, 255, 0)
}

/// [`visibility`] of one fill of a cloud that grows with the wind, to be put
/// together with the next one's ([`crate::Between::light`]): 0 for the voxels
/// nothing reads, and at least 1 for all others.
pub fn visibility_marked<L: Level + ?Sized>(grid: &Grid, level: &L, units: &Units, rays: &LightRays) -> Vec<[u8; 2]> {
    seen(grid, level, units, rays, 0, 1)
}

/// With `unread` for the voxels nothing reads, and at least `least` for the
/// others.
fn seen<L: Level + ?Sized>(
    grid: &Grid,
    level: &L,
    units: &Units,
    rays: &LightRays,
    unread: u8,
    least: u8,
) -> Vec<[u8; 2]> {
    let count = grid.len();
    let mut out = vec![[unread; 2]; count];
    if grid.is_empty() {
        return out;
    }
    let dims = grid.dims.as_ivec3();
    let decode = |i: usize| {
        let i = i as i32;
        let plane = dims.x * dims.y;
        IVec3::new(i % dims.x, (i % plane) / dims.x, i / plane)
    };
    let center = |c: IVec3| grid.min + (c.as_vec3() + 0.5) * grid.voxel_size;
    let filled = |i: usize| grid.distance[i] != EMPTY_VOXEL;
    // Not from padded voxels: a wall reaches into them, so in a voxelised
    // level every ray from one would start inside it. They take their
    // neighbours' light like any other voxel without rays.
    let open = |i: usize| filled(i) && grid.occupancy.get(i) != Some(&occupancy::PADDED);
    let second = |i: usize| {
        let c = decode(i);
        (c.x | c.y | c.z) & 1 == 0 && open(i)
    };
    let sampled: Vec<bool> = (0..count)
        .map(|i| open(i) && (second(i) || !neighbours(i, dims).any(second)))
        .collect();
    let around = |voxels: Vec<usize>| -> Vec<usize> {
        let mut near = vec![false; count];
        for i in voxels {
            neighbours(i, dims).for_each(|n| near[n] = true);
        }
        (0..count).filter(|&i| near[i]).collect()
    };
    // The voxels whose light is read. For a sample in the smoke: those that
    // hold some, and those beside them. Faceted puffs fill the region instead,
    // and are lit from up to a voxel outside it.
    let in_region = |i: usize| {
        let region = grid.region.get(i).copied().unwrap_or(255);
        decode_region(BYTE_TO_UNIT[region as usize]) < 0.0
    };
    let region: Vec<usize> = (0..count).filter(|&i| in_region(i)).collect();
    let read = if region.is_empty() {
        around((0..count).filter(|&i| filled(i)).collect())
    } else {
        around(around(region))
    };
    let v = grid.voxel_size;
    let hit = |p: Vec3, d: Vec3, len: f32| {
        level.ray_hit(
            units.from_internal(p),
            units.dir_from_internal(d),
            units.length_from_internal(len),
        )
    };

    if let Some(sun) = rays.sun.map(|s| units.dir_to_internal(s).normalize_or_zero())
        && sun != Vec3::ZERO
    {
        let len = units.length_to_internal(rays.sun_length);
        let light = |i: usize| {
            if hit(center(decode(i)) + sun * v * 0.75, sun, len) {
                0
            } else {
                255
            }
        };
        let light = (0..count).map(|i| sampled[i].then(|| light(i))).collect();
        smooth(&mut out, (0, least), light, read.clone(), grid);
    }
    if rays.sky_length > 0.0 {
        let dirs = sky_directions();
        let len = units.length_to_internal(rays.sky_length);
        let light = |i: usize| {
            let c = center(decode(i));
            let open = dirs.iter().filter(|d| !hit(c + **d * v * 0.75, **d, len)).count();
            (open * 255 / dirs.len()) as u8
        };
        let light = (0..count).map(|i| sampled[i].then(|| light(i))).collect();
        smooth(&mut out, (1, least), light, read, grid);
    }
    out
}

/// Upper-hemisphere directions (internal frame) for sky visibility.
fn sky_directions() -> [Vec3; 6] {
    let mut dirs = [Vec3::Y; 6];
    let (elevation_sin, elevation_cos) = sin_cos(40.0 * core::f32::consts::PI / 180.0);
    for (i, d) in dirs.iter_mut().enumerate().skip(1) {
        let (s, c) = sin_cos((i as f32 - 1.0) * core::f32::consts::TAU / 5.0);
        *d = Vec3::new(elevation_cos * c, elevation_sin, elevation_cos * s);
    }
    dirs
}

/// The voxels of the 3×3×3 block around one, itself among them.
fn neighbours(i: usize, dims: IVec3) -> impl Iterator<Item = usize> {
    let i = i as i32;
    let plane = dims.x * dims.y;
    let c = IVec3::new(i % dims.x, (i % plane) / dims.x, i / plane);
    let near = |c: i32, dim: i32| (c - 1).max(0)..=(c + 1).min(dim - 1);
    near(c.z, dims.z).flat_map(move |z| {
        near(c.y, dims.y).flat_map(move |y| near(c.x, dims.x).map(move |x| (x + dims.x * (y + dims.y * z)) as usize))
    })
}

/// Write a 3×3×3 average of `light`, which the voxels that cast rays have,
/// into one channel of the voxels in `to`, but at least `least`. Those just
/// outside the cloud are among them, so trilinear filtering at the boundary
/// doesn't darken the edge.
///
/// Voxels with no ray that near (along a wall, and in it) then take the
/// average of what their neighbours got, a round at a time until all have
/// some. Not from solid ones: those have the light of whatever is on their
/// other side too, which mustn't come through the wall. And from padded ones,
/// which a wall clips, only where there are no others: a solid voxel then has
/// the light of the side whose samples read it the most. What is left then
/// lies deeper in a wall, and does take the light of the solid ones before it.
fn smooth(
    out: &mut [[u8; 2]],
    (channel, least): (usize, u8),
    mut light: Vec<Option<u8>>,
    mut to: Vec<usize>,
    grid: &Grid,
) {
    let dims = grid.dims.as_ivec3();
    let average = |light: &[Option<u8>], i: usize, kinds: usize| {
        // The sum and number of the open voxels, of the padded ones, and of the
        // solid ones, with those in a wall that the fill never asked about.
        let mut near = [(0u32, 0u32); 3];
        for n in neighbours(i, dims) {
            if let Some(light) = light[n] {
                let kind = match grid.occupancy.get(n) {
                    None | Some(&occupancy::OPEN) => 0,
                    Some(&occupancy::PADDED) => 1,
                    _ => 2,
                };
                near[kind].0 += light as u32;
                near[kind].1 += 1;
            }
        }
        near[..kinds].iter().find_map(|(sum, number)| sum.checked_div(*number))
    };
    for kinds in [2, 3] {
        loop {
            let found: Vec<_> = to
                .iter()
                .filter_map(|&i| Some((i, average(&light, i, kinds)?)))
                .collect();
            if found.is_empty() {
                break;
            }
            for (i, average) in found {
                light[i] = Some(average as u8);
                out[i][channel] = (average as u8).max(least);
            }
            to.retain(|&i| light[i].is_none());
        }
    }
}
