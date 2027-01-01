//! How wind goes through a level ([`Wind`]).
//!
//! Like the rest of the crate it's bit-identical on every machine, as smoke
//! that goes with the wind needs it to be: only `+ - * /`, `floor` and
//! comparisons, in a fixed order. Rows of cells are worked on whole, so the
//! compiler can use wide registers, which changes no result.

use glam::{IVec3, Vec3};

use crate::{
    fill::level_center,
    level::{Lattice, Level},
    units::Units,
};

/// Voxels along each edge of a cell.
const WIDE: i32 = 2;
/// The way air goes in a cell is kept in 16 bits for each axis, in steps of
/// this part of the wind over open ground. So it goes up to eight times as
/// fast as that, which a narrow gap in a long wall can get near.
const STEPS: f32 = 4096.0;
/// Solving stops once what's left to put right is this much of what there was
/// to begin with. That leaves the wind 1 % off at worst, and mostly far less.
const CLOSE: f32 = 1e-3;
/// Or after this many steps. In the open it takes about 12 to get there, in a
/// town 20. One large building full of rooms takes more than these, and is left
/// 2 % off for 99 in 100 points.
const MOST_STEPS: usize = 40;

/// How wind goes through a level: round a building, over a wall, in at one door
/// and out at another.
///
/// A voxelised level works it out and answers with it by itself, once it's
/// told to ([`VoxelObstacles::with_wind`](crate::VoxelObstacles::with_wind)).
/// For a [`Level`] of your own, make one with [`Wind::new`] as the level loads
/// and answer [`Level::air`] with [`Wind::at`].
///
/// Turning the wind costs nothing: what's worked out is a wind along each of
/// the two horizontal axes, and any other is a blend of those.
///
/// It's a simple model of air. As much goes into every cell of a grid as comes
/// out of it, and at the edges of the region it blows as it does over open
/// ground. Close behind a wall real air breaks away and turns about. This
/// closes up behind it as smoothly as it parted.
#[derive(Clone, Debug)]
pub struct Wind {
    units: Units,
    cells: Cells,
    /// Per cell, the way air goes in a wind of 1 along x, then in one along z,
    /// in [`STEPS`].
    along: Vec<[i16; 6]>,
}

impl Wind {
    /// Works out how wind goes through the part of `level` from `min` to
    /// `max`, from voxels of `voxel_size`: take [`crate::Tuning::voxel_size`].
    /// All of them are in your `units`.
    ///
    /// Leave some open ground round the buildings, as at the edges of the
    /// region it blows as if nothing were there: with six metres of it the
    /// wind among them is right to about 3 %.
    ///
    /// On an Apple M4, 60 × 9 × 60 m take 40 to 65 ms, 120 × 18 × 120 m 0.4 to
    /// 1 s and 256 × 32 × 256 m 4 to 11 s: the more walls and rooms, the
    /// longer. It keeps 2, 15 and 120 MB for those, and needs six times as much
    /// while it works.
    ///
    /// Like a [`VoxelObstacles`](crate::VoxelObstacles) it panics if the region
    /// isn't finite, if the voxel size isn't above 0, or if it has more than
    /// 2^32 - 1 voxels.
    pub fn new(level: &dyn Level, units: Units, min: Vec3, max: Vec3, voxel_size: f32) -> Self {
        Self::through(level, units, Lattice::around(min, max, voxel_size))
    }

    /// The same for the voxels of a lattice in the caller's units and frame.
    pub(crate) fn through<L: Level + ?Sized>(level: &L, units: Units, voxels: Lattice) -> Self {
        let flow = Flow::through(level, &units, voxels);
        Self {
            units,
            cells: flow.cells,
            along: flow.along(),
        }
    }

    /// The way the air goes at `point`, and how fast, while `wind` blows over
    /// open ground: both in your units a second. Only the level part of `wind`
    /// counts. Past the edges of the region it's as it is at the nearest.
    pub fn at(&self, point: Vec3, wind: Vec3) -> Vec3 {
        let mut along = [0.0f32; 6];
        self.cells.near(self.units.to_internal(point), |i, share| {
            for (sum, &a) in along.iter_mut().zip(&self.along[i]) {
                *sum += share * a as f32;
            }
        });
        let wind = self.units.dir_to_internal(wind) / STEPS;
        let way = |a: usize| along[a] * wind.x + along[a + 3] * wind.z;
        self.units.dir_from_internal(Vec3::new(way(0), way(1), way(2)))
    }
}

/// A grid of cells, x fastest, then up, then z, in the internal frame: metres,
/// Y up.
#[derive(Clone, Copy, Debug)]
struct Cells {
    /// Where its corner is.
    corner: Vec3,
    /// The edge of a cell.
    cell: f32,
    /// Cells along each axis: at least two.
    dims: IVec3,
}

impl Cells {
    fn count(&self) -> usize {
        self.dims.x as usize * self.dims.y as usize * self.dims.z as usize
    }

    fn at(&self, i: usize) -> IVec3 {
        let (i, d) = (i as i32, self.dims);
        IVec3::new(i % d.x, i / d.x % d.y, i / d.x / d.y)
    }

    /// Cells from one to the next along each axis.
    fn strides(&self) -> [usize; 3] {
        [1, self.dims.x as usize, self.dims.x as usize * self.dims.y as usize]
    }

    /// Where the wind is as it is over open ground: the sides and the top.
    fn is_edge(&self, c: IVec3) -> bool {
        c.x == 0 || c.z == 0 || c.x == self.dims.x - 1 || c.z == self.dims.z - 1 || c.y == self.dims.y - 1
    }

    /// The eight cells round a point, and the share each has in it.
    fn near(&self, p: Vec3, mut each: impl FnMut(usize, f32)) {
        let last = (self.dims - 1).as_vec3();
        let g = ((p - self.corner) / self.cell - 0.5).clamp(Vec3::ZERO, last);
        let from = g.floor().min(last - 1.0);
        let part = g - from;
        let s = self.strides();
        let first = from.x as usize + s[1] * from.y as usize + s[2] * from.z as usize;
        for k in 0..8 {
            let (x, y, z) = (k & 1, k >> 1 & 1, k >> 2);
            let share = |one: usize, part: f32| if one == 1 { part } else { 1.0 - part };
            each(
                first + x + y * s[1] + z * s[2],
                share(x, part.x) * share(y, part.y) * share(z, part.z),
            );
        }
    }
}

/// What goes from cell to cell, in a wind of 1 along x and in one along z.
struct Flow {
    cells: Cells,
    /// How open the face of each cell towards +x, +y and +z is. The last cell
    /// along an axis has none that way.
    open: [Vec<f32>; 3],
    /// What the level does to each of the two winds: this drives the air from
    /// where it's low to where it's high. 0 at the edges.
    push: [Vec<f32>; 2],
}

impl Flow {
    fn through<L: Level + ?Sized>(level: &L, units: &Units, voxels: Lattice) -> Self {
        let (voxels, size) = (voxels.turned(units), voxels.voxel_size);
        // Every other voxel of the world starts a cell, wherever the region
        // does: a building has the same wind round it in a larger one.
        let first = voxels.first.div_euclid(IVec3::splat(WIDE)) * WIDE;
        let past = voxels.first + voxels.dims.as_ivec3();
        let cells = Cells {
            corner: first.as_vec3() * units.length_to_internal(size),
            cell: units.length_to_internal(size) * WIDE as f32,
            dims: ((past - first + WIDE - 1) / WIDE).max(IVec3::new(4, 2, 4)),
        };
        let solid = |v| level.is_blocked(level_center(first + v, size, units), size * 0.5);
        let mut grids = Grid::all(cells.dims, open_faces(&cells, solid));
        let s = cells.strides();
        let push = [0, 2].map(|a| {
            // Over open ground it blows evenly. Left at that it would go right
            // through walls: as much as goes missing there is to be put right.
            let open = &grids[0].open[a];
            let wrong: Vec<f32> = (0..cells.count())
                .map(|i| {
                    if cells.is_edge(cells.at(i)) {
                        0.0
                    } else {
                        open[i] - open[i - s[a]]
                    }
                })
                .collect();
            put_right(&mut grids, wrong)
        });
        Self {
            cells,
            open: grids.swap_remove(0).open,
            push,
        }
    }

    /// What goes through a cell's face towards +x, +y or +z, in one of the two
    /// winds.
    fn out(&self, wind: usize, i: usize, axis: usize) -> f32 {
        let even = if axis == 2 * wind { 1.0 } else { 0.0 };
        let push = &self.push[wind];
        self.open[axis][i] * (even + (push[i + self.cells.strides()[axis]] - push[i]))
    }

    /// Per cell, the way the air goes in each of the two winds, in [`STEPS`].
    fn along(&self) -> Vec<[i16; 6]> {
        let (s, last) = (self.cells.strides(), self.cells.dims - 1);
        let cell = |i: usize| {
            let c = self.cells.at(i);
            let mut out = [0; 6];
            for wind in 0..2 {
                // The mean of what goes through the faces on either side.
                let way = Vec3::from([0, 1, 2].map(|a| {
                    let up = (c[a] < last[a]).then(|| self.out(wind, i, a));
                    let down = (c[a] > 0).then(|| self.out(wind, i - s[a], a));
                    (up.or(down).unwrap_or(0.0) + down.or(up).unwrap_or(0.0)) * 0.5
                })) * STEPS;
                // Too fast for 16 bits, it still goes the same way.
                let most = i16::MAX as f32;
                let fastest = way.abs().max_element();
                let way = if fastest > most { way * (most / fastest) } else { way };
                for a in 0..3 {
                    out[a + 3 * wind] = (way[a] + 0.5).floor() as i16;
                }
            }
            out
        };
        (0..self.cells.count()).map(cell).collect()
    }
}

/// How open the face of each cell towards +x, +y and +z is, when `solid` says
/// which voxels are. That's the share of its small columns that are clear from
/// the middle of one cell to the middle of the next, so a thin wall or a narrow
/// gap counts for what it is.
fn open_faces(cells: &Cells, solid: impl Fn(IVec3) -> bool) -> [Vec<f32>; 3] {
    // A bit for each voxel: each is looked at six times.
    let d = cells.dims * WIDE;
    let s = [1, d.x as usize, d.x as usize * d.y as usize];
    let mut bits = vec![0u64; (s[2] * d.z as usize).div_ceil(64)];
    let mut i = 0;
    for z in 0..d.z {
        for y in 0..d.y {
            for x in 0..d.x {
                bits[i / 64] |= (solid(IVec3::new(x, y, z)) as u64) << (i % 64);
                i += 1;
            }
        }
    }
    let clear = |i: usize| bits[i / 64] >> (i % 64) & 1 == 0;
    std::array::from_fn(|a| {
        let (b, e) = (s[(a + 1) % 3], s[(a + 2) % 3]);
        (0..cells.count())
            .map(|i| {
                let c = cells.at(i);
                if c[a] + 1 == cells.dims[a] {
                    return 0.0;
                }
                let v = c * WIDE;
                let corner = v.x as usize + s[1] * v.y as usize + s[2] * v.z as usize;
                let middle = corner + s[a] * (WIDE as usize / 2);
                let columns = [0, b, e, b + e].into_iter();
                let open = columns.filter(|k| (0..WIDE as usize).all(|t| clear(middle + k + t * s[a])));
                open.count() as f32 / (WIDE * WIDE) as f32
            })
            .collect()
    })
}

// ---------------------------------------------------------------------------
// Solving: conjugate gradients, with a multigrid cycle before each step.
// ---------------------------------------------------------------------------

/// One of the grids: each half as fine as the one before it.
struct Grid {
    dims: [usize; 3],
    /// How easily air goes through each cell's faces towards +x, +y and +z.
    open: [Vec<f32>; 3],
    /// The sum of a cell's six, and one over that: 0 for one at the edge, which
    /// keeps what it has, and for one that's all solid.
    all: Vec<f32>,
    over: Vec<f32>,
    /// What's being solved for, and what it should come to.
    x: Vec<f32>,
    want: Vec<f32>,
    /// A row, and one of nothing for what's below the lowest.
    row: Vec<f32>,
    none: Vec<f32>,
}

/// A row of cells with its six neighbours, and the faces between them.
struct Row<'a> {
    open: [&'a [f32]; 6],
    x: [&'a [f32]; 6],
}

impl Row<'_> {
    /// What the neighbours of the row's cell `k` add up to.
    #[inline(always)]
    fn sum(&self, k: usize) -> f32 {
        let part = |n: usize| self.open[n][k] * self.x[n][k];
        part(0) + part(1) + part(2) + part(3) + part(4) + part(5)
    }
}

impl Grid {
    fn all(dims: IVec3, open: [Vec<f32>; 3]) -> Vec<Self> {
        let mut grids = vec![Self::new(dims.to_array().map(|n| n as usize), open)];
        while let Some(next) = grids.last().filter(|g| g.dims.iter().all(|&n| n > 5)).map(Self::halved) {
            grids.push(next);
        }
        grids
    }

    fn new(dims: [usize; 3], open: [Vec<f32>; 3]) -> Self {
        let len = dims.iter().product();
        let mut grid = Self {
            dims,
            open,
            all: vec![0.0; len],
            over: vec![0.0; len],
            x: vec![0.0; len],
            want: vec![0.0; len],
            row: vec![0.0; dims[0]],
            none: vec![0.0; dims[0]],
        };
        let (sy, sz) = (dims[0], dims[0] * dims[1]);
        for (y, z) in grid.rows() {
            for x in 1..dims[0] - 1 {
                let i = x + sy * y + sz * z;
                let below = if y > 0 { grid.open[1][i - sy] } else { 0.0 };
                let all = grid.open[0][i - 1]
                    + grid.open[0][i]
                    + below
                    + grid.open[1][i]
                    + grid.open[2][i - sz]
                    + grid.open[2][i];
                grid.all[i] = all;
                grid.over[i] = if all > 0.0 { 1.0 / all } else { 0.0 };
            }
        }
        grid
    }

    /// The rows of cells that aren't at an edge.
    fn rows(&self) -> impl Iterator<Item = (usize, usize)> + use<> {
        let [_, y, z] = self.dims;
        (1..z - 1).flat_map(move |z| (0..y - 1).map(move |y| (y, z)))
    }

    /// The same at twice the size: the faces between two of its cells are four
    /// of these, each with half as far to go. Worked out from coarser voxels
    /// instead, the ground would cut cells off, and solving would hardly get
    /// anywhere.
    fn halved(&self) -> Self {
        let (from, dims) = (self.dims, self.dims.map(|n| n.div_ceil(2)));
        let s = [1, from[0], from[0] * from[1]];
        let open = std::array::from_fn(|a| {
            let (b, e) = ((a + 1) % 3, (a + 2) % 3);
            let faces = |i: usize| -> f32 {
                let c = [i % dims[0], i / dims[0] % dims[1], i / dims[0] / dims[1]].map(|n| 2 * n);
                if c[a] + 2 >= from[a] {
                    return 0.0;
                }
                [(0, 0), (1, 0), (0, 1), (1, 1)]
                    .into_iter()
                    .filter(|(p, q)| c[b] + p < from[b] && c[e] + q < from[e])
                    .map(|(p, q)| c[0] + s[1] * c[1] + s[2] * c[2] + s[a] + p * s[b] + q * s[e])
                    .map(|j| 0.5 * self.open[a][j])
                    .sum()
            };
            (0..dims.iter().product()).map(faces).collect()
        });
        Self::new(dims, open)
    }

    /// The cells of a row but for the two at its ends, and all round them.
    #[inline(always)]
    fn row<'a>(&'a self, x: &'a [f32], y: usize, z: usize) -> (usize, usize, Row<'a>) {
        let (sy, sz) = (self.dims[0], self.dims[0] * self.dims[1]);
        let (n, first) = (self.dims[0] - 2, 1 + sy * y + sz * z);
        let from = |v: &'a [f32], at: usize| &v[at..at + n];
        let below = |v: &'a [f32]| if y > 0 { from(v, first - sy) } else { &self.none[..n] };
        let [ox, oy, oz] = &self.open;
        let row = Row {
            open: [
                from(ox, first - 1),
                from(ox, first),
                below(oy),
                from(oy, first),
                from(oz, first - sz),
                from(oz, first),
            ],
            x: [
                from(x, first - 1),
                from(x, first + 1),
                below(x),
                from(x, first + sy),
                from(x, first - sz),
                from(x, first + sz),
            ],
        };
        (first, n, row)
    }

    /// Lets the cells of every other row settle between their neighbours.
    fn settle(&mut self, odd: usize) {
        let (mut x, mut out) = (std::mem::take(&mut self.x), std::mem::take(&mut self.row));
        for (y, z) in self.rows().filter(|(y, z)| (y + z) & 1 == odd) {
            let (first, n, row) = self.row(&x, y, z);
            let (want, over) = (&self.want[first..first + n], &self.over[first..first + n]);
            for (k, out) in out[..n].iter_mut().enumerate() {
                *out = (row.sum(k) + want[k]) * over[k];
            }
            x[first..first + n].copy_from_slice(&out[..n]);
        }
        (self.x, self.row) = (x, out);
    }

    /// What there's still to put right.
    fn left(&self) -> Vec<f32> {
        let mut out = vec![0.0; self.x.len()];
        for (y, z) in self.rows() {
            let (first, n, row) = self.row(&self.x, y, z);
            let (want, all, x) = (
                &self.want[first..first + n],
                &self.all[first..first + n],
                &self.x[first..first + n],
            );
            for (k, out) in out[first..first + n].iter_mut().enumerate() {
                *out = row.sum(k) + want[k] - all[k] * x[k];
            }
        }
        out
    }

    /// What flows out of each cell for `x`.
    fn flows(&self, x: &[f32], out: &mut [f32]) {
        for (y, z) in self.rows() {
            let (first, n, row) = self.row(x, y, z);
            let (all, x) = (&self.all[first..first + n], &x[first..first + n]);
            for (k, out) in out[first..first + n].iter_mut().enumerate() {
                *out = all[k] * x[k] - row.sum(k);
            }
        }
    }
}

/// Roughly solves the first of the grids: what's bumpy on it is put right
/// there, and the rest on the next one, where it's bumpier.
fn cycle(grids: &mut [Grid]) {
    let Some((here, coarser)) = grids.split_first_mut() else {
        return;
    };
    here.x.fill(0.0);
    let times = if coarser.is_empty() { 8 } else { 2 };
    for _ in 0..times {
        here.settle(0);
        here.settle(1);
    }
    if let Some(next) = coarser.first_mut() {
        let left = here.left();
        next.want.fill(0.0);
        let onto = |y: usize, z: usize, dims: [usize; 3]| dims[0] * (y / 2 + dims[1] * (z / 2));
        let rows: Vec<_> = here.rows().collect();
        for &(y, z) in &rows {
            let (from, to) = (here.dims[0] * (y + here.dims[1] * z), onto(y, z, next.dims));
            for (k, two) in left[from..from + here.dims[0]].chunks(2).enumerate() {
                next.want[to + k] += two.iter().sum::<f32>();
            }
        }
        cycle(coarser);
        let next = &coarser[0];
        for (y, z) in rows {
            let (to, from) = (here.dims[0] * (y + here.dims[1] * z), onto(y, z, next.dims));
            for x in 1..here.dims[0] - 1 {
                if here.over[to + x] > 0.0 {
                    here.x[to + x] += next.x[from + x / 2];
                }
            }
        }
    }
    // The other way round, so that it's the same seen from either side: the
    // conjugate gradients rely on it.
    for _ in 0..times {
        here.settle(1);
        here.settle(0);
    }
}

fn dot(a: &[f32], b: &[f32]) -> f32 {
    let ((a, a_rest), (b, b_rest)) = (a.as_chunks::<8>(), b.as_chunks::<8>());
    let mut sums = [0.0f32; 8];
    for (a, b) in a.iter().zip(b) {
        for k in 0..8 {
            sums[k] += a[k] * b[k];
        }
    }
    for (sum, (a, b)) in sums.iter_mut().zip(a_rest.iter().zip(b_rest)) {
        *sum += a * b;
    }
    sums.iter().sum()
}

/// What to push with for as much to flow out of each cell as into it, when
/// `left` flows out of it without.
fn put_right(grids: &mut [Grid], mut left: Vec<f32>) -> Vec<f32> {
    let mut x = vec![0.0f32; left.len()];
    let start = dot(&left, &left);
    if start == 0.0 {
        return x;
    }
    let roughly = |grids: &mut [Grid], left: &[f32]| {
        grids[0].want.copy_from_slice(left);
        cycle(grids);
    };
    roughly(grids, &left);
    let mut way = grids[0].x.clone();
    let mut flows = vec![0.0f32; left.len()];
    let mut much = dot(&left, &way);
    for _ in 0..MOST_STEPS {
        grids[0].flows(&way, &mut flows);
        let step = much / dot(&way, &flows);
        for (x, way) in x.iter_mut().zip(&way) {
            *x += step * way;
        }
        for (left, flows) in left.iter_mut().zip(&flows) {
            *left -= step * flows;
        }
        if dot(&left, &left) <= CLOSE * CLOSE * start {
            break;
        }
        roughly(grids, &left);
        let next = dot(&left, &grids[0].x);
        let again = next / much;
        much = next;
        for (way, x) in way.iter_mut().zip(&grids[0].x) {
            *way = x + again * *way;
        }
    }
    x
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{BoxObstacles, FlatGround, ObstacleBox, VoxelObstacles};

    const METRES: Units = Units::METRES_Y_UP;
    const REGION: (Vec3, Vec3) = (Vec3::new(-18.0, -0.6, -18.0), Vec3::new(18.0, 7.8, 18.0));

    /// A house with a door at either end and one shut room in it, and a wall by
    /// itself out in the open.
    const BOXES: [([f32; 3], [f32; 3]); 10] = [
        ([-6.0, 0.0, -4.0], [6.0, 3.0, -3.6]),
        ([-6.0, 0.0, 3.6], [6.0, 3.0, 4.0]),
        ([-6.0, 0.0, -4.0], [-5.6, 3.0, -1.2]),
        ([-6.0, 0.0, 1.2], [-5.6, 3.0, 4.0]),
        ([5.6, 0.0, -4.0], [6.0, 3.0, -1.2]),
        ([5.6, 0.0, 1.2], [6.0, 3.0, 4.0]),
        ([-6.0, 3.0, -4.0], [6.0, 3.3, 4.0]),
        // The shut room, in a corner.
        ([1.5, 0.0, 1.5], [6.0, 3.0, 1.8]),
        ([1.5, 0.0, 1.5], [1.8, 3.0, 4.0]),
        // The wall.
        ([-3.0, 0.0, 10.0], [3.0, 3.0, 10.3]),
    ];

    /// Boxes in metres, Y up, as a level in other units, on flat ground.
    fn level(boxes: &[([f32; 3], [f32; 3])], units: Units) -> BoxObstacles {
        let corner = |p: [f32; 3]| units.from_internal(p.into());
        let boxes = boxes.iter().map(|&(a, b)| ObstacleBox {
            min: corner(a).min(corner(b)),
            max: corner(a).max(corner(b)),
        });
        BoxObstacles {
            boxes: boxes.collect(),
            ground: Some(FlatGround::new(0.0, units.up)),
        }
    }

    fn house() -> Wind {
        Wind::new(&level(&BOXES, METRES), METRES, REGION.0, REGION.1, 0.3)
    }

    /// Random boxes: some overlap, some float, some reach out of the region.
    fn random_boxes(seed: u32) -> Vec<([f32; 3], [f32; 3])> {
        let mut state = seed.wrapping_mul(0x9e37_79b9) | 1;
        let mut up_to = |most: f32| {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            (state >> 8) as f32 / (1 << 24) as f32 * most
        };
        let mut boxes = Vec::new();
        for _ in 0..4 + seed % 20 {
            let min = [up_to(36.0) - 20.0, up_to(5.0) - 1.0, up_to(36.0) - 20.0];
            let size = [up_to(9.0), up_to(6.0), up_to(9.0)];
            boxes.push((min, [0, 1, 2].map(|a| min[a] + size[a])));
        }
        boxes
    }

    #[test]
    fn no_air_is_lost() {
        for seed in 0..12 {
            let boxes = if seed == 0 { BOXES.to_vec() } else { random_boxes(seed) };
            let region = Lattice::around(REGION.0, REGION.1, 0.3);
            let flow = Flow::through(&level(&boxes, METRES), &METRES, region);
            let s = flow.cells.strides();
            for i in 0..flow.cells.count() {
                let c = flow.cells.at(i);
                if flow.cells.is_edge(c) {
                    continue;
                }
                for wind in 0..2 {
                    let into = |a: usize| if c[a] > 0 { flow.out(wind, i - s[a], a) } else { 0.0 };
                    let lost: f32 = (0..3).map(|a| flow.out(wind, i, a) - into(a)).sum();
                    assert!(lost.abs() < 0.01, "{lost} at {c} of level {seed}");
                }
            }
        }
    }

    #[test]
    fn it_goes_round_a_wall_and_through_a_house() {
        let wind = house();
        let speed = |x: f32, z: f32, blows: Vec3| wind.at(Vec3::new(x, 1.2, z), blows).length() / blows.length();
        let (along, across) = (Vec3::X * 5.0, Vec3::Z * 3.0);
        // In at one door and out at the other, but only when it blows on them.
        assert!(speed(-5.8, 0.0, along) > 0.5 && speed(0.0, 0.0, along) > 0.1);
        assert!(speed(0.0, 0.0, across) < 0.05);
        // None in the shut room.
        assert!(speed(4.0, 2.7, along) < 0.02 && speed(4.0, 2.7, across) < 0.02);
        // Stopped by the wall, and faster round its end.
        assert!(speed(0.0, 9.7, across) < 0.35);
        assert!(speed(3.6, 10.15, across) > 1.1);
        // Any wind is a blend of two, and only its level part counts.
        let p = Vec3::new(-7.0, 1.0, 2.0);
        let both = wind.at(p, along + across);
        assert!((both - wind.at(p, along) - wind.at(p, across)).length() < 1e-4);
        assert_eq!(wind.at(p, along + Vec3::Y), wind.at(p, along));
    }

    #[test]
    fn over_open_ground_it_is_what_it_is() {
        let blows = Vec3::new(4.0, 0.0, -2.0);
        let open = Wind::new(&level(&[], METRES), METRES, REGION.0, REGION.1, 0.3);
        // As far off as you like.
        for p in [Vec3::Y, Vec3::new(5.1, 0.7, -3.3), Vec3::new(-900.0, 80.0, 40.0)] {
            assert!((open.at(p, blows) - blows).length() < 1e-3, "{p}");
            assert_eq!(open.at(p, Vec3::ZERO), Vec3::ZERO);
        }
        assert!((house().at(Vec3::new(-900.0, 1.0, 40.0), blows) - blows).length() < 0.05);
        // In the ground there's none, nor where all is solid.
        assert_eq!(open.at(Vec3::new(1.0, -0.4, 1.0), blows), Vec3::ZERO);
        let solid = level(&[([-40.0; 3], [40.0; 3])], METRES);
        let solid = Wind::new(&solid, METRES, REGION.0, REGION.1, 0.3);
        assert_eq!(solid.at(Vec3::Y, blows), Vec3::ZERO);
    }

    /// A door moving at the far end of a level mustn't change the wind round
    /// every wall, only as the region does.
    #[test]
    fn a_larger_region_gives_the_same_wind() {
        let (level, here) = (level(&BOXES, METRES), house());
        for more in [0.3, 0.6, 0.9] {
            let larger = Wind::new(&level, METRES, REGION.0 - more, REGION.1 + more, 0.3);
            for i in 0..2000 {
                let p = Vec3::new(
                    (i * 37 % 100) as f32 * 0.16 - 8.0,
                    0.1 + (i % 29) as f32 * 0.1,
                    (i * 53 % 101) as f32 * 0.2 - 6.0,
                );
                for blows in [Vec3::X, Vec3::Z] {
                    let (a, b) = (here.at(p, blows), larger.at(p, blows));
                    assert!((a - b).length() < 0.03, "{a} and {b} at {p}, {more} m more");
                }
            }
        }
    }

    #[test]
    fn it_is_the_same_in_other_units() {
        let inches = Units::INCHES_Z_UP;
        let (a, b) = (inches.from_internal(REGION.0), inches.from_internal(REGION.1));
        let size = inches.length_from_internal(0.3);
        let there = Wind::new(&level(&BOXES, inches), inches, a.min(b), a.max(b), size);
        let here = house();
        assert_eq!(there.cells.dims, here.cells.dims);
        for p in [[-5.8, 1.2, 0.0], [3.6, 1.2, 10.1], [9.0, 2.0, -6.0]] {
            let (p, blows) = (Vec3::from(p), Vec3::new(3.0, 0.0, 2.0));
            let (x, y) = (
                here.at(p, blows),
                inches.to_internal(there.at(inches.from_internal(p), inches.from_internal(blows))),
            );
            assert!((x - y).length() < 0.02, "{p}: {x} and {y}");
        }
    }

    #[test]
    fn a_voxelised_level_answers_by_itself() {
        let voxels = VoxelObstacles::from_level(REGION.0, REGION.1, 0.3, &level(&BOXES, METRES));
        let (blows, house) = (Vec3::new(2.0, 0.0, 1.0), house());
        let shut = Vec3::new(4.0, 1.2, 2.7);
        // Before it's told to, it says the wind is the same everywhere.
        assert_eq!(voxels.air(shut, blows), blows);
        // Read back from bytes too, with the wind worked out again.
        let read = VoxelObstacles::from_bytes(&voxels.to_bytes()).expect("its own bytes");
        assert_eq!(read.air(shut, blows), blows);
        for voxels in [voxels.with_wind(METRES), read.with_wind(METRES)] {
            assert!(voxels.air(shut, blows).length() < 0.05);
            for x in -20..20 {
                let p = Vec3::new(x as f32 * 0.7, 1.2, x as f32 * 0.3);
                assert_eq!(voxels.air(p, blows), house.at(p, blows), "{p}");
                // Behind a pointer as well, as the plugin keeps it.
                let shared: Arc<dyn Level> = Arc::new(&voxels);
                assert_eq!(shared.air(p, blows), house.at(p, blows), "{p}");
            }
        }
    }

    /// Air too fast for 16 bits is slowed down, but still goes the same way.
    #[test]
    fn the_fastest_air_keeps_its_way() {
        let cells = Cells {
            corner: Vec3::ZERO,
            cell: 0.6,
            dims: IVec3::splat(4),
        };
        let s = cells.strides();
        // Everywhere 20 along x and 10 along z.
        let push: Vec<f32> = (0..64)
            .map(|i| 19.0 * (i % s[1]) as f32 + 10.0 * (i / s[2]) as f32)
            .collect();
        let flow = Flow {
            cells,
            open: std::array::from_fn(|_| vec![1.0; 64]),
            push: [push, vec![0.0; 64]],
        };
        let most = i16::MAX;
        assert!(flow.along().iter().all(|a| a[..3] == [most, 0, most / 2 + 1]));
        assert!(flow.along().iter().all(|a| a[3..] == [0, 0, STEPS as i16]));
    }
}
