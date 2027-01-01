//! Draws fires ([`crate::fire`]), after the smokes. Per camera, each fire is
//! raymarched at reduced resolution inside the part of the screen it can
//! reach (`fire_march.wesl`), less what the smokes before it hide, into a
//! texture of its own. The march leaves some grain: up close, where a fire
//! covers the most, it's marched coarser still, and the grain is evened out
//! (`fire_smooth.wesl`). Then they are laid over the scene by the smoke's own
//! depth-aware composite, the farthest first.
//!
//! One pass marches them all, and one lays them all: on a tile-based GPU each
//! pass over the picture loads and stores all of it, and Bevy's diagnostics
//! count only one pass of a name a frame.

use super::{
    blast::{Eye, Ways, multisampled},
    *,
};
use crate::{
    fire::{FireFrame, FrameFire},
    quality::{TIERS, tier_from_quality},
};

/// `smoke_common.wesl`: what a fire's march writes is already as the screen
/// shows it, so the composite leaves its brightness alone.
pub(super) const FLAG_AS_SHOWN: u32 = 16;

/// `fire_march.wesl`'s `Fire`. In the internal frame.
#[derive(ShaderType, Clone, Copy)]
struct GpuFire {
    /// xyz: the grid's minimum corner, w: its voxel size.
    grid_min: Vec4,
    /// xyz: its voxels, w: how far out the fire gets in the open.
    grid_dims: Vec4,
    /// xyz: a box around all of it, w: seconds since it was lit.
    bounds_min: Vec4,
    bounds_max: Vec4,
    /// xyz: where it was lit.
    middle: Vec4,
    /// rgb: its smoke's colour, w: how bright the fire is.
    soot: Vec4,
    /// xyz: the way to the sun, w: its seed, from 0 to 1.
    to_sun: Vec4,
    /// rgb: the sun's light, as smoke is lit by it, w: how hard the fire is
    /// thrown.
    sun: Vec4,
    /// rgb: the sky's light, w: how far out the fire gets here.
    sky: Vec4,
    now: Now,
}

/// `fire_march.wesl`'s `Now`: the fire at its age, the same for every ray.
#[derive(ShaderType, Clone, Copy, Debug)]
struct Now {
    /// Its age as a share of how long it burns.
    u: f32,
    /// How far it has spread (m).
    front: f32,
    /// How hot its heart is.
    heat: f32,
    /// How far through thinning away its smoke is, 0 to 1.
    after: f32,
    /// How far the lumps push its surface (m).
    lump: f32,
    /// How big it is by now (m): its lumps swell with it.
    size: f32,
    /// How drawn out its lumps are, away from the middle, 0 to 1.
    streaks: f32,
    /// How far out the blast has emptied it, as a share of its front.
    hollow: f32,
    /// How far it has sunk (m), and rolled up (noise tiles).
    sunk: f32,
    rolled: f32,
    /// Per metre, at its thickest.
    extinction: f32,
    /// How deep its skin is, from clear air to its thickest (m).
    skin: f32,
}

impl Now {
    fn new(fire: &FrameFire) -> Self {
        let (age, force) = (fire.age, fire.force);
        let (reach, longest) = (fire.way.reach, fire.way.longest);
        let mix = |fuel: f32, thrown: f32| fuel + (thrown - fuel) * force;
        let sstep = |from: f32, to: f32, x: f32| {
            let t = ((x - from) / (to - from)).clamp(0.0, 1.0);
            t * t * (3.0 - 2.0 * t)
        };
        let u = age / fire.burn_time;
        let end = (fire.lifetime / fire.burn_time).max(0.6);
        let after = ((u - 0.35) / (end - 0.35)).clamp(0.0, 1.0);
        let spread = 1.0 - (-mix(6.5, 8.5) * u).exp();
        let lump = reach * mix(0.17 * (0.35 + 0.65 * spread), 0.30 * spread);
        // Thrown out, it thins as it goes.
        let rolling = 26.0 - 17.0 * sstep(0.3, 1.0, u);
        let thrown = 26.0 * (-2.0 * (u - 0.25).max(0.0)).exp() * (1.0 - sstep(0.55, 1.0, after));
        Self {
            u,
            front: longest * mix(0.86 * spread + 0.04 * u.min(1.5), 0.56 * spread + 0.05 * u.min(2.4)),
            heat: mix(1.62 * (-2.1 * u).exp(), 1.95 * (-4.3 * u).exp()),
            after,
            lump,
            size: reach * (mix(0.45, 0.12) + mix(0.55, 0.88) * spread + 0.10 * force * u),
            streaks: force * (1.0 - 0.45 * sstep(0.25, 1.1, u)),
            hollow: force * 0.85 * sstep(0.10, 1.0, u),
            sunk: force * 1.7 * age * age,
            rolled: 0.20 * (1.0 - force) * u,
            extinction: mix(rolling, thrown) / reach,
            skin: mix(0.22, 0.10) * lump + 0.10 * reach * after,
        }
    }
}

/// What marches fires, and what evens their grain out.
#[derive(Resource)]
pub(super) struct FirePipelines {
    march: Kernel,
    smooth: Kernel,
}

/// A compute shader that reads the scene's depth, without MSAA and with it.
struct Kernel {
    label: &'static str,
    entry_point: &'static str,
    shader: Handle<Shader>,
    layouts: [BindGroupLayoutDescriptor; 2],
    /// Made for the first camera to need each.
    pipelines: [Option<CachedComputePipelineId>; 2],
}

impl Kernel {
    fn pipeline(&mut self, msaa: bool, pipeline_cache: &PipelineCache) -> CachedComputePipelineId {
        *self.pipelines[msaa as usize].get_or_insert_with(|| {
            pipeline_cache.queue_compute_pipeline(ComputePipelineDescriptor {
                label: Some(self.label.into()),
                layout: vec![self.layouts[msaa as usize].clone()],
                shader: self.shader.clone(),
                shader_defs: multisampled(msaa),
                entry_point: Some(self.entry_point.into()),
                ..default()
            })
        })
    }
}

#[derive(Resource, Default)]
pub(super) struct FireWays(Ways);

#[derive(Resource, Default)]
pub(super) struct FireUniforms {
    fires: DynamicUniformBuffer<GpuFire>,
    views: DynamicUniformBuffer<GpuView>,
}

/// The fires one camera sees, the farthest first.
#[derive(Component)]
pub(super) struct ViewFires {
    msaa: bool,
    /// How they're drawn only onto the samples behind where they begin, if so.
    exact: Option<ExactEdges>,
    march: CachedComputePipelineId,
    smooth: CachedComputePipelineId,
    composite: OverlayPipelines,
    draws: Vec<FireDraw>,
}

impl ViewFires {
    /// How many fires the camera draws.
    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.draws.len()
    }

    /// How many of them have their grain evened out.
    #[cfg(test)]
    pub(super) fn smooth_count(&self) -> usize {
        self.draws.iter().filter(|draw| draw.smooth.is_some()).count()
    }

    /// Whether their marches write down where each of them begins.
    #[cfg(test)]
    pub(super) fn edges(&self) -> bool {
        self.draws.iter().all(|draw| draw.edges.is_some())
    }
}

struct FireDraw {
    /// What its march writes.
    marched: CachedTexture,
    /// That with its grain evened out, where it is. The composite reads this
    /// one then.
    smooth: Option<CachedTexture>,
    /// With exact edges, where the fire begins along each ray.
    edges: Option<CachedTexture>,
    way: TextureView,
    fire_offset: u32,
    view_offset: u32,
    /// Workgroups of either shader.
    tiles: UVec2,
    scissor: UVec4,
}

pub(super) fn init_fire(
    mut commands: Commands,
    adapter: Res<RenderAdapter>,
    device: Res<RenderDevice>,
    asset_server: Res<AssetServer>,
) {
    if !compute_supported(adapter.get_downlevel_capabilities().flags, &device.limits()) {
        return;
    }
    let depth = |msaa| {
        if msaa {
            texture_depth_2d_multisampled()
        } else {
            texture_depth_2d()
        }
    };
    let march_layouts = [false, true].map(|msaa| {
        BindGroupLayoutDescriptor::new(
            if msaa {
                "fire_march_layout_msaa"
            } else {
                "fire_march_layout"
            },
            &BindGroupLayoutEntries::sequential(
                ShaderStages::COMPUTE,
                (
                    uniform_buffer::<GpuFire>(true),
                    uniform_buffer::<GpuView>(true),
                    depth(msaa),
                    texture_3d(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    texture_3d(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
                    uniform_buffer::<GpuGlobals>(false),
                    texture_3d(TextureSampleType::Float { filterable: true }),
                    texture_3d(TextureSampleType::Float { filterable: true }),
                    texture_storage_2d(TextureFormat::Rg32Float, StorageTextureAccess::WriteOnly),
                ),
            ),
        )
    });
    let smooth_layouts = [false, true].map(|msaa| {
        BindGroupLayoutDescriptor::new(
            if msaa {
                "fire_smooth_layout_msaa"
            } else {
                "fire_smooth_layout"
            },
            &BindGroupLayoutEntries::sequential(
                ShaderStages::COMPUTE,
                (
                    uniform_buffer::<GpuView>(true),
                    depth(msaa),
                    texture_2d(TextureSampleType::Float { filterable: false }),
                    texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
                ),
            ),
        )
    });
    let [march, smooth] = fire_shaders(&asset_server);
    commands.insert_resource(FirePipelines {
        march: Kernel {
            label: "fire_march_pipeline",
            entry_point: "march",
            shader: march,
            layouts: march_layouts,
            pipelines: [None; 2],
        },
        smooth: Kernel {
            label: "fire_smooth_pipeline",
            entry_point: "even_out",
            shader: smooth,
            layouts: smooth_layouts,
            pipelines: [None; 2],
        },
    });
}

/// How fires are marched at each step of the dial, cheapest first: at 1 over
/// how much of the screen's resolution each way (or less, up close:
/// `resolution`), and how long a step is, as a share of how far out the fire
/// gets in the open. No step changes a fire's shape, only how finely it's
/// drawn.
const MARCH: [(f32, f32); TIERS] = [
    (4.0, 0.050),
    (4.0, 0.042),
    (3.0, 0.040),
    (3.0, 0.034),
    (2.0, 0.034),
    (2.0, 0.030),
];
/// The most steps a ray takes.
const MOST_STEPS: u32 = 56;
/// How many of the march's pixels a fire's skin must be deep for its grain to
/// be evened out: burning fuel's, and one thrown as hard as can be, whose lumps
/// are bigger for their skin. From there on, that's as close to a far finer
/// march as half the resolution is with its grain left in.
const SKIN_PIXELS: (f32, f32) = (7.0, 4.0);
/// The coarsest any fire is marched, as smoke is: 1 over how much of the
/// screen's resolution each way.
const COARSEST: f32 = 4.0;

/// 1 over how much of the screen's resolution to march a fire at, and whether
/// to even its grain out: as coarse as a skin `deep` pixels of the screen deep
/// allows, or at the dial's own `divisor`, with the grain left in, where that's
/// coarser.
fn resolution(divisor: f32, deep: f32, force: f32) -> (f32, bool) {
    let (fuel, thrown) = SKIN_PIXELS;
    let allowed = (deep / (fuel + (thrown - fuel) * force)).floor().min(COARSEST);
    (allowed.max(divisor), allowed >= divisor)
}

#[allow(clippy::too_many_arguments, clippy::type_complexity)]
pub(super) fn prepare_fires(
    mut commands: Commands,
    views: Query<(
        Entity,
        &ExtractedView,
        &ExtractedCamera,
        &SmokeCamera,
        Option<&SmokeQuality>,
        &Msaa,
    )>,
    fires: Res<FireFrame>,
    frame: Res<SmokeFrame>,
    device: Res<RenderDevice>,
    queue: Res<RenderQueue>,
    mut texture_cache: ResMut<TextureCache>,
    mut ways: ResMut<FireWays>,
    mut uniforms: ResMut<FireUniforms>,
    pipelines: Option<ResMut<FirePipelines>>,
    specializer: Option<Res<OverlaySpecializer>>,
    mut specialized: ResMut<SpecializedRenderPipelines<OverlaySpecializer>>,
    pipeline_cache: Res<PipelineCache>,
) {
    // Without compute shaders nothing draws them.
    let (Some(mut pipelines), Some(specializer)) = (pipelines, specializer) else {
        return;
    };
    let each = fires.0.iter().map(|fire| (fire.id, &*fire.way));
    ways.0.keep(&device, &queue, each);
    uniforms.fires.clear();
    uniforms.views.clear();
    for (entity, view, camera, settings, quality, msaa) in &views {
        let tier = quality.map_or_else(|| tier_from_quality(settings.quality), |q| q.tier);
        let (divisor, step) = MARCH[tier.min(TIERS - 1)];
        let prepared = (|| {
            let eye = Eye::new(view, camera, &frame)?;
            // On its first frame, fire or no fire, as the smoke's are
            // (`prepare_smoke_views`); the composite is one of those.
            let msaa_on = msaa.samples() > 1;
            let march = pipelines.march.pipeline(msaa_on, &pipeline_cache);
            let smooth = pipelines.smooth.pipeline(msaa_on, &pipeline_cache);
            if fires.0.iter().all(|fire| fire.age < 0.0) {
                return None;
            }
            let mut seen: Vec<_> = fires
                .0
                .iter()
                .filter(|fire| fire.age >= 0.0)
                .filter_map(|fire| Some((fire, eye.sees(fire.way.bounds)?, fire.way.middle.distance(eye.place))))
                .collect();
            if seen.is_empty() {
                return None;
            }
            seen.sort_by(|(.., a), (.., b)| b.total_cmp(a));
            let overlays = specializer.camera(view, camera, settings, msaa);
            let exact = overlays.exact.is_some();
            let composite = specializer.pipelines(&mut specialized, &pipeline_cache, OverlayKind::Composite, &overlays);
            // The angle of one of the screen's pixels.
            let pixel = 2.0 / (eye.zoom * eye.size.y as f32);
            let draws = seen
                .into_iter()
                .filter_map(|(fire, covers, away)| {
                    let way = &fire.way;
                    let now = Now::new(fire);
                    let (divisor, even_out) = resolution(divisor, now.skin / (pixel * away.max(0.01)), fire.force);
                    let rect = eye.low_rect(covers, divisor);
                    let fire_offset = uniforms.fires.push(&GpuFire {
                        grid_min: way.min.extend(way.voxel_size),
                        grid_dims: way.dims.as_vec3().extend(way.reach),
                        bounds_min: way.bounds.0.extend(fire.age),
                        bounds_max: way.bounds.1.extend(0.0),
                        middle: way.middle.extend(0.0),
                        soot: fire.soot.extend(fire.brightness),
                        to_sun: frame.sun_direction.extend(fire.seed),
                        sun: frame.sun_color.extend(fire.force),
                        sky: frame.ambient.extend(way.longest),
                        now,
                    });
                    let mut uniform = eye.uniform(divisor);
                    (uniform.march.y, uniform.march.z) = (step * way.reach, 0.012);
                    uniform.rect = rect;
                    (uniform.params.x, uniform.params.y) = (MOST_STEPS, even_out as u32);
                    uniform.facet.w = if camera.hdr { 0 } else { FLAG_AS_SHOWN };
                    if exact {
                        uniform.facet.w |= FLAG_EXACT_EDGES;
                    }
                    // Its far side: as far past where it was lit as the box
                    // around it goes.
                    let (lo, hi) = way.bounds;
                    let past = (way.middle - lo).max(hi - way.middle).length();
                    (uniform.facet_f.x, uniform.facet_f.y) = (away + past, pixel * divisor);
                    let mut texture =
                        |label, format| cached_texture(&mut texture_cache, &device, label, eye.low(divisor), format);
                    let size = UVec2::new(rect.z, rect.w) - UVec2::new(rect.x, rect.y);
                    Some(FireDraw {
                        marched: texture("fire", TextureFormat::Rgba16Float),
                        smooth: even_out.then(|| texture("fire_smooth", TextureFormat::Rgba16Float)),
                        edges: exact.then(|| texture("fire_edges", TextureFormat::Rg32Float)),
                        way: ways.0.get(fire.id)?.clone(),
                        fire_offset,
                        view_offset: uniforms.views.push(&uniform),
                        tiles: ((size + MARCH_WORKGROUP - 1) / MARCH_WORKGROUP).max(UVec2::ONE),
                        scissor: eye.scissor(covers),
                    })
                })
                .collect();
            Some(ViewFires {
                msaa: msaa_on,
                exact: overlays.exact,
                march,
                smooth,
                composite,
                draws,
            })
        })();
        match prepared {
            Some(fires) => {
                commands.entity(entity).insert(fires);
            }
            None => {
                commands.entity(entity).remove::<ViewFires>();
            }
        }
    }
    uniforms.fires.write_buffer(&device, &queue);
    uniforms.views.write_buffer(&device, &queue);
}

#[allow(clippy::too_many_arguments)]
pub(super) fn fire_pass(
    view: ViewQuery<(&ViewTarget, &ViewDepthStencilTexture, &ViewFires, &ExtractedView)>,
    transparent_phases: Res<ViewSortedRenderPhases<Transparent3d>>,
    gpu: Option<Res<SmokeGpu>>,
    pipelines: Option<Res<FirePipelines>>,
    specializer: Option<Res<OverlaySpecializer>>,
    uniforms: Res<FireUniforms>,
    pipeline_cache: Res<PipelineCache>,
    mut ctx: RenderContext,
) {
    let (Some(gpu), Some(pipelines), Some(specializer)) = (gpu, pipelines, specializer) else {
        return;
    };
    let (target, depth, fires, extracted_view) = view.into_inner();
    let msaa = fires.msaa as usize;
    // Into the same target as the smokes: see `smoke_pass`.
    let resolved = fires.msaa
        && fires.exact.is_none()
        && transparent_phases
            .get(&extracted_view.retained_view_entity)
            .is_none_or(|phase| phase.items.is_empty());
    let (Some(march), Some(smooth), Some(composite)) = (
        pipeline_cache.get_compute_pipeline(fires.march),
        pipeline_cache.get_compute_pipeline(fires.smooth),
        pipeline_cache.get_render_pipeline(fires.composite[resolved as usize]),
    ) else {
        return;
    };
    let (Some(globals), Some(fire_binding), Some(view_binding), Some(depth_view)) = (
        gpu.globals.binding(),
        uniforms.fires.binding(),
        uniforms.views.binding(),
        depth.attachment.depth_stencil_views().depth_only_view(),
    ) else {
        return;
    };
    let device = ctx.render_device().clone();
    let diagnostics = ctx.diagnostic_recorder();
    let diagnostics = diagnostics.as_deref();
    let march_layout = pipeline_cache.get_bind_group_layout(&pipelines.march.layouts[msaa]);
    let smooth_layout = pipeline_cache.get_bind_group_layout(&pipelines.smooth.layouts[msaa]);
    let groups: Vec<_> = fires
        .draws
        .iter()
        .map(|draw| {
            let marched = &draw.marched.default_view;
            let smooth = draw.smooth.as_ref().map(|texture| &texture.default_view);
            let march = device.create_bind_group(
                "fire_march",
                &march_layout,
                &BindGroupEntries::sequential((
                    fire_binding.clone(),
                    view_binding.clone(),
                    depth_view,
                    &draw.way,
                    &gpu.linear_clamp,
                    &gpu.noise_view,
                    &gpu.linear_repeat,
                    marched,
                    globals.clone(),
                    &gpu.atlas.lit_view,
                    &gpu.atlas.open_view,
                    draw.edges.as_ref().map_or(&gpu.edges_unused, |t| &t.default_view),
                )),
            );
            let composite = composite_bind_group(
                "fire_composite",
                &device,
                &pipeline_cache,
                &specializer,
                fires.msaa,
                (view_binding.clone(), depth_view, smooth.unwrap_or(marched)),
                draw.edges.as_ref(),
            );
            let smooth = smooth.map(|smooth| {
                device.create_bind_group(
                    "fire_smooth",
                    &smooth_layout,
                    &BindGroupEntries::sequential((view_binding.clone(), depth_view, marched, smooth)),
                )
            });
            (march, smooth, composite)
        })
        .collect();

    let span = diagnostics.time_span(ctx.command_encoder(), "fire_march");
    {
        let mut pass = ctx.command_encoder().begin_compute_pass(&ComputePassDescriptor {
            label: Some("fire_march"),
            timestamp_writes: None,
        });
        pass.set_pipeline(march);
        for (draw, (group, ..)) in fires.draws.iter().zip(&groups) {
            pass.set_bind_group(0, group, &[draw.fire_offset, draw.view_offset]);
            pass.dispatch_workgroups(draw.tiles.x, draw.tiles.y, 1);
        }
        pass.set_pipeline(smooth);
        for (draw, (_, group, _)) in fires.draws.iter().zip(&groups) {
            if let Some(group) = group {
                pass.set_bind_group(0, group, &[draw.view_offset]);
                pass.dispatch_workgroups(draw.tiles.x, draw.tiles.y, 1);
            }
        }
    }
    span.end(ctx.command_encoder());

    let span = diagnostics.time_span(ctx.command_encoder(), "fire_composite");
    {
        let mut pass = overlay_pass!(ctx, target, resolved, fires.exact, depth_view, "fire_composite");
        pass.set_pipeline(composite);
        for (draw, (.., group)) in fires.draws.iter().zip(&groups) {
            let s = draw.scissor;
            pass.set_bind_group(0, group, &[draw.view_offset]);
            pass.set_scissor_rect(s.x, s.y, s.z, s.w);
            pass.draw(0..3, 0..1);
        }
    }
    span.end(ctx.command_encoder());
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The closer a fire is, the coarser it's marched, never finer than the
    /// dial asks for, and only as coarse as its skin allows with its grain
    /// evened out.
    #[test]
    fn a_fire_is_marched_as_coarse_as_its_skin_allows() {
        for (divisor, _) in MARCH {
            for (force, needs) in [(0.0, SKIN_PIXELS.0), (1.0, SKIN_PIXELS.1)] {
                let mut last = divisor;
                for deep in 0..60 {
                    let (found, even_out) = resolution(divisor, deep as f32, force);
                    let case = format!("dial {divisor}, force {force}, {deep} pixels deep");
                    assert!(found >= last && found <= COARSEST, "{case}: {found} after {last}");
                    assert_eq!(even_out, deep as f32 >= found * needs, "{case}: at {found}");
                    assert!(even_out || found == divisor, "{case}: {found} with its grain");
                    last = found;
                }
                assert_eq!(last, COARSEST, "dial {divisor}, force {force}: up close");
            }
        }
        // A bomb's skin, 10 m and 100 m away at 1080p and the best step.
        assert_eq!(resolution(2.0, 25.0, 1.0), (4.0, true));
        assert_eq!(resolution(2.0, 2.5, 1.0), (2.0, false));
    }

    /// `Now` is numbers alone, so wgpu can't tell when its order here isn't the
    /// shader's.
    #[test]
    fn now_is_as_the_shader_reads_it() {
        fn fields(source: &str) -> Vec<&str> {
            let (_, from) = source.split_once("struct Now {").unwrap();
            let (fields, _) = from.split_once('}').unwrap();
            fields
                .lines()
                .filter_map(|line| line.trim().strip_suffix(": f32,"))
                .collect()
        }
        let ours = fields(include_str!("fire.rs"));
        assert_eq!(ours.len() * size_of::<f32>(), size_of::<Now>());
        assert_eq!(ours, fields(include_str!("../shaders/fire_march.wesl")));
    }
}
