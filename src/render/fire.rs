//! Draws fires ([`crate::fire`]), after the smokes. Per camera, each fire is
//! raymarched at reduced resolution inside the part of the screen it can
//! reach (`fire_march.wesl`), less what the smokes before it hide, into a
//! texture of its own. Then they are laid over the scene by the smoke's own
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
    fire::FireFrame,
    quality::{TIERS, tier_from_quality},
};

/// `smoke_common.wesl`: what a fire's march writes is already as the screen
/// shows it, so the composite leaves its brightness alone.
const FLAG_AS_SHOWN: u32 = 16;

/// `fire_march.wesl`'s `Fire`. In the internal frame.
#[derive(ShaderType, Clone, Copy)]
struct GpuFire {
    /// xyz: the grid's minimum corner, w: its voxel size.
    grid_min: Vec4,
    /// xyz: its voxels, w: how far out the fire gets in the open.
    grid_dims: Vec4,
    /// xyz: a box around all of it, w: seconds since it was lit.
    bounds_min: Vec4,
    /// w: seconds it burns for.
    bounds_max: Vec4,
    /// xyz: where it was lit, w: seconds until the last smoke is gone.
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
}

/// What marches fires, without MSAA and with it.
#[derive(Resource)]
pub(super) struct FirePipelines {
    shader: Handle<Shader>,
    layouts: [BindGroupLayoutDescriptor; 2],
    /// Made for the first camera to need each.
    marches: [Option<CachedComputePipelineId>; 2],
}

impl FirePipelines {
    fn march(&mut self, msaa: bool, pipeline_cache: &PipelineCache) -> CachedComputePipelineId {
        *self.marches[msaa as usize].get_or_insert_with(|| {
            pipeline_cache.queue_compute_pipeline(ComputePipelineDescriptor {
                label: Some("fire_march_pipeline".into()),
                layout: vec![self.layouts[msaa as usize].clone()],
                shader: self.shader.clone(),
                shader_defs: multisampled(msaa),
                entry_point: Some("march".into()),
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
    march: CachedComputePipelineId,
    composite: OverlayPipelines,
    draws: Vec<FireDraw>,
}

impl ViewFires {
    /// How many fires the camera draws.
    #[cfg(test)]
    pub(super) fn count(&self) -> usize {
        self.draws.len()
    }
}

struct FireDraw {
    /// What its march writes and its composite reads.
    texture: CachedTexture,
    way: TextureView,
    fire_offset: u32,
    view_offset: u32,
    rect: UVec4,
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
    let layouts = [false, true].map(|msaa| {
        let depth = if msaa {
            texture_depth_2d_multisampled()
        } else {
            texture_depth_2d()
        };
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
                    depth,
                    texture_3d(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    texture_3d(TextureSampleType::Float { filterable: true }),
                    sampler(SamplerBindingType::Filtering),
                    texture_storage_2d(TextureFormat::Rgba16Float, StorageTextureAccess::WriteOnly),
                    uniform_buffer::<GpuGlobals>(false),
                    texture_3d(TextureSampleType::Float { filterable: true }),
                    texture_3d(TextureSampleType::Float { filterable: true }),
                ),
            ),
        )
    });
    commands.insert_resource(FirePipelines {
        shader: fire_shader(&asset_server),
        layouts,
        marches: [None; 2],
    });
}

/// How fires are marched at each step of the dial, cheapest first: at 1 over
/// how much of the screen's resolution each way, and how long a step is, as a
/// share of how far out the fire gets in the open. No step changes a fire's
/// shape, only how finely it's drawn.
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
            let march = pipelines.march(msaa_on, &pipeline_cache);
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
            let composite = [msaa.samples(), 1].map(|samples| {
                let key = OverlayKey {
                    kind: OverlayKind::Composite,
                    msaa: msaa_on,
                    samples,
                    hdr: camera.hdr,
                    format: view.target_format,
                };
                specialized.specialize(&pipeline_cache, &specializer, key)
            });
            // The angle of one of the march's pixels.
            let pixel = 2.0 / (eye.zoom * eye.size.y as f32) * divisor;
            let draws = seen
                .into_iter()
                .filter_map(|(fire, covers, _)| {
                    let way = &fire.way;
                    let rect = eye.low_rect(covers, divisor);
                    let fire_offset = uniforms.fires.push(&GpuFire {
                        grid_min: way.min.extend(way.voxel_size),
                        grid_dims: way.dims.as_vec3().extend(way.reach),
                        bounds_min: way.bounds.0.extend(fire.age),
                        bounds_max: way.bounds.1.extend(fire.burn_time),
                        middle: way.middle.extend(fire.lifetime),
                        soot: fire.soot.extend(fire.brightness),
                        to_sun: frame.sun_direction.extend(fire.seed),
                        sun: frame.sun_color.extend(fire.force),
                        sky: frame.ambient.extend(way.longest),
                    });
                    let mut uniform = eye.uniform(divisor);
                    (uniform.march.y, uniform.march.z) = (step * way.reach, 0.012);
                    uniform.rect = rect;
                    uniform.params.x = MOST_STEPS;
                    uniform.facet.w = if camera.hdr { 0 } else { FLAG_AS_SHOWN };
                    uniform.facet_f.y = pixel;
                    Some(FireDraw {
                        texture: cached_texture(
                            &mut texture_cache,
                            &device,
                            "fire",
                            eye.low(divisor),
                            TextureFormat::Rgba16Float,
                        ),
                        way: ways.0.get(fire.id)?.clone(),
                        fire_offset,
                        view_offset: uniforms.views.push(&uniform),
                        rect,
                        scissor: eye.scissor(covers),
                    })
                })
                .collect();
            Some(ViewFires {
                msaa: msaa_on,
                march,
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
        && transparent_phases
            .get(&extracted_view.retained_view_entity)
            .is_none_or(|phase| phase.items.is_empty());
    let (Some(march), Some(composite), Some(globals), Some(fire_binding), Some(view_binding), Some(depth_view)) = (
        pipeline_cache.get_compute_pipeline(fires.march),
        pipeline_cache.get_render_pipeline(fires.composite[resolved as usize]),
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
    let march_layout = pipeline_cache.get_bind_group_layout(&pipelines.layouts[msaa]);
    let composite_layout = pipeline_cache.get_bind_group_layout(&specializer.composite_layouts[msaa]);
    let groups: Vec<_> = fires
        .draws
        .iter()
        .map(|draw| {
            let texture = &draw.texture.default_view;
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
                    texture,
                    globals.clone(),
                    &gpu.lit_view,
                    &gpu.open_view,
                )),
            );
            let composite = device.create_bind_group(
                "fire_composite",
                &composite_layout,
                &BindGroupEntries::sequential((view_binding.clone(), depth_view, texture)),
            );
            (march, composite)
        })
        .collect();

    let span = diagnostics.time_span(ctx.command_encoder(), "fire_march");
    {
        let mut pass = ctx.command_encoder().begin_compute_pass(&ComputePassDescriptor {
            label: Some("fire_march"),
            timestamp_writes: None,
        });
        pass.set_pipeline(march);
        for (draw, (group, _)) in fires.draws.iter().zip(&groups) {
            let r = draw.rect;
            let tiles = (UVec2::new(r.z, r.w) - UVec2::new(r.x, r.y) + MARCH_WORKGROUP - 1) / MARCH_WORKGROUP;
            pass.set_bind_group(0, group, &[draw.fire_offset, draw.view_offset]);
            pass.dispatch_workgroups(tiles.x.max(1), tiles.y.max(1), 1);
        }
    }
    span.end(ctx.command_encoder());

    let span = diagnostics.time_span(ctx.command_encoder(), "fire_composite");
    {
        let mut pass = overlay_pass!(ctx, target, resolved, "fire_composite");
        pass.set_pipeline(composite);
        for (draw, (_, group)) in fires.draws.iter().zip(&groups) {
            let s = draw.scissor;
            pass.set_bind_group(0, group, &[draw.view_offset]);
            pass.set_scissor_rect(s.x, s.y, s.z, s.w);
            pass.draw(0..3, 0..1);
        }
    }
    span.end(ctx.command_encoder());
}
