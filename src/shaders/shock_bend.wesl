// Draws the whole picture again, bent by the shockwaves in view
// (`shock_march.wesl`).

import package::shaders::smoke_common::SmokeView;

@group(0) @binding(0) var picture: texture_2d<f32>;
@group(0) @binding(1) var near_side: texture_2d<f32>;
@group(0) @binding(2) var far_side: texture_2d<f32>;
@group(0) @binding(3) var linear_clamp: sampler;
@group(0) @binding(4) var<uniform> view: SmokeView;
@if(MULTISAMPLED)
@group(0) @binding(5) var depth_texture: texture_depth_multisampled_2d;
@else
@group(0) @binding(5) var depth_texture: texture_depth_2d;

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> @builtin(position) vec4<f32> {
    let uv = vec2<f32>(f32(index >> 1u), f32(index & 1u)) * 2.0;
    return vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
}

// How far off what's drawn at a place in the viewport is (m).
fn far_off(uv: vec2<f32>) -> f32 {
    let px = vec2<i32>(uv * view.target_size.xy + view.viewport.xy);
    let raw_depth = textureLoad(depth_texture, px, 0);
    if (raw_depth <= 0.0) {
        return 1e6;
    }
    let scene = view.world_from_clip * vec4<f32>(uv.x * 2.0 - 1.0, 1.0 - uv.y * 2.0, raw_depth, 1.0);
    return distance(scene.xyz / scene.w, view.camera_position.xyz);
}

// One of the march's textures, smoother than one filtered sample of it.
fn smooth_sample(texture: texture_2d<f32>, uv: vec2<f32>) -> vec4<f32> {
    let by = 0.5 / view.target_size.zw;
    return 0.25 * (textureSampleLevel(texture, linear_clamp, uv - by, 0.0)
        + textureSampleLevel(texture, linear_clamp, uv + by, 0.0)
        + textureSampleLevel(texture, linear_clamp, uv + vec2<f32>(by.x, -by.y), 0.0)
        + textureSampleLevel(texture, linear_clamp, uv + vec2<f32>(-by.x, by.y), 0.0));
}

@fragment
fn fragment(@builtin(position) position: vec4<f32>) -> @location(0) vec4<f32> {
    let here = textureLoad(picture, vec2<i32>(position.xy), 0);
    let uv = (position.xy - view.viewport.xy) / view.target_size.xy;
    if (any(uv < vec2<f32>(0.0)) || any(uv >= vec2<f32>(1.0))) {
        return here;
    }
    // Where that is in the march's textures, whose last pixels may stand for
    // fewer than the rest.
    let low = uv * view.target_size.xy / (view.march.w * view.target_size.zw);
    // Most of the screen, most of the time.
    if (textureSampleLevel(near_side, linear_clamp, low, 0.0).z + textureSampleLevel(far_side, linear_clamp, low, 0.0).z < 1e-3) {
        return here;
    }
    let sides = array<vec4<f32>, 2>(smooth_sample(near_side, low), smooth_sample(far_side, low));
    // Only what's behind a side of the wave is bent by it, and less the
    // nearer to it it is.
    let off = max(vec2<f32>(sides[0].w, sides[1].w) / max(vec2<f32>(sides[0].z, sides[1].z), vec2<f32>(1e-5)),
        vec2<f32>(0.01));
    let behind = clamp((far_off(uv) / off - 1.0) * 12.0, vec2<f32>(0.0), vec2<f32>(1.0));
    let wave = sides[0].xyz * behind.x + sides[1].xyz * behind.y;
    // From an angle to a share of the screen, whose y points down.
    var by = wave.xy * 0.5 * view.facet_f.x * vec2<f32>(view.target_size.y / view.target_size.x, -1.0);
    let edge = 0.5 / view.target_size.xy;
    // Nor does it smear what's in front of it, a gun in hand say, over what's
    // behind.
    let nearest = select(off.y, off.x, sides[0].z * behind.x > 0.1 * sides[1].z);
    by *= smoothstep(0.75, 1.0, far_off(clamp(uv + by, edge, 1.0 - edge)) / nearest);
    // Each colour is bent a little differently, as by glass.
    let whole = vec2<f32>(textureDimensions(picture));
    var colour = here.rgb;
    for (var i = 0; i < 3; i++) {
        let at = clamp(uv + by * (0.96 + 0.04 * f32(i)), edge, 1.0 - edge);
        colour[i] = textureSampleLevel(picture, linear_clamp, (at * view.target_size.xy + view.viewport.xy) / whole, 0.0)[i];
    }
    // Squeezed air shows a little pale, as damp air does in a blast.
    colour += wave.z * 0.03 * (0.35 + colour);
    return vec4<f32>(colour, here.a);
}
