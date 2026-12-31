//! Smoke against walls and floors: dense right up to them wherever they sit
//! on the voxel lattice, no more than half a voxel of smoke past a wall
//! thinner than a voxel (at any angle, and however thin), a voxelised level
//! that answers exactly like the level it was built from, and meshes whose
//! faces lie right between voxels.

mod common;

use smokescreen::glam::{IVec3, UVec3, Vec3, Vec3Swizzles};
use smokescreen::*;

fn config() -> Config {
    Config::new(Units::METRES_Y_UP, 128.0)
}

/// A corridor along z: a thick wall on the right whose face is at `face`
/// (voxels are 0.3 m, on a lattice from the origin, so 2.1 is a voxel face
/// and 2.07 clips 3 cm off a voxel), a 10 cm wall on the left whose near face
/// is at `thin_x`, and a floor at `floor` (0 is a voxel face).
fn corridor(face: f32, thin_x: f32, floor: f32) -> BoxObstacles {
    let mut boxes = vec![
        ObstacleBox {
            min: Vec3::new(face, -1.0, -9.0),
            max: Vec3::new(face + 0.6, 3.0, 9.0),
        },
        ObstacleBox {
            min: Vec3::new(thin_x - 0.1, -1.0, -9.0),
            max: Vec3::new(thin_x, 3.0, 9.0),
        },
    ];
    if floor > 0.0 {
        boxes.push(ObstacleBox {
            min: Vec3::new(-9.0, -1.0, -9.0),
            max: Vec3::new(9.0, floor, 9.0),
        });
    }
    BoxObstacles::new(boxes)
}

/// Smoke pressed against a wall or floor used to fade out over the last
/// voxel before it, then stop at the middle of the first solid voxel, which
/// could be up to 12 cm short of a wall that only clips it: a see-through
/// layer along the surface. Samples skip solid voxels, and the fill pads
/// clipped ones, so a sight line 1 cm off the surface sees as much smoke as
/// one well inside the cloud, along walls, floors and the edge where they
/// meet, wherever they sit on the lattice.
#[test]
fn smoke_is_dense_right_up_to_walls_and_floors() {
    for (face, floor) in [
        (2.1, 0.0),
        (2.07, 0.0),
        (2.04, 0.0),
        (2.0, 0.0),
        (1.96, 0.0),
        (2.07, 0.04),
        (2.04, 0.1),
        (2.0, 0.14),
    ] {
        let level = corridor(face, -2.1, floor);
        let mut smokes = Smokes::new(config(), &level);
        smokes.pop(CloudSpec::new(Vec3::new(0.0, floor, 0.0), 0, 7, Style::Volumetric));
        let view = smokes.view(5 * 128);
        let along = |x: f32, y: f32| (Vec3::new(x, floor + y, -6.0), Vec3::new(x, floor + y, 6.0));
        for (name, near, inside) in [
            ("wall", along(face - 0.01, 1.0), along(face - 0.3, 1.0)),
            ("thin wall", along(-2.09, 1.0), along(-1.8, 1.0)),
            ("floor", along(0.0, 0.01), along(0.0, 0.3)),
            ("wall and floor", along(face - 0.01, 0.01), along(face - 0.3, 0.3)),
        ] {
            let (n, i) = (view.occlusion(near.0, near.1), view.occlusion(inside.0, inside.1));
            assert!(
                n > 2.0 && n >= 0.95 * i,
                "wall at {face}, floor at {floor}, {name}: {n} m of cloud 1 cm off the surface, {i} m further in"
            );
            assert!(
                view.blocks_sight(near.0, near.1),
                "wall at {face}, floor at {floor}, {name}: sight line along the surface not blocked"
            );
        }
    }
}

/// A doorway through a 40 cm wall, its jambs and lintel off the lattice, a
/// cloud in front of it: the smoke in the doorway is dense right up to the
/// jambs and the lintel. Next to the door frame's edges the air past them
/// is empty (nothing on the far side), which the padding must tell apart
/// from air past a thin wall.
#[test]
fn smoke_fills_a_doorway_right_up_to_its_frame() {
    let (z0, z1) = (5.83, 6.23);
    let wall = |min: Vec3, max: Vec3| ObstacleBox { min, max };
    let level = BoxObstacles::new(vec![
        wall(Vec3::new(-9.0, 0.0, z0), Vec3::new(-0.97, 4.0, z1)),
        wall(Vec3::new(1.03, 0.0, z0), Vec3::new(9.0, 4.0, z1)),
        wall(Vec3::new(-0.97, 2.03, z0), Vec3::new(1.03, 4.0, z1)),
    ]);
    let mut smokes = Smokes::new(config(), &level);
    smokes.pop(CloudSpec::new(Vec3::new(0.0, 0.0, 4.6), 0, 7, Style::Volumetric));
    let view = smokes.view(5 * 128);
    // Through the doorway, from one face of the wall to the other.
    let through = |x: f32, y: f32| view.occlusion(Vec3::new(x, y, z0 + 0.01), Vec3::new(x, y, z1 - 0.01));
    let middle = through(0.03, 1.0);
    assert!(middle > 0.35, "{middle} m of cloud through the middle of the doorway");
    for (name, amount) in [
        ("left jamb", through(-0.96, 1.0)),
        ("right jamb", through(1.02, 1.0)),
        ("lintel", through(0.03, 2.02)),
    ] {
        assert!(
            amount >= 0.95 * middle,
            "{amount} m of cloud through the doorway 1 cm from its {name}, {middle} m through the middle"
        );
    }
}

/// The smoke stops at the middle of the first solid voxel, so past a wall
/// thinner than a voxel there is never more than half a voxel of it,
/// wherever the wall sits on the voxel lattice. (Clipped voxels are only
/// padded when the voxel behind them is inside the wall.)
#[test]
fn smoke_goes_at_most_half_a_voxel_past_a_thin_wall() {
    for k in 0..12 {
        let thin_x = -2.05 - 0.025 * k as f32;
        let level = corridor(2.1, thin_x, 0.0);
        let mut smokes = Smokes::new(config(), &level);
        smokes.pop(CloudSpec::new(Vec3::ZERO, 0, 7, Style::Volumetric));
        let view = smokes.view(5 * 128);
        let far_face = thin_x - 0.1;
        let mut worst = 0.0f32;
        for i in 0..40 {
            for j in 0..12 {
                let p = Vec3::new(
                    far_face - 0.15 - 0.02 * i as f32,
                    0.1 + 0.2 * j as f32,
                    -2.0 + 0.1 * i as f32,
                );
                worst = worst.max(view.density_at(p));
            }
        }
        assert_eq!(worst, 0.0, "smoke more than half a voxel past the wall at x = {thin_x}");
        // And the near side is full.
        let (a, b) = (Vec3::new(thin_x + 0.3, 1.0, -6.0), Vec3::new(thin_x + 0.3, 1.0, 6.0));
        assert!(view.blocks_sight(a, b), "wall at {thin_x}: no smoke in front of it");
    }
}

/// However thin a box is and wherever it sits (right on a voxel boundary, or
/// kilometres from the origin, where a float is coarse), one of the voxels
/// around its middle is blocked: no row of them steps over it. Every voxel it
/// reaches a tenth of a voxel into is blocked, and for a box a quarter of a
/// voxel thick or more those are all.
#[test]
fn no_box_falls_between_two_voxels() {
    let mut rng = common::Rng(0x7a11_0fb0_0c5e_0001);
    let (v, half) = (0.3f32, 0.15f32);
    let mut thin_boxes = 0;
    for i in 0..30_000 {
        let reach = Vec3::splat(if i % 2 == 0 { 20.0 } else { 4000.0 });
        let mut middle = rng.point(-reach, reach);
        if i % 3 == 0 {
            middle = (middle / v).round() * v;
        }
        let thin = rng.next_u32() % 8;
        let mut size = Vec3::ZERO;
        for axis in 0..3 {
            let (lo, hi) = if thin & 1 << axis != 0 {
                (0.0, 0.07)
            } else {
                (0.075, 1.5)
            };
            size[axis] = rng.range(lo, hi);
        }
        let wall = ObstacleBox::from_center_size(middle, size);
        let level = BoxObstacles {
            boxes: vec![wall],
            ground: None,
        };
        let mut blocked = 0;
        for n in 0..27 {
            let step = Vec3::new((n % 3) as f32, ((n / 3) % 3) as f32, (n / 9) as f32) - 1.0;
            let c = ((middle / v).floor() + step + 0.5) * v;
            let reached = (c + half * 0.8).cmpgt(wall.min).all() && (c - half * 0.8).cmplt(wall.max).all();
            let blocks = level.is_blocked(c, half);
            assert!(blocks || !reached, "{wall:?} reaches into the open voxel at {c}");
            assert!(thin != 0 || blocks == reached, "{wall:?} blocks the voxel at {c}");
            blocked += blocks as u32;
        }
        assert!(blocked > 0, "{wall:?} blocks no voxel around its middle");
        thin_boxes += (thin != 0) as u32;
    }
    assert!(thin_boxes > 20_000, "only {thin_boxes} thin boxes");
}

/// Smoke stops at walls and floors made of boxes, however thin they are and
/// wherever they sit on the voxel lattice: in every look, in metres and in
/// Z-up inches. One that lay right between two voxels used to block neither,
/// and smoke went straight through it. So did explosions that walls stop.
#[test]
fn smoke_stops_at_box_walls_and_floors_of_any_thickness() {
    for units in [Units::METRES_Y_UP, common::z_up_inches()] {
        let config = stopped_by_walls(Config::new(units, 128.0));
        let v = config.tuning.voxel_size;
        let up = units.up_vector();
        let metre = 1.0 / units.metres_per_unit;
        let boundary = (2.1 * metre / v).round() * v;
        let (a, b) = (
            units.from_internal(Vec3::new(-8.0, -2.0, -8.0)),
            units.from_internal(Vec3::new(8.0, 8.0, 8.0)),
        );
        // A wall across either horizontal axis, and a floor a storey up.
        for across in [Vec3::X, up.cross(Vec3::X).abs(), up] {
            let is_floor = across == up;
            let along = if is_floor { Vec3::X } else { Vec3::ONE - across - up };
            let aside = Vec3::ONE - across - along;
            for (thick, off) in [0.0, 0.01, 0.03, 0.06]
                .into_iter()
                .flat_map(|t| (-3..=3).map(move |k| (t, k)))
            {
                let middle = boundary + 0.01 * off as f32 * metre;
                let reach = across * 0.5 * thick * metre + (Vec3::ONE - across) * 15.0 * metre;
                let source = BoxObstacles {
                    boxes: vec![ObstacleBox {
                        min: across * middle - reach,
                        max: across * middle + reach,
                    }],
                    ground: Some(FlatGround::new(0.0, units.up)),
                };
                // The smoke is this side of a wall and on top of a floor. A
                // line along it, some metres past it (or short of it).
                let past = if is_floor { -1.0 } else { 1.0 };
                let line = |d: f32, h: f32| {
                    let p = across * (middle + past * (d + 0.5 * thick * d.signum()) * metre) + aside * h * metre;
                    (p - along * 7.0 * metre, p + along * 7.0 * metre)
                };
                let origin = if is_floor {
                    up * (middle + (0.5 * thick + 0.02) * metre)
                } else {
                    Vec3::ZERO
                };
                for style in [Style::Volumetric, Style::Faceted, Style::Crystal] {
                    let what = format!("{units:?}, {style:?}: {thick} m thick at {middle} across {across}");
                    let spec = CloudSpec::new(origin, 0, 7, style);
                    if style == Style::Volumetric {
                        let voxels = VoxelObstacles::from_level(a.min(b), a.max(b), v, &source);
                        assert!(
                            fill_cloud(&config, &spec, &source) == fill_cloud(&config, &spec, &voxels),
                            "{what}: another cloud with the voxelised level"
                        );
                    }
                    let mut smokes = Smokes::new(config.clone(), &source);
                    smokes.pop(spec);
                    let view = smokes.view(5 * 128);
                    for (d, h) in [0.16, 0.4, 0.8, 1.6]
                        .into_iter()
                        .flat_map(|d| [(d, 0.3), (d, 1.0), (d, 1.7)])
                    {
                        let (a, b) = line(d, h);
                        assert_eq!(view.occlusion(a, b), 0.0, "{what}: smoke {d} m past it");
                    }
                    let (a, b) = line(-1.0, 1.0);
                    assert!(view.occlusion(a, b) > 4.0, "{what}: little smoke in front of it");
                    let (a, b) = line(0.5, 1.0);
                    smokes.explosion(a.midpoint(b), Some(6.0 * metre), 5 * 128);
                    let view = smokes.view(5 * 128 + 32);
                    assert!(
                        view.clouds().all(|c| c.state.holes.is_empty()),
                        "{what}: an explosion behind it reaches the smoke"
                    );
                }
            }
        }
    }
}

/// Closed rooms at random places, each side of two thin panes that meet
/// anywhere, a little out of line: no smoke gets out.
#[test]
fn smoke_stays_in_rooms_of_thin_panes() {
    let mut rng = common::Rng(0x0c10_5ed0_4004_0001);
    for room in 0..300 {
        // On centimetres, on voxel boundaries, and anywhere.
        let snap = |x: f32| match room % 3 {
            0 => (x * 100.0).round() / 100.0,
            1 => (x / 0.3).round() * 0.3,
            _ => x,
        };
        let lo = rng
            .point(Vec3::new(-4.0, 0.1, -4.0), Vec3::new(-1.2, 1.0, -1.2))
            .to_array();
        let hi = rng.point(Vec3::new(1.2, 3.0, 1.2), Vec3::new(4.0, 5.0, 4.0)).to_array();
        let (lo, hi) = (lo.map(snap), hi.map(snap));
        let mut boxes = Vec::new();
        for axis in 0..3 {
            for side in [lo[axis], hi[axis]] {
                let split = (axis + 1 + rng.next_u32() as usize % 2) % 3;
                let seam = snap(rng.range(lo[split] + 0.3, hi[split] - 0.3));
                for (from, to) in [(lo[split] - 0.06, seam), (seam, hi[split] + 0.06)] {
                    let mut min = Vec3::from(lo) - 0.06;
                    let mut max = Vec3::from(hi) + 0.06;
                    (min[split], max[split]) = (from, to);
                    // Both hold the side's plane, so they touch.
                    let thick = rng.range(0.0, 0.06);
                    min[axis] = side - thick * rng.range(0.0, 1.0);
                    max[axis] = min[axis] + thick;
                    boxes.push(ObstacleBox { min, max });
                }
            }
        }
        let level = BoxObstacles { boxes, ground: None };
        let origin = rng.point(Vec3::new(-0.6, 1.6, -0.6), Vec3::new(0.6, 2.4, 0.6));
        let grid = fill_cloud(&config(), &CloudSpec::new(origin, 0, room, Style::Volumetric), &level).grid;
        let mut filled = 0;
        for i in (0..grid.distance.len()).filter(|&i| grid.distance[i] != grid::EMPTY_VOXEL) {
            let (i, d) = (i as u32, grid.dims);
            let cell = UVec3::new(i % d.x, (i / d.x) % d.y, i / (d.x * d.y));
            let c = grid.min + (cell.as_vec3() + 0.5) * grid.voxel_size;
            assert!(
                c.cmpgt(Vec3::from(lo) - 0.06).all() && c.cmplt(Vec3::from(hi) + 0.06).all(),
                "room {room}, {lo:?} to {hi:?}: smoke outside it, at {c}"
            );
            filled += 1;
        }
        assert!(filled > 200, "room {room}: only {filled} voxels of smoke in it");
    }
}

/// A wall `thick` thick at an angle to the grid: everything with
/// `d0 < n·p < d0 + thick` (n unit length), on a floor at 0. Blocks a
/// voxel like `BoxObstacles` does (a cube shrunk to 80 %).
struct Slab {
    n: Vec3,
    d0: f32,
    thick: f32,
}

impl Level for Slab {
    fn is_blocked(&self, c: Vec3, half: f32) -> bool {
        let reach = half * 0.8 * (self.n.x.abs() + self.n.y.abs() + self.n.z.abs());
        let s = self.n.dot(c);
        (s + reach > self.d0 && s - reach < self.d0 + self.thick) || c.y < half * 0.25
    }

    fn is_inside(&self, p: Vec3) -> bool {
        let s = self.n.dot(p);
        (s > self.d0 && s < self.d0 + self.thick) || p.y < 0.0
    }

    fn ray_hit(&self, _: Vec3, _: Vec3, _: f32) -> bool {
        false
    }
}

/// The same for thin walls at an angle to the grid, where a padded voxel's
/// smoke could otherwise reach diagonally past the wall; and thick ones at
/// the same angles are dense right up to their face.
#[test]
fn walls_at_an_angle_to_the_grid() {
    // Exact unit normals: 0°, about 16°, 37°, 45°, 53°.
    let normals = [
        Vec3::X,
        Vec3::new(0.96, 0.0, 0.28),
        Vec3::new(0.8, 0.0, 0.6),
        Vec3::new(core::f32::consts::FRAC_1_SQRT_2, 0.0, core::f32::consts::FRAC_1_SQRT_2),
        Vec3::new(0.6, 0.0, 0.8),
    ];
    for n in normals {
        let along = Vec3::new(-n.z, 0.0, n.x);
        for k in 0..12 {
            let d0 = 1.9 + 0.025 * k as f32;
            // Thin: nothing half a voxel or more past its far face.
            let thin = Slab { n, d0, thick: 0.1 };
            let mut smokes = Smokes::new(config(), &thin);
            smokes.pop(CloudSpec::new(Vec3::ZERO, 0, 7, Style::Volumetric));
            let view = smokes.view(5 * 128);
            let mut worst = 0.0f32;
            for i in 0..80 {
                for j in 0..8 {
                    let p = n * (d0 + 0.1 + 0.15 + 0.01 * (i % 4) as f32)
                        + along * (-2.0 + 0.05 * i as f32)
                        + Vec3::Y * (0.2 + 0.3 * j as f32);
                    worst = worst.max(view.density_at(p));
                }
            }
            assert_eq!(worst, 0.0, "smoke half a voxel past a thin wall, normal {n}, at {d0}");
            // Thick: a 3 m sight line 1 cm off its face sees about 3 m of cloud.
            let thick = Slab { n, d0, thick: 1.0 };
            let mut smokes = Smokes::new(config(), &thick);
            smokes.pop(CloudSpec::new(Vec3::ZERO, 0, 7, Style::Volumetric));
            let view = smokes.view(5 * 128);
            let base = n * (d0 - 0.01) + Vec3::Y * 1.0;
            let amount = view.occlusion(base - along * 1.5, base + along * 1.5);
            assert!(amount > 2.7, "{amount} m of cloud along a wall, normal {n}, at {d0}");
        }
    }
}

/// Thin walls leaning over a floor, smoke on the side they lean away from:
/// where the wall meets the floor, a voxel past the wall can touch a filled
/// voxel along an edge. Still nothing half a voxel past the wall.
#[test]
fn thin_walls_leaning_over_a_floor() {
    let normals = [
        Vec3::new(0.6, -0.8, 0.0),
        Vec3::new(0.8, -0.6, 0.0),
        Vec3::new(0.48, -0.6, 0.64),
        Vec3::new(0.64, -0.6, 0.48),
        Vec3::new(0.36, -0.48, 0.8),
    ];
    for n in normals {
        for k in 0..12 {
            let d0 = 1.3 + 0.025 * k as f32;
            let wall = Slab { n, d0, thick: 0.1 };
            let mut smokes = Smokes::new(config(), &wall);
            smokes.pop(CloudSpec::new(Vec3::ZERO, 0, 7, Style::Volumetric));
            let view = smokes.view(5 * 128);
            for i in 0..45 {
                for j in 0..20 {
                    for l in 0..45 {
                        let p = Vec3::new(-4.5 + 0.2 * i as f32, 0.01 + 0.05 * j as f32, -4.5 + 0.2 * l as f32);
                        if n.dot(p) - (d0 + 0.1) >= 0.15 {
                            let d = view.density_at(p);
                            assert_eq!(
                                d, 0.0,
                                "smoke half a voxel past a wall, normal {n}, at {d0}: {d} at {p}"
                            );
                        }
                    }
                }
            }
        }
    }
}

/// Smoke along a wall that only clips voxels isn't lit as if inside the
/// wall: a voxelised level answers rays from a padded voxel's own cell as
/// blocked, so padded voxels take their neighbours' light instead.
#[test]
fn padded_voxels_are_lit_like_their_neighbours() {
    let wall = BoxObstacles::new(vec![ObstacleBox {
        min: Vec3::new(2.07, 0.0, -9.0),
        max: Vec3::new(2.67, 6.0, 9.0),
    }]);
    let voxels = VoxelObstacles::from_level(Vec3::splat(-12.0), Vec3::splat(12.0), 0.3, &wall);
    let shape = fill_cloud(&config(), &CloudSpec::new(Vec3::ZERO, 0, 7, Style::Volumetric), &voxels);
    let grid = &shape.grid;
    // Sun from above, on the smoke's side of the wall: nothing shades it.
    let rays = light::LightRays {
        sun: Some(Vec3::new(-0.3, 0.9, 0.2).normalize()),
        sun_length: 30.0,
        sky_length: 0.0,
    };
    let lit = light::visibility(grid, &voxels, &Units::METRES_Y_UP, &rays);
    let mut near = 0;
    for (i, sun) in lit.iter().map(|l| l[0]).enumerate() {
        let d = grid.dims;
        let c = UVec3::new(i as u32 % d.x, (i as u32 / d.x) % d.y, i as u32 / (d.x * d.y));
        let centre = grid.min + (c.as_vec3() + 0.5) * grid.voxel_size;
        let filled = grid.distance[i] != grid::EMPTY_VOXEL;
        if filled && centre.y > 0.0 && centre.x > 2.07 - 0.7 {
            near += 1;
            assert_eq!(sun, 255, "smoke at {centre} by the wall in shade");
        }
    }
    assert!(near > 100, "only {near} voxels by the wall");
}

/// The light a sample at `p` reads, 0 to 1, from the voxels around it that
/// aren't solid, as the volumetric march reads it, and from all of them, as
/// the faceted look does. `None` where there's little smoke to see it on.
fn light_at(grid: &grid::Grid, light: impl Fn(usize) -> u8, p: Vec3) -> Option<[f32; 2]> {
    let at = (p - grid.min) / grid.voxel_size - 0.5;
    let f = at - at.floor();
    let [mut open, mut all, mut smoke, mut lit, mut lit_all] = [0.0; 5];
    for k in 0..8 {
        let corner = UVec3::new(k & 1, k >> 1 & 1, k >> 2);
        let c = at.floor().as_uvec3() + corner;
        let i = (c.x + grid.dims.x * (c.y + grid.dims.y * c.z)) as usize;
        let share = Vec3::select(corner.cmpeq(UVec3::ONE), f, 1.0 - f).element_product();
        let light = share * light(i) as f32 / 255.0;
        (all, lit_all) = (all + share, lit_all + light);
        if grid.occupancy[i] != grid::occupancy::SOLID {
            (open, lit) = (open + share, lit + light);
        }
        if grid.distance[i] != grid::EMPTY_VOXEL {
            smoke += share;
        }
    }
    (smoke > 0.02 && smoke > 0.5 * open).then_some([lit / open, lit_all / all])
}

/// With smoke on both sides of a wall, the sun on one side doesn't light the
/// other, and the shade there doesn't darken the first, wherever the wall and
/// the smoke lie on the grid.
#[test]
fn no_light_comes_through_a_wall() {
    let rays = light::LightRays {
        sun: Some(Vec3::new(-0.75, 0.6, 0.1)),
        sun_length: 30.0,
        sky_length: 0.0,
    };
    for k in 0..48 {
        let thick = [0.3, 0.45, 0.6, 1.2][k % 4];
        let (x, aside) = (0.01 + 0.05 * (k / 4 % 6) as f32, 0.3 * (k / 24) as f32);
        let mut level = cuboid(Vec3::new(x, -0.3, -3.0), Vec3::new(x + thick, 3.0, 3.0), true);
        level.extend(cuboid(Vec3::new(-15.0, -0.6, -15.0), Vec3::new(15.0, 0.0, 15.0), true));
        let level = VoxelObstacles::from_triangles(&level, 0.3, 1.2, UpAxis::Y);
        // Popped beside the wall's end, it goes round it to both sides.
        let pop = Vec3::new(x + 0.5 * thick + aside, 0.05, 3.7);
        let shape = fill_cloud(&config(), &CloudSpec::new(pop, 0, 7, Style::Volumetric), &level);
        let lit = light::visibility(&shape.grid, &level, &Units::METRES_Y_UP, &rays);
        for (face, sun) in [(x + thick + 0.01, 0.0), (x - 0.01, 1.0)] {
            let mut seen = 0;
            for j in 0..160 {
                let p = Vec3::new(face, 0.25 + 0.15 * (j % 8) as f32, 2.0 - 0.1 * (j / 8) as f32);
                let Some([open, all]) = light_at(&shape.grid, |i| lit[i][0], p) else {
                    continue;
                };
                seen += 1;
                let at = format!("at {p}, by a wall {thick} thick at {x}, smoke from {pop}");
                assert!((open - sun).abs() < 0.01, "{open} of the sun {at}, not {sun}");
                // One solid voxel can't have the light of both sides; two can.
                if thick >= 0.6 {
                    assert!(
                        (all - sun).abs() < 0.01,
                        "{all} of the sun {at}, solid voxels too, not {sun}"
                    );
                }
            }
            assert!(seen > 20, "only {seen} places with smoke by the wall at {face}");
        }
    }
}

/// Smoke in a roofed passage one or two voxels wide is as dark as the passage
/// is, wherever it lies on the grid: also where none of every second voxel,
/// which cast the rays, are in it. And so is all that faceted puffs are lit
/// from there, up to two voxels past the ones they fill.
#[test]
fn smoke_in_a_narrow_passage_is_as_dark_as_it() {
    let rays = light::LightRays {
        sun: Some(Vec3::new(-0.75, 0.6, 0.1)),
        sun_length: 30.0,
        sky_length: 20.0,
    };
    for k in 0..12 {
        let (x, aside) = (0.05 * (k % 6) as f32, 0.3 * (k / 6) as f32);
        let walls = [
            (Vec3::new(x - 2.0, 0.0, -3.0), Vec3::new(x, 3.0, 3.0)),
            (Vec3::new(x + 0.6, 0.0, -3.0), Vec3::new(x + 2.6, 3.0, 3.0)),
            (Vec3::new(x - 2.0, 1.8, -3.0), Vec3::new(x + 2.6, 3.0, 3.0)),
            (Vec3::new(-15.0, -0.6, -15.0), Vec3::new(15.0, 0.0, 15.0)),
        ];
        let level: Vec<_> = walls.iter().flat_map(|&(lo, hi)| cuboid(lo, hi, true)).collect();
        let level = VoxelObstacles::from_triangles(&level, 0.3, 1.2, UpAxis::Y);
        // Popped before one end, it runs in.
        let pop = Vec3::new(x + 0.3 + aside, 0.05, 3.5);
        let shape = fill_cloud(&config(), &CloudSpec::new(pop, 0, 7, Style::Volumetric), &level);
        let lit = light::visibility(&shape.grid, &level, &Units::METRES_Y_UP, &rays);
        let mut seen = 0;
        for j in 0..80 {
            let p = Vec3::new(x + 0.3, 0.25 + 0.15 * (j % 8) as f32, 1.0 - 0.1 * (j / 8) as f32);
            for (channel, name) in ["sun", "sky"].iter().enumerate() {
                if let Some([light, _]) = light_at(&shape.grid, |i| lit[i][channel], p) {
                    seen += 1;
                    assert!(light < 0.01, "{light} of the {name} at {p}, smoke from {pop}");
                }
            }
        }
        assert!(
            seen > 100,
            "only {seen} places with smoke in the passage at {x}, from {pop}"
        );

        let shape = fill_cloud(&config(), &CloudSpec::new(pop, 0, 7, Style::Faceted), &level);
        let lit = light::visibility(&shape.grid, &level, &Units::METRES_Y_UP, &rays);
        let (grid, d) = (&shape.grid, shape.grid.dims.as_ivec3());
        let mut seen = 0;
        for i in (0..grid.len()).filter(|&i| grid.region[i] < 128) {
            let c = IVec3::new(i as i32 % d.x, i as i32 / d.x % d.y, i as i32 / (d.x * d.y));
            let p = grid.min + (c.as_vec3() + 0.5) * grid.voxel_size;
            if !(x..x + 0.6).contains(&p.x) || p.y > 1.8 || !(0.0..0.7).contains(&p.z) {
                continue;
            }
            seen += 1;
            for k in 0..25 {
                let n = c + IVec3::new(k % 5 - 2, k / 5 - 2, 0);
                let light = lit[(n.x + d.x * (n.y + d.y * n.z)) as usize];
                assert_eq!(
                    light,
                    [0, 0],
                    "sun and sky at voxel {n}, two from {c}, smoke from {pop}"
                );
            }
        }
        assert!(
            seen > 5,
            "only {seen} voxels for puffs in the passage at {x}, from {pop}"
        );
    }
}

/// A box as triangles facing outwards (counter-clockwise seen from
/// outside, like Bevy's `Cuboid`), or inwards.
fn cuboid(lo: Vec3, hi: Vec3, outwards: bool) -> Vec<[Vec3; 3]> {
    let p = |x: bool, y: bool, z: bool| {
        Vec3::new(
            if x { hi.x } else { lo.x },
            if y { hi.y } else { lo.y },
            if z { hi.z } else { lo.z },
        )
    };
    let (f, t) = (false, true);
    let faces = [
        [p(f, f, f), p(f, f, t), p(f, t, t), p(f, t, f)], // -x
        [p(t, f, f), p(t, t, f), p(t, t, t), p(t, f, t)], // +x
        [p(f, f, f), p(t, f, f), p(t, f, t), p(f, f, t)], // -y
        [p(f, t, f), p(f, t, t), p(t, t, t), p(t, t, f)], // +y
        [p(f, f, f), p(f, t, f), p(t, t, f), p(t, f, f)], // -z
        [p(f, f, t), p(t, f, t), p(t, t, t), p(f, t, t)], // +z
    ];
    let mut out = Vec::new();
    for [a, b, c, d] in faces {
        if outwards {
            out.extend([[a, b, c], [a, c, d]]);
        } else {
            out.extend([[a, c, b], [a, d, c]]);
        }
    }
    out
}

/// Swap x and z (a mirror, so the triangles' winding turns round too).
fn swapped(tris: Vec<[Vec3; 3]>) -> Vec<[Vec3; 3]> {
    let s = |v: Vec3| Vec3::new(v.z, v.y, v.x);
    tris.into_iter().map(|[a, b, c]| [s(a), s(c), s(b)]).collect()
}

/// The same for a level made of meshes (`VoxelObstacles::from_triangles`,
/// which is what `SmokeObstacle` builds): it voxelises only surfaces, so
/// the triangles' facing says which side is solid. Walls facing every way,
/// on and off the lattice, and a floor.
#[test]
fn smoke_is_dense_right_up_to_mesh_walls() {
    for swap in [false, true] {
        for (face, floor) in [(2.1, 0.0), (2.07, 0.0), (2.0, 0.05), (1.96, 0.12)] {
            let mut tris = cuboid(Vec3::new(face, -0.5, -9.0), Vec3::new(face + 0.6, 3.0, 9.0), true);
            tris.extend(cuboid(
                Vec3::new(-face - 0.6, -0.5, -9.0),
                Vec3::new(-face, 3.0, 9.0),
                true,
            ));
            tris.extend(cuboid(Vec3::new(-9.0, -0.5, -9.0), Vec3::new(9.0, floor, 9.0), true));
            let at = |v: Vec3| if swap { Vec3::new(v.z, v.y, v.x) } else { v };
            let level = VoxelObstacles::from_triangles(&if swap { swapped(tris) } else { tris }, 0.3, 1.2, UpAxis::Y);
            let mut smokes = Smokes::new(config(), &level);
            smokes.pop(CloudSpec::new(Vec3::new(0.0, floor, 0.0), 0, 7, Style::Volumetric));
            let view = smokes.view(5 * 128);
            let along = |x: f32, y: f32| (at(Vec3::new(x, floor + y, -6.0)), at(Vec3::new(x, floor + y, 6.0)));
            for (name, near, inside) in [
                ("wall facing -x", along(face - 0.01, 1.0), along(face - 0.3, 1.0)),
                ("wall facing +x", along(-face + 0.01, 1.0), along(-face + 0.3, 1.0)),
                ("floor", along(0.0, 0.01), along(0.0, 0.3)),
                ("wall and floor", along(face - 0.01, 0.01), along(face - 0.3, 0.3)),
            ] {
                let (n, i) = (view.occlusion(near.0, near.1), view.occlusion(inside.0, inside.1));
                assert!(
                    n > 2.0 && n >= 0.95 * i,
                    "swapped {swap}, walls at ±{face}, floor at {floor}, {name}: {n} m of cloud 1 cm off it, {i} m further in"
                );
            }
        }
    }
}

/// Mesh walls thinner than a voxel let no more smoke past them than box
/// walls do; neither do boxes whose triangles face inwards (they just aren't
/// filled up to), nor single sheets, facing the smoke or away from it (a
/// partition made of a plane: no inside).
#[test]
fn smoke_goes_at_most_half_a_voxel_past_thin_or_inside_out_mesh_walls() {
    for (thick, outwards) in [(0.1, true), (0.6, false), (0.1, false), (0.0, true), (0.0, false)] {
        for k in 0..12 {
            let near_face = -2.05 - 0.025 * k as f32;
            let far_face = near_face - thick;
            let mut tris = if thick > 0.0 {
                cuboid(
                    Vec3::new(far_face, -0.5, -9.0),
                    Vec3::new(near_face, 3.0, 9.0),
                    outwards,
                )
            } else {
                // Facing the smoke (+x), or away.
                let (a, b, c, d) = (
                    Vec3::new(near_face, -0.5, -9.0),
                    Vec3::new(near_face, -0.5, 9.0),
                    Vec3::new(near_face, 3.0, 9.0),
                    Vec3::new(near_face, 3.0, -9.0),
                );
                if outwards {
                    vec![[a, c, b], [a, d, c]]
                } else {
                    vec![[a, b, c], [a, c, d]]
                }
            };
            tris.extend(cuboid(Vec3::new(-9.0, -0.5, -9.0), Vec3::new(9.0, 0.0, 9.0), true));
            let level = VoxelObstacles::from_triangles(&tris, 0.3, 1.2, UpAxis::Y);
            let mut smokes = Smokes::new(config(), &level);
            smokes.pop(CloudSpec::new(Vec3::ZERO, 0, 7, Style::Volumetric));
            let view = smokes.view(5 * 128);
            let mut worst = 0.0f32;
            for i in 0..40 {
                for j in 0..12 {
                    let p = Vec3::new(
                        far_face - 0.15 - 0.02 * i as f32,
                        0.1 + 0.2 * j as f32,
                        -2.0 + 0.1 * i as f32,
                    );
                    worst = worst.max(view.density_at(p));
                }
            }
            assert_eq!(
                worst,
                0.0,
                "{thick} m wall facing {}: smoke half a voxel past it at x = {near_face}",
                if outwards { "out" } else { "in" }
            );
        }
    }
}

/// The voxelised level is exact even where a wall's face lies exactly on
/// a voxel's centre, or on the edge of the shrunk cube `BoxObstacles` tests
/// (a voxel centre plus 0.4 voxels), or a thin wall's middle on the edge of
/// what counts as in a voxel, where the slightest difference in how the two
/// compute a voxel's centre would flip the answer. Faces across both
/// horizontal axes, in metres and in Z-up inches (where one of them runs
/// backwards in the internal frame).
#[test]
fn voxelised_level_is_exact_on_voxel_boundaries() {
    for units in [Units::METRES_Y_UP, common::z_up_inches()] {
        let config = Config::new(units, 128.0);
        let v = config.tuning.voxel_size;
        let up = units.up_vector();
        let metre = 1.0 / units.metres_per_unit;
        let k = (2.0 * metre / v).round();
        let centre = (k + 0.5) * v;
        let edge = v * 0.5 * 0.8;
        // Walls 1 m thick from the face outwards, and thin ones by their middle.
        let mut walls = Vec::new();
        for face in [centre, centre + edge, centre - edge] {
            walls.push((face, face + metre));
        }
        for face in [-centre, -centre + edge, -centre - edge] {
            walls.push((face - metre, face));
        }
        for middle in [
            centre - v * 0.49,
            centre + v * 0.515,
            -centre - v * 0.49,
            -centre + v * 0.515,
        ] {
            walls.push((middle - 0.02 * metre, middle + 0.02 * metre));
        }
        for across in [Vec3::X, up.cross(Vec3::X).abs()] {
            let along = Vec3::ONE - across - up;
            for &(lo, hi) in &walls {
                // On a floor, its face towards the smoke.
                let face = if lo > 0.0 { lo } else { hi };
                let wall = ObstacleBox {
                    min: across * lo - along * 9.0 * metre,
                    max: across * hi + along * 9.0 * metre + up * 3.0 * metre,
                };
                let source = BoxObstacles {
                    boxes: vec![wall],
                    ground: Some(FlatGround::new(0.0, units.up)),
                };
                let reach = 12.0 * metre;
                let voxels = VoxelObstacles::from_level(Vec3::splat(-reach), Vec3::splat(reach), v, &source);
                for seed in 0..4u32 {
                    let side = if face > 0.0 { 1.0 } else { -1.0 };
                    let pop = across * (face - side * (1.2 + 0.1 * seed as f32) * metre)
                        + along * (0.3 * seed as f32 * metre);
                    let spec = CloudSpec::new(pop, 0, seed, Style::Volumetric);
                    assert!(
                        fill_cloud(&config, &spec, &source) == fill_cloud(&config, &spec, &voxels),
                        "{units:?}: face at {face} across {across}, cloud {seed} differs with the voxelised level"
                    );
                }
            }
        }
    }
}

/// A mesh whose faces lie right between voxels blocks those behind them and
/// none before them, whichever way they look, and just the same if they are up
/// to a hundredth of a voxel off. Also where boxes stand on each other, touch,
/// or reach into each other, and with a region that ends right at them. In
/// metres and in Z-up inches. (Where two meet only along an edge, or three in
/// one spot, a voxel more can be blocked at the end of an edge.)
#[test]
fn meshes_on_the_lattice_block_their_own_voxels() {
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0010);
    let mut more = 0;
    for i in 0..800 {
        let units = [Units::METRES_Y_UP, common::z_up_inches()][i % 2];
        let v = Config::new(units, 128.0).tuning.voxel_size;
        let mut boxes: Vec<(IVec3, IVec3)> = Vec::new();
        while boxes.len() < 1 + i / 2 % 4 {
            let lo = rng.point(Vec3::splat(-4.0), Vec3::splat(4.0)).floor().as_ivec3();
            let hi = lo + rng.point(Vec3::ONE, Vec3::splat(7.0)).as_ivec3();
            let along_an_edge = |&(a, b): &(IVec3, IVec3)| {
                let ends = a.cmpeq(hi) | b.cmpeq(lo);
                (a.cmple(hi) & b.cmpge(lo)).all() && ends.bitmask().count_ones() > 1
            };
            if !boxes.iter().any(along_an_edge) {
                boxes.push((lo, hi));
            }
        }
        // The second half of them a little off, each face by itself.
        let mut near = |p: IVec3| {
            let mut off = || {
                let hair = rng.range(-0.01, 0.01);
                [0.0, 0.01, -0.01, hair][rng.next_u32() as usize % 4]
            };
            let off = if i < 400 {
                Vec3::ZERO
            } else {
                Vec3::new(off(), off(), off())
            };
            (p.as_vec3() + off) * v
        };
        let tris: Vec<_> = boxes
            .iter()
            .flat_map(|&(lo, hi)| cuboid(near(lo), near(hi), true))
            .collect();
        let margin = [0.0, v][i / 8 % 2];
        let level = VoxelObstacles::from_triangles(&tris, v, margin, units.up);

        let inside = |c: IVec3| boxes.iter().any(|&(lo, hi)| (c.cmpge(lo) & c.cmplt(hi)).all());
        let blocked = |c: IVec3| level.is_blocked((c.as_vec3() + 0.5) * v, 0.5 * v);
        for k in 0..17 * 17 * 17 {
            let c = IVec3::new(k % 17, k / 17 % 17, k / 289) - 5;
            let case = || format!("level {i}, voxel {c} of {v}, boxes {boxes:?}, a margin of {margin}");
            if !inside(c) {
                assert!(!blocked(c) || boxes.len() > 2, "blocked before a face: {}", case());
                more += blocked(c) as u32;
            } else if IVec3::AXES.iter().any(|&a| !inside(c + a) || !inside(c - a)) {
                assert!(blocked(c), "open behind a face: {}", case());
            }
            // What it says of what's inside, where a fill may ask.
            let near = |k: i32| c + IVec3::new(k % 3, k / 3 % 3, k / 9) - 1;
            if blocked(c) || margin > 0.0 && (0..27).any(|k| blocked(near(k))) {
                let p = (c.as_vec3() + 0.5) * v;
                assert_eq!(level.is_inside(p), inside(c), "inside: {}", case());
            }
        }
    }
    assert!(more < 10, "{more} voxels blocked before faces");
}

/// A wall that holds no voxel's middle blocks the voxels on both sides of a
/// face between them: with only the one behind it blocked, smoke popped right
/// by the wall's other face would start past it. A sheet has nothing behind
/// it, nor has a ground that faces down by mistake: they block the voxel on
/// the lower side, whichever way they face.
#[test]
fn thin_walls_and_sheets_between_voxels_let_nothing_past() {
    // From where to where, and which of the voxels -2 to 1 it blocks.
    let walls = [
        (0.0, 0.1, [false, true, true, false]),
        (0.0, 0.14, [false, true, true, false]),
        (0.0, 0.16, [false, false, true, false]),
        (-0.1, 0.0, [false, true, false, false]),
        (-0.16, 0.0, [false, true, false, false]),
    ];
    let sheet = [false, true, false, false];
    for units in [Units::METRES_Y_UP, common::z_up_inches()] {
        let v = Config::new(units, 128.0).tuning.voxel_size;
        let metre = 1.0 / units.metres_per_unit;
        for axis in 0..3 {
            let across = Vec3::ONE - Vec3::AXES[axis];
            let part = |lo: f32, hi: f32| {
                let side = across * 1.3 * metre;
                cuboid(
                    Vec3::AXES[axis] * lo * metre - side,
                    Vec3::AXES[axis] * hi * metre + side,
                    true,
                )
            };
            let mut levels: Vec<_> = walls.iter().map(|&(lo, hi, want)| (part(lo, hi), want)).collect();
            // The faces of a box that look along the axis: down it, then up it.
            let faces: Vec<_> = part(0.0, 1.2)[4 * axis..4 * axis + 2].to_vec();
            let turned: Vec<_> = faces.iter().map(|t| [t[0], t[2], t[1]]).collect();
            levels.extend([
                (faces.clone(), sheet),
                (turned.clone(), sheet),
                ([faces, turned].concat(), sheet),
            ]);
            for (k, (tris, want)) in levels.into_iter().enumerate() {
                let level = VoxelObstacles::from_triangles(&tris, v, v, units.up);
                for (j, want) in want.into_iter().enumerate() {
                    let p = (Vec3::AXES[axis] * (j as f32 - 1.5) + 0.5 * across) * v;
                    let got = level.is_blocked(p, 0.5 * v);
                    assert_eq!(got, want, "{units:?}, axis {axis}, level {k}, voxel {}", j as i32 - 2);
                }
            }
        }
    }
}

/// Does the way from `p` to `q` meet the triangle, or an edge of it?
fn meets(t: &[Vec3; 3], p: Vec3, q: Vec3) -> bool {
    let [a, b, c] = t.map(|p| p.as_dvec3());
    let (p, way) = (p.as_dvec3(), (q - p).as_dvec3());
    let (e, f) = (b - a, c - a);
    let h = way.cross(f);
    let det = e.dot(h);
    if det.abs() < 1.0e-14 {
        return false;
    }
    let k = (p - a).cross(e);
    let (u, w, at) = ((p - a).dot(h) / det, way.dot(k) / det, f.dot(k) / det);
    u >= -1.0e-9 && w >= -1.0e-9 && u + w <= 1.0 + 1.0e-9 && (0.0..=1.0).contains(&at)
}

/// Nothing gets through a mesh: no triangle lies between the middles of two
/// open voxels side by side, whatever the mesh, and wherever its faces lie on
/// the lattice. Boxes facing out and in, sheets, slopes and loose triangles,
/// most of them with faces right between voxels or a hair off.
#[test]
fn no_mesh_has_gaps_between_its_voxels() {
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0012);
    for i in 0..240 {
        let v = [0.3, 0.25, 0.3 / 0.0254][i % 3];
        // Two in three lie between voxels, half of those a hair off it. And
        // half of these by the hundredth of a voxel that triangles are off the
        // boundaries where they look for them.
        let at = |rng: &mut common::Rng, x: f32| {
            let hair = rng.range(-0.02, 0.02);
            let hair = [0.01, -0.01, hair, hair][rng.next_u32() as usize % 4];
            [x.round(), x.round() + hair, x][rng.next_u32() as usize % 3]
        };
        let point = |rng: &mut common::Rng, p: Vec3| Vec3::new(at(rng, p.x), at(rng, p.y), at(rng, p.z));
        let mut tris = Vec::new();
        for k in 0..5 {
            let lo = rng.point(Vec3::splat(-5.0), Vec3::splat(5.0));
            let lo = point(&mut rng, lo);
            let hi = lo + rng.point(Vec3::splat(0.1), Vec3::splat(5.0));
            let hi = point(&mut rng, hi).max(lo + 0.02);
            // Every other one leans: a sheet by a lot, a box by so little that
            // its walls still lie along a boundary.
            let lean = [0.0, rng.range(-1.0, 1.0)][k % 2];
            let leant = |by: f32| move |p: Vec3| p + Vec3::new(p.y - lo.y, 0.0, p.y - lo.y) * by * lean;
            match (i / 3 + k) % 5 {
                0 | 1 => tris.extend(cuboid(lo, hi, true).iter().map(|t| t.map(leant(0.01)))),
                2 => tris.extend(cuboid(lo, hi, false).iter().map(|t| t.map(leant(0.01)))),
                3 => {
                    // One face of a box: a sheet.
                    let face = 2 * (rng.next_u32() as usize % 6);
                    let sheet = &cuboid(lo, hi, true)[face..face + 2];
                    tris.extend(sheet.iter().map(|t| t.map(leant(0.3))));
                }
                _ => tris.extend((0..6).map(|_| {
                    let mut near = || {
                        let p = lo + rng.point(Vec3::splat(-1.5), Vec3::splat(1.5));
                        point(&mut rng, p)
                    };
                    [near(), near(), near()]
                })),
            }
        }
        for t in &mut tris {
            *t = t.map(|p| p * v);
        }
        let level = VoxelObstacles::from_triangles(&tris, v, v, UpAxis::Y);
        let middle = |c: IVec3| (c.as_vec3() + 0.5) * v;
        let open = |c: IVec3| !level.is_blocked(middle(c), 0.5 * v);
        for t in &tris {
            let lo = (t[0].min(t[1]).min(t[2]) / v).floor().as_ivec3() - 1;
            let size = (t[0].max(t[1]).max(t[2]) / v).floor().as_ivec3() + 2 - lo;
            for k in 0..size.element_product() {
                let c = lo + IVec3::new(k % size.x, k / size.x % size.y, k / (size.x * size.y));
                for next in IVec3::AXES.map(|a| c + a) {
                    assert!(
                        !(open(c) && open(next) && meets(t, middle(c), middle(next))),
                        "level {i}, voxels of {v}: {t:?} lies between the open voxels {c} and {next}"
                    );
                }
            }
        }
    }
}

/// A flat face blocks one voxel of every row that crosses it, never two and
/// never none, wherever it lies. Up to a hundredth of a voxel past a boundary
/// (3 mm, with voxels of 30 cm) that's the one before the boundary. Sheets
/// facing either way or both, across each axis, level or leaning by a hair,
/// near the origin or far off, and also as the last thing in a region without a
/// margin.
#[test]
fn a_flat_face_blocks_one_voxel_wherever_it_lies() {
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0013);
    for i in 0..40_000 {
        let v = [0.3, 0.25, 0.2, 0.4, 1.0, 0.3 / 0.0254][i % 6];
        let axis = i / 6 % 3;
        // In voxels: a boundary, and how far off it. Every other one is
        // written in decimals, as in a level's editor.
        let k = rng.range(-1.0, 1.0) * [20.0, 300.0, 2500.0][i / 18 % 3];
        let off = [0.0, 0.01, -0.01, 0.0105, 0.011, -0.011, 0.012, -0.012][i / 54 % 8];
        let at = (k.round() as f64 + off) * v as f64;
        let at = if i % 4 < 2 { (at * 1.0e4).round() / 1.0e4 } else { at } as f32;
        let at = [at.next_down(), at, at.next_up()][rng.next_u32() as usize % 3];
        // By how much it rises from voxel to voxel, across.
        let lean = [0.0, 0.0, 1.0e-6, 1.0e-5, 1.0e-4][i % 5] * v;
        let corner = |a: f32, b: f32| {
            let mut p = Vec3::ZERO;
            (p[axis], p[(axis + 1) % 3], p[(axis + 2) % 3]) = (at + (a - 0.4 * b) * lean, a * v, b * v);
            p
        };
        let q = [
            corner(-1.3, -1.3),
            corner(1.3, -1.3),
            corner(1.3, 1.3),
            corner(-1.3, 1.3),
        ];
        let faces = [
            [q[0], q[1], q[2]],
            [q[0], q[2], q[3]],
            [q[0], q[2], q[1]],
            [q[0], q[3], q[2]],
        ];
        let tris = [&faces[..2], &faces[2..], &faces[..]][i % 7 % 3];
        let margin = [0.0, 1.0e-3, 1.0][i % 11 % 3] * v;
        let level = VoxelObstacles::from_triangles(tris, v, margin, UpAxis::Y);
        let near = (at / v).round() as i32;
        for row in 0..4 {
            let blocked: Vec<i32> = (-3..3)
                .filter(|j| {
                    let mut c = IVec3::ZERO;
                    (c[axis], c[(axis + 1) % 3], c[(axis + 2) % 3]) = (near + j, row % 2 - 1, row / 2 - 1);
                    level.is_blocked((c.as_vec3() + 0.5) * v, 0.5 * v)
                })
                .collect();
            assert!(
                blocked == [-1] || off > 0.01 && blocked == [0],
                "case {i}: a face across axis {axis} at {at}, {off} of a voxel of {v} past a boundary, leaning by {lean}, a margin of {margin}: blocks {blocked:?} of the voxels -3 to 2 from there"
            );
        }
    }
}

/// Wide sheets that lean by a hair, like the plains of a terrain, block the
/// voxels they lie in and no others, and leave no hole where they pass from one
/// layer of voxels into the next.
#[test]
fn wide_sheets_that_lean_a_little_block_the_voxels_they_lie_in() {
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0015);
    for i in 0..360 {
        let v = [0.3, 0.25, 0.3 / 0.0254][i % 3];
        let axis = i / 3 % 3;
        // In voxels: how far it rises from one to the next, and how high it is.
        let lean = [1.0e-5, 1.0e-4, 1.0e-3, 3.0e-3][i / 9 % 4];
        let (a, b) = (rng.range(-lean, lean), rng.range(-lean, lean));
        let middle = rng.range(-0.02, 0.02) + (i % 7) as f32;
        let height = |x: f32, y: f32| middle + a * x + b * y;
        let corner = |x: f32, y: f32| {
            let mut p = Vec3::ZERO;
            (p[axis], p[(axis + 1) % 3], p[(axis + 2) % 3]) = (height(x, y), x, y);
            p * v
        };
        let (p, q) = (corner(-150.0, -3.0), corner(150.0, 3.0));
        let tris = [[p, corner(150.0, -3.0), q], [p, q, corner(-150.0, 3.0)]];
        let level = VoxelObstacles::from_triangles(&tris, v, v, UpAxis::Y);
        for (x, y) in (-150..150).flat_map(|x| (-3..3).map(move |y| (x, y))) {
            let at = height(x as f32 + 0.5, y as f32 + 0.5);
            let blocked: Vec<i32> = (at.floor() as i32 - 2..=at.floor() as i32 + 2)
                .filter(|&k| {
                    let mut c = IVec3::ZERO;
                    (c[axis], c[(axis + 1) % 3], c[(axis + 2) % 3]) = (k, x, y);
                    level.is_blocked((c.as_vec3() + 0.5) * v, 0.5 * v)
                })
                .collect();
            // It may be a little past a boundary, and rises on the way across.
            let off = 0.0125 + 0.5 * (a.abs() + b.abs());
            let lies_in = |k: &i32| at > *k as f32 - off && at < *k as f32 + 1.0 + off;
            assert!(
                !blocked.is_empty() && blocked.iter().all(lies_in),
                "sheet {i} across axis {axis}, leaning by {a} and {b} a voxel of {v}: at {at} over {x}, {y} it blocks {blocked:?}"
            );
        }
    }
}

/// Smoke popped on a floor that is a single sheet stays on it, at any height:
/// also 3 mm above a boundary between voxels, and where nothing lies below it
/// in a level voxelised without a margin.
#[test]
fn smoke_stays_on_a_floor_that_is_a_single_sheet() {
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0014);
    for i in 0..240 {
        let units = [Units::METRES_Y_UP, common::z_up_inches()][i % 2];
        let storey = 0.3 * rng.range(-30.0, 30.0).round();
        let floor = storey + [0.003, 0.0, -0.003, 0.0031, 0.1][i / 2 % 5];
        let v = Config::new(units, 128.0).tuning.voxel_size;
        // The face of a box that looks up.
        let b = obstacle(units, Vec3::new(-4.0, floor - 1.0, -4.0), Vec3::new(4.0, floor, 4.0));
        let looks_up = |t: &[Vec3; 3]| (t[1] - t[0]).cross(t[2] - t[0]).dot(units.up_vector()) > 0.0;
        let tris: Vec<_> = cuboid(b.min, b.max, true).into_iter().filter(looks_up).collect();
        assert_eq!(tris.len(), 2);
        let level = VoxelObstacles::from_triangles(&tris, v, [0.0, v][i / 10 % 2], units.up);
        let pop = Vec3::new(rng.range(-0.5, 0.5), floor + 0.05, rng.range(-0.5, 0.5));
        let (filled, astray) = astray(units, &level, pop, STYLES[i % 3], |c| c.y > floor - 0.03);
        assert!(
            filled >= 370 && astray.is_empty(),
            "case {i}, {units:?}: a floor at {floor}, popped at {pop}: {filled} voxels of smoke, {} of them under it",
            astray.len()
        );
    }
}

/// Smoke popped exactly on a mesh wall starts before it, not inside: as from
/// a grenade that sticks to what it hits, where a game takes the point its
/// ray met the wall for the grenade's middle. Also a hair off that, and a
/// millimetre past it. Walls between voxels, facing every way.
#[test]
fn smoke_popped_exactly_on_a_mesh_wall_starts_before_it() {
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0011);
    for i in 0..480 {
        let units = [Units::METRES_Y_UP, common::z_up_inches()][i % 2];
        let turned = |v: Vec3| (0..i / 2 % 4).fold(v, |v, _| Vec3::new(v.z, v.y, -v.x));
        let back = |v: Vec3| (0..(4 - i / 2 % 4) % 4).fold(v, |v, _| Vec3::new(v.z, v.y, -v.x));
        let thick = [0.2, 0.3, 0.6, 1.0][i / 8 % 4];
        let off = [0.0, 1.0e-6, -0.001, 0.001, 0.02][i / 32 % 5];
        let face = 0.3 * rng.range(-20.0, 20.0).round();
        let mut tris = Vec::new();
        for (lo, hi) in [
            (Vec3::new(face - thick, -0.6, -4.0), Vec3::new(face, 3.0, 4.0)),
            (Vec3::new(face - 4.0, -0.6, -4.0), Vec3::new(face + 4.0, 0.0, 4.0)),
        ] {
            let b = obstacle(units, turned(lo).min(turned(hi)), turned(lo).max(turned(hi)));
            tris.extend(cuboid(b.min, b.max, true));
        }
        let v = Config::new(units, 128.0).tuning.voxel_size;
        let level = VoxelObstacles::from_triangles(&tris, v, v, units.up);
        let pop = turned(Vec3::new(face + off, rng.range(0.02, 1.5), rng.range(-2.0, 2.0)));
        let ok = |c: Vec3| back(c).x > face - 0.03 && c.y > -0.03;
        let (filled, astray) = astray(units, &level, pop, STYLES[i % 3], ok);
        assert!(
            filled >= 370 && astray.is_empty(),
            "case {i}, {units:?}: a wall {thick} m thick, its face at {face}, popped at {pop}: {filled} voxels of smoke, {} of them astray",
            astray.len()
        );
    }
}

/// In the corners of a room whose walls lie right between voxels, smoke is as
/// dense as further in. Also where the walls are separate boxes, one of which
/// runs on behind the other's end or has it reach in. (Where two touch only
/// along an edge, the open air past it counts in: a little over half.)
#[test]
fn smoke_is_dense_in_the_corners_between_mesh_walls() {
    for (thick, on, into, least) in [
        (0.3, 0.3, 0.0, 0.95),
        (0.6, 0.6, 0.0, 0.95),
        (0.9, 0.3, 0.0, 0.95),
        (0.9, 0.9, 0.3, 0.95),
        (0.3, 0.0, 0.0, 0.5),
        (0.9, 0.0, 0.0, 0.5),
    ] {
        let (lo, hi) = (Vec3::new(-1.8, 0.0, -1.5), Vec3::new(1.5, 2.4, 1.8));
        let (x, z) = (Vec3::X, Vec3::Z);
        let mut tris = cuboid(lo - Vec3::new(1.2, 0.6, 1.2), hi.with_y(0.0) + x + z, true);
        // The walls across x run on past the others by `on`, and those reach
        // into them by `into`.
        for (a, b) in [
            (lo - x * thick - z * on, hi.with_x(lo.x) + z * on),
            (lo.with_x(hi.x) - z * on, hi + x * thick + z * on),
            (lo - z * thick - x * into, hi.with_z(lo.z) + x * into),
            (lo.with_z(hi.z) - x * into, hi + z * thick + x * into),
        ] {
            tris.extend(cuboid(a, b, true));
        }
        let level = VoxelObstacles::from_triangles(&tris, 0.3, 0.9, UpAxis::Y);
        let mut smokes = Smokes::new(config(), &level);
        smokes.pop(CloudSpec::new(Vec3::new(0.0, 0.05, 0.1), 0, 7, Style::Volumetric).with_volume(60.0));
        let view = smokes.view(5 * 128);
        for corner in 0..4 {
            let up = |off: f32| {
                let x = if corner % 2 == 0 { lo.x + off } else { hi.x - off };
                let z = if corner / 2 == 0 { lo.z + off } else { hi.z - off };
                view.occlusion(Vec3::new(x, 0.3, z), Vec3::new(x, 2.1, z))
            };
            let (near, inside) = (up(0.01), up(0.31));
            assert!(
                inside > 1.0 && near > least * inside,
                "corner {corner}, walls {thick} m thick that run on by {on} and reach in by {into}: {near} m of cloud 1 cm off both, {inside} m further in"
            );
        }
    }
}

/// Cloud grids lie on the world voxel lattice (multiples of the voxel size
/// from the origin, in the caller's units and frame), so with the tuning's
/// voxel size every cloud voxel is exactly one cell of a `VoxelObstacles`,
/// which asked its source level the same questions when it was built: the
/// clouds come out identical, padding against walls included. In metres,
/// and in Z-up inches.
#[test]
fn voxelised_level_gives_the_same_clouds_as_its_source() {
    let mut padded = 0;
    for units in [Units::METRES_Y_UP, common::z_up_inches()] {
        let config = Config::new(units, 128.0);
        let source = common::level_in(units);
        let (a, b) = (
            units.from_internal(Vec3::new(-30.0, -2.0, -30.0)),
            units.from_internal(Vec3::new(30.0, 10.0, 30.0)),
        );
        let voxels = VoxelObstacles::from_level(a.min(b), a.max(b), config.tuning.voxel_size, &source);
        for (i, (origin, seed)) in common::pops().into_iter().enumerate() {
            let style = [Style::Volumetric, Style::Faceted, Style::Crystal][i % 3];
            let spec = CloudSpec::new(units.from_internal(origin), 0, seed, style);
            let direct = fill_cloud(&config, &spec, &source);
            let voxelised = fill_cloud(&config, &spec, &voxels);
            assert!(
                direct == voxelised,
                "{units:?}: cloud {i} differs with the voxelised level"
            );
            padded += direct
                .grid
                .occupancy
                .iter()
                .filter(|&&o| o == grid::occupancy::PADDED)
                .count();
        }
    }
    // The test level's walls clip voxels, so this compared padded clouds.
    assert!(padded > 50, "only {padded} padded voxels");
}

/// Boxes made of surfaces, as meshes are. A voxel that none of them passes
/// through is open, inside a box too, and the level says which are inside,
/// wherever it is asked.
struct Shells(Vec<ObstacleBox>);

impl Level for Shells {
    fn is_blocked(&self, c: Vec3, half: f32) -> bool {
        self.0.iter().any(|b| {
            let reached = (c + half).cmpgt(b.min).all() && (c - half).cmplt(b.max).all();
            let within = (c - half).cmpgt(b.min).all() && (c + half).cmplt(b.max).all();
            reached && !within
        })
    }

    fn is_inside(&self, p: Vec3) -> bool {
        self.0.iter().any(|b| p.cmpgt(b.min).all() && p.cmplt(b.max).all())
    }

    fn ray_hit(&self, _: Vec3, _: Vec3, _: f32) -> bool {
        false
    }
}

/// A box given in metres, Y up, in the caller's units.
fn obstacle(units: Units, lo: Vec3, hi: Vec3) -> ObstacleBox {
    let (a, b) = (units.from_internal(lo), units.from_internal(hi));
    ObstacleBox {
        min: a.min(b),
        max: a.max(b),
    }
}

/// So many cubic metres in the caller's units.
fn volume(units: Units, cubic_metres: f32) -> f32 {
    let m = units.metres_per_unit;
    cubic_metres / (m * m * m)
}

/// The middles of the open voxels that 10 m³ of smoke fills, from `pop`, or
/// along a line from there to `end`. All in metres, Y up.
fn smoke<L: Level>(units: Units, level: &L, pop: Vec3, end: Option<Vec3>, style: Style) -> Vec<Vec3> {
    let source = end.map_or(CloudSource::Point, |end| CloudSource::Line {
        end: units.from_internal(end),
    });
    let spec = CloudSpec::new(units.from_internal(pop), 0, 7, style)
        .with_volume(volume(units, 10.0))
        .with_source(source);
    let grid = fill_cloud(&Config::new(units, 128.0), &spec, level).grid;
    (0..grid.distance.len())
        .filter(|&i| grid.distance[i] != grid::EMPTY_VOXEL && grid.occupancy[i] == grid::occupancy::OPEN)
        .map(|i| {
            let (i, d) = (i as u32, grid.dims);
            let cell = UVec3::new(i % d.x, (i / d.x) % d.y, i / (d.x * d.y));
            grid.min + (cell.as_vec3() + 0.5) * grid.voxel_size
        })
        .collect()
}

/// 10 m³ of smoke popped at `pop`: how many voxels it fills, and the middles
/// of those that aren't where they should be. All in metres, Y up.
fn astray<L: Level>(units: Units, level: &L, pop: Vec3, style: Style, ok: impl Fn(Vec3) -> bool) -> (u32, Vec<Vec3>) {
    let smoke = smoke(units, level, pop, None, style);
    (smoke.len() as u32, smoke.into_iter().filter(|&c| !ok(c)).collect())
}

const STYLES: [Style; 3] = [Style::Volumetric, Style::Faceted, Style::Crystal];

/// Smoke popped right against a wall, as from a grenade that came to rest
/// there, fills the grenade's own side of it: not the far side, nor the
/// hollow inside of a mesh, nor what lies under the floor. Walls and floors as
/// boxes, as meshes and voxelised from another level, on and off the
/// lattice, and corners of two walls. (Walls thinner than half a voxel don't
/// always tell the two sides apart.)
#[test]
fn smoke_starts_on_its_own_side_of_a_wall() {
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0001);
    for i in 0..720 {
        let units = [Units::METRES_Y_UP, common::z_up_inches()][i % 2];
        let thick = [0.2, 0.3, 0.4, 0.6, 1.0][i % 5];
        let corner = i % 4 == 3;
        // The faces of the wall, of the floor and of the corner's other wall.
        let mut face = rng.point(Vec3::ZERO, Vec3::splat(0.3));
        if i % 9 == 0 {
            face = Vec3::ZERO;
        }
        let floor = [0.1, 0.5][i / 2 % 2];
        let mut boxes = vec![
            (
                Vec3::new(face.x - thick, face.y - floor, -4.0),
                Vec3::new(face.x, 4.0, 4.0),
            ),
            (Vec3::new(-4.0, face.y - floor, -4.0), Vec3::new(4.0, face.y, 4.0)),
        ];
        // Its middle at least a small grenade's radius off them.
        let near = |rng: &mut common::Rng| if i % 7 == 0 { 0.02 } else { rng.range(0.02, 0.3) };
        let mut pop = face + Vec3::new(near(&mut rng), rng.range(0.0, 0.1), rng.range(0.4, 1.0));
        if corner {
            boxes.push((
                Vec3::new(-4.0, face.y - floor, face.z - thick),
                Vec3::new(4.0, 4.0, face.z),
            ));
            pop.z = face.z + near(&mut rng);
        }
        // Facing every way.
        let turn = i / 8 % 4;
        let turned = |v: Vec3| (0..turn).fold(v, |v, _| Vec3::new(v.z, v.y, -v.x));
        let boxes: Vec<ObstacleBox> = boxes
            .iter()
            .map(|&(lo, hi)| {
                let (a, b) = (turned(lo), turned(hi));
                obstacle(units, a.min(b), a.max(b))
            })
            .collect();
        let ok = |c: Vec3| {
            // Back to where the wall faces +x.
            let c = (0..(4 - turn) % 4).fold(c, |v, _| Vec3::new(v.z, v.y, -v.x));
            c.x > face.x - 0.03 && c.y > face.y - 0.03 && (!corner || c.z > face.z - 0.03)
        };
        let v = Config::new(units, 128.0).tuning.voxel_size;
        let reach = Vec3::splat(5.0 / units.metres_per_unit);
        let (style, pop) = (STYLES[i % 3], turned(pop));
        let made = match i / 3 % 3 {
            0 => astray(units, &BoxObstacles { boxes, ground: None }, pop, style, ok),
            1 => {
                let tris: Vec<_> = boxes.iter().flat_map(|b| cuboid(b.min, b.max, true)).collect();
                let level = VoxelObstacles::from_triangles(&tris, v, v, units.up);
                astray(units, &level, pop, style, ok)
            }
            _ => {
                let level = VoxelObstacles::from_level(-reach, reach, v, &Shells(boxes));
                astray(units, &level, pop, style, ok)
            }
        };
        assert!(
            made.0 >= 370 && made.1.is_empty(),
            "case {i}, {units:?}: a wall {thick} m thick, faces at {face}, popped at {pop}: {} voxels of smoke, {} of them astray, one at {:?}",
            made.0,
            made.1.len(),
            made.1.first()
        );
    }
}

/// Under a terrain, a single sheet that faces up, everything counts as inside:
/// a cellar as well as the walls around it. A smoke popped in the cellar fills
/// it all the same, against its walls too. (Up to three voxels thick, that is:
/// the middle of a thicker one is as far from any surface as the middle of a
/// room.)
#[test]
fn smoke_popped_in_a_cellar_stays_there() {
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0002);
    for i in 0..120 {
        let thick = [0.3, 0.6, 0.9][i % 3];
        let lo = rng.point(Vec3::splat(-0.3), Vec3::ZERO) - Vec3::new(1.5, 0.0, 1.5);
        let hi = lo + Vec3::new(3.0, 2.4, 3.0);
        let mut tris = cuboid(lo - thick, hi + thick, true);
        tris.extend(cuboid(lo, hi, false));
        let corner = |x: f32, z: f32| Vec3::new(5.0 * x, hi.y + thick + 0.5, 5.0 * z);
        let (a, b, c, d) = (
            corner(-1.0, -1.0),
            corner(-1.0, 1.0),
            corner(1.0, 1.0),
            corner(1.0, -1.0),
        );
        tris.extend([[a, b, c], [a, c, d]]);
        let level = VoxelObstacles::from_triangles(&tris, 0.3, 0.6, UpAxis::Y);
        let off = if i % 2 == 0 { 0.3 } else { 1.5 };
        let pop = Vec3::new(
            if i % 4 < 2 {
                lo.x + rng.range(0.02, off)
            } else {
                hi.x - rng.range(0.02, off)
            },
            lo.y + rng.range(0.0, 0.1),
            rng.range(lo.z + 0.1, hi.z - 0.1),
        );
        let ok = |c: Vec3| c.cmpgt(lo - 0.03).all() && c.cmplt(hi + 0.03).all();
        let (filled, astray) = astray(Units::METRES_Y_UP, &level, pop, STYLES[i / 2 % 3], ok);
        assert!(
            filled >= 370 && astray.is_empty(),
            "a cellar from {lo} to {hi}, its walls {thick} m thick, popped at {pop}: {filled} voxels of smoke, {} of them astray, one at {:?}",
            astray.len(),
            astray.first()
        );
    }
}

/// A room in a hillside, from `lo` to `hi`, with a front wall `front` metres
/// thick towards +x. The terrain goes over it and down to the ground before
/// it.
fn bunker(lo: Vec3, hi: Vec3, front: f32) -> Vec<[Vec3; 3]> {
    // Its floor, roof, back, sides and front.
    let (from, to) = (lo - 0.4, Vec3::new(hi.x + front, hi.y + 0.4, hi.z + 0.4));
    let mut tris: Vec<_> = [
        (from, to.with_y(lo.y)),
        (from.with_y(hi.y), to),
        (from, to.with_x(lo.x)),
        (from, to.with_z(lo.z)),
        (from.with_z(hi.z), to),
        (from.with_x(hi.x), to),
    ]
    .into_iter()
    .flat_map(|(a, b)| cuboid(a, b, true))
    .collect();
    // The hill: over the roof, down inside the front wall, and on as the
    // ground before it.
    let (top, ground, face) = (hi.y + 0.8, lo.y - 0.05, hi.x + 0.8 * front);
    let ridge = [(-5.0, top), (face - 0.05, top), (face, ground), (5.0, ground)];
    for step in ridge.windows(2) {
        let corner = |(x, y): (f32, f32), z: f32| Vec3::new(x, y, z);
        let (a, b, c, d) = (
            corner(step[0], -5.0),
            corner(step[0], 5.0),
            corner(step[1], 5.0),
            corner(step[1], -5.0),
        );
        tris.extend([[a, b, c], [a, c, d]]);
    }
    tris
}

/// A bunker in a hillside is such a room too, but past its front wall lies
/// open air, which counts as outside. Smoke popped against the front wall
/// stays in the bunker.
#[test]
fn smoke_popped_in_a_bunker_stays_there() {
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0006);
    for i in 0..120 {
        let front = [0.3, 0.6][i % 2];
        let mut lo = rng.point(Vec3::ZERO, Vec3::splat(0.3)) - Vec3::new(1.5, 0.0, 1.5);
        if i % 5 == 0 {
            lo.y = 0.0;
        }
        let hi = lo + Vec3::new(3.0, 2.4, 3.0);
        let tris = bunker(lo, hi, front);
        let level = VoxelObstacles::from_triangles(&tris, 0.3, 0.6, UpAxis::Y);
        let off = if i % 4 < 2 { 0.3 } else { 1.0 };
        let pop = Vec3::new(
            hi.x - rng.range(0.02, off),
            lo.y + rng.range(0.0, 0.1),
            rng.range(lo.z + 0.5, hi.z - 0.5),
        );
        let ok = |c: Vec3| c.cmpgt(lo - 0.03).all() && c.cmplt(hi + 0.03).all();
        let (filled, astray) = astray(Units::METRES_Y_UP, &level, pop, STYLES[i / 4 % 3], ok);
        assert!(
            filled >= 370 && astray.is_empty(),
            "a bunker from {lo} to {hi}, its front wall {front} m thick, popped at {pop}: {filled} voxels of smoke, {} of them astray, one at {:?}",
            astray.len(),
            astray.first()
        );
    }
}

/// In a gap between a wall and a crate that's narrower than a voxel, no voxel
/// may be open. The smoke of a grenade that dropped into it comes out of it.
#[test]
fn smoke_popped_in_a_narrow_gap_comes_out() {
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0003);
    for i in 0..60 {
        let face = rng.point(Vec3::ZERO, Vec3::splat(0.3));
        let gap = rng.range(0.1, 0.25);
        let boxes = vec![
            obstacle(
                Units::METRES_Y_UP,
                Vec3::new(face.x - 0.6, face.y - 0.5, -4.0),
                Vec3::new(face.x, 4.0, 4.0),
            ),
            obstacle(
                Units::METRES_Y_UP,
                Vec3::new(face.x + gap, face.y, -0.4),
                Vec3::new(face.x + gap + 0.8, face.y + 0.8, 0.4),
            ),
            obstacle(
                Units::METRES_Y_UP,
                Vec3::new(-4.0, face.y - 0.5, -4.0),
                Vec3::new(4.0, face.y, 4.0),
            ),
        ];
        let walls = boxes.clone();
        let ok = |c: Vec3| {
            !walls
                .iter()
                .any(|b| c.cmpgt(b.min + 0.03).all() && c.cmplt(b.max - 0.03).all())
        };
        let pop = face.with_z(0.0) + Vec3::new(rng.range(0.02, gap - 0.02), rng.range(0.0, 0.1), rng.range(-0.3, 0.3));
        let made = if i % 2 == 0 {
            astray(
                Units::METRES_Y_UP,
                &BoxObstacles { boxes, ground: None },
                pop,
                STYLES[i / 2 % 3],
                ok,
            )
        } else {
            let tris: Vec<_> = boxes.iter().flat_map(|b| cuboid(b.min, b.max, true)).collect();
            let level = VoxelObstacles::from_triangles(&tris, 0.3, 0.6, UpAxis::Y);
            astray(Units::METRES_Y_UP, &level, pop, STYLES[i / 2 % 3], ok)
        };
        assert!(
            made.0 >= 370 && made.1.is_empty(),
            "a gap of {gap} m at {face}, popped at {pop}: {} voxels of smoke, {} of them astray",
            made.0,
            made.1.len()
        );
    }
}

/// A smoke wall from `a` to `b`, which lies `deep` metres under the ground:
/// all of its smoke is where it should be, and there is some over every point
/// of the line that should have any.
fn check_smoke_wall<L: Level>(
    units: Units,
    level: &L,
    [a, b]: [Vec3; 2],
    deep: f32,
    style: Style,
    ok: impl Fn(Vec3) -> bool,
) {
    let smoke = smoke(units, level, a, Some(b), style);
    let astray = smoke.iter().filter(|&&c| !ok(c)).count();
    assert!(
        smoke.len() >= 370 && astray == 0,
        "{units:?}, a line from {a} to {b}: {} voxels of smoke, {astray} of them astray",
        smoke.len()
    );
    let points = (a.distance(b) / 0.3).ceil() as i32;
    for p in (0..=points).map(|i| a.lerp(b, i as f32 / points as f32) + deep * Vec3::Y) {
        let over = |c: &Vec3| (c.xz() - p.xz()).length() < 0.45 && (-0.1..1.0).contains(&(c.y - p.y));
        assert!(
            !ok(p) || smoke.iter().any(over),
            "{units:?}, a line from {a} to {b}: no smoke at {p}"
        );
    }
}

/// A smoke wall can lie right on the ground, whatever its height on the
/// lattice, and on a slope. The floor reaches into the voxels it lies in, so
/// none of them may be open.
#[test]
fn smoke_walls_stand_on_any_ground() {
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0007);
    for i in 0..240 {
        let units = [Units::METRES_Y_UP, common::z_up_inches()][i / 4 % 2];
        let v = Config::new(units, 128.0).tuning.voxel_size;
        let style = STYLES[i / 8 % 3];
        let height = if i % 9 == 0 { 0.0 } else { rng.range(0.0, 0.3) };
        let slope = if i % 4 == 3 {
            Vec3::new(rng.range(-0.4, 0.4), 0.0, rng.range(-0.4, 0.4))
        } else {
            Vec3::ZERO
        };
        let ground = |p: Vec3| height + p.dot(slope);
        // Somewhere on it, up to 10 cm over it.
        let (from, along) = (
            rng.point(Vec3::splat(-0.3), Vec3::splat(0.3)),
            rng.point(Vec3::splat(-1.0), Vec3::ONE),
        );
        let along = along.with_y(0.0).normalize() * rng.range(1.5, 3.0);
        let up = if i % 5 == 0 { 0.0 } else { rng.range(0.0, 0.1) };
        let line = [from - along, from + along].map(|p| p.with_y(ground(p) + up));
        let ok = |c: Vec3| c.y > ground(c) - 0.05;
        let floor = obstacle(units, Vec3::new(-6.0, height - 0.6, -6.0), Vec3::new(6.0, height, 6.0));
        if i % 4 == 0 {
            let level = BoxObstacles {
                boxes: vec![floor],
                ground: None,
            };
            check_smoke_wall(units, &level, line, 0.0, style, ok);
            continue;
        }
        let tris = if i % 4 == 1 {
            cuboid(floor.min, floor.max, true)
        } else {
            // A terrain: a single sheet that faces up.
            let [a, b, c, d] = [(-6.0, -6.0), (-6.0, 6.0), (6.0, 6.0), (6.0, -6.0)].map(|(x, z)| {
                let p = Vec3::new(x, 0.0, z);
                units.from_internal(p.with_y(ground(p)))
            });
            vec![[a, b, c], [a, c, d]]
        };
        let level = VoxelObstacles::from_triangles(&tris, v, v, units.up);
        check_smoke_wall(units, &level, line, 0.0, style, ok);
    }
}

/// Along the foot of a wall, all the voxels a smoke wall lies in and those
/// above them may be solid. It stands on its own side of the wall then, and
/// one that starts inside a wall and comes out leaves no smoke behind it.
#[test]
fn smoke_walls_stay_on_their_side_of_a_wall() {
    let units = Units::METRES_Y_UP;
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0008);
    for i in 0..120 {
        let thick = [0.2, 0.3, 0.6][i % 3];
        let style = STYLES[i / 6 % 3];
        let face = rng.point(Vec3::ZERO, Vec3::splat(0.3));
        let low = face.y - 0.5;
        let boxes = vec![
            obstacle(units, Vec3::new(face.x - thick, low, -8.0), Vec3::new(face.x, 4.0, 8.0)),
            obstacle(units, Vec3::new(-8.0, low, -8.0), Vec3::new(8.0, face.y, 8.0)),
        ];
        let ok = |c: Vec3| c.x > face.x - 0.03 && c.y > face.y - 0.03;
        let (x, y, long) = (rng.range(0.02, 0.3), rng.range(0.0, 0.1), rng.range(3.0, 6.0));
        let mut lines = vec![[Vec3::new(x, y, -0.5 * long), Vec3::new(x, y, 0.5 * long)]];
        if thick < 0.5 {
            let inside = -thick * rng.range(0.5, 1.0);
            lines.push([Vec3::new(inside, y, 0.0), Vec3::new(long, y, 0.5)]);
        }
        for line in lines.into_iter().map(|line| line.map(|p| face + p)) {
            if i % 2 == 0 {
                let boxes = boxes.clone();
                check_smoke_wall(units, &BoxObstacles { boxes, ground: None }, line, 0.0, style, ok);
            } else {
                let tris: Vec<_> = boxes.iter().flat_map(|b| cuboid(b.min, b.max, true)).collect();
                let level = VoxelObstacles::from_triangles(&tris, 0.3, 0.6, UpAxis::Y);
                check_smoke_wall(units, &level, line, 0.0, style, ok);
            }
        }
    }
}

/// Only the surface of a terrain is solid, or of a floor or a crate made of a
/// mesh. Smoke popped up to a voxel under it comes up all the same, as it does
/// from a floor that's a box: from grenades and along smoke walls, on slopes too.
#[test]
fn smoke_popped_just_under_the_ground_comes_up() {
    let mut rng = common::Rng(0x0dd5_1de5_0f00_000d);
    for i in 0..320 {
        let units = [Units::METRES_Y_UP, common::z_up_inches()][i / 4 % 2];
        let v = Config::new(units, 128.0).tuning.voxel_size;
        let style = STYLES[i / 8 % 3];
        let height = if i % 9 == 0 { 0.0 } else { rng.range(0.0, 0.3) };
        let steep = if i % 4 < 2 { 0.8 } else { 0.0 };
        let slope = Vec3::new(rng.range(-steep, steep), 0.0, rng.range(-steep, steep));
        let ground = |p: Vec3| height + p.dot(slope);
        let floor = Vec3::new(6.0, 0.0, 6.0);
        // The top of a crate, or of what it stands on.
        let half = Vec3::new(rng.range(0.4, 1.0), 0.0, rng.range(0.4, 1.0));
        let foot = height - rng.range(0.6, 1.5);
        let tris = match i % 4 {
            0 | 1 => {
                // A terrain: a single sheet that faces up.
                let [a, b, c, d] = [(-6.0, -6.0), (-6.0, 6.0), (6.0, 6.0), (6.0, -6.0)].map(|(x, z)| {
                    let p = Vec3::new(x, 0.0, z);
                    p.with_y(ground(p))
                });
                vec![[a, b, c], [a, c, d]]
            }
            2 => cuboid(-floor.with_y(0.6 - height), floor.with_y(height), true),
            _ => {
                let mut tris = cuboid(-floor.with_y(0.5 - foot), floor.with_y(foot), true);
                tris.extend(cuboid(-half.with_y(-foot), half.with_y(height), true));
                tris
            }
        };
        let level: Box<dyn Level> = if i % 4 == 2 && i / 16 % 2 == 0 {
            let boxes = vec![obstacle(units, -floor.with_y(0.6 - height), floor.with_y(height))];
            Box::new(BoxObstacles { boxes, ground: None })
        } else {
            let tris: Vec<_> = tris.iter().map(|t| t.map(|p| units.from_internal(p))).collect();
            Box::new(VoxelObstacles::from_triangles(&tris, v, v, units.up))
        };
        let on_crate = i % 4 == 3;
        let ok = |c: Vec3| {
            if on_crate {
                c.y > foot - 0.03 && !(c.y < height - 0.03 && c.xz().abs().cmplt(half.xz() - 0.03).all())
            } else {
                c.y > ground(c) - 0.05
            }
        };
        let deep = if i % 5 == 0 { 0.3 } else { rng.range(0.0, 0.3) };
        let at = rng.point(-0.8 * half, 0.8 * half);
        let pop = at.with_y(ground(at) - deep);
        let (filled, lost) = astray(units, &level, pop, style, ok);
        assert!(
            filled >= 370 && lost.is_empty(),
            "case {i}: {units:?}, ground at {height}, slope {slope}, popped {deep} m under it at {pop}: {filled} voxels of smoke, {} of them astray, one at {:?}",
            lost.len(),
            lost.first()
        );
        if !on_crate {
            let along = rng.point(Vec3::splat(-1.0), Vec3::ONE).with_y(0.0).normalize();
            // Not so far down a slope that it leaves the fill's grid.
            let along = along * rng.range(1.5, 3.0).min(1.8 / along.dot(slope).abs());
            let line = [at - along, at + along].map(|p| p.with_y(ground(p) - deep));
            check_smoke_wall(units, &level, line, deep, style, ok);
        }
    }
}

/// Smoke popped in the voxel under that of a ceiling stays in the room, however
/// thin the roof. In one under a terrain too, if the roof with the soil on it is
/// a voxel thick, though all the air there counts as inside, as the soil does.
#[test]
fn smoke_popped_under_a_low_ceiling_stays_there() {
    let units = Units::METRES_Y_UP;
    let mut rng = common::Rng(0x0dd5_1de5_0f00_000e);
    for i in 0..180 {
        let lo = rng.point(Vec3::ZERO, Vec3::splat(0.3)) - Vec3::new(2.5, 0.0, 2.5);
        // The bottom of the ceiling's voxel, and of the one under it.
        let ceiling = 0.3 * [4.0, 5.0, 8.0][i / 9 % 3];
        let hi = (lo + 5.0).with_y(ceiling + rng.range(0.02, 0.28));
        let pop = rng.point(lo + 0.4, hi - 0.4).with_y(ceiling - rng.range(0.01, 0.29));
        let under_terrain = i % 3 == 1;
        let roof = rng.range(if under_terrain { 0.31 } else { 0.1 }, 0.7);
        let ok = |c: Vec3| c.cmpgt(lo - 0.03).all() && c.cmplt(hi + 0.03).all();
        let style = STYLES[i / 3 % 3];
        let (outer_lo, outer_hi) = (lo - 0.4, (hi + 0.4).with_y(hi.y + roof));
        let (filled, lost) = if i % 3 == 0 {
            let level = BoxObstacles {
                boxes: [
                    (outer_lo, outer_hi.with_y(lo.y)),
                    (outer_lo.with_y(hi.y), outer_hi),
                    (outer_lo, outer_hi.with_x(lo.x)),
                    (outer_lo.with_x(hi.x), outer_hi),
                    (outer_lo, outer_hi.with_z(lo.z)),
                    (outer_lo.with_z(hi.z), outer_hi),
                ]
                .map(|(lo, hi)| obstacle(units, lo, hi))
                .into(),
                ground: None,
            };
            astray(units, &level, pop, style, ok)
        } else {
            let mut tris = cuboid(outer_lo, outer_hi, true);
            tris.extend(cuboid(lo, hi, false));
            if under_terrain {
                // The terrain right on the roof, or some way over it.
                let top = outer_hi.y + if i % 2 == 0 { 0.0 } else { rng.range(0.0, 0.5) };
                let [a, b, c, d] =
                    [(-6.0, -6.0), (-6.0, 6.0), (6.0, 6.0), (6.0, -6.0)].map(|(x, z)| Vec3::new(x, top, z));
                tris.extend([[a, b, c], [a, c, d]]);
            }
            let level = VoxelObstacles::from_triangles(&tris, 0.3, 0.6, UpAxis::Y);
            astray(units, &level, pop, style, ok)
        };
        assert!(
            filled >= 370 && lost.is_empty(),
            "case {i}: a room from {lo} to {hi}, its roof {roof} m thick, popped at {pop}: {filled} voxels of smoke, {} of them astray, one at {:?}",
            lost.len(),
            lost.first()
        );
    }
}

/// Smoke popped against walls, or somewhere inside them, starts at the same
/// voxel with a voxelised level as with its source, also where the source
/// knows more than the voxels do: these only say what's inside beside solid
/// voxels, so nothing else may be asked.
#[test]
fn voxelised_level_starts_smoke_where_its_source_does() {
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0004);
    for units in [Units::METRES_Y_UP, common::z_up_inches()] {
        let config = Config::new(units, 128.0);
        for i in 0..150 {
            let at = rng.point(Vec3::ZERO, Vec3::splat(0.3));
            let size = rng.point(Vec3::splat(0.1), Vec3::splat(3.0));
            let source = Shells(vec![
                obstacle(units, at, at + size),
                obstacle(units, at - Vec3::new(4.0, 0.5, 4.0), at + Vec3::new(4.0, 0.0, 4.0)),
            ]);
            let reach = Vec3::splat(8.0 / units.metres_per_unit);
            let voxels = VoxelObstacles::from_level(-reach, reach, config.tuning.voxel_size, &source);
            let pop = at + rng.point(Vec3::splat(-0.6), size + 0.6);
            let spec =
                CloudSpec::new(units.from_internal(pop), 0, i, STYLES[i as usize % 3]).with_volume(volume(units, 3.0));
            assert!(
                fill_cloud(&config, &spec, &source) == fill_cloud(&config, &spec, &voxels),
                "{units:?}: popped at {pop}, a box of {size} at {at}: the voxelised level gives another cloud"
            );
        }
    }
}

/// The same, with explosions that walls stop
/// (`HoleSettings::explosion_through_walls` off).
fn stopped_by_walls(mut config: Config) -> Config {
    if let Some(holes) = &mut config.tuning.holes {
        holes.explosion_through_walls = false;
    }
    config
}

/// How much cloud lies on each of a few dozen lines through where the test
/// level's smokes hang, to the bit.
fn amounts<L: Level>(smokes: &mut Smokes<L>, units: Units, tick: u64) -> Vec<u32> {
    let mut rng = common::Rng(0x0bad_cafe_1234_5678);
    let (lo, hi) = (Vec3::new(-16.0, 0.1, -10.0), Vec3::new(16.0, 4.0, 16.0));
    let mut point = || units.from_internal(rng.point(lo, hi));
    let lines: Vec<_> = (0..64).map(|_| (point(), point())).collect();
    let view = smokes.view(tick);
    lines.iter().map(|&(a, b)| view.occlusion(a, b).to_bits()).collect()
}

/// With `explosion_through_walls` off, an explosion clears a smoke it has a
/// straight line to just as it does without the setting, and leaves one
/// behind a wall or a roof just as it was. In every look.
#[test]
fn explosions_leave_smokes_behind_walls_alone() {
    let (tick, blast) = (5 * 128, 4 * 128 + 64);
    for style in [Style::Volumetric, Style::Faceted, Style::Crystal] {
        let after = |config: Config, explosion: Option<Vec3>, crisp: bool| {
            let mut smokes = Smokes::new(config, common::level());
            // Inside the room behind the doorway.
            smokes.pop(CloudSpec::new(Vec3::new(3.0, 0.0, 9.0), 0, 5, style));
            if let Some(at) = explosion {
                let radius = Some(8.0);
                if crisp {
                    smokes.crisp_explosion(at, radius, blast);
                } else {
                    smokes.explosion(at, radius, blast);
                }
            }
            amounts(&mut smokes, Units::METRES_Y_UP, tick)
        };
        let calm = after(config(), None, false);
        for (place, at, stopped) in [
            ("inside the room", Vec3::new(-3.0, 0.1, 10.0), false),
            ("in front of the doorway", Vec3::new(0.0, 0.1, 3.0), false),
            ("past the back wall", Vec3::new(3.0, 0.1, 15.6), true),
            ("on the roof", Vec3::new(3.0, 4.4, 9.0), true),
            (
                "against the front wall, off to the side",
                Vec3::new(4.0, 0.1, 5.75),
                true,
            ),
        ] {
            for crisp in [false, true] {
                let through = after(config(), Some(at), crisp);
                assert!(through != calm, "{style:?}: a blast {place} does nothing");
                let with_walls = after(stopped_by_walls(config()), Some(at), crisp);
                assert!(
                    with_walls == if stopped { &calm } else { &through }.clone(),
                    "{style:?}: a blast {place}, crisp: {crisp}"
                );
            }
        }
    }
}

/// Whether an explosion at `at` with a radius of 4.5 m that walls can stop
/// clears 10 m³ of smoke popped at `pop`. In metres, Y up.
fn clears<L: Level>(units: Units, level: &L, pop: Vec3, at: Vec3, style: Style) -> bool {
    let mut smokes = Smokes::new(stopped_by_walls(Config::new(units, 128.0)), level);
    smokes.pop(CloudSpec::new(units.from_internal(pop), 0, 7, style).with_volume(volume(units, 10.0)));
    smokes.explosion(units.from_internal(at), Some(units.length_from_internal(4.5)), 500);
    let holes = smokes.view(520).clouds().next().map(|c| c.state.holes.len());
    holes.expect("no smoke") == 1
}

/// Boxes as they are, or with `kind` 1 as meshes, or with 2 voxelised from
/// another level made of surfaces.
fn made_of(units: Units, boxes: Vec<ObstacleBox>, kind: usize) -> Box<dyn Level> {
    let v = Config::new(units, 128.0).tuning.voxel_size;
    match kind {
        0 => Box::new(BoxObstacles { boxes, ground: None }),
        1 => {
            let tris: Vec<_> = boxes.iter().flat_map(|b| cuboid(b.min, b.max, true)).collect();
            Box::new(VoxelObstacles::from_triangles(&tris, v, v, units.up))
        }
        _ => {
            let reach = Vec3::splat(6.0 / units.metres_per_unit);
            Box::new(VoxelObstacles::from_level(-reach, reach, v, &Shells(boxes)))
        }
    }
}

/// An explosion right by a wall or on a floor clears the smoke on its own
/// side, and none on the other. The nearest open voxel may be inside the wall,
/// if that is made of surfaces, as meshes are.
#[test]
fn explosions_by_walls_and_floors_clear_the_smoke_on_their_side() {
    let mut rng = common::Rng(0x0dd5_1de5_0f00_0009);
    for i in 0..720 {
        let units = [Units::METRES_Y_UP, common::z_up_inches()][i % 2];
        let thick = [0.2, 0.3, 0.4, 0.6, 1.0][i % 5];
        let mut face = rng.point(Vec3::ZERO, Vec3::splat(0.3));
        if i % 9 == 0 {
            face = Vec3::ZERO;
        }
        let far = i / 4 % 2 == 1;
        let (boxes, at, pop) = if i % 4 == 3 {
            // An upper floor.
            let boxes = vec![(Vec3::new(-5.5, face.y - thick, -5.5), Vec3::new(5.5, face.y, 5.5))];
            let pop = Vec3::new(1.5, if far { -thick - 1.5 } else { 0.05 }, 1.0);
            (boxes, Vec3::Y * rng.range(0.0, 0.1), pop)
        } else {
            let boxes = vec![
                (
                    Vec3::new(face.x - thick, face.y - 0.5, -5.5),
                    Vec3::new(face.x, 5.5, 5.5),
                ),
                (Vec3::new(-5.5, face.y - 0.5, -5.5), Vec3::new(5.5, face.y, 5.5)),
            ];
            // A grenade at its foot, or a rocket that hit it.
            let at = if i % 4 == 0 {
                Vec3::new(rng.range(0.0, 0.05), rng.range(0.3, 1.5), 0.0)
            } else {
                Vec3::new(rng.range(0.02, 0.3), rng.range(0.0, 0.1), 0.0)
            };
            (boxes, at, Vec3::new(if far { -thick - 1.8 } else { 1.8 }, 0.05, 0.5))
        };
        // Facing every way.
        let turned = |v: Vec3| (0..i / 8 % 4).fold(v, |v, _| Vec3::new(v.z, v.y, -v.x));
        let boxes = boxes.iter().map(|&(lo, hi)| {
            let (a, b) = (turned(lo), turned(hi));
            obstacle(units, a.min(b), a.max(b))
        });
        let level = made_of(units, boxes.collect(), i / 3 % 3);
        let (at, pop) = (face + at, face + pop);
        assert_eq!(
            clears(units, &level, turned(pop), turned(at), STYLES[i / 7 % 3]),
            !far,
            "case {i}, {units:?}: {thick} m thick, faces at {face}, an explosion at {at}, smoke at {pop}"
        );
    }
}

/// The same on a terrain, flat or sloping, and at the foot of a boulder on
/// it (a box here, sunk into the ground).
#[test]
fn explosions_on_a_terrain_clear_the_smoke_there() {
    let units = Units::METRES_Y_UP;
    let mut rng = common::Rng(0x0dd5_1de5_0f00_000a);
    for i in 0..240 {
        let height = rng.range(0.0, 0.3);
        let boulder = i % 3 == 2;
        let steep = if boulder { 0.0 } else { 0.4 };
        let slope = Vec3::new(rng.range(-steep, steep), 0.0, rng.range(-steep, steep));
        let on = |p: Vec3, up: f32| p.with_y(height + p.dot(slope) + up);
        let [a, b, c, d] =
            [(-6.0, -6.0), (-6.0, 6.0), (6.0, 6.0), (6.0, -6.0)].map(|(x, z)| on(Vec3::new(x, 0.0, z), 0.0));
        let mut tris = vec![[a, b, c], [a, c, d]];
        let mut at = rng.point(Vec3::ZERO, Vec3::splat(0.3));
        if boulder {
            let (low, high) = (height - rng.range(0.2, 1.0), height + rng.range(0.5, 1.5));
            let size = rng.range(1.0, 3.0);
            tris.extend(cuboid(
                Vec3::new(at.x - size, low, -0.5 * size),
                Vec3::new(at.x, high, 0.5 * size),
                true,
            ));
            at.x += rng.range(0.02, 0.3);
        }
        let level = VoxelObstacles::from_triangles(&tris, 0.3, 0.6, UpAxis::Y);
        let (at, pop) = (on(at, rng.range(0.0, 0.1)), on(at + Vec3::new(1.8, 0.0, 0.7), 0.05));
        assert!(
            clears(units, &level, pop, at, STYLES[i % 7 % 3]),
            "case {i}: ground at {height}, slope {slope}, an explosion at {at}, smoke at {pop}"
        );
    }
}

/// What goes off may be an obstacle itself: a barrel or a crate less than
/// 90 cm wide clears the smoke round it from its middle. And in a cellar,
/// where everything counts as inside, an explosion by a wall clears the smoke
/// in the room and none on the ground above.
#[test]
fn explosions_in_barrels_and_cellars_clear_the_smoke_round_them() {
    let units = Units::METRES_Y_UP;
    let mut rng = common::Rng(0x0dd5_1de5_0f00_000b);
    for i in 0..240 {
        let corner = rng.point(Vec3::ZERO, Vec3::splat(0.3));
        let floor = (Vec3::new(-6.0, corner.y - 0.5, -6.0), Vec3::new(6.0, corner.y, 6.0));
        let size = Vec3::new(rng.range(0.3, 0.9), rng.range(0.4, 1.2), rng.range(0.3, 0.9));
        let mut tris = cuboid(floor.0, floor.1, true);
        tris.extend(cuboid(corner, corner + size, true));
        let level = VoxelObstacles::from_triangles(&tris, 0.3, 0.6, UpAxis::Y);
        // The smoke pours down round it from its top.
        let at = corner + 0.5 * size;
        let pop = at.with_y(corner.y + size.y + 0.05);
        assert!(
            clears(units, &level, pop, at, STYLES[i % 3]),
            "case {i}: a barrel of {size} at {corner}"
        );
    }
    for i in 0..240 {
        let thick = [0.3, 0.4, 0.6][i % 3];
        let lo = rng.point(Vec3::splat(-0.3), Vec3::ZERO) - Vec3::new(1.5, 0.0, 1.5);
        let hi = lo + Vec3::new(3.0, 2.4, 3.0);
        let ground = hi.y + thick + 0.5;
        let mut tris = cuboid(lo - thick, hi + thick, true);
        tris.extend(cuboid(lo, hi, false));
        let [a, b, c, d] = [(-6.0, -6.0), (-6.0, 6.0), (6.0, 6.0), (6.0, -6.0)].map(|(x, z)| Vec3::new(x, ground, z));
        tris.extend([[a, b, c], [a, c, d]]);
        let level = VoxelObstacles::from_triangles(&tris, 0.3, 0.6, UpAxis::Y);
        let mut at = rng.point(lo + Vec3::splat(0.4), hi - 0.4);
        let near = rng.range(0.02, 0.3);
        match i / 2 % 4 {
            0 => at.x = lo.x + near,
            1 => at.z = hi.z - near,
            2 => at.y = lo.y + near,
            _ => at.y = hi.y - near,
        }
        let above = i % 2 == 1;
        let pop = Vec3::new(0.0, if above { ground } else { lo.y } + 0.05, 0.0);
        assert_eq!(
            clears(units, &level, pop, at, STYLES[i / 6 % 3]),
            !above,
            "case {i}: a cellar from {lo} to {hi}, walls {thick} m thick, an explosion at {at}, smoke at {pop}"
        );
    }
}

/// By the front wall of a bunker, the open air that the level knows of is out
/// in front of it. An explosion there clears the smoke inside all the same,
/// and through a wall at least a voxel thick none outside.
#[test]
fn explosions_in_a_bunker_clear_the_smoke_there() {
    let mut rng = common::Rng(0x0dd5_1de5_0f00_000d);
    for i in 0..240 {
        let front = [0.2, 0.3, 0.6][i % 3];
        let lo = rng.point(Vec3::ZERO, Vec3::splat(0.3)) - Vec3::new(1.5, 0.0, 1.5);
        let hi = lo + Vec3::new(3.0, 2.4, 3.0);
        let level = VoxelObstacles::from_triangles(&bunker(lo, hi, front), 0.3, 0.6, UpAxis::Y);
        let outside = front > 0.25 && i % 2 == 1;
        let at = Vec3::new(
            hi.x - rng.range(0.02, 0.3),
            lo.y + rng.range(0.3, 1.5),
            rng.range(-1.0, 1.0),
        );
        let pop = Vec3::new(if outside { hi.x + front + 1.5 } else { lo.x + 1.0 }, lo.y + 0.05, 0.0);
        assert_eq!(
            clears(Units::METRES_Y_UP, &level, pop, at, STYLES[i / 6 % 3]),
            !outside,
            "case {i}: a bunker from {lo} to {hi}, its front wall {front} m thick, an explosion at {at}, smoke at {pop}"
        );
    }
}

/// An explosion against walls, or somewhere inside them, clears the same
/// smokes with a voxelised level as with its source, also where the source
/// knows more than the voxels do.
#[test]
fn voxelised_level_stops_the_explosions_its_source_does() {
    let mut rng = common::Rng(0x0dd5_1de5_0f00_000c);
    let mut cleared = 0;
    for units in [Units::METRES_Y_UP, common::z_up_inches()] {
        for i in 0..200 {
            let at = rng.point(Vec3::ZERO, Vec3::splat(0.3));
            let size = rng.point(Vec3::splat(0.1), Vec3::splat(3.0));
            let source = Shells(vec![
                obstacle(units, at, at + size),
                obstacle(units, at - Vec3::new(5.0, 0.5, 5.0), at + Vec3::new(5.0, 0.0, 5.0)),
            ]);
            let v = Config::new(units, 128.0).tuning.voxel_size;
            let reach = Vec3::splat(8.0 / units.metres_per_unit);
            let voxels = VoxelObstacles::from_level(-reach, reach, v, &source);
            let blast = at + rng.point(Vec3::splat(-0.4), size + 0.4);
            let pop = at + Vec3::new(-2.0, 0.05, rng.range(-1.0, 1.0));
            let style = STYLES[i % 3];
            let there = clears(units, &source, pop, blast, style);
            cleared += u32::from(there);
            assert_eq!(
                there,
                clears(units, &voxels, pop, blast, style),
                "{units:?}: an explosion at {blast}, smoke at {pop}, a box of {size} at {at}"
            );
        }
    }
    assert!((100..300).contains(&cleared), "{cleared} of 400 cleared the smoke");
}

/// An explosion that a wall stops takes none of a cloud's
/// `max_holes_per_cloud`: an older one that did reach it still counts.
#[test]
fn stopped_explosions_take_no_holes() {
    let after = |outside: bool| {
        let mut config = stopped_by_walls(config());
        config.tuning.max_holes_per_cloud = 2;
        let mut smokes = Smokes::new(config, common::level());
        smokes.pop(CloudSpec::new(Vec3::new(3.0, 0.0, 9.0), 0, 5, Style::Volumetric));
        smokes.explosion(Vec3::new(1.0, 0.5, 9.0), None, 500);
        for i in 0..5 * outside as u64 {
            smokes.explosion(Vec3::new(3.0, 0.1, 15.6), Some(8.0), 510 + i);
        }
        assert_eq!(smokes.view(560).clouds().next().map(|c| c.state.holes.len()), Some(1));
        amounts(&mut smokes, Units::METRES_Y_UP, 560)
    };
    assert_eq!(after(true), after(false));
}

/// Which explosions walls stop is the same for a level and the voxels made
/// from it, whatever order the world hears of clouds and explosions in, and
/// for a player who joins late. Some of them are stopped, and some aren't.
#[test]
fn walls_stop_the_same_explosions_everywhere() {
    for units in [Units::METRES_Y_UP, common::z_up_inches()] {
        let mut through = Config::new(units, 128.0);
        through.tuning.max_holes_per_cloud = 64;
        let config = stopped_by_walls(through.clone());
        let voxel_size = config.tuning.voxel_size;
        let level = common::level_in(units);
        let (a, b) = (
            units.from_internal(Vec3::new(-24.0, -2.0, -24.0)),
            units.from_internal(Vec3::new(24.0, 9.0, 24.0)),
        );
        let voxels = VoxelObstacles::from_level(a.min(b), a.max(b), voxel_size, &level);
        let specs: Vec<CloudSpec> = (common::pops().iter().enumerate())
            .map(|(i, &(origin, seed))| {
                let style = [Style::Volumetric, Style::Faceted, Style::Crystal][i % 3];
                CloudSpec::new(units.from_internal(origin), 3 * i as u64, seed, style)
            })
            .collect();
        let mut rng = common::Rng(0x00c0_ffee_5eed_0001);
        let explosions: Vec<(Vec3, f32, u64)> = (0..60)
            .map(|i| {
                let at = rng.point(Vec3::new(-16.0, 0.02, -10.0), Vec3::new(16.0, 4.6, 17.0));
                let radius = units.length_from_internal(rng.range(2.0, 14.0));
                (units.from_internal(at), radius, 200 + 9 * i)
            })
            .collect();
        // One hears of everything as it happens, on every tick; the other
        // joins at the end and hears of it all at once, backwards.
        let mut server = Smokes::new(config.clone(), &level);
        let mut client = Smokes::new(config, &voxels);
        let end = 200 + 9 * 60;
        for tick in 0..=end {
            for spec in specs.iter().filter(|s| s.pop_tick == tick) {
                server.pop(*spec);
            }
            for &(at, radius, _) in explosions.iter().filter(|e| e.2 == tick) {
                server.explosion(at, Some(radius), tick);
            }
            server.advance(tick);
            server.view(tick);
        }
        for &(at, radius, tick) in explosions.iter().rev() {
            client.explosion(at, Some(radius), tick);
        }
        for spec in specs.iter().rev() {
            client.pop(*spec);
        }
        let holes = |view: View| -> Vec<Vec<HoleShape>> { view.clouds().map(|c| c.state.holes.clone()).collect() };
        let there = holes(server.view(end));
        assert!(there == holes(client.view(end)), "{units:?}");
        assert_eq!(
            amounts(&mut server, units, end),
            amounts(&mut client, units, end),
            "{units:?}"
        );
        let mut without = Smokes::new(through, &level);
        for spec in &specs {
            without.pop(*spec);
        }
        for &(at, radius, tick) in &explosions {
            without.explosion(at, Some(radius), tick);
        }
        let count = |holes: Vec<Vec<HoleShape>>| holes.iter().map(Vec::len).sum::<usize>();
        let (near, reached) = (count(holes(without.view(end))), count(there));
        assert!(
            reached > near / 4 && reached < near * 3 / 4,
            "{units:?}: {reached} of the {near} explosions near a smoke reach it"
        );
    }
}
