// Reduced-resolution raymarch through one fire.
//
// A fire is a front that spreads out from where it was lit, over the way the
// flood fill found (`spread.rs`): each voxel holds how far the fire travels
// to it, so the fire stands wherever that is less than how far it has got by
// now; and the last corner it came round, so it flies on from there. The
// tiling noise pushes its surface in and out in lumps, and goes out with it,
// so the lumps swell as it does.
//
// How hard it's thrown (`force`) sets the rest. Burning fuel swells in round
// lumps that roll upwards and burn on. A high explosive's is all thrown out
// at once: the lumps are drawn out into streaks that race away from the
// middle and leave it empty, then the air stops them, they thin, and sink.
//
// Per pixel the ray first jumps through the clear air, by how far it is from
// the front, then steps through the fire. Fire is thick: most rays end
// within a few steps of its surface. Deep inside it is hot, its skin is
// cooler, and what has gone dark is smoke, lit by the sun and the sky.
//
// Neighbouring rays start at different shares of a step, so that its length
// shows as grain and not as bands. Where the fire's skin is many pixels deep,
// `fire_smooth.wesl` evens the grain out.
//
// It's laid over the smokes' picture, so a ray that found fire then goes back
// over the way there, and adds up the smoke that hides it.
//
// Everything follows from the fire's age, so nothing is kept from frame to
// frame.

import package::shaders::smoke_common::{
    SmokeGlobals, SmokeSlot, SmokeView, FLAG_AS_SHOWN, FLAG_EXACT_EDGES, STOPPED, STYLE_FACETED, farthest_depth,
    ray_aabb, interleaved_gradient_noise, remap, sstep
};

// `render/fire.rs`: `GpuFire`.
struct Fire {
    // xyz: the grid's minimum corner, w: its voxel size (m)
    grid_min: vec4<f32>,
    // xyz: its voxels, w: how far out the fire gets in the open (m)
    grid_dims: vec4<f32>,
    // xyz: a box around all of it, w: seconds since it was lit
    bounds_min: vec4<f32>,
    bounds_max: vec4<f32>,
    // xyz: where it was lit
    middle: vec4<f32>,
    // rgb: its smoke's colour, w: how bright the fire is
    soot: vec4<f32>,
    // xyz: the way to the sun, w: its seed, from 0 to 1
    to_sun: vec4<f32>,
    // rgb: the sun's light, w: how hard the fire is thrown, 0 to 1
    sun: vec4<f32>,
    // rgb: the sky's light, w: how far out the fire gets here (m)
    sky: vec4<f32>,
    now: Now,
}

@group(0) @binding(0) var<uniform> fire: Fire;
@group(0) @binding(1) var<uniform> view: SmokeView;
@if(MULTISAMPLED)
@group(0) @binding(2) var depth_texture: texture_depth_multisampled_2d;
@else
@group(0) @binding(2) var depth_texture: texture_depth_2d;
// Per voxel, xyz: the last corner on the way there, as shares of the grid, w:
// how far the fire travels to it, as a share of the longest way; more than 1
// where it never gets.
@group(0) @binding(3) var way: texture_3d<f32>;
@group(0) @binding(4) var linear_clamp: sampler;
@group(0) @binding(5) var noise_texture: texture_3d<f32>;
@group(0) @binding(6) var linear_repeat: sampler;
@group(0) @binding(7) var fire_out: texture_storage_2d<rgba16float, write>;
// The smokes, as `smoke_march.wesl` reads them.
@group(0) @binding(8) var<uniform> globals: SmokeGlobals;
@group(0) @binding(9) var lit_atlas: texture_3d<f32>;
@group(0) @binding(10) var open_atlas: texture_3d<f32>;
// With exact edges, as `smoke_march.wesl` writes them for the smokes: how far
// off the scene is, and where the fire begins.
@group(0) @binding(11) var edges_out: texture_storage_2d<rg32float, write>;

// Writes down what one ray found.
fn store(px: vec2<u32>, shown: vec4<f32>, edges: vec2<f32>) {
    textureStore(fire_out, px, shown);
    if ((view.facet.w & FLAG_EXACT_EDGES) != 0u) {
        textureStore(edges_out, px, vec4<f32>(edges, 0.0, 0.0));
    }
}

// A ray ends once less than this share of the scene shows through.
const OPAQUE_BELOW: f32 = 0.03;
// The fire begins where it first leaves less than this share to see.
const NOT_YET: f32 = 0.95;

// The most steps through each smoke before the fire. They're no shorter than
// its voxels, and end where it's drawn opaque: `OPAQUE_BELOW` in
// `smoke_march.wesl`, and as thick as that makes it.
const SMOKE_STEPS: f32 = 24.0;
const SMOKE_OPAQUE: f32 = 0.05;
const SMOKE_THICK: f32 = 3.0;

// The fire at its age: the same for every ray (`Now` in `render/fire.rs`).
struct Now {
    // Its age as a share of how long it burns.
    u: f32,
    // How far it has spread (m).
    front: f32,
    // How hot its heart is (`fire_colour`).
    heat: f32,
    // How far through thinning away its smoke is, 0 to 1.
    after: f32,
    // How far the lumps push its surface (m).
    lump: f32,
    // How big it is by now (m): its lumps swell with it.
    size: f32,
    // How drawn out its lumps are, away from the middle, 0 to 1.
    streaks: f32,
    // How far out the blast has emptied it, as a share of its front.
    hollow: f32,
    // How far it has sunk (m), and rolled up (noise tiles).
    sunk: f32,
    rolled: f32,
    // Per metre, at its thickest.
    extinction: f32,
    // How deep its skin is, from clear air to its thickest (m).
    skin: f32,
}

// xyz: the last corner on the way to a point, w: how far that way is (m).
fn way_to(p: vec3<f32>, now: Now) -> vec4<f32> {
    let extent = fire.grid_min.w * fire.grid_dims.xyz;
    let uvw = (p + vec3<f32>(0.0, now.sunk, 0.0) - fire.grid_min.xyz) / extent;
    let found = textureSampleLevel(way, linear_clamp, uvw, 0.0);
    return vec4<f32>(fire.grid_min.xyz + found.xyz * extent, found.w * fire.sky.w);
}

// Where in the noise a point of the fire is, by the way there (`way_to`), with
// its lumps drawn out by `streaks`.
fn tile_of(p: vec3<f32>, travelled: vec4<f32>, now: Now, streaks: f32) -> vec3<f32> {
    let seed = fire.to_sun.w * vec3<f32>(17.0, 31.0, 47.0);
    let off = p + vec3<f32>(0.0, now.sunk, 0.0) - travelled.xyz;
    // Drawn out, a lump depends on the direction more than on how far it is:
    // but not right by the corner, where all directions meet.
    let along = 0.44 * streaks + (0.5 - 0.44 * streaks) * travelled.w / now.size;
    return off / max(length(off), 0.25 * now.size) * along + seed - vec3<f32>(0.0, now.rolled, 0.0);
}

// The noise's channels, evened out: from about -1, a hollow, to 1, a lump.
fn big_lump(n: vec4<f32>) -> f32 {
    return clamp((n.r - 0.32) * 4.2, -1.3, 1.1);
}

fn small_lump(n: vec4<f32>) -> f32 {
    return clamp((n.r - 0.32) * 2.2 + (n.g - 0.48) * 2.6 + (n.b - 0.48) * 1.2, -1.3, 1.3);
}

// The colour of fire as hot as `heat`, as the screen should show it: dark
// red, orange, yellow, nearly white.
fn fire_colour(heat: f32) -> vec3<f32> {
    var colour = mix(vec3<f32>(0.16, 0.020, 0.004), vec3<f32>(0.90, 0.17, 0.016), sstep(0.04, 0.30, heat));
    colour = mix(colour, vec3<f32>(1.0, 0.46, 0.075), sstep(0.30, 0.58, heat));
    colour = mix(colour, vec3<f32>(1.0, 0.78, 0.33), sstep(0.58, 0.85, heat));
    return mix(colour, vec3<f32>(1.0, 0.96, 0.82), sstep(0.88, 1.25, heat));
}

fn luminance(c: vec3<f32>) -> f32 {
    return dot(c, vec3<f32>(0.2126, 0.7152, 0.0722));
}

// How dense volumetric smoke is drawn at `p`, where the rule counts `base` of
// it. The noise leaves nothing of the thin smoke round a hole or at an edge: a
// fire shows there, as the scene does. It's `detail_density` in
// `smoke_march.wesl`, with the average for the fine wisps.
fn as_drawn(slot: SmokeSlot, p: vec3<f32>, base: f32) -> f32 {
    if (base > 0.9) {
        return base;
    }
    let seed = vec3<f32>(slot.params.w, slot.params.w * 0.37, slot.params.w * 0.71);
    let q = (p - globals.wind.xyz * globals.noise.w) * globals.noise.x + seed;
    let n = textureSampleLevel(noise_texture, linear_repeat, q, 0.0);
    let erosion = clamp(globals.noise.y + slot.params.z, 0.0, 0.95);
    let d = clamp(remap(base, (1.0 - n.r) * erosion, 1.0, 0.0, 1.0), 0.0, 1.0);
    let fray = 0.48 * globals.noise.z * (1.0 - d);
    return clamp(remap(d, fray, 1.0, 0.0, 1.0), 0.0, 1.0);
}

// How dense faceted smoke is, where the rule of volumetric smoke would count
// `base` of it: solid, or nothing. Its puffs come and go whole, as the edge of
// the cloud gets to them. Once they're all there, their faces are further in,
// as are those round a hole.
fn as_faceted(slot: SmokeSlot, base: f32) -> f32 {
    let all = clamp(min((slot.params.x - 0.9) / 0.3, 1.0 - 8.0 * slot.bounds_max.w), 0.0, 1.0);
    let face = mix(0.05, 0.35, all);
    return 4.0 * sstep(face, face + 0.1, base);
}

// How much of what's `far` along a ray shows past the smokes before it, as
// they're drawn.
fn past_smokes(ro: vec3<f32>, rd: vec3<f32>, inv_rd: vec3<f32>, far: f32, jitter: f32) -> f32 {
    let dims = vec3<f32>(globals.grid.xyz);
    let half_texel = 0.5 / dims.z;
    // How much smoke is on the way: as the rule counts it (m at full density),
    // and as it's drawn (an optical thickness).
    var ruled = 0.0;
    var thick = 0.0;
    // How much more of it the noise may take (m).
    var budget = select(1e9, globals.fairness.x, globals.fairness.w == 1.0);
    for (var i = 0u; i < globals.counts.x; i++) {
        let slot = globals.slots[i];
        let hit = ray_aabb(ro, inv_rd, slot.bounds_min.xyz, slot.bounds_max.xyz);
        let start = max(hit.x, 0.0);
        let end = min(hit.y, far);
        if (end <= start) {
            continue;
        }
        let step = min(max((end - start) / SMOKE_STEPS, slot.grid_min.w), end - start);
        for (var t = start + jitter * step; t < end && thick < SMOKE_THICK; t += step) {
            let p = ro + rd * t;
            var uvw = (p - slot.grid_min.xyz) / (slot.grid_min.w * dims);
            uvw.z = (clamp(uvw.z, half_texel, 1.0 - half_texel) + slot.bounds_min.w) / f32(globals.grid.w);
            let filled = textureSampleLevel(lit_atlas, linear_clamp, uvw, 0.0).r;
            if (filled <= 0.002) {
                continue;
            }
            // Solid voxels hold no smoke: the open ones alone count.
            let open = textureSampleLevel(open_atlas, linear_clamp, uvw, 0.0).r;
            let base = min(filled / max(open, 0.004), 1.0);
            var drawn = 0.0;
            if (slot.holes.z == STYLE_FACETED) {
                drawn = as_faceted(slot, base);
            } else {
                drawn = max(as_drawn(slot, p, base), base - budget / step);
                budget -= (base - drawn) * step;
                ruled += base * step;
            }
            thick += drawn * slot.params.y * globals.medium.w * step;
        }
    }
    // They're drawn opaque before they quite are, and `NOISE_FILLED` fills in
    // what the noise took.
    let clear = max(exp(-thick) - SMOKE_OPAQUE, 0.0) / (1.0 - SMOKE_OPAQUE);
    if (globals.fairness.w == 2.0) {
        return clear * (1.0 - sstep(globals.fairness.y, globals.fairness.z, ruled));
    }
    return clear;
}

// The next of a ray's points: they're all one step apart, and each ray's a
// share of a step on from its neighbours', wherever it jumped from. Straight
// from the jump, neighbours' points would line up, and show as grain.
fn on_grid(t: f32, step: f32, jitter: f32) -> f32 {
    return (ceil(t / step - jitter) + jitter) * step;
}

@compute @workgroup_size(8, 8, 1)
fn march(@builtin(global_invocation_id) gid: vec3<u32>) {
    let px = view.rect.xy + gid.xy;
    if (px.x >= view.rect.z || px.y >= view.rect.w) {
        return;
    }
    let divisor = view.march.w;
    let full_size = vec2<u32>(view.target_size.xy);
    let full_px = min(vec2<u32>(floor(vec2<f32>(px) * divisor)), full_size - vec2<u32>(1u));
    let raw_depth = farthest_depth(depth_texture, vec2<i32>(full_px) + vec2<i32>(view.viewport.xy));
    let uv = (vec2<f32>(full_px) + 0.5) / vec2<f32>(full_size);
    let ndc = vec2<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0);
    let ro = view.camera_position.xyz;
    let near_point = view.world_from_clip * vec4<f32>(ndc, 1.0, 1.0);
    let rd = normalize(near_point.xyz / near_point.w - ro);
    var t_scene = 1e30;
    if (raw_depth > 0.0) {
        let scene = view.world_from_clip * vec4<f32>(ndc, raw_depth, 1.0);
        t_scene = dot(scene.xyz / scene.w - ro, rd);
    }
    let inv_rd = 1.0 / select(rd, vec3<f32>(1e-6), abs(rd) < vec3<f32>(1e-6));
    let hit = ray_aabb(ro, inv_rd, fire.bounds_min.xyz, fire.bounds_max.xyz);
    var t = max(hit.x, 0.0);
    let t_end = min(hit.y, t_scene);
    let stopped = select(0.0, STOPPED, view.params.y != 0u && t_scene < hit.y);
    if (t_end <= t) {
        store(px, vec4<f32>(0.0, 0.0, 0.0, 1.0 + stopped), vec2<f32>(raw_depth, 0.0));
        return;
    }

    let now = fire.now;
    let reach = fire.grid_dims.w;
    let to_sun = fire.to_sun.xyz;
    let sun = fire.sun.rgb * view.march.x / 3.14159;
    let sky = fire.sky.rgb * view.march.x;
    let force = fire.sun.w;
    let contrast = 0.16 + 0.14 * force + 0.30 * sstep(0.05, 0.45, now.u);
    // The fire's own light on its smoke.
    let ember = fire_colour(now.heat) * 0.55 * exp(-2.2 * now.u);

    // The grain moves on the fire's own age, so it's gone in a blur, and the
    // same for everyone who draws the same tick.
    let jitter = interleaved_gradient_noise(vec2<f32>(px), u32(fire.bounds_min.w * 128.0) & 63u);
    // Finer steps for the fire's crisp skin, and longer ones once it's soft
    // smoke, which rays go a long way through: that's what costs the most.
    let base = view.march.y * mix(0.62 + 0.38 * sstep(0.6, 1.1, now.u) + 1.6 * now.after * sstep(0.7, 1.4, now.u),
        0.62 + 1.1 * sstep(0.2, 0.75, now.u) + 1.0 * now.after, force);
    t = on_grid(t, base, jitter);
    var through = 1.0;
    var colour = vec3<f32>(0.0);
    // How far off what's seen of it is, each part by how much it shows.
    var far = 0.0;
    // Where it begins.
    var front = 0.0;
    for (var i = 0u; i < view.params.x; i++) {
        if (t >= t_end || through < OPAQUE_BELOW) {
            break;
        }
        let p = ro + rd * t;
        let dt = base * (1.0 + t * view.march.z);
        // How far inside the front, without its lumps (m).
        let travelled = way_to(p, now);
        let smooth_in = now.front - travelled.w;
        if (smooth_in < -1.3 * now.lump) {
            // The fire is no nearer than as the crow flies from where it was
            // lit. Closer in than that, a voxel at a time: the way round to a
            // point behind a wall is long, with the fire right beside it, and
            // the game may not draw that wall (a roof it hides, say).
            let furthest = now.front + 1.1 * now.lump;
            let straight = distance(p + vec3<f32>(0.0, now.sunk, 0.0), fire.middle.xyz);
            let gap = max(straight - furthest, min(travelled.w - furthest, fire.grid_min.w));
            t = on_grid(t + max(0.5 * dt, 0.8 * gap), base, jitter);
            continue;
        }
        let tile = tile_of(p, travelled, now, now.streaks);
        let n = textureSampleLevel(noise_texture, linear_repeat, tile, 0.0);
        let big = big_lump(n);
        let lumpy_in = smooth_in + now.lump * big;
        if (lumpy_in < -0.6 * now.lump) {
            t = on_grid(t + max(0.5 * dt, -0.5 * lumpy_in), base, jitter);
            continue;
        }
        // Finer lumps on the big ones, churning.
        let swirl = (n.a - 0.5) * 0.45;
        // Less drawn out, they break the streaks up.
        let finer = mix(tile, tile_of(p, travelled, now, 0.6 * now.streaks), force);
        let small = small_lump(textureSampleLevel(noise_texture, linear_repeat,
            finer * 2.9 + vec3<f32>(swirl, -1.5 * now.rolled, -swirl), 0.0));
        var inside = lumpy_in + now.lump * mix(0.36, 0.30, force) * small;
        // Its smoke is eaten away from its skin and its hollows inwards.
        inside -= (1.0 - force) * now.after * reach * (0.16 + 0.80 * now.after * (1.0 - 0.45 * big - 0.2 * small));
        // No edge is sharper than the march's pixels can show.
        let soft = max(now.skin, 1.7 * t * view.facet_f.y);
        var thick = clamp(inside / soft, 0.0, 1.0);
        // The blast has emptied its middle, less behind the longest streaks.
        thick *= mix(1.0, sstep(now.hollow - 0.35, now.hollow + 0.10, travelled.w / now.front + 0.14 * big + 0.10 * small),
            min(now.hollow * 2.0, 1.0));
        if (thick <= 0.0) {
            t += dt;
            continue;
        }

        // Hot within, and in the hollows between lumps, where the eye sees
        // deeper; the lumps' tips cool first.
        let deep = clamp(0.5 + smooth_in / (4.0 * now.lump), 0.0, 1.0);
        var hot = now.heat * (0.66 + 0.45 * deep) - contrast * (0.62 * big + 0.40 * small) - 0.06 * now.u;
        // Not long before the heart does, though: nothing turns to smoke in
        // the first instant.
        let least = 0.44 * now.heat * (1.0 - 0.5 * min(now.u, 1.0));
        hot = select(hot, least + 0.55 * (hot - least), hot < least);
        let burning = sstep(0.05, 0.32, hot);
        var shade = vec3<f32>(0.0);
        if (burning < 1.0) {
            // How much of the sun gets to it: whether there's less smoke
            // towards it.
            let step = 0.6 * now.lump;
            let there = p + to_sun * step;
            let way_there = way_to(there, now);
            let tile_there = tile_of(there, way_there, now, now.streaks);
            let sunward = now.front - way_there.w
                + now.lump * big_lump(textureSampleLevel(noise_texture, linear_repeat, tile_there, 0.0));
            let facing = clamp(0.42 + 0.40 * (lumpy_in - sunward) / step, 0.0, 1.0);
            let open = clamp(0.55 + 0.28 * big + 0.16 * small, 0.12, 1.0);
            shade = fire.soot.rgb * (sun * facing * facing * 1.15 + sky * open * 0.9)
                + ember * (0.3 + 0.7 * deep) * (1.0 - open * 0.6);
            // As the game's own tone mapping would show it, near enough.
            shade = shade / (1.0 + luminance(shade));
        }
        let seen = mix(shade, fire_colour(hot), burning);

        let kept = exp(-thick * now.extinction * min(dt, t_end - t) * select(1.0, 0.8 - 0.55 * now.after, burning < 0.5));
        front = select(front, t, through > NOT_YET);
        colour += through * (1.0 - kept) * seen;
        far += through * (1.0 - kept) * t;
        through *= kept;
        t += dt;
    }
    if (through > 0.999) {
        store(px, vec4<f32>(0.0, 0.0, 0.0, 1.0 + stopped), vec2<f32>(raw_depth, 0.0));
        return;
    }
    let clear = past_smokes(ro, rd, inv_rd, far / (1.0 - through), jitter);
    let opaque = through < OPAQUE_BELOW;
    if (opaque) {
        colour /= 1.0 - through;
        through = 0.0;
    }
    if ((view.facet.w & FLAG_AS_SHOWN) == 0u) {
        // An HDR camera's tone mapping comes later: undo about what it does.
        colour *= fire.soot.w / max(1.0 - 0.92 * luminance(colour), 0.05);
    }
    // How far off the scene is makes no difference to an opaque one.
    let shows = 1.0 - (1.0 - through) * clear + select(stopped, 0.0, opaque);
    let near = distance(near_point.xyz / near_point.w, ro);
    store(px, vec4<f32>(colour * clear, shows), vec2<f32>(raw_depth, near / max(front, 1e-3)));
}
