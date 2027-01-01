// Evens out the grain of a fire, at the resolution it's marched at.
//
// Neighbouring rays of the march start at different shares of a step, and the
// noise that picks them (interleaved gradient noise) spreads any 3x3 of them
// about evenly. So their average is close to what far shorter steps would
// show. It's taken only where a fire's skin is several pixels deep
// (`resolution` in `render/fire.rs`): what there is to see is wider than that.
//
// It mustn't smear the fire over the edge of what stands in it. A ray that the
// scene didn't stop saw all there is of the fire, whatever is behind it. Where
// it did stop one, and the nine differ, they count by how close the scene is
// to where it is at the pixel, as in the composite.

import package::shaders::smoke_common::{SmokeView, STOPPED, farthest_depth};

@group(0) @binding(0) var<uniform> view: SmokeView;
@if(MULTISAMPLED)
@group(0) @binding(1) var depth_texture: texture_depth_multisampled_2d;
@else
@group(0) @binding(1) var depth_texture: texture_depth_2d;
@group(0) @binding(2) var marched: texture_2d<f32>;
@group(0) @binding(3) var fire_out: texture_storage_2d<rgba16float, write>;

// How far apart, in every channel, the nine may be for the depth to be left
// unread: whichever of them counted, the average would be as good (`AGREE` in
// `smoke_composite.wesl`).
const AGREE: f32 = 0.03;

// One of the 3x3 pixels round one, or the nearest that was marched.
fn near(px: vec2<i32>, i: i32) -> vec2<i32> {
    let last = vec2<i32>(view.rect.zw) - vec2<i32>(1);
    return clamp(px + vec2<i32>(i % 3 - 1, i / 3 - 1), vec2<i32>(view.rect.xy), last);
}

// How far off the scene is where a ray went, or the fire's far side if that's
// nearer: past it, it's all the same.
fn scene_at(px: vec2<i32>) -> f32 {
    let full_px = min(vec2<i32>(floor(vec2<f32>(px) * view.march.w)), vec2<i32>(view.target_size.xy) - vec2<i32>(1));
    let raw = farthest_depth(depth_texture, full_px + vec2<i32>(view.viewport.xy));
    return min(view.camera_position.w / max(raw, 1e-7), view.facet_f.x);
}

@compute @workgroup_size(8, 8, 1)
fn even_out(@builtin(global_invocation_id) gid: vec3<u32>) {
    let px = vec2<i32>(view.rect.xy + gid.xy);
    if (any(px >= vec2<i32>(view.rect.zw))) {
        return;
    }
    var rays: array<vec4<f32>, 9>;
    var sum = vec4<f32>(0.0);
    var lo = vec4<f32>(1e9);
    var hi = vec4<f32>(0.0);
    var stopped = false;
    for (var i = 0; i < 9; i++) {
        var ray = textureLoad(marched, near(px, i), 0);
        if (ray.a >= STOPPED) {
            ray.a -= STOPPED;
            stopped = true;
        }
        rays[i] = ray;
        sum += ray;
        lo = min(lo, ray);
        hi = max(hi, ray);
    }
    var weights = 9.0;
    if (stopped && any(hi - lo > vec4<f32>(AGREE))) {
        let here = scene_at(px);
        sum = vec4<f32>(0.0);
        weights = 0.0;
        for (var i = 0; i < 9; i++) {
            let relative = (scene_at(near(px, i)) - here) / max(here, 1e-3);
            let weight = 1.0 / (1.0 + relative * relative * 1000.0);
            sum += rays[i] * weight;
            weights += weight;
        }
    }
    textureStore(fire_out, px, sum / weights);
}
