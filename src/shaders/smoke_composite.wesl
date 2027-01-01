// Depth-aware upsample of the reduced-resolution smoke buffer, blended over
// the scene by the fixed-function blender: scene * transmittance + light.
//
// Each smoke texel was marched against the depth of one representative
// full-resolution texel (with MSAA, that of its farthest sample, as are all
// depths here). For every full-resolution pixel we take the 2x2
// smoke texels around it and weight them by bilinear position and by how
// close their representative depth is to this pixel's depth, so smoke doesn't
// bleed across the silhouettes of objects in front of it. Where the four
// texels agree within `AGREE` anyway (more at the dial's cheapest steps, whose
// longer march steps leave them noisier), any blend of them does too, so they
// are blended by position alone and the depth buffer is left unread. At full
// resolution a pixel's own texel is all it needs.
//
// With MSAA, that alone would lay up to a pixel of smoke over the edges of
// things in front of it, and over thin things altogether. So with
// EXACT_EDGES the smoke goes only onto those of a pixel's samples that lie
// behind where it begins (`begins`), which the march writes down for each of
// its rays. That takes the multisampled target.

import package::shaders::smoke_common::{
    SmokeView, DepthSamples, Drawn, FLAG_AS_SHOWN, FLAG_DEBUG_TRANSMITTANCE, SKY, depth_samples, drawn, farthest,
    farthest_depth
};

// How far apart, in every channel, the four texels around a pixel may be for
// it to skip the depth weights: no weights could then move the pixel by more.
// Close up at the best dial step about four pixels in five skip them, which on
// an Apple M4 at 1080p saved 0.25 of the 0.33 ms the depth reads cost there.
// At 0.03 no pixel of the demo's sweep changed by more than 5 levels out of
// 255. At 0.01 none changed by more than 1, but at the two cheapest steps,
// whose texels lie 4 pixels apart, about a tenth as many pixels skipped.
const AGREE: f32 = 0.03;
// The march's step (metres) beyond which the tolerance grows with it: the
// medium dial step's. Longer steps leave neighbouring texels noisier, so at
// 0.03 close up only 29 % of the pixels skipped at the cheapest step's 0.26 m,
// and the cheapest steps cost more than the best. Grown to 0.071 there (a
// pixel may move by up to 18 levels), 81 % skip, and they cost no more than
// low.
const AGREE_STEP: f32 = 0.11;

@group(0) @binding(0) var<uniform> view: SmokeView;
@if(MULTISAMPLED)
@group(0) @binding(1) var depth_texture: texture_depth_multisampled_2d;
@else
@group(0) @binding(1) var depth_texture: texture_depth_2d;
// The smoke's light, and the share of the scene that shows through it. With
// EXACT_EDGES, if none does, that's where the smoke begins, as less than 0
// (`store` in `smoke_march.wesl`). For a fire it stays 0.
@group(0) @binding(2) var smoke_texture: texture_2d<f32>;
// Per smoke texel, as the depth buffer holds them: x: how far off the scene is
// that its ray was marched up to, y: where its smoke begins, or 0 without any.
@if(EXACT_EDGES)
@group(0) @binding(3) var edges_texture: texture_2d<f32>;

// Depths closer to each other than this are the same thing's: a surface seen
// at a slant, mostly.
const SAME: f32 = 1.03;

struct FullscreenOutput {
    @builtin(position) position: vec4<f32>,
}

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> FullscreenOutput {
    // One triangle covering the screen.
    let uv = vec2<f32>(f32(index >> 1u), f32(index & 1u)) * 2.0;
    var out: FullscreenOutput;
    out.position = vec4<f32>(uv * vec2<f32>(2.0, -2.0) + vec2<f32>(-1.0, 1.0), 0.0, 1.0);
    return out;
}

// View-space distance for Bevy's reverse-Z infinite perspective projection.
fn linear_depth(raw: f32) -> f32 {
    return view.camera_position.w / max(raw, 1e-7);
}

@fragment
fn fragment(in: FullscreenOutput) -> Drawn {
    let target_px = vec2<i32>(floor(in.position.xy));
    let local = vec2<f32>(target_px) - view.viewport.xy;
    let divisor = view.march.w;
    let viewport_origin = vec2<i32>(view.viewport.xy);
    let full_max = vec2<i32>(view.target_size.xy) - vec2<i32>(1);
    let low_max = vec2<i32>(view.target_size.zw) - vec2<i32>(1);

    let u = local / divisor;
    let base = vec2<i32>(floor(u));
    let f = u - vec2<f32>(base);

    // With EXACT_EDGES, the pixel's samples, and how far off one must be for
    // the smoke to go onto it.
    var samples = SKY;
    var limit = 0.0;

    // At full resolution every pixel has a smoke texel of its own, marched
    // against its own depth: the bilinear weights of its neighbours are all
    // but zero, so take it alone.
    if (divisor == 1.0) {
        let own = clamp(base, vec2<i32>(0), low_max);
        var smoke = textureLoad(smoke_texture, own, 0);
        if (smoke.a > 0.999) {
            discard;
        }
        @if(EXACT_EDGES) {
            samples = depth_samples(depth_texture, target_px);
            limit = begins(samples, textureLoad(edges_texture, own, 0).xy);
            smoke.a = max(smoke.a, 0.0);
        }
        return drawn(finish(smoke), samples, limit);
    }

    // Fetch the 2x2 smoke texels first: most pixels in the scissor rect see
    // no smoke at all and can leave before touching the depth buffer.
    var texels: array<vec4<f32>, 4>;
    var coords: array<vec2<i32>, 4>;
    var clear = true;
    // With EXACT_EDGES, whether all four are opaque, and then where the nearest
    // smoke begins.
    var opaque = true;
    var front = 0.0;
    for (var k = 0; k < 4; k++) {
        let c = clamp(base + vec2<i32>(k & 1, k >> 1), vec2<i32>(0), low_max);
        coords[k] = c;
        texels[k] = textureLoad(smoke_texture, c, 0);
        clear = clear && texels[k].a > 0.999;
        @if(EXACT_EDGES) {
            opaque = opaque && texels[k].a < 0.0;
            front = max(front, -texels[k].a);
            texels[k].a = max(texels[k].a, 0.0);
        }
    }
    if (clear) {
        discard;
    }
    // Where the four texels agree, they can be blended by position.
    let lo = min(min(texels[0], texels[1]), min(texels[2], texels[3]));
    let hi = max(max(texels[0], texels[1]), max(texels[2], texels[3]));
    let agree = all(hi - lo <= vec4<f32>(AGREE * max(1.0, view.march.y / AGREE_STEP)));
    let blend = mix(mix(texels[0], texels[1], f.x), mix(texels[2], texels[3], f.x), f.y);
    // If they're all opaque too, they bring along all it takes. Close up at 4K
    // on an Apple M4, leaving `edges_texture` unread there saved 0.6 of the
    // 1.5 ms a frame that EXACT_EDGES cost.
    @if(EXACT_EDGES) {
        if (agree && opaque) {
            return drawn(finish(blend), depth_samples(depth_texture, target_px), front);
        }
    }
    @if(EXACT_EDGES) var edges: array<vec2<f32>, 4>;
    @if(EXACT_EDGES) {
        samples = depth_samples(depth_texture, target_px);
        // The nearest of the four, of either.
        var nearest = vec2<f32>(0.0);
        for (var k = 0; k < 4; k++) {
            edges[k] = textureLoad(edges_texture, coords[k], 0).xy;
            nearest = max(nearest, edges[k]);
        }
        limit = begins(samples, nearest);
        if (farthest(samples) > limit) {
            discard;
        }
    }
    if (agree) {
        if (blend.a > 0.999) {
            discard;
        }
        return drawn(finish(blend), samples, limit);
    }

    @if(EXACT_EDGES) let z = linear_depth(farthest(samples));
    @else let z = linear_depth(farthest_depth(depth_texture, target_px));
    var sum = vec4<f32>(0.0);
    var weight_sum = 0.0;
    for (var k = 0; k < 4; k++) {
        @if(EXACT_EDGES) let zs = linear_depth(edges[k].x);
        @else let representative = viewport_origin + min(vec2<i32>(floor(vec2<f32>(coords[k]) * divisor)), full_max);
        @if(!EXACT_EDGES) let zs = linear_depth(farthest_depth(depth_texture, representative));
        let wx = select(1.0 - f.x, f.x, (k & 1) == 1);
        let wy = select(1.0 - f.y, f.y, (k >> 1) == 1);
        let relative = abs(zs - z) / max(z, 1e-3);
        // ~0.5 at a 3 % depth difference, ~0.01 at 30 %.
        let depth_weight = 1.0 / (1.0 + relative * relative * 1000.0);
        let w = max(wx * wy, 1e-3) * depth_weight;
        sum += texels[k] * w;
        weight_sum += w;
    }
    let smoke = sum / max(weight_sum, 1e-6);
    if (smoke.a > 0.999) {
        discard;
    }
    return drawn(finish(smoke), samples, limit);
}

// How far off a pixel's samples must be for its smoke to go onto them: behind
// where the smoke begins, by the `nearest` of the texels round it (x and y as
// in `edges_texture`).
//
// The colour is the smoke up to the pixel's farthest sample, so that one gets
// it too, and with it all of the same surface: where smoke thins out over the
// ground, only the colour knows how. Unless all of the rays went past what's
// there, as they can past a thin pole: then the colour is that of the smoke
// behind it.
@if(EXACT_EDGES)
fn begins(samples: DepthSamples, nearest: vec2<f32>) -> f32 {
    let far = farthest(samples);
    let met = far <= nearest.x * SAME;
    return max(nearest.y, select(0.0, far * SAME, met));
}

// The premultiplied colour and coverage the blender applies.
fn finish(smoke: vec4<f32>) -> vec4<f32> {
    if ((view.facet.w & FLAG_DEBUG_TRANSMITTANCE) != 0u) {
        // The transmittance itself, opaque (`SmokeSettings::debug_transmittance`).
        return vec4<f32>(1.0, smoke.a, 1.0, 1.0);
    }
    var light = smoke.rgb;
    @if(LDR_TARGET) {
        // LDR cameras tonemap inside the main pass, so approximate that here.
        let shown = light / (1.0 + dot(light, vec3<f32>(0.2126, 0.7152, 0.0722)));
        light = select(shown, light, (view.facet.w & FLAG_AS_SHOWN) != 0u);
    }
    return vec4<f32>(light, 1.0 - smoke.a);
}
