// How shockwaves bend the light, at a quarter of the picture's resolution:
// one draw per wave, added up.
//
// A wave is a thin shell of squeezed air. It stands where the way out from
// the blast (`spread.rs`: each voxel holds how far it is by it) is as long as
// the wave has got by now, so it comes round corners and out of doorways.
// Light turns towards denser air, so a ray through the shell comes out
// pointing a little aside: most where it grazes the shell, which is why a
// wave shows as a ring.
//
// A ray jumps to the shell, steps through it, jumps to where it leaves on the
// far side and steps through again: a few dozen steps at most.

import package::shaders::smoke_common::{SmokeView, ray_aabb};

// `render/shockwave.rs`: `GpuWave`.
struct Wave {
    // xyz: the grid's minimum corner, w: its voxel size (m)
    grid_min: vec4<f32>,
    // xyz: its voxels, w: how far out the wave gets in the open (m)
    grid_dims: vec4<f32>,
    // xyz: a box around all of its way, w: how far it has got, 0 to 1
    bounds_min: vec4<f32>,
    // w: how thick it is, as a share of how far it gets
    bounds_max: vec4<f32>,
    // xyz: the camera's right, w: how strongly the wave bends
    right: vec4<f32>,
    // xyz: the camera's up
    up: vec4<f32>,
}

@group(0) @binding(0) var<uniform> wave: Wave;
@group(0) @binding(1) var<uniform> view: SmokeView;
@if(MULTISAMPLED)
@group(0) @binding(2) var depth_texture: texture_depth_multisampled_2d;
@else
@group(0) @binding(2) var depth_texture: texture_depth_2d;
// Per voxel: how far it is by the way out, as a share of how far the wave
// gets; more than 1 where it never gets.
@group(0) @binding(3) var way: texture_3d<f32>;
@group(0) @binding(4) var linear_clamp: sampler;

// Where the shell starts and ends, in its own thicknesses: ahead of its
// crest, and behind it.
const AHEAD: f32 = 1.9;
const BEHIND: f32 = 3.6;
const MOST_STEPS: u32 = 48u;
// The most it moves the picture, in its own thicknesses: further, and the
// ring would show the picture twice. And as an angle, as it passes the camera.
const MOST: f32 = 1.3;
const WIDEST: f32 = 0.06;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32(index >> 1u), f32(index & 1u)) * 2.0;
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

fn far_at(p: vec3<f32>) -> f32 {
    let uvw = (p - wave.grid_min.xyz) / (wave.grid_min.w * wave.grid_dims.xyz);
    return textureSampleLevel(way, linear_clamp, uvw, 0.0).r;
}

// How squeezed the air is, `x` thicknesses behind the crest: sharply at the
// crest, then thinner than the air around it for a while.
fn squeezed_at(x: f32) -> f32 {
    return exp(-1.9 * x * x) - 0.42 * exp(-0.9 * (x - 1.9) * (x - 1.9));
}

// How much of that shows: its thin tail less than its crest.
fn shown(air: f32) -> f32 {
    return max(air, -0.3 * air);
}

// The way the wave is going at a point.
fn outwards(p: vec3<f32>) -> vec3<f32> {
    let e = wave.grid_min.w * 0.75;
    let g = vec3<f32>(
        far_at(p + vec3<f32>(e, 0.0, 0.0)) - far_at(p - vec3<f32>(e, 0.0, 0.0)),
        far_at(p + vec3<f32>(0.0, e, 0.0)) - far_at(p - vec3<f32>(0.0, e, 0.0)),
        far_at(p + vec3<f32>(0.0, 0.0, e)) - far_at(p - vec3<f32>(0.0, 0.0, e)));
    return g / max(length(g), 1e-5);
}

// The wave's near side, and its far side: a ray through it crosses it twice.
// xy: how far it moves the picture, right and up, as an angle, z: how much of
// the wave there is on the way, w: how far off that is (m), times how much, so
// that it filters and adds up right.
struct Bent {
    @location(0) near_side: vec4<f32>,
    @location(1) far_side: vec4<f32>,
}

@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> Bent {
    let divisor = view.march.w;
    let uv = position.xy * divisor / view.target_size.xy;
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let ro = view.camera_position.xyz;
    let near_point = view.world_from_clip * vec4<f32>(ndc, 1.0, 1.0);
    let rd = normalize(near_point.xyz / near_point.w - ro);
    // As far as the farthest pixel that reads this one: which of them have
    // something in front of the wave, `shock_bend.wesl` settles for each.
    var raw_depth = 1.0;
    let middle = vec2<i32>(position.xy * divisor);
    let last = vec2<i32>(view.target_size.xy) - vec2<i32>(1);
    for (var i = 0; i < 9; i++) {
        let at = clamp(middle + vec2<i32>(i % 3 - 1, i / 3 - 1) * i32(divisor), vec2<i32>(0), last);
        raw_depth = min(raw_depth, textureLoad(depth_texture, at + vec2<i32>(view.viewport.xy), 0));
    }
    var t_scene = 1e6;
    if (raw_depth > 0.0) {
        let scene = view.world_from_clip * vec4<f32>(ndc, raw_depth, 1.0);
        t_scene = dot(scene.xyz / scene.w - ro, rd);
    }
    let inv_rd = 1.0 / select(rd, vec3<f32>(1e-6), abs(rd) < vec3<f32>(1e-6));
    let hit = ray_aabb(ro, inv_rd, wave.bounds_min.xyz, wave.bounds_max.xyz);
    var t = max(hit.x, 0.0);
    let t_end = min(hit.y, t_scene);

    let front = wave.bounds_min.w;
    let thick = wave.bounds_max.w;
    let thick_m = thick * wave.grid_dims.w;
    var bend = array<vec2<f32>, 2>(vec2<f32>(0.0), vec2<f32>(0.0));
    // How far off each side is, times how much of it there is; and how much.
    var off = array<vec2<f32>, 2>(vec2<f32>(0.0), vec2<f32>(0.0));
    // Which side the ray is at: the far one, once it has been inside.
    var side = 0u;
    // The last point in the shell: how far behind the crest and how squeezed,
    // and how long the step from there was, or 0.
    var last_x = 0.0;
    var last_air = 0.0;
    var step = 0.0;
    for (var i = 0u; i < MOST_STEPS && t < t_end; i++) {
        let p = ro + rd * t;
        // How far behind the crest, in thicknesses.
        // Where it never gets is no nearer to it than where it gets to last.
        let x = (front - min(far_at(p), 1.05)) / thick;
        if (x < -AHEAD || x > BEHIND) {
            side = select(side, 1u, x > 0.0);
            let away = select(x - BEHIND, -AHEAD - x, x < 0.0);
            step = 0.0;
            t += (0.9 * away + 0.2) * thick_m;
            continue;
        }
        let air = squeezed_at(x);
        let n = outwards(p);
        let across = dot(rd, n);
        side = select(side, 1u, across > 0.0);
        if (step > 0.0) {
            // How fast it changes on the way from the last point: from what it
            // is at both ends, so that a whole crossing sums up right wherever
            // the points fall.
            let by = x - last_x;
            let middle = 0.5 * (x + last_x);
            let slope = select((squeezed_at(middle + 0.05) - squeezed_at(middle - 0.05)) * 10.0,
                (air - last_air) / by, abs(by) > 0.1);
            // The nearer what's behind is, the less it moves.
            let shows = clamp((t_scene - t) / (3.0 * thick_m), 0.0, 1.0) * step / thick_m;
            // `x` grows inwards: the pull is towards the densest air.
            bend[side] -= slope * shows * vec2<f32>(dot(n, wave.right.xyz), dot(n, wave.up.xyz));
            off[side] += 0.5 * (shown(air) + shown(last_air)) * shows * vec2<f32>(t, 1.0);
        }
        // Long steps where the ray runs along the shell, short ones across it.
        step = 0.4 * thick_m / max(abs(across), 0.2);
        last_x = x;
        last_air = air;
        t += step;
    }
    // Both sides together move it no further than `MOST`.
    let least = MOST * wave.right.w / (MOST + length(bend[0] + bend[1]));
    var bent: array<vec4<f32>, 2>;
    for (var i = 0; i < 2; i++) {
        let far = off[i].x / max(off[i].y, 1e-5);
        // As big as a thickness looks from here.
        let by = bend[i] * least * min(thick_m / max(far, 0.01), WIDEST);
        bent[i] = vec4<f32>(by, vec2<f32>(off[i].y, off[i].x) * wave.right.w);
    }
    return Bent(bent[0], bent[1]);
}
